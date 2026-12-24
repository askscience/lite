//! ```sh
//! lite-sync-server serve     # started by systemd or OpenRC
//! lite-sync-server pair      # shows a code for one of your computers
//! lite-sync-server status    # what it keeps, and where it is
//! lite-sync-server remove    # leaves your computers, and deletes what it keeps
//! ```

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use lite_sync_core::status::Trouble;
use lite_sync_server::config::Config;
use lite_sync_server::{Options, Status, Tell};

const HELP: &str = "usage: lite-sync-server pair | status [--json] | remove [--yes] | serve";

fn place(var: &str, normal: &str) -> PathBuf {
    std::env::var_os(var).map_or_else(|| normal.into(), PathBuf::from)
}

fn socket() -> PathBuf {
    place("LITE_SYNC_SERVER_SOCKET", "/run/lite-sync-server/control.sock")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["serve"] => serve(),
        ["pair"] => pair(),
        ["status"] => status(false),
        ["status", "--json"] => status(true),
        ["remove"] => remove(false),
        ["remove", "--yes"] => remove(true),
        ["--version" | "-V"] => {
            println!("lite-sync-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [] | ["--help" | "-h"] => {
            println!("{HELP}");
            Ok(())
        }
        _ => {
            eprintln!("{HELP}");
            std::process::exit(2);
        }
    };
    if let Err(e) = done {
        eprintln!("lite-sync-server: {e}");
        std::process::exit(1);
    }
}

fn serve() -> std::io::Result<()> {
    let o = Options {
        config: Config::load(&place("LITE_SYNC_SERVER_CONFIG", "/etc/lite-sync-server.conf")),
        data: place("LITE_SYNC_SERVER_DATA", "/var/lib/lite-sync-server"),
        socket: socket(),
        loopback: std::env::var("LITE_SYNC_NET").is_ok_and(|v| v == "loopback"),
    };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(2).thread_keep_alive(std::time::Duration::from_millis(100)).build()?;
    tokio::task::LocalSet::new().block_on(&rt, lite_sync_server::run(o))
}

/// Sends `cmd`; the answers come line by line.
fn ask(cmd: &str) -> std::io::Result<(UnixStream, impl Iterator<Item = Tell>)> {
    let path = socket();
    let mut c = UnixStream::connect(&path).map_err(|e| {
        std::io::Error::other(match e.kind() {
            std::io::ErrorKind::PermissionDenied => "only root may do this: try with sudo or doas".to_string(),
            _ => "it does not run. Start it with `systemctl enable --now lite-sync-server`, or on Alpine `rc-update add lite-sync-server && rc-service lite-sync-server start`".to_string(),
        })
    })?;
    writeln!(c, "{cmd}")?;
    let lines = BufReader::new(c.try_clone()?).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str(&l).ok());
    Ok((c, lines))
}

fn gone() -> std::io::Error {
    std::io::Error::other("the server stopped answering; its log says why")
}

/// A yes that was typed.
fn yes(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut l = String::new();
    std::io::stdin().read_line(&mut l).is_ok() && ["y", "yes"].contains(&l.trim().to_lowercase().as_str())
}

fn pair() -> std::io::Result<()> {
    let (mut c, answers) = ask("pair")?;
    for a in answers {
        match a {
            Tell::Code { code, link, seconds } => {
                println!("On one of your computers open Settings, Sync, \"Add a computer\", and enter this code:\n\n    {code}\n\nIf the two are not on the same network, paste this line there instead:\n\n    {link}\n\nIt is good for {} minutes and for one computer.", seconds / 60);
            }
            Tell::Ask { name, number } => {
                println!("\n\"{name}\" knows the code. It must show this number now:\n\n    {number}\n");
                let said = yes("Is it the same there?");
                writeln!(c, "{}", if said { "yes" } else { "no" })?;
                if said {
                    println!("Say yes on the computer too.");
                }
            }
            Tell::Done { name } => {
                println!("Done: this server keeps the sealed documents of \"{name}\" and of the computers paired with it.");
                return Ok(());
            }
            Tell::Failed { why } => {
                return Err(std::io::Error::other(match why {
                    Trouble::Expired => "the code has run out: start again",
                    Trouble::Refused => "one of the two said no",
                    Trouble::Groups => "this server works for other computers already: `lite-sync-server remove` first",
                    Trouble::Removed => "the computer is not in its group any more: try again",
                    _ => "the connection was lost: try again",
                }))
            }
            _ => {}
        }
    }
    Err(gone())
}

fn size(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MiB", n as f64 / (1u64 << 20) as f64),
        n => format!("{} KiB", n.div_ceil(1024)),
    }
}

fn status(json: bool) -> std::io::Result<()> {
    let (_c, mut answers) = ask("status")?;
    let Some(Tell::Status(s)) = answers.next() else { return Err(gone()) };
    if json {
        println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
        return Ok(());
    }
    let Status { name, id, computers, leaving, documents, copies, used, limit, days, port, addresses } = s;
    println!("{name}");
    if leaving {
        println!("  left its computers and keeps nothing. It listens on UDP port {port} until one of them hears it, 30 days at most.");
        return Ok(());
    }
    if computers == 0 {
        println!("  not paired: `lite-sync-server pair`. Nothing is on the network.");
        return Ok(());
    }
    println!("  works for {computers} computer{} (a recovery code counts as one)", if computers == 1 { "" } else { "s" });
    println!("  keeps {documents} sealed documents in {copies} copies: {} of {}", size(used), size(limit));
    println!("  replaced copies stay {days} days");
    println!("  UDP port {port}, at {}", addresses.join(", "));
    println!("  for a recovery code: lite-sync-server:{id}?{}", addresses.join(","));
    Ok(())
}

fn remove(sure: bool) -> std::io::Result<()> {
    if !sure && !yes("Leave the computers this server works for, and delete everything it keeps for them?") {
        return Ok(());
    }
    let (_c, mut answers) = ask("remove")?;
    match answers.next() {
        Some(Tell::Removed) => {
            println!("Done. The computers hear it the next time one of them calls.");
            Ok(())
        }
        _ => Err(gone()),
    }
}
