//! Mapping the params of nodes saved by an older Tír onto the current ones. One home: the
//! node schema's `migrate` hook (cook) and project loading (panels, sliders, lessons, undo)
//! both use these, so every reader sees the new names.

use crate::graph::Graph;
use crate::node::Registry;
use crate::promoted::Promoted;
use crate::schema::{ParamValue, Params};

/// Rivers once kept one `width`: the width at the starting catchment, which grew as
/// (area / start area)^0.35 and so reached about five times as much (a hundred times the
/// starting catchment) at the biggest river. Such a node becomes Start width = `width` and
/// Mouth width = five times it, which keeps rivers about as wide as they were; the schema's
/// limits then clamp both. Params already saved in the new form win over `width`.
pub fn rivers_width(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(w) = p.remove("width") {
        let w = w.as_f32();
        p.entry("start_width".into())
            .or_insert(ParamValue::Float(w));
        p.entry("mouth_width".into())
            .or_insert(ParamValue::Float(w * 5.0));
    }
    p
}

/// A promoted slider that drove a Rivers node's old `width` now drives Mouth width: it was
/// the size control for the whole river, and Mouth width is the size that shows.
pub const RIVERS_WIDTH_SLIDER: &str = "mouth_width";

/// Hydraulic Erode once took `rain` as a 0..1 strength (default 0.3); it now takes `rainfall`
/// in millimetres a year (default 1000). The old default maps onto the new one and the rest
/// in proportion ([`HYDRAULIC_RAIN_MM`] per unit of the old strength). Params already saved in
/// the new form win over `rain`.
pub fn hydraulic_rain(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(r) = p.remove("rain") {
        p.entry("rainfall".into())
            .or_insert(ParamValue::Float(r.as_f32() * HYDRAULIC_RAIN_MM));
    }
    p
}

/// Millimetres a year of rainfall per unit of Hydraulic Erode's old `rain` strength.
pub const HYDRAULIC_RAIN_MM: f32 = 1000.0 / 0.3;

/// Migrate every node's saved params (through its schema's `migrate` hook, so a project opens
/// showing the same values a cook would use) and the promoted sliders that name them, in place.
/// Only what a hook changes is touched: defaults are not filled in, so saved files stay small.
pub fn project(graph: &mut Graph, promoted: &mut [Promoted], registry: &Registry) {
    for n in graph.nodes.values_mut() {
        if let Some(schema) = registry.schema(&n.type_id) {
            n.params = schema.migrate_params(&n.params);
        }
    }
    for pr in promoted.iter_mut() {
        let Some(schema) = graph
            .nodes
            .get(&pr.node)
            .and_then(|n| registry.schema(&n.type_id))
        else {
            continue;
        };
        if let Some(r) = schema.migrate_slider_for(&pr.param) {
            pr.param = r.param.into();
            (pr.min, pr.max) = r.range(pr.min, pr.max);
            if let Some(u) = r.unit {
                pr.unit = u;
            }
        }
    }
}

/// Where a Rivers slider on the old `width` goes.
pub fn rivers_width_slider(old: &str) -> Option<crate::schema::SliderRename> {
    (old == "width").then(|| crate::schema::SliderRename::renamed(RIVERS_WIDTH_SLIDER))
}

/// Where a Hydraulic Erode slider on the old `rain` goes: rainfall, its range scaled to mm a year.
pub fn hydraulic_rain_slider(old: &str) -> Option<crate::schema::SliderRename> {
    (old == "rain").then_some(crate::schema::SliderRename {
        param: "rainfall",
        scale: HYDRAULIC_RAIN_MM,
        offset: 0.0,
        unit: Some(crate::schema::Unit::MillimetresPerYear),
        wrap: None,
    })
}

// Compass directions. North is −y: the top of the map on screen, the first row of an exported
// image and Unreal's −Y (the Georeferencing plugin's north), with east +x to the right. A
// bearing counts clockwise from north, the unit vector (sin b, −cos b). Settings saved in two
// other frames are brought into it here:
// - bearings measured from +y (Thaw Lakes, Dunes and Strata between 14 and 15 Nov 2026, and
//   Hoodoos before that): north and south swap, east stays east;
// - maths angles, 0 = east turning towards +y (Aspect, Hillshade, Foliage Layer and the view's
//   sun): the bearing is the angle plus 90°.

/// A bearing measured from one end of the y axis, measured from the other: 180° − `b`, brought
/// into 0..`period` (360° for a direction, 180° for an axis, whose ends are the same). Its own
/// inverse in exact arithmetic; [`unflip_bearing`] undoes it bit for bit in f32.
pub fn flip_bearing(b: f32, period: f32) -> f32 {
    let n = 180.0 - b;
    if n < 0.0 { n + period } else { n }
}

