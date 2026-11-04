//! The starter material's textures, compiled in so Tír works offline. They are CC0 texture
//! sets from Poly Haven (see `assets/materials/starter/CREDITS.md`). Normal maps are in
//! Unreal's DirectX convention (green channel pointing down).

use anyhow::Result;
use std::path::Path;
use tir_core::Materials;
use tir_core::material::STARTER_TEXTURES;

macro_rules! starter {
    ($file:literal) => {
        include_bytes!(concat!("../../../assets/materials/starter/", $file)).as_slice()
    };
}

/// The embedded bytes of each file in `STARTER_TEXTURES`, in the same order.
const BYTES: [&[u8]; 9] = [
    starter!("grass_albedo.jpg"),
    starter!("grass_normal.png"),
    starter!("grass_rough.jpg"),
    starter!("rock_albedo.jpg"),
    starter!("rock_normal.png"),
    starter!("rock_rough.jpg"),
    starter!("snow_albedo.jpg"),
    starter!("snow_normal.png"),
    starter!("snow_rough.jpg"),
];

/// The embedded file for a project-relative starter path such as
/// `materials/starter-grass-albedo.jpg`.
pub fn bytes(path: &str) -> Option<&'static [u8]> {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./");
    STARTER_TEXTURES
        .iter()
        .position(|(_, _, p)| *p == path)
        .map(|i| BYTES[i])
}

/// Write the starter textures `m` uses into the project folder `dir` where they are missing,
/// so the folder carries everything it needs.
pub fn install(dir: &Path, m: &Materials) -> Result<()> {
    for l in &m.layers {
        for path in [&l.albedo, &l.normal, &l.roughness].into_iter().flatten() {
            if let Some(b) = bytes(path) {
                let to = dir.join(path.trim_start_matches("./"));
                if !to.exists() {
                    if let Some(parent) = to.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    tir_io::write_atomic(&to, b)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_starter_path_is_embedded_and_the_pack_is_small() {
        let mut total = 0;
        for (_, _, p) in STARTER_TEXTURES {
            total += bytes(p).unwrap().len();
        }
        assert!(total < 8 * 1024 * 1024, "{total}");
        assert!(bytes("materials/other.jpg").is_none());
    }
}
