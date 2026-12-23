//! How long the keys of a pairing code take here, and the memory it takes (temporary).
use lite_sync_core::pair::Code;

fn main() {
    let peak = || std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with("VmHWM")).unwrap().to_string();
    println!("before: {}", peak());
    for _ in 0..5 {
        let c = Code::new();
        let t = std::time::Instant::now();
        std::hint::black_box(c.keys());
        println!("{:.0} ms, {}", t.elapsed().as_secs_f64() * 1e3, peak());
    }
}
