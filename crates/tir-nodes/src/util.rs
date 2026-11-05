//! Shared helpers for node implementations.

use rayon::prelude::*;
use std::sync::Arc;
use tir_core::{CookCtx, CookError, Field, Params, Value};

/// The value of param `name`. A node reads only params its schema declares and the engine
/// fills every one in, so a missing name is a typo in the node (or a schema that lost the
/// param). It reads as zero / empty in a release build, so a student's cook never panics, and
/// panics in tests and debug builds, where it is caught the first time the node cooks.
fn param<'a>(p: &'a Params, name: &str) -> Option<&'a tir_core::ParamValue> {
    let v = p.get(name);
    if v.is_none() && cfg!(any(test, debug_assertions)) {
        panic!("node read param `{name}` that its schema does not declare");
    }
    v
}

pub fn p_f32(p: &Params, name: &str) -> f32 {
    param(p, name).map(|v| v.as_f32()).unwrap_or(0.0)
}
pub fn p_i32(p: &Params, name: &str) -> i32 {
    param(p, name).map(|v| v.as_i32()).unwrap_or(0)
}
pub fn p_bool(p: &Params, name: &str) -> bool {
    param(p, name).map(|v| v.as_bool()).unwrap_or(false)
}
pub fn p_str<'a>(p: &'a Params, name: &str) -> &'a str {
    param(p, name).map(|v| v.as_str()).unwrap_or("")
}
pub fn p_seed(p: &Params, name: &str) -> u32 {
    p_i32(p, name) as u32
}
/// A seed that falls back to `default` when absent, for nodes whose default seed reproduces
/// the fixed pattern they had before they had a seed.
pub fn p_seed_or(p: &Params, name: &str, default: u32) -> u32 {
    p.get(name).map(|v| v.as_i32() as u32).unwrap_or(default)
}

/// Resolve a user-supplied file path against the project folder. Absolute paths and any
/// path that ends up outside the project folder are refused, so a shared project cannot
/// make a node read arbitrary files. With no project folder only plain relative paths
/// (no `..`) are accepted, resolved against the working directory.
pub fn resolve_project_path(
    project_dir: Option<&std::path::Path>,
    path: &str,
    node: &str,
) -> Result<std::path::PathBuf, CookError> {
    use std::path::{Component, Path};
    let rel = Path::new(path);
    let outside = || {
        CookError::Node(format!(
            "{node}: `{path}` must be a file inside the project folder"
        ))
    };
    if rel.is_absolute() || rel.has_root() {
        return Err(outside());
    }
    match project_dir {
        Some(d) => {
            let full = d.join(rel);
            let inside = full
                .canonicalize()
                .ok()
                .zip(d.canonicalize().ok())
                .is_some_and(|(f, d)| f.starts_with(d));
            if inside {
                Ok(full)
            } else {
                Err(CookError::Node(format!(
                    "{node}: `{path}` is missing or outside the project folder"
                )))
            }
        }
        None => {
            if rel
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            {
                return Err(outside());
            }
            Ok(rel.to_path_buf())
        }
    }
}

/// The file a cache holds: its path, modified time, size and decoded value.
type CachedFile<T> = (std::path::PathBuf, std::time::SystemTime, u64, Arc<T>);

/// A one-entry cache of a decoded file, keyed by its path, modified time and size, so a node
/// that reads a big file decodes it once and not on every cook. One entry bounds the memory;
/// a file that changed on disk (or another file) is decoded afresh.
pub struct FileCache<T> {
    slot: std::sync::Mutex<Option<CachedFile<T>>>,
}

impl<T> FileCache<T> {
    pub const fn new() -> Self {
        FileCache {
            slot: std::sync::Mutex::new(None),
        }
    }

    /// The decoded file, from the cache when `path` is unchanged since it was loaded. `load`
    /// receives the file's size in bytes (already read from its metadata), so it can refuse a
    /// file that is too big before opening it.
    pub fn get_or_load(
        &self,
        path: &std::path::Path,
        load: impl FnOnce(u64) -> anyhow::Result<T>,
    ) -> anyhow::Result<Arc<T>> {
        let meta = std::fs::metadata(path)?;
        let (mtime, len) = (meta.modified()?, meta.len());
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((p, t, l, v)) = slot.as_ref()
            && p == path
            && *t == mtime
            && *l == len
        {
            return Ok(v.clone());
        }
        let v = Arc::new(load(len)?);
        *slot = Some((path.to_path_buf(), mtime, len, v.clone()));
        Ok(v)
    }
}

