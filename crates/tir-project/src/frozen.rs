//! Frozen nodes' results, saved in `frozen/<node id>.bin` so a frozen node gives the same
//! result after the project is reopened and in a command-line build.
//!
//! Each file holds every result the node was saved with, one per cook target (the sizes it
//! was shown and built at), each with every output of the node. Numbers are stored exactly:
//!
//! ```text
//! "TIRFROZ1"                      8 bytes
//! node id                         u64
//! node type                       u32 length, UTF-8
//! result count                    u32
//!   per result: width, height     u32, u32
//!               area              origin x, origin y, size x, size y: f32
//!               output count      u32
//!     per output: kind            u8 (0 height, 1 mask, 2 colour, 3 direction)
//!                 width, height   u32, u32
//!                 area            4 × f32
//!                 numbers         f32 × width × height × (1, 1, 4 or 3)
//! check                           u64, FNV-1a of every byte before it
//! ```
//!
//! All little-endian. A file that is missing, cut short, damaged or of the wrong size is left
//! out with a warning, and the node cooks again.

use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use tir_core::field::{ColourField, DirectionField, Extent, Field, Value};
use tir_core::{CookTarget, FrozenResult, Graph, NodeId, Registry};

/// The folder in the project that holds the saved results.
pub const FROZEN_DIR: &str = "frozen";
const MAGIC: &[u8; 8] = b"TIRFROZ1";
/// The largest side a result may have (a build's limit).
const MAX_SIDE: u32 = 16384;
/// More results or outputs than this in one file means it is damaged.
const MAX_COUNT: u32 = 64;

fn file_name(id: NodeId) -> String {
    format!("{}.bin", id.0)
}

fn channels(kind: u8) -> Option<usize> {
    match kind {
        0 | 1 => Some(1),
        2 => Some(4),
        3 => Some(3),
        _ => None,
    }
}

fn kind_of(v: &Value) -> u8 {
    match v {
        Value::Height(_) => 0,
        Value::Mask(_) => 1,
        Value::Colour(_) => 2,
        Value::Direction(_) => 3,
    }
}

fn extent_of(v: &Value) -> Extent {
    match v {
        Value::Height(f) | Value::Mask(f) => f.extent,
        Value::Colour(c) => c.extent,
        Value::Direction(d) => d.extent,
    }
}

fn checksum(bytes: &[u8]) -> u64 {
    tir_core::hash::fnv64(bytes)
}

fn put_extent(out: &mut Vec<u8>, e: &Extent) {
    for x in [e.origin_m[0], e.origin_m[1], e.size_m[0], e.size_m[1]] {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

/// The file's bytes for node `id` of type `type_id` and its `results`.
pub fn encode(id: NodeId, type_id: &str, results: &[FrozenResult]) -> Vec<u8> {
    let size: usize = results
        .iter()
        .flat_map(|r| &r.values)
        .map(|v| v.bytes() + 64)
        .sum();
    let mut out = Vec::with_capacity(size + 64 + type_id.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&id.0.to_le_bytes());
    out.extend_from_slice(&(type_id.len() as u32).to_le_bytes());
    out.extend_from_slice(type_id.as_bytes());
    out.extend_from_slice(&(results.len() as u32).to_le_bytes());
    for r in results {
        out.extend_from_slice(&r.target.w.to_le_bytes());
        out.extend_from_slice(&r.target.h.to_le_bytes());
        put_extent(&mut out, &r.target.extent);
        out.extend_from_slice(&(r.values.len() as u32).to_le_bytes());
        for v in &r.values {
            let (w, h) = v.resolution();
            out.push(kind_of(v));
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&h.to_le_bytes());
            put_extent(&mut out, &extent_of(v));
            for x in tir_core::cook::value_data(v) {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
    }
    let check = checksum(&out);
    out.extend_from_slice(&check.to_le_bytes());
    out
}

/// Reads the file's parts in order, refusing to read past its end.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.bytes.len() - self.at < n {
            bail!("the file is cut short");
        }
        let s = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into()?))
    }
    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn side(&mut self) -> Result<u32> {
        let s = self.u32()?;
        if !(1..=MAX_SIDE).contains(&s) {
            bail!("a size of {s} is out of range");
        }
        Ok(s)
    }
    fn count(&mut self) -> Result<u32> {
        let n = self.u32()?;
        if n > MAX_COUNT {
            bail!("it says it holds {n} parts");
        }
        Ok(n)
    }
    fn extent(&mut self) -> Result<Extent> {
        let v = [self.f32()?, self.f32()?, self.f32()?, self.f32()?];
        Ok(Extent {
            origin_m: [v[0], v[1]],
            size_m: [v[2], v[3]],
        })
    }
    fn floats(&mut self, n: usize) -> Result<Vec<f32>> {
        let raw = self.take(
            n.checked_mul(4)
                .ok_or_else(|| anyhow::anyhow!("too large"))?,
        )?;
        Ok(raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect())
    }
}

