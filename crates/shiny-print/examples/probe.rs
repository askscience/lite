//! Development probe: `cargo run -p shiny-print --example probe -- [PRINTER FILE]`
//! lists the queues and the user's jobs; with a printer and a file it prints
//! the file and follows the job to its end. Use a simulated printer
//! (`ippeveprinter`), never a real one, for tests.

use std::path::Path;
use std::time::Duration;

use shiny_print::{Cups, PrintOptions};

fn main() {
    let user = std::env::var("USER").unwrap_or_else(|_| "nobody".into());
    let cups = Cups::new(&user);
    println!("available: {}", cups.available());
    for p in cups.printers().expect("printers") {
        println!("{} ({:?}) default={} color={} duplex={} reasons={:?} media={:?} markers={:?}", p.info, p.state, p.is_default, p.color, p.duplex, p.reasons, p.media_default, p.markers);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [printer, file] = args.as_slice() {
        let opts = PrintOptions { title: "probe".into(), copies: 1, ..Default::default() };
        let id = cups.print_file(printer, Path::new(file), &opts).expect("print");
        println!("job {id}");
        for _ in 0..60 {
            let job = cups.job(id).expect("job");
            println!("  {:?} {:?} pages={:?}", job.state, job.reasons, job.pages);
            if job.state.is_final() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    println!("active: {:?}", cups.jobs(false).expect("jobs").len());
    println!("done: {:?}", cups.jobs(true).expect("jobs").iter().take(3).map(|j| (j.id, j.state, j.title.clone())).collect::<Vec<_>>());
}