impl<T> Default for FileCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Required scalar input.
pub fn input_field<'a>(
    inputs: &'a [Option<Value>],
    i: usize,
    name: &str,
) -> Result<&'a Arc<Field>, CookError> {
    inputs
        .get(i)
        .and_then(|v| v.as_ref())
        .and_then(|v| v.field())
        .ok_or_else(|| CookError::MissingInput(name.into()))
}

/// Optional scalar input.
pub fn opt_field(inputs: &[Option<Value>], i: usize) -> Option<&Arc<Field>> {
    inputs
        .get(i)
        .and_then(|v| v.as_ref())
        .and_then(|v| v.field())
}

pub fn height(f: Field) -> Value {
    Value::Height(Arc::new(f))
}
pub fn mask(f: Field) -> Value {
    Value::Mask(Arc::new(f))
}

/// Build a field from a function of world coordinates (metres).
pub fn from_world(ctx: &CookCtx, f: impl Fn(f32, f32) -> f32 + Sync) -> Field {
    let (w, h, e) = (ctx.w, ctx.h, ctx.extent);
    Field::from_fn(w, h, e, |x, y| {
        let p = e.world_at(x, y, w, h);
        f(p[0], p[1])
    })
}

/// Combine two fields pixel-wise.
pub fn zip(a: &Field, b: &Field, f: impl Fn(f32, f32) -> f32 + Sync) -> Field {
    let mut out = a.clone();
    out.data
        .par_iter_mut()
        .zip(&b.data)
        .for_each(|(o, &bv)| *o = f(*o, bv));
    out
}

/// Combine three fields pixel-wise.
pub fn zip3(a: &Field, b: &Field, c: &Field, f: impl Fn(f32, f32, f32) -> f32 + Sync) -> Field {
    let mut out = a.clone();
    out.data
        .par_iter_mut()
        .zip(&b.data)
        .zip(&c.data)
        .for_each(|((o, &bv), &cv)| *o = f(*o, bv, cv));
    out
}

/// The widest Gaussian (sigma, in pixels) blurred with its exact kernel. Wider ones use three
/// box passes, which cost the same at any width, so a big radius is never cut short.
const EXACT_BLUR_SIGMA_PX: f32 = 85.0;

/// Gaussian blur with sigma in pixels, separable, clamped borders. Sigma ≤ 0 returns a copy.
/// Up to [`EXACT_BLUR_SIGMA_PX`] the kernel is exact; wider blurs are three box blurs (within
/// about 3% of a Gaussian), so the same radius in metres blurs the same at any resolution.
pub fn gaussian_blur(f: &Field, sigma_px: f32) -> Field {
    if sigma_px <= 0.01 {
        return f.clone();
    }
    if sigma_px > EXACT_BLUR_SIGMA_PX {
        return box_gaussian(f, sigma_px);
    }
    let r = (sigma_px * 3.0).ceil() as i64;
    let kernel: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma_px * sigma_px)).exp())
        .collect();
    let sum: f32 = kernel.iter().sum();
    let kernel: Vec<f32> = kernel.iter().map(|k| k / sum).collect();
    let (w, h) = (f.w as usize, f.h as usize);
    let mut tmp = f.clone();
    tmp.data
        .par_chunks_mut(w)
        .zip(f.data.par_chunks(w))
        .for_each(|(out, src)| {
            for (x, o) in out.iter_mut().enumerate() {
                let mut acc = 0.0;
                for (k, kv) in kernel.iter().enumerate() {
                    let sx = (x as i64 + k as i64 - r).clamp(0, w as i64 - 1);
                    acc += src[sx as usize] * kv;
                }
                *o = acc;
            }
        });
    let mut out = f.clone();
    out.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut acc = 0.0;
            for (k, kv) in kernel.iter().enumerate() {
                let sy = (y as i64 + k as i64 - r).clamp(0, h as i64 - 1);
                acc += tmp.data[sy as usize * w + x] * kv;
            }
            *o = acc;
        }
    });
    out
}