/// The results in `bytes`, which must be node `id`'s of type `type_id`. Every output must be
/// its result's size.
pub fn decode(bytes: &[u8], id: NodeId, type_id: &str) -> Result<Vec<FrozenResult>> {
    if bytes.len() < MAGIC.len() + 8 || &bytes[..MAGIC.len()] != MAGIC {
        bail!("it is not a saved result");
    }
    let (body, check) = bytes.split_at(bytes.len() - 8);
    if checksum(body) != u64::from_le_bytes(check.try_into()?) {
        bail!("the file is damaged or cut short");
    }
    let mut r = Reader {
        bytes: body,
        at: MAGIC.len(),
    };
    let saved_id = r.u64()?;
    if saved_id != id.0 {
        bail!("it belongs to node {saved_id}");
    }
    let len = r.u32()? as usize;
    let saved_type = String::from_utf8_lossy(r.take(len)?).into_owned();
    if saved_type != type_id {
        bail!("it is for a different kind of node ({saved_type})");
    }
    let mut out = Vec::new();
    for _ in 0..r.count()? {
        let (w, h) = (r.side()?, r.side()?);
        let target = CookTarget {
            w,
            h,
            extent: r.extent()?,
        };
        let mut values = Vec::new();
        for _ in 0..r.count()? {
            let kind = r.u8()?;
            let ch = channels(kind).ok_or_else(|| anyhow::anyhow!("unknown output kind {kind}"))?;
            let (vw, vh) = (r.side()?, r.side()?);
            if (vw, vh) != (w, h) {
                bail!("an output is {vw} × {vh}, not {w} × {h}");
            }
            let extent = r.extent()?;
            let data = r.floats(w as usize * h as usize * ch)?;
            values.push(match kind {
                0 | 1 => {
                    let f = Arc::new(Field { w, h, extent, data });
                    if kind == 0 {
                        Value::Height(f)
                    } else {
                        Value::Mask(f)
                    }
                }
                2 => Value::Colour(Arc::new(ColourField {
                    w,
                    h,
                    extent,
                    data: data.as_chunks::<4>().0.to_vec(),
                    // Not saved: a frozen colour is drawn from its colours alone.
                    cover: None,
                })),
                _ => Value::Direction(Arc::new(DirectionField {
                    w,
                    h,
                    extent,
                    data: data.as_chunks::<3>().0.to_vec(),
                })),
            });
        }
        out.push(FrozenResult { target, values });
    }
    if r.at != body.len() {
        bail!("it has more in it than it should");
    }
    Ok(out)
}

/// The frozen nodes of `graph` that `frozen` has results for: what a save writes.
fn to_write<'a>(
    graph: &'a Graph,
    frozen: &'a BTreeMap<NodeId, Vec<FrozenResult>>,
) -> impl Iterator<Item = (NodeId, &'a str, &'a [FrozenResult])> {
    frozen.iter().filter_map(|(id, results)| {
        let n = graph.nodes.get(id).filter(|n| n.frozen)?;
        (!results.is_empty()).then_some((*id, n.type_id.as_str(), results.as_slice()))
    })
}

