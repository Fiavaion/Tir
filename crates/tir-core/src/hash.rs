//! Stable, deterministic hashing for cache keys and seeding.
//!
//! `std::collections::hash_map::DefaultHasher` is randomly seeded per process, so cache keys
//! and seeds use FNV-1a 64 here. The same function is reproduced in WGSL as `hash_u32`
//! for world-coordinate seeding, so CPU and GPU draw the same random streams.

use std::hash::Hasher;

#[derive(Clone, Copy, Debug)]
pub struct Fnv64(u64);

impl Default for Fnv64 {
    fn default() -> Self {
        Fnv64(0xcbf29ce484222325)
    }
}

impl Hasher for Fnv64 {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= *b as u64;
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
}

pub fn fnv64(bytes: &[u8]) -> u64 {
    let mut h = Fnv64::default();
    h.write(bytes);
    h.finish()
}

/// 32-bit integer hash (PCG-style permutation). Mirrored in WGSL.
#[inline]
pub fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^= x >> 16;
    x
}

/// Hash a 2D lattice coordinate with a seed into a uniform float in [0, 1). Mirrored in WGSL.
#[inline]
pub fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let h = hash_u32(
        (x as u32).wrapping_mul(0x9e3779b1)
            ^ (y as u32).wrapping_mul(0x85ebca77)
            ^ seed.wrapping_mul(0xc2b2ae3d),
    );
    (h >> 8) as f32 / 16777216.0
}

/// The internal stream seed for a node's user `seed`: exactly `base` at the node's `default`
/// seed (so projects saved before the node had a seed are unchanged), and a well-scrambled
/// offset from it for any other seed.
#[inline]
pub fn derive_seed(base: u32, seed: u32, default: u32) -> u32 {
    base.wrapping_add(hash_u32(seed).wrapping_sub(hash_u32(default)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hash_is_stable() {
        assert_eq!(fnv64(b"tir"), fnv64(b"tir"));
        assert_ne!(fnv64(b"tir"), fnv64(b"tir2"));
        assert_eq!(hash_u32(1), hash_u32(1));
        let v = hash2(3, -4, 7);
        assert!((0.0..1.0).contains(&v));
    }

    #[test]
    fn derived_seed_is_the_base_at_the_default_and_differs_elsewhere() {
        assert_eq!(derive_seed(0x7269_7672, 1, 1), 0x7269_7672);
        assert_eq!(derive_seed(5, 7, 7), 5);
        let seeds: std::collections::HashSet<u32> =
            (1..=1000).map(|s| derive_seed(0x7269_7672, s, 1)).collect();
        assert_eq!(seeds.len(), 1000);
    }
}