/// A Gaussian of `sigma_px` as three successive box blurs per axis (the box widths of Kovesi's
/// "Fast Almost-Gaussian Filtering"), each a running sum with clamped borders.
fn box_gaussian(f: &Field, sigma_px: f32) -> Field {
    let n = 3.0f32;
    let ideal = (12.0 * sigma_px * sigma_px / n + 1.0).sqrt();
    let mut lower = ideal.floor() as i64;
    if lower % 2 == 0 {
        lower -= 1;
    }
    let lower_f = lower as f32;
    let m = ((12.0 * sigma_px * sigma_px - n * lower_f * lower_f - 4.0 * n * lower_f - 3.0 * n)
        / (-4.0 * lower_f - 4.0))
        .round() as i64;
    let radii: Vec<i64> = (0..3)
        .map(|i| (if i < m { lower } else { lower + 2 } - 1) / 2)
        .collect();
    let (w, h) = (f.w as usize, f.h as usize);
    let mut data = f.data.clone();
    for &r in &radii {
        data.par_chunks_mut(w).for_each(|row| box_line(row, r));
    }
    let mut t = transpose(&data, w, h);
    for &r in &radii {
        t.par_chunks_mut(h).for_each(|col| box_line(col, r));
    }
    Field {
        data: transpose(&t, h, w),
        w: f.w,
        h: f.h,
        extent: f.extent,
    }
}

/// Box blur of one line in place: each sample becomes the mean of the `2r + 1` around it, with
/// the end samples repeated past the ends.
fn box_line(line: &mut [f32], r: i64) {
    let n = line.len() as i64;
    if n == 0 || r <= 0 {
        return;
    }
    let at = |i: i64| line[i.clamp(0, n - 1) as usize] as f64;
    let mut acc: f64 = (-r..=r).map(at).sum();
    let width = (2 * r + 1) as f64;
    let out: Vec<f32> = (0..n)
        .map(|i| {
            let v = (acc / width) as f32;
            acc += at(i + r + 1) - at(i - r);
            v
        })
        .collect();
    line.copy_from_slice(&out);
}

/// The transpose of a `w` x `h` row-major grid, as an `h` x `w` one.
fn transpose(data: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        for (y, o) in col.iter_mut().enumerate() {
            *o = data[y * w + x];
        }
    });
    out
}

/// Grey-scale morphological erosion (min) or dilation (max) with a square radius in pixels.
/// The cost does not grow with the radius (van Herk / Gil-Werman), so a big radius in metres
/// is never cut short; one past the grid's size reaches everywhere already and is capped there.
pub fn morph(f: &Field, radius_px: i64, max: bool) -> Field {
    let (w, h) = (f.w as usize, f.h as usize);
    let r = radius_px.clamp(0, w.max(h) as i64) as usize;
    if r == 0 {
        return f.clone();
    }
    let mut data = f.data.clone();
    data.par_chunks_mut(w)
        .for_each(|row| morph_line(row, r, max));
    let mut t = transpose(&data, w, h);
    t.par_chunks_mut(h).for_each(|col| morph_line(col, r, max));
    Field {
        data: transpose(&t, h, w),
        w: f.w,
        h: f.h,
        extent: f.extent,
    }
}

/// Min or max of the `2r + 1` samples around each sample of a line (the end samples repeated
/// past the ends), by van Herk / Gil-Werman: block-wise running extremes from both sides.
fn morph_line(line: &mut [f32], r: usize, max: bool) {
    let n = line.len();
    let k = 2 * r + 1;
    let pick = |a: f32, b: f32| if max { a.max(b) } else { a.min(b) };
    let none = if max {
        f32::NEG_INFINITY
    } else {
        f32::INFINITY
    };
    // Pad by r each side with the end samples, then pad to a whole number of blocks.
    let padded = n + 2 * r;
    let total = padded.div_ceil(k) * k;
    let mut p = Vec::with_capacity(total);
    p.extend(std::iter::repeat_n(line[0], r));
    p.extend_from_slice(line);
    p.extend(std::iter::repeat_n(line[n - 1], r));
    p.resize(total, none);
    let (mut g, mut hh) = (p.clone(), p.clone());
    for b in (0..total).step_by(k) {
        for i in b + 1..b + k {
            g[i] = pick(g[i - 1], p[i]);
        }
        for i in (b..b + k - 1).rev() {
            hh[i] = pick(hh[i + 1], p[i]);
        }
    }
    for (i, o) in line.iter_mut().enumerate() {
        // The window is padded samples i ..= i + k - 1.
        *o = pick(hh[i], g[i + k - 1]);
    }
}

/// Smoothstep.
#[inline]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0).max(1e-9)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Resample `src` to the cook target's resolution if it differs.
pub fn fit(ctx: &CookCtx, src: &Field) -> Field {
    if src.w == ctx.w && src.h == ctx.h {
        src.clone()
    } else {
        src.resampled(ctx.w, ctx.h)
    }
}

#[cfg(test)]
mod filter_tests {
    use super::*;
    use tir_core::Extent;