/// True when the file at `path` already holds exactly `bytes`, compared in full: a file damaged
/// anywhere is written again. Reading it costs far less than writing and flushing it.
fn unchanged(path: &Path, bytes: &[u8]) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == bytes.len() as u64)
        && std::fs::read(path).is_ok_and(|old| old == bytes)
}

/// Write each frozen node's results into `dir/frozen/`, each file atomically; a file that
/// already holds the same is left as it is. Returns the file names that belong there now.
pub fn write_all(
    dir: &Path,
    graph: &Graph,
    frozen: &BTreeMap<NodeId, Vec<FrozenResult>>,
) -> Result<BTreeSet<String>> {
    let mut kept = BTreeSet::new();
    let folder = dir.join(FROZEN_DIR);
    for (id, type_id, results) in to_write(graph, frozen) {
        if kept.is_empty() {
            std::fs::create_dir_all(&folder)?;
        }
        let name = file_name(id);
        let path = folder.join(&name);
        let bytes = encode(id, type_id, results);
        if !unchanged(&path, &bytes) {
            tir_io::write_atomic(&path, &bytes)?;
        }
        kept.insert(name);
    }
    Ok(kept)
}

/// Remove every saved result in `dir/frozen/` not named in `kept` (an unfrozen or deleted
/// node's, or a damaged one), with any temporary file a crash left, and the folder itself
/// when nothing is left. Best effort: what cannot be removed now goes at the next save.
pub fn remove_others(dir: &Path, kept: &BTreeSet<String>) {
    let folder = dir.join(FROZEN_DIR);
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = name.ends_with(".bin") || (name.starts_with('.') && name.ends_with(".tmp"));
        if ours && !kept.contains(&name) && e.path().is_file() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    if kept.is_empty() {
        // Only when empty: anything else put there is left alone.
        let _ = std::fs::remove_dir(&folder);
    }
}

