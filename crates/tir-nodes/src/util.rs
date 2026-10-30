//! Shared helpers for node implementations.

use rayon::prelude::*;
use std::sync::Arc;
use tir_core::{CookCtx, CookError, Field, Params, Value};

pub fn p_f32(p: &Params, name: &str) -> f32 {
    p.get(name).map(|v| v.as_f32()).unwrap_or(0.0)
}
pub fn p_i32(p: &Params, name: &str) -> i32 {
    p.get(name).map(|v| v.as_i32()).unwrap_or(0)
}
pub fn p_bool(p: &Params, name: &str) -> bool {
    p.get(name).map(|v| v.as_bool()).unwrap_or(false)
}
pub fn p_str<'a>(p: &'a Params, name: &str) -> &'a str {
    p.get(name).map(|v| v.as_str()).unwrap_or("")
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

/// Gaussian blur with sigma in pixels, separable, clamped borders. Sigma ≤ 0 returns a copy.
pub fn gaussian_blur(f: &Field, sigma_px: f32) -> Field {
    if sigma_px <= 0.01 {
        return f.clone();
    }
    let r = (sigma_px * 3.0).ceil().min(256.0) as i64;
    let kernel: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma_px * sigma_px)).exp())
        .collect();
    let sum: f32 = kernel.iter().sum();
    let kernel: Vec<f32> = kernel.iter().map(|k| k / sum).collect();
    let (w, h) = (f.w as i64, f.h as i64);
    let mut tmp = f.clone();
    tmp.data
        .par_chunks_mut(f.w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let mut acc = 0.0;
                for (k, kv) in kernel.iter().enumerate() {
                    let sx = (x as i64 + k as i64 - r).clamp(0, w - 1);
                    acc += f.get(sx as u32, y as u32) * kv;
                }
                *o = acc;
            }
        });
    let mut out = f.clone();
    out.data
        .par_chunks_mut(f.w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let mut acc = 0.0;
                for (k, kv) in kernel.iter().enumerate() {
                    let sy = (y as i64 + k as i64 - r).clamp(0, h - 1);
                    acc += tmp.get(x as u32, sy as u32) * kv;
                }
                *o = acc;
            }
        });
    out
}

/// Grey-scale morphological erosion (min) or dilation (max) with a square radius in pixels.
pub fn morph(f: &Field, radius_px: i64, max: bool) -> Field {
    let r = radius_px.clamp(0, 64);
    if r == 0 {
        return f.clone();
    }
    let pass = |src: &Field, horizontal: bool| {
        let mut out = src.clone();
        out.data
            .par_chunks_mut(src.w as usize)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let mut v = if max {
                        f32::NEG_INFINITY
                    } else {
                        f32::INFINITY
                    };
                    for d in -r..=r {
                        let s = if horizontal {
                            src.get_clamped(x as i64 + d, y as i64)
                        } else {
                            src.get_clamped(x as i64, y as i64 + d)
                        };
                        v = if max { v.max(s) } else { v.min(s) };
                    }
                    *o = v;
                }
            });
        out
    };
    pass(&pass(f, true), false)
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
