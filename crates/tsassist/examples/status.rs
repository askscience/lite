//! Print the assistant's status as JSON, read-only (LocalAPI GETs only).
//!
//! ```sh
//! cargo run -p tsassist --example status -- [ROOT] [APP_PORT]
//! ```

fn main() {
    let mut args = std::env::args().skip(1);
    let root = args.next().unwrap_or_else(|| {
        format!("{}/.shiny/tailscale", std::env::var("HOME").unwrap_or_default())
    });
    let port = args.next().and_then(|p| p.parse().ok()).unwrap_or(8080);
    let assistant = tsassist::Assistant::new(tsassist::Config::new(root, port));
    let started = std::time::Instant::now();
    let status = assistant.refresh();
    let took = started.elapsed();
    println!("{}", serde_json::to_string_pretty(&status).unwrap_or_default());
    eprintln!("probe took {took:?}");
}
