//! Depression filling (Priority-Flood, Barnes, Lehman & Mulla, Computers & Geosciences 2014)
//! and flow accumulation (D8 after O'Callaghan & Mark 1984; MFD after Freeman 1991), all
//! implemented from the papers.

use crate::shapes::node;
use crate::util::*;
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

/// Heap key for Priority-Flood: height in the high half (f32 bits mapped so integer order is
/// numeric order), cell index in the low half. Popping the smallest key takes the lowest cell,
/// ties by index, so the result is deterministic; an integer key keeps the heap small and fast.
#[inline]
fn flood_key(h: f32, i: usize) -> Reverse<u64> {
    let b = h.to_bits();
    let ordered = if b & 0x8000_0000 != 0 {
        !b
    } else {
        b | 0x8000_0000
    };
    Reverse(((ordered as u64) << 32) | i as u64)
}

/// Fill every depression so water can always reach the border. `epsilon` > 0 adds a tiny
/// gradient across filled areas so flow routing has a direction.
pub fn fill_sinks(f: &Field, epsilon: f32) -> Field {
    let (w, h) = (f.w as usize, f.h as usize);
    let mut out = f.data.clone();
    let mut done = vec![false; w * h];
    let mut heap = BinaryHeap::new();
    for x in 0..w {
        for &y in &[0, h - 1] {
            let i = y * w + x;
            if !done[i] {
                done[i] = true;
                heap.push(flood_key(out[i], i));
            }
        }
    }
    for y in 0..h {
        for &x in &[0, w - 1] {
            let i = y * w + x;
            if !done[i] {
                done[i] = true;
                heap.push(flood_key(out[i], i));
            }
        }
    }
    while let Some(Reverse(key)) = heap.pop() {
        let i = (key & 0xffff_ffff) as usize;
        let ch = out[i];
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if done[j] {
                    continue;
                }
                done[j] = true;
                if out[j] < ch + epsilon {
                    out[j] = ch + epsilon;
                }
                heap.push(flood_key(out[j], j));
            }
        }
    }
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: out,
    }
}

/// Contributing area in cells (each cell contributes 1 plus everything upstream).
pub fn flow_accumulation(f: &Field, multi: bool) -> Field {
    let filled = fill_sinks(f, 1e-4);
    let (w, h) = (filled.w as usize, filled.h as usize);
    let n = w * h;
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        filled.data[b]
            .partial_cmp(&filled.data[a])
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.cmp(&b))
    });
    let mut acc = vec![1.0f32; n];
    for &i in &order {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        let hc = filled.data[i];
        let mut slopes = [0.0f32; 8];
        let mut targets = [usize::MAX; 8];
        let mut total = 0.0;
        let mut best = 0usize;
        let mut k = 0;
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    k += 1;
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                let dist = if dx != 0 && dy != 0 {
                    std::f32::consts::SQRT_2
                } else {
                    1.0
                };
                let s = (hc - filled.data[j]) / dist;
                if s > 0.0 {
                    slopes[k] = s;
                    targets[k] = j;
                    total += s;
                    if s > slopes[best] || targets[best] == usize::MAX {
                        best = k;
                    }
                }
                k += 1;
            }
        }
        if total <= 0.0 {
            continue;
        }
        if multi {
            for k in 0..8 {
                if targets[k] != usize::MAX {
                    acc[targets[k]] += acc[i] * slopes[k] / total;
                }
            }
        } else {
            acc[targets[best]] += acc[i];
        }
    }
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: acc,
    }
}

node!(
    FillSinks,
    NodeSchema::new(
        "fill_sinks",
        "Fill Sinks",
        "Simulate",
        "Fills hollows that would trap water, so lakes become flat and rivers can flow out."
    )
    .synonyms(&[
        "lakes",
        "pits",
        "depressions",
        "fill",
        "hollows",
        "flat water"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("lakes", DataKind::Mask))
    .param(ParamSchema::float(
        "max_depth",
        "Maximum fill",
        "Hollows deeper than this are left as lakes rather than filled.",
        Unit::Metres,
        0.0,
        9000.0,
        9000.0
    ))
    .reach(100000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let filled = fill_sinks(src, 0.0);
        let maxd = p_f32(p, "max_depth");
        let out = zip(&filled, src, |f, s| if f - s > maxd { s } else { f });
        let lakes = zip(&filled, src, |f, s| f - s);
        let (_, mx) = lakes.min_max();
        let lakes = lakes.map(move |v| {
            if mx > 0.0 {
                (v / mx).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        Ok(vec![height(out), mask(lakes)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn fill_sinks_raises_a_pit_to_its_spill_height() {
        let e = Extent::square(8.0);
        let mut f = Field::from_fn(8, 8, e, |_, _| 10.0);
        f.set(3, 3, 1.0);
        f.set(4, 3, 2.0);
        let out = fill_sinks(&f, 0.0);
        assert_eq!(out.get(3, 3), 10.0);
        assert_eq!(out.get(4, 3), 10.0);
        assert_eq!(out.get(0, 0), 10.0);
    }

    #[test]
    fn flow_accumulates_downhill() {
        let e = Extent::square(16.0);
        let f = Field::from_fn(16, 16, e, |x, _| (16 - x) as f32);
        let acc = flow_accumulation(&f, false);
        assert!(acc.get(15, 8) > acc.get(0, 8));
        assert_eq!(acc.get(0, 8), 1.0);
        let total: f32 = acc.data.iter().sum();
        assert!(total >= 256.0);
    }
}
