//! Bakes the city's voxel models into the game.
//!
//! Every recipe in `src/models.rs`, and every MagicaVoxel file dropped in
//! `assets/vox/`, is built here and meshed once (`src/voxmesh.rs`): the
//! game embeds the merged faces at full and half resolution and finds each
//! model by name. At 4 cm a voxel a building is millions of cells, which is
//! work for the build machine, not for the browser.

use std::{env, fs, path::Path};

#[allow(dead_code)]
#[path = "src/voxmesh.rs"]
mod voxmesh;

#[allow(dead_code)]
#[path = "src/beacons.rs"]
mod beacons;

#[allow(dead_code)]
#[path = "src/models.rs"]
mod models;

fn main() {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).to_path_buf();
    for file in ["src/voxmesh.rs", "src/beacons.rs", "src/models.rs"] {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("baked");
    fs::create_dir_all(&out).unwrap();

    let mut grids: Vec<(String, voxmesh::Grid)> = models::all()
        .into_iter()
        .map(|(name, b)| (name.to_string(), b.grid()))
        .collect();
    let dir = root.join("assets/vox");
    println!("cargo:rerun-if-changed={}", dir.display());
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut files: Vec<_> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "vox"))
            .collect();
        files.sort();
        for path in files {
            println!("cargo:rerun-if-changed={}", path.display());
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            match voxmesh::Grid::parse_vox(&fs::read(&path).unwrap()) {
                Ok(grid) => {
                    grids.retain(|(n, _)| *n != name);
                    grids.push((name, grid));
                }
                Err(e) => panic!("{}: {e}", path.display()),
            }
        }
    }

    let mut baked = String::from("pub const VOX_BAKED: &[(&str, &[u8])] = &[\n");
    let mut sizes = String::from("pub const VOX_SIZES: &[(&str, [u32; 3])] = &[\n");
    for (name, grid) in &grids {
        let bytes = voxmesh::Baked::of(grid).encode();
        let path = out.join(format!("{name}.hwb"));
        fs::write(&path, bytes).unwrap();
        baked.push_str(&format!(
            "    ({name:?}, include_bytes!({:?})),\n",
            path.display().to_string()
        ));
        sizes.push_str(&format!("    ({name:?}, {:?}),\n", grid.size));
    }
    baked.push_str("];\n");
    sizes.push_str("];\n");
    fs::write(
        Path::new(&env::var("OUT_DIR").unwrap()).join("vox_baked.rs"),
        baked + &sizes,
    )
    .unwrap();
}
