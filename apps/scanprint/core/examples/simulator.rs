//! A simulated printer and scanner on localhost, to try the app without a
//! real device:
//!
//! ```sh
//! cargo run -p lite-scanprint-core --features sim --example simulator -- [pdf|raster] [REASON...]
//! ```
//!
//! It prints the environment the app needs to see it, and only it, and what it
//! is sent. Documents "printed" go to `/tmp/lite-simulator-N.<ext>`.

use lite_scanprint_core::sim::Sim;

fn main() {
    let mut args = std::env::args().skip(1);
    let raster = args.next().as_deref() == Some("raster");
    let sim = Sim::start(if raster { &["image/pwg-raster", "image/jpeg"] } else { &["application/pdf", "image/pwg-raster"] });
    sim.state.lock().unwrap().reasons = args.collect();
    println!("export LITE_MDNS_ADDR={} LITE_CUPS_SOCKET=/nonexistent LITE_SCANIMAGE=/nonexistent", sim.mdns);
    println!("# {} {}", sim.printer(), sim.scanner());
    let mut seen = 0;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let mut s = sim.state.lock().unwrap();
        for p in &s.printed[seen..] {
            seen += 1;
            let ext = if p.format == "application/pdf" { "pdf" } else { "pwg" };
            let _ = std::fs::write(format!("/tmp/lite-simulator-{seen}.{ext}"), &p.data);
            println!("# printed {:?} {} {} {} {} x{} ({} bytes)", p.title, p.format, p.media, p.sides, p.color, p.copies, p.data.len());
        }
        // A job is done a while after it came.
        s.done = false;
        s.feeder = 3;
    }
}
