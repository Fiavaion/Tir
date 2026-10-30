//! "Size in Unreal": how big the landscape is in Unreal, as a plain factor of its real size or
//! as a width in metres. The terrain shrinks or grows evenly, heights included; material
//! tiling stays in real metres (see `docs/build/MATERIALS-PLAN.md`).

use anyhow::{Result, bail};
use tir_project::{MAX_UE_SCALE, MIN_UE_SCALE};

/// The preset widths offered besides real size, in metres.
pub const PRESET_WIDTHS_M: [f32; 3] = [4000.0, 2000.0, 1000.0];

/// "9 km" or "750 m".
pub fn width_label(m: f32) -> String {
    if m >= 1000.0 {
        let km = format!("{:.1}", m / 1000.0);
        format!("{} km", km.trim_end_matches(".0"))
    } else {
        format!("{m:.0} m")
    }
}

/// The presets for a terrain `width_m` across: real size, then each preset width smaller than
/// the terrain, as (label, factor).
pub fn presets(width_m: f32) -> Vec<(String, f32)> {
    let mut v = vec![(format!("Real size ({})", width_label(width_m)), 1.0)];
    for w in PRESET_WIDTHS_M {
        if w < width_m * 0.999 {
            v.push((format!("{} across", width_label(w)), w / width_m));
        }
    }
    v
}

/// What a factor means for this terrain: "Real size, 9 km across" or "1 km across (0.111 ×)".
pub fn describe(scale: f32, width_m: f32) -> String {
    if scale == 1.0 {
        format!("Real size, {} across", width_label(width_m))
    } else {
        format!(
            "{} across in Unreal ({} × real size)",
            width_label(width_m * scale),
            trim(scale)
        )
    }
}

fn trim(v: f32) -> String {
    let t = format!("{v:.3}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Whether `scale` is a factor Tír sends.
pub fn valid(scale: f32) -> bool {
    scale.is_finite() && (MIN_UE_SCALE..=MAX_UE_SCALE).contains(&scale)
}

/// `--scale`: a plain factor (`0.25`), a width (`4km`, `1500m`) for a terrain `width_m`
/// across, or `real`.
pub fn parse(s: &str, width_m: f32) -> Result<f32> {
    let t = s.trim().to_ascii_lowercase().replace(' ', "");
    let scale = if t == "real" {
        1.0
    } else if let Some(km) = t.strip_suffix("km") {
        km.parse::<f32>()
            .map_err(|_| anyhow::anyhow!("--scale {s}: not a width"))?
            * 1000.0
            / width_m
    } else if let Some(m) = t.strip_suffix('m') {
        m.parse::<f32>()
            .map_err(|_| anyhow::anyhow!("--scale {s}: not a width"))?
            / width_m
    } else {
        t.parse::<f32>().map_err(|_| {
            anyhow::anyhow!("--scale {s}: give a factor (0.25), a width (4km, 1500m) or `real`")
        })?
    };
    if !valid(scale) {
        bail!(
            "--scale {s} is {} × real size; it must be between {MIN_UE_SCALE} and {MAX_UE_SCALE}",
            trim(scale)
        );
    }
    Ok(scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_factors_and_presets() {
        assert_eq!(parse("0.25", 9000.0).unwrap(), 0.25);
        assert_eq!(parse("real", 9000.0).unwrap(), 1.0);
        assert!((parse("1km", 9000.0).unwrap() - 1.0 / 9.0).abs() < 1e-6);
        assert!((parse("4500 m", 9000.0).unwrap() - 0.5).abs() < 1e-6);
        for bad in ["", "abc", "0", "-1", "nan", "inf", "100", "1px", "0.001"] {
            assert!(parse(bad, 9000.0).is_err(), "{bad}");
        }
        let p = presets(9000.0);
        assert_eq!(p[0], ("Real size (9 km)".into(), 1.0));
        assert_eq!(
            p.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>()[1..],
            ["4 km across", "2 km across", "1 km across"]
        );
        assert!(p.iter().all(|(_, s)| valid(*s)));
        // A 2 km terrain only offers the smaller widths.
        assert_eq!(presets(2000.0).len(), 2);
        assert_eq!(describe(1.0, 9000.0), "Real size, 9 km across");
        assert_eq!(
            describe(0.25, 8000.0),
            "2 km across in Unreal (0.25 × real size)"
        );
        assert_eq!(width_label(1500.0), "1.5 km");
        assert_eq!(width_label(750.0), "750 m");
    }
}