/// The saved results of `graph`'s frozen nodes in `dir`, with a plain-language warning for
/// each frozen node whose file is missing (when the project has saved results at all),
/// unreadable, or does not fit the node. Files of nodes that are gone or not frozen are left
/// out quietly; the next save removes them.
pub fn read_all(
    dir: &Path,
    graph: &Graph,
    registry: &Registry,
) -> (BTreeMap<NodeId, Vec<FrozenResult>>, Vec<String>) {
    let folder = dir.join(FROZEN_DIR);
    let mut out = BTreeMap::new();
    let mut warnings = Vec::new();
    // A project saved before results were kept has no folder: it opens as it always did.
    if !folder.is_dir() {
        return (out, warnings);
    }
    for n in graph.nodes.values().filter(|n| n.frozen) {
        let schema = registry.schema(&n.type_id);
        let label = schema.map_or(n.type_id.as_str(), |s| s.label.as_str());
        let path = folder.join(file_name(n.id));
        let read = std::fs::read(&path)
            .map_err(anyhow::Error::from)
            .and_then(|b| decode(&b, n.id, &n.type_id))
            .and_then(|results| {
                let outputs = schema.map(|s| s.outputs.len());
                match results.iter().find(|r| Some(r.values.len()) != outputs) {
                    Some(r) => bail!(
                        "it has {} output(s) and the node has {}",
                        r.values.len(),
                        outputs.unwrap_or(0)
                    ),
                    None => Ok(results),
                }
            });
        let why = match read {
            Ok(results) if !results.is_empty() => {
                out.insert(n.id, results);
                continue;
            }
            Ok(_) => "it is empty".to_string(),
            Err(e) => match e.downcast_ref::<std::io::Error>() {
                Some(io) if io.kind() == std::io::ErrorKind::NotFound => "it is missing".into(),
                _ => format!("{e:#}"),
            },
        };
        warnings.push(format!(
            "{label} (node {}) is frozen, but its saved result ({FROZEN_DIR}/{}) could not be \
             used because {why}, so it will be cooked again and may not match what was frozen.",
            n.id.0,
            file_name(n.id)
        ));
    }
    (out, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Project;
    use tir_core::Params;

    /// A project with a frozen Terrace on a Mountain, and a made-up result for the Terrace at
    /// `res`: every output, with awkward numbers (negative zero, a NaN, a subnormal).
    fn frozen_project(res: u32) -> (Project, NodeId, Vec<FrozenResult>) {
        let reg = tir_nodes::registry();
        let mut p = Project::new("Frozen Test");
        let m = p.graph.add_node("mountain", Params::new(), [0.0, 0.0]);
        let t = p.graph.add_node("terrace", Params::new(), [200.0, 0.0]);
        p.graph
            .connect(
                tir_core::PinRef { node: m, pin: 0 },
                tir_core::PinRef { node: t, pin: 0 },
            )
            .unwrap();
        p.graph.node_mut(t).unwrap().frozen = true;
        let extent = p.meta.extent;
        let outputs = reg.schema("terrace").unwrap().outputs.len();
        let values = (0..outputs)
            .map(|o| {
                let mut data: Vec<f32> =
                    (0..res * res).map(|i| i as f32 * 0.37 - o as f32).collect();
                data[0] = -0.0;
                data[1] = f32::from_bits(0x7fc0_1234);
                data[2] = f32::MIN_POSITIVE / 2.0;
                Value::Height(Arc::new(Field {
                    w: res,
                    h: res,
                    extent,
                    data,
                }))
            })
            .collect();
        let results = vec![FrozenResult {
            target: CookTarget::square(res, extent),
            values,
        }];
        p.frozen.insert(t, results.clone());
        (p, t, results)
    }

    type Bits = Vec<(u32, u32, Vec<u32>)>;

    fn bits(r: &[FrozenResult]) -> Bits {
        r.iter()
            .flat_map(|r| {
                r.values.iter().map(|v| {
                    let (w, h) = v.resolution();
                    let d = tir_core::cook::value_data(v)
                        .iter()
                        .map(|x| x.to_bits())
                        .collect();
                    (w, h, d)
                })
            })
            .collect()
    }

    fn file(dir: &Path, t: NodeId) -> std::path::PathBuf {
        dir.join(FROZEN_DIR).join(file_name(t))
    }

    #[test]
    fn a_frozen_result_reads_back_bit_for_bit() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, t, results) = frozen_project(16);
        p.save(dir.path()).unwrap();
        assert!(file(dir.path(), t).is_file());
        let q = Project::load(dir.path()).unwrap();
        assert!(q.frozen_warnings.is_empty(), "{:?}", q.frozen_warnings);
        assert_eq!(bits(&q.frozen[&t]), bits(&results));
        assert_eq!(q.frozen[&t][0].target, results[0].target);
        // Colour and direction outputs keep every channel too.
        let e = Extent::square(10.0);
        let colour = Value::Colour(Arc::new(ColourField {
            w: 2,
            h: 1,
            extent: e,
            data: vec![[0.1, 0.2, 0.3, 1.0], [0.5, -0.0, 7.0, 0.25]],
            cover: None,
        }));
        let dirn = Value::Direction(Arc::new(DirectionField {
            w: 2,
            h: 1,
            extent: e,
            data: vec![[1.0, 0.0, 0.5], [0.6, 0.8, 1.0]],
        }));
        let r = vec![FrozenResult {
            target: CookTarget {
                w: 2,
                h: 1,
                extent: e,
            },
            values: vec![colour, dirn],
        }];
        let back = decode(&encode(NodeId(9), "x", &r), NodeId(9), "x").unwrap();
        assert_eq!(bits(&back), bits(&r));
        assert!(matches!(back[0].values[0], Value::Colour(_)));
        assert!(matches!(back[0].values[1], Value::Direction(_)));
    }

    #[test]
    fn unfreezing_or_deleting_the_node_then_saving_removes_its_file() {
        for delete in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut p, t, _) = frozen_project(8);
            p.save(dir.path()).unwrap();
            assert!(file(dir.path(), t).is_file());
            let mut q = Project::load(dir.path()).unwrap();
            if delete {
                q.graph.remove_node(t).unwrap();
            } else {
                q.graph.node_mut(t).unwrap().frozen = false;
            }
            q.save(dir.path()).unwrap();
            assert!(!file(dir.path(), t).exists(), "delete: {delete}");
            assert!(
                !dir.path().join(FROZEN_DIR).exists(),
                "no empty folder left"
            );
            let r = Project::load(dir.path()).unwrap();
            assert!(r.frozen.is_empty() && r.frozen_warnings.is_empty());
        }
    }

    #[test]
    fn a_missing_damaged_or_wrong_sized_file_opens_with_a_warning_and_no_result() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, t, _) = frozen_project(8);
        p.save(dir.path()).unwrap();
        let path = file(dir.path(), t);
        let good = std::fs::read(&path).unwrap();
        let mut flipped = good.clone();
        flipped[good.len() / 2] ^= 0x40;
        let mut grown = good.clone();
        grown.extend_from_slice(&[0; 8]);
        // A result whose outputs are not the size it says it is.
        let mut odd = frozen_project(8).2;
        odd[0].target.w = 4;
        let wrong_size = encode(t, "terrace", &odd);
        let other_node = encode(NodeId(77), "terrace", &frozen_project(8).2);
        let cases: Vec<(&str, Option<Vec<u8>>)> = vec![
            ("missing", None),
            ("cut short", Some(good[..good.len() - 100].to_vec())),
            ("damaged", Some(flipped)),
            ("too long", Some(grown)),
            ("empty", Some(vec![])),
            ("wrong size", Some(wrong_size)),
            ("other node", Some(other_node)),
        ];
        for (what, bytes) in cases {
            match bytes {
                Some(b) => std::fs::write(&path, b).unwrap(),
                None => std::fs::remove_file(&path).unwrap(),
            }
            let q = Project::load(dir.path()).unwrap();
            assert!(q.frozen.is_empty(), "{what}");
            assert_eq!(q.frozen_warnings.len(), 1, "{what}");
            let w = &q.frozen_warnings[0];
            assert!(
                w.starts_with(&format!("Terrace (node {}) is frozen", t.0))
                    && w.contains("cooked again"),
                "{what}: {w}"
            );
            assert!(q.graph.nodes[&t].frozen, "still frozen");
        }
        // Saving then removes the useless file.
        std::fs::write(&path, b"junk").unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        q.save(dir.path()).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_project_without_saved_results_opens_and_saves_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, _, _) = frozen_project(8);
        // A frozen node from before results were saved: no folder, no warning.
        p.frozen.clear();
        p.save(dir.path()).unwrap();
        assert!(!dir.path().join(FROZEN_DIR).exists());
        let q = Project::load(dir.path()).unwrap();
        assert!(q.frozen.is_empty() && q.frozen_warnings.is_empty());
        assert!(q.load_warnings.is_empty());
        assert_eq!(q.graph, p.graph);
    }

    #[test]
    fn saving_the_same_result_again_leaves_its_file_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, t, _) = frozen_project(8);
        p.save(dir.path()).unwrap();
        let path = file(dir.path(), t);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        // Damaged in the middle (its length and check at the end as before): written again.
        let good = std::fs::read(&path).unwrap();
        let mut bad = good.clone();
        bad[good.len() / 2] ^= 1;
        std::fs::write(&path, &bad).unwrap();
        q.save(dir.path()).unwrap();
        assert!(std::fs::read(&path).unwrap() == good);
    }
}
