//! `lite-studio-host scan FILE [FROM]` says what plug-ins a file has, one line
//! of JSON each; `lite-studio-host run` plays one for Studio (see the library).

mod clap;
mod run;
mod vst;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("scan") if args.len() > 2 => run::scan(&args[2], args.get(3).and_then(|n| n.parse().ok()).unwrap_or(0)),
        Some("run") => run::run(),
        _ => {
            eprintln!("lite-studio-host scan FILE [FROM]\nlite-studio-host run    (started by Studio)");
            std::process::exit(2);
        }
    }
}
