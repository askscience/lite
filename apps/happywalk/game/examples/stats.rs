//! Print how heavy each voxel model is once meshed.
//!
//!     cargo run --example stats
//!
//! Quads are what the renderer draws (two triangles each), at full detail
//! and halved (far chunks). A model that is placed many times (trees,
//! lamps) is worth keeping light.

use happywalk_game::vox;

fn main() {
    let mut rows: Vec<(&str, [u32; 3], usize, usize)> = vox::baked()
        .map(|(name, baked)| (name, baked.size, baked.full.len(), baked.half.len()))
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.2));
    println!(
        "{:<18} {:>15} {:>8} {:>8}",
        "model", "size", "quads", "halved"
    );
    for (name, size, quads, half) in &rows {
        let size = format!("{}x{}x{}", size[0], size[1], size[2]);
        println!("{name:<18} {size:>15} {quads:>8} {half:>8}");
    }
    println!(
        "{:<18} {:>15} {:>8} {:>8}",
        "total",
        "",
        rows.iter().map(|r| r.2).sum::<usize>(),
        rows.iter().map(|r| r.3).sum::<usize>()
    );
}