/// Undo [`flip_bearing`] bit for bit (exact for every bearing a few bits short of full f32
/// precision: all whole and simple decimal degrees), so a cook can keep an old formula's
/// arithmetic and give byte-identical output.
pub fn unflip_bearing(n: f32, period: f32) -> f32 {
    if n <= 180.0 {
        180.0 - n
    } else {
        180.0 + period - n
    }
}

/// Where a promoted slider (or lesson) on a bearing from the other end of y goes: `param`, the
/// range flipped as [`flip_bearing`] flips the values.
pub const fn bearing_slider(param: &'static str, period: f32) -> crate::schema::SliderRename {
    crate::schema::SliderRename {
        param,
        scale: -1.0,
        offset: 180.0,
        unit: None,
        wrap: Some(period),
    }
}

/// Move a bearing from +y saved under `old_key` to `new_key`, from north (−y). The value is
/// [`unflip_bearing`] of the saved one, exactly what the cook of 14 Nov 2026 worked with, so
/// the result is byte for byte the same. A value already saved under `new_key` wins.
pub fn move_bearing(p: &mut Params, old_key: &str, new_key: &str, period: f32) {
    if let Some(b) = p.remove(old_key) {
        p.entry(new_key.into())
            .or_insert(ParamValue::Float(unflip_bearing(b.as_f32(), period)));
    }
}

/// A maths angle (degrees from +x turning towards +y) as a compass bearing from north (−y):
/// the angle plus 90°, in 0..360.
pub fn bearing_from_maths(a: f32) -> f32 {
    let b = a + 90.0;
    if b >= 360.0 { b - 360.0 } else { b }
}

/// Undo [`bearing_from_maths`] bit for bit (for whole and simple decimal degrees), so a cook
/// keeps the old formula's arithmetic.
pub fn maths_from_bearing(b: f32) -> f32 {
    let a = b - 90.0;
    if a < 0.0 { a + 360.0 } else { a }
}

/// Move a maths angle saved under `old_key` to a bearing under `new_key` (see
/// [`bearing_from_maths`]). A value already saved under `new_key` wins.
pub fn move_maths_angle(p: &mut Params, old_key: &str, new_key: &str) {
    if let Some(a) = p.remove(old_key) {
        p.entry(new_key.into())
            .or_insert(ParamValue::Float(bearing_from_maths(a.as_f32())));
    }
}

/// The view's sun, saved before 15 Nov 2026 as an azimuth from east turning towards north
/// (anticlockwise on the map), as a compass bearing: 90° − `a`, in 0..360. The same formula
/// turns a bearing back into that azimuth, bit for bit for whole and simple decimal degrees.
pub fn bearing_from_azimuth(a: f32) -> f32 {
    let b = 90.0 - a;
    if b < 0.0 { b + 360.0 } else { b }
}

