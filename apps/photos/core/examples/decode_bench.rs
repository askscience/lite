//! Decode times of the paths the window uses, for one picture:
//!
//!     cargo run --release -p lite-photos-core --example decode_bench -- FILE [RUNS]
//!
//! A thumbnail made (256 and 384 px buckets, no cache), a thumbnail read back
//! from the cache, and the viewer's decode for a 1024 x 600 and a 731 x 548
//! box (the netbook's screen and its stage), plus a full-size decode.

use std::path::Path;
use std::time::Instant;

use lite_photos_core::media;
use lite_photos_core::thumbs::{self, Source};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = Path::new(args.first().expect("FILE"));
    let runs: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5);
    let meta = std::fs::metadata(path).expect("file");
    let src = Source {
        path: path.to_path_buf(),
        rel: path.display().to_string(),
        ext: media::ext_of(path),
        kind: media::kind_of(path).expect("a picture"),
        len: meta.len(),
        mtime: 1,
        orientation: 1,
        rotation: 0,
        duration_ms: 0,
    };
    let dir = std::env::temp_dir().join(format!("lite-photos-bench-{}", std::process::id()));
    let time = |label: &str, f: &mut dyn FnMut()| {
        let mut all = Vec::new();
        for _ in 0..runs {
            let t = Instant::now();
            f();
            all.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        all.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("{label}: median {:.1} ms, min {:.1} ms", all[all.len() / 2], all[0]);
    };
    for size in [256, 384] {
        time(&format!("thumbnail {size} made"), &mut || {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            thumbs::load(&dir, &src, size).expect("decode");
        });
        time(&format!("thumbnail {size} from cache"), &mut || {
            thumbs::load(&dir, &src, size).expect("decode");
        });
    }
    for (w, h) in [(1024, 600), (731, 548)] {
        time(&format!("viewer {w}x{h}"), &mut || {
            thumbs::decode_for_box(&src, w, h).expect("decode");
        });
    }
    time("full size", &mut || {
        thumbs::decode_for_box(&src, u32::MAX / 4, u32::MAX / 4).expect("decode");
    });
    let _ = std::fs::remove_dir_all(&dir);
}