    fn noise_field(w: u32, h: u32) -> Field {
        Field::from_fn(w, h, Extent::square(1000.0), |x, y| {
            let n = x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663);
            (n % 1000) as f32
        })
    }

    fn naive_morph(f: &Field, r: i64, max: bool) -> Field {
        let pass = |src: &Field, horizontal: bool| {
            Field::from_fn(src.w, src.h, src.extent, |x, y| {
                (-r..=r)
                    .map(|d| {
                        if horizontal {
                            src.get_clamped(x as i64 + d, y as i64)
                        } else {
                            src.get_clamped(x as i64, y as i64 + d)
                        }
                    })
                    .fold(if max { f32::MIN } else { f32::MAX }, |a, b| {
                        if max { a.max(b) } else { a.min(b) }
                    })
            })
        };
        pass(&pass(f, true), false)
    }

    #[test]
    fn morph_matches_the_plain_window_at_every_radius_even_past_the_grid() {
        let f = noise_field(23, 17);
        for r in [1, 2, 5, 11, 40, 200] {
            for max in [false, true] {
                assert_eq!(
                    morph(&f, r, max).data,
                    naive_morph(&f, r, max).data,
                    "r={r}"
                );
            }
        }
    }

    #[test]
    fn a_wide_radius_is_not_cut_short() {
        // One tall spike: a max filter 100 samples wide must spread it 100 samples each way,
        // which the old 64-sample cap could not.
        let mut f = Field::new(301, 3, Extent::square(301.0));
        f.data[301 + 150] = 10.0;
        let m = morph(&f, 100, true);
        assert_eq!(m.get(150 + 100, 1), 10.0);
        assert_eq!(m.get(150 - 100, 1), 10.0);
        assert_eq!(m.get(150 + 101, 1), 0.0);
    }

    #[test]
    fn a_wide_blur_has_the_width_asked_for_at_any_resolution() {
        // The standard deviation of a blurred spike is the sigma asked for, also beyond the
        // exact kernel (sigma 85 px), and a flat field stays flat.
        for sigma in [20.0f32, 60.0, 200.0, 400.0] {
            let n = 4001u32;
            let mut f = Field::new(n, 1, Extent::square(n as f32));
            f.data[(n / 2) as usize] = 1.0;
            let b = gaussian_blur(&f, sigma);
            let total: f32 = b.data.iter().sum();
            let var: f32 = b
                .data
                .iter()
                .enumerate()
                .map(|(i, v)| v * (i as f32 - (n / 2) as f32).powi(2))
                .sum::<f32>()
                / total;
            assert!(
                (var.sqrt() / sigma - 1.0).abs() < 0.06,
                "sigma {sigma}: measured {}",
                var.sqrt()
            );
        }
        let mut flat = Field::new(64, 48, Extent::square(100.0));
        flat.data.fill(7.0);
        assert!(
            gaussian_blur(&flat, 300.0)
                .data
                .iter()
                .all(|v| (v - 7.0).abs() < 1e-3)
        );
    }
}

#[cfg(test)]
mod resolve_tests {
    use super::resolve_project_path as r;
    use std::path::Path;

    #[test]
    fn accepts_files_inside_the_project() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/a.png"), b"x").unwrap();
        assert!(r(Some(dir.path()), "sub/a.png", "T").is_ok());
        assert!(r(Some(dir.path()), "sub/../sub/a.png", "T").is_ok());
    }

    #[test]
    fn rejects_absolute_paths() {
        let dir = tempfile::tempdir().unwrap();
        assert!(r(Some(dir.path()), "/etc/hosts", "T").is_err());
        assert!(r(None, "/etc/hosts", "T").is_err());
    }

    #[test]
    fn rejects_escapes_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path().join("outer.png");
        std::fs::write(&outer, b"x").unwrap();
        let proj = dir.path().join("proj");
        std::fs::create_dir(&proj).unwrap();
        assert!(r(Some(&proj), "../outer.png", "T").is_err());
        assert!(r(Some(&proj), "nope.png", "T").is_err());
    }

    #[test]
    #[cfg(unix)]
    fn rejects_symlink_escape() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("proj");
        std::fs::create_dir(&proj).unwrap();
        std::fs::write(dir.path().join("secret.png"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.png"), proj.join("l.png")).unwrap();
        assert!(r(Some(&proj), "l.png", "T").is_err());
    }

    #[test]
    fn without_a_project_folder_only_plain_relative_paths() {
        assert!(r(None, "../x.png", "T").is_err());
        assert!(r(None, "a/../../x.png", "T").is_err());
        assert_eq!(r(None, "a/x.png", "T").unwrap(), Path::new("a/x.png"));
    }
}