/// Where a promoted slider (or lesson) on a maths angle goes: `param`, the range turned by 90°.
pub const fn maths_angle_slider(param: &'static str) -> crate::schema::SliderRename {
    crate::schema::SliderRename {
        param,
        scale: 1.0,
        offset: 90.0,
        unit: None,
        wrap: Some(360.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{CookCtx, CookError, NodeImpl};
    use crate::schema::NodeSchema;

    /// A node of the given type id carrying the real slider hook.
    struct Stub(NodeSchema);
    impl NodeImpl for Stub {
        fn schema(&self) -> &NodeSchema {
            &self.0
        }
        fn cook(
            &self,
            _: &CookCtx,
            _: &[Option<crate::field::Value>],
            _: &Params,
        ) -> Result<Vec<crate::field::Value>, CookError> {
            Ok(vec![])
        }
    }

    /// East and west stay put, north and south swap; whole-degree and simple decimal bearings
    /// come back bit for bit either way round, so a cook through the inverse matches the old one.
    #[test]
    fn a_bearing_from_the_other_end_of_y_flips_and_back() {
        assert_eq!(flip_bearing(90.0, 360.0), 90.0);
        assert_eq!(flip_bearing(270.0, 360.0), 270.0);
        assert_eq!(flip_bearing(0.0, 360.0), 180.0);
        assert_eq!(flip_bearing(180.0, 360.0), 0.0);
        assert_eq!(flip_bearing(30.0, 360.0), 150.0);
        assert_eq!(flip_bearing(300.0, 360.0), 240.0);
        assert_eq!(flip_bearing(25.0, 180.0), 155.0);
        assert_eq!(unflip_bearing(240.0, 360.0), 300.0);
        for period in [180.0, 360.0] {
            for k in 0..=(period as i32 * 4) {
                let b = k as f32 * 0.25;
                if b >= period {
                    continue;
                }
                let back = unflip_bearing(flip_bearing(b, period), period);
                assert_eq!(back.to_bits(), b.to_bits(), "{b} over {period}");
                let back = flip_bearing(unflip_bearing(b, period), period);
                assert_eq!(back.to_bits(), b.to_bits(), "{b} over {period}");
            }
        }
        let s = bearing_slider("bearing", 360.0);
        assert_eq!(s.range(0.0, 360.0), (0.0, 360.0));
        assert_eq!(s.range(20.0, 90.0), (90.0, 160.0));
        assert_eq!(s.range(200.0, 300.0), (240.0, 340.0));
        // Carried across north it has no one span left: the whole circle.
        assert_eq!(s.range(100.0, 300.0), (0.0, 360.0));
        assert_eq!(s.value(250.0), 290.0);
    }

    /// 0 = east, 90 = +y (south) and 270 = −y (north) as maths angles are bearings 90, 180 and
    /// 0; the cook's way back is exact, and sliders turn with the values.
    #[test]
    fn a_maths_angle_turns_into_a_bearing_and_back() {
        assert_eq!(bearing_from_maths(0.0), 90.0);
        assert_eq!(bearing_from_maths(90.0), 180.0);
        assert_eq!(bearing_from_maths(270.0), 0.0);
        assert_eq!(bearing_from_maths(315.0), 45.0);
        for k in 0..1440 {
            let a = k as f32 * 0.25;
            assert_eq!(
                maths_from_bearing(bearing_from_maths(a)).to_bits(),
                a.to_bits()
            );
        }
        let s = maths_angle_slider("bearing");
        assert_eq!(s.range(0.0, 360.0), (0.0, 360.0));
        assert_eq!(s.range(20.0, 90.0), (110.0, 180.0));
        assert_eq!(s.range(280.0, 300.0), (10.0, 30.0));
        assert_eq!(s.range(200.0, 300.0), (0.0, 360.0));
        assert_eq!(s.value(300.0), 30.0);
        let mut p = Params::new();
        p.insert("direction".into(), ParamValue::Float(90.0));
        move_maths_angle(&mut p, "direction", "bearing");
        assert_eq!(p["bearing"], ParamValue::Float(180.0));
        assert!(!p.contains_key("direction"));
    }

    /// The view's old azimuth: 0 east, 90 north (−y), 300 south-south-east.
    #[test]
    fn a_view_azimuth_turns_into_a_bearing_and_back() {
        assert_eq!(bearing_from_azimuth(0.0), 90.0);
        assert_eq!(bearing_from_azimuth(90.0), 0.0);
        assert_eq!(bearing_from_azimuth(180.0), 270.0);
        assert_eq!(bearing_from_azimuth(300.0), 150.0);
        for k in 0..1440 {
            let a = k as f32 * 0.25;
            let back = bearing_from_azimuth(bearing_from_azimuth(a));
            assert_eq!(back.to_bits(), a.to_bits(), "{a}");
        }
    }

    #[test]
    fn hydraulic_rain_strength_becomes_rainfall_and_its_slider_follows() {
        let mut g = Graph::new();
        let mut old = Params::new();
        old.insert("rain".into(), ParamValue::Float(0.3));
        let id = g.add_node("hydraulic_erode", old, [0.0, 0.0]);
        let mut sliders = vec![Promoted {
            node: id,
            param: "rain".into(),
            label: "Rain".into(),
            min: 0.0,
            max: 1.0,
            unit: crate::schema::Unit::Ratio,
            help: String::new(),
            section: None,
        }];
        // The slider follows the node's own slider hook (tir-nodes registers the real node).
        let mut reg = Registry::new();
        reg.register(Stub(
            NodeSchema::new("hydraulic_erode", "H", "Erode", "stub")
                .migrate(hydraulic_rain)
                .migrate_slider(hydraulic_rain_slider),
        ));
        project(&mut g, &mut sliders, &reg);
        let p = &g.nodes[&id].params;
        assert!(!p.contains_key("rain"));
        assert!((p["rainfall"].as_f32() - 1000.0).abs() < 1e-2);
        assert_eq!(sliders[0].param, "rainfall");
        assert!((sliders[0].max - HYDRAULIC_RAIN_MM).abs() < 1e-2);
        assert_eq!(sliders[0].unit, crate::schema::Unit::MillimetresPerYear);
        // A node saved in the new form keeps its rainfall.
        let mut newer = Params::new();
        newer.insert("rainfall".into(), ParamValue::Float(250.0));
        newer.insert("rain".into(), ParamValue::Float(1.0));
        assert_eq!(hydraulic_rain(&newer)["rainfall"].as_f32(), 250.0);
    }
}
