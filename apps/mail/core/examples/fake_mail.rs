//! Serve a realistic fake mailbox for screenshots and benchmarks of
//! lite-mail: the in-process fake IMAP + SMTP server, user
//! `sam@example.com`, password `test`, plain TCP on 127.0.0.1.
//!
//! ```text
//! cargo run -p lite-mail-core --features fake-server --example fake_mail -- \
//!     --imap-port 31143 --smtp-port 31025 --messages 40 \
//!     [--bulk 5000] [--db PATH --key PATH]
//! ```
//!
//! `--db`/`--key` also store a verified account ("Work", id `fake-account`,
//! user `local`) pointing at the server in that lite-mail database.
//! `--bulk N` fills a "Bulk" folder with N small messages. Serves until
//! killed.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lite_mail_core::fakeserver::{self, Config, FakeServer};

const SENDERS: [&str; 10] = [
    "Ann Lee <ann@example.com>",
    "Bob Stone <bob@northwind.example>",
    "Carla Mendes <carla@studio.example>",
    "David Kim <david.kim@example.org>",
    "Emma Novak <emma@example.net>",
    "Farid Haddad <farid@example.com>",
    "GitLab <noreply@gitlab.example>",
    "Hannah Weber <hannah@example.org>",
    "Iris Tan <iris@bookclub.example>",
    "Jonas Berg <jonas@example.net>",
];

const NEWSLETTERS: [(&str, &str, &str); 3] = [
    ("Northwind Market <news@northwind.example>", "This week at Northwind Market", "Seasonal produce is back, with member prices on forty items."),
    ("Cloud Weekly <digest@cloudweekly.example>", "Cloud Weekly: five things to read", "Our picks on caching, cold starts and the cost of idle servers."),
    ("City Library <events@library.example>", "Events in December", "Readings, a repair cafe and a winter book swap."),
];

const PLAIN: [(&str, &str); 16] = [
    ("Lunch on Friday?", "Hi Sam,\n\nAre you free for lunch on Friday? The new place on Elm Street has a terrace.\n\nAnn"),
    ("Invoice 2026-118", "Hello,\n\nPlease find the details of invoice 2026-118 below.\nAmount due: 1,240.00 EUR, payable within 30 days.\n\nBest regards,\nBob"),
    ("Moodboard feedback", "Sam,\n\nI went through the moodboard. The second palette works best for the landing page.\nCan we talk tomorrow morning?\n\nCarla"),
    ("Your pipeline passed", "Pipeline #4182 for main passed in 6 minutes 12 seconds.\n\n12 jobs, 0 failed."),
    ("Book club: next title", "Hi everyone,\n\nThe vote is in: next month we read \"The Remains of the Day\".\nSee you on the 14th.\n\nIris"),
    ("Kitchen renovation quote", "Dear Sam,\n\nAs promised, here is the summary of the quote for the kitchen.\nWork can start in the second week of January.\n\nFarid"),
    ("Re: running group", "Sam, we meet at 7 at the park gate on Saturday. Bring a headlamp, it is still dark then.\n\nJonas"),
    ("Slides for Thursday", "Hi Sam,\n\nI added three slides on the survey results. Could you check the numbers on slide 9?\n\nHannah"),
    ("Merge request !311 approved", "David Kim approved merge request !311: Cache folder counts on disk."),
    ("Weekend plans", "Hey,\n\nWe are thinking of a day trip to the lake on Sunday. Want to join?\n\nEmma"),
    ("Contract renewal", "Hello Sam,\n\nYour service contract renews on 1 February. No action is needed if the plan stays the same.\n\nBob"),
    ("Photos from the workshop", "Hi Sam,\n\nThe photos from the workshop are in the shared folder. My favourite is the group shot.\n\nCarla"),
    ("Question about the API", "Hi,\n\nDoes the export endpoint support pagination? We have accounts with about 20,000 records.\n\nDavid"),
    ("Dinner next week", "Sam, how about Wednesday at 8? I can book a table for four.\n\nAnn"),
    ("Reminder: dentist appointment", "This is a reminder of your appointment on Tuesday at 9:30."),
    ("Draft agenda for the offsite", "Hi team,\n\nHere is a first draft of the agenda. Day one is planning, day two is hands-on.\n\nHannah"),
];

struct Args {
    imap_port: u16,
    smtp_port: u16,
    messages: u32,
    bulk: u32,
    db: Option<PathBuf>,
    key: Option<PathBuf>,
    /// A folder of `.eml` files, the newest messages of the inbox.
    mails: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args { imap_port: 31143, smtp_port: 31025, messages: 40, bulk: 0, db: None, key: None, mails: None };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        let num = |v: String| v.parse::<u32>().map_err(|_| format!("{flag}: not a number: {v}"));
        match flag.as_str() {
            "--imap-port" => a.imap_port = num(value()?)?.try_into().map_err(|_| "--imap-port: out of range")?,
            "--smtp-port" => a.smtp_port = num(value()?)?.try_into().map_err(|_| "--smtp-port: out of range")?,
            "--messages" => a.messages = num(value()?)?,
            "--bulk" => a.bulk = num(value()?)?,
            "--db" => a.db = Some(PathBuf::from(value()?)),
            "--key" => a.key = Some(PathBuf::from(value()?)),
            "--mails" => a.mails = Some(PathBuf::from(value()?)),
            "-h" | "--help" => {
                return Err("usage: fake_mail [--imap-port N] [--smtp-port N] [--messages N] [--bulk N] [--db PATH --key PATH] [--mails DIR]".into())
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    if a.db.is_some() != a.key.is_some() {
        return Err("--db and --key go together".into());
    }
    Ok(a)
}

/// A message Sam sent (or is writing): from Sam to `to`.
fn from_sam(i: u32, to: &str, subject: &str, body: &str, in_reply_to: &[u32]) -> Vec<u8> {
    let mut extra = String::new();
    if let Some(parent) = in_reply_to.last() {
        let refs: Vec<String> = in_reply_to.iter().map(|t| format!("<{}>", fakeserver::synth_message_id(*t))).collect();
        extra = format!("In-Reply-To: <{}>\r\nReferences: {}\r\n", fakeserver::synth_message_id(*parent), refs.join(" "));
    }
    format!(
        "From: Sam Rivera <sam@example.com>\r\nTo: {to}\r\nSubject: {subject}\r\nDate: {}\r\nMessage-ID: <{}>\r\n{extra}\
MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{}\r\n",
        fakeserver::synth_date(i),
        fakeserver::synth_message_id(i),
        body.replace('\n', "\r\n")
    )
    .into_bytes()
}

enum Kind {
    Plain,
    Html,
    Attachment,
    /// A message of a thread: (sender, subject, body, earlier messages).
    Thread(&'static str, &'static str, &'static str, Vec<u32>),
}

/// The INBOX: N messages with two threads of three, newsletters with remote
/// images, one attachment, recent mail mostly unread, a few starred.
fn seed_inbox(srv: &FakeServer, n: u32) -> (Vec<u32>, Vec<u32>) {
    let mut kinds: Vec<Kind> = (0..n).map(|_| Kind::Plain).collect();
    let mut set = |i: u32, k: Kind| {
        if i >= 1 && i <= n && matches!(kinds[(i - 1) as usize], Kind::Plain) {
            kinds[(i - 1) as usize] = k;
            true
        } else {
            false
        }
    };
    let (mut thread_a, mut thread_b) = (Vec::new(), Vec::new());
    if n >= 12 {
        let a = [2, 5, 8];
        let a_msgs = [
            (SENDERS[0], "Quarterly planning", "Hi Sam,\n\nCan we fix a date for the quarterly planning? I suggest the 15th.\n\nAnn"),
            (SENDERS[3], "Re: Quarterly planning", "The 15th works for me. I will bring the roadmap draft.\n\nDavid"),
            (SENDERS[0], "Re: Quarterly planning", "Great, the 15th it is. Room 4B is booked from 10 to 12.\n\nAnn"),
        ];
        for (k, (from, subject, body)) in a_msgs.into_iter().enumerate() {
            set(a[k], Kind::Thread(from, subject, body, a[..k].to_vec()));
        }
        thread_a = a.to_vec();
        let b = [n - 5, n - 3, n];
        let b_msgs = [
            (SENDERS[2], "Trip to Lisbon", "Hi Sam,\n\nShall we book the Lisbon trip for March? Flights are cheap right now.\n\nCarla"),
            (SENDERS[9], "Re: Trip to Lisbon", "Count me in. I can look for an apartment near Alfama.\n\nJonas"),
            (SENDERS[2], "Re: Trip to Lisbon", "Perfect. I booked the flights; the apartment is yours, Jonas.\n\nCarla"),
        ];
        for (k, (from, subject, body)) in b_msgs.into_iter().enumerate() {
            set(b[k], Kind::Thread(from, subject, body, b[..k].to_vec()));
        }
        thread_b = b.to_vec();
    }
    set(n.saturating_sub(7).max(1), Kind::Attachment);
    for i in 1..=n {
        if i % 7 == 4 {
            set(i, Kind::Html);
        }
    }
    for (idx, kind) in kinds.iter().enumerate() {
        let i = idx as u32 + 1;
        let raw = match kind {
            Kind::Plain => {
                let (subject, body) = PLAIN[(i as usize * 5) % PLAIN.len()];
                fakeserver::synth_plain(i, SENDERS[(i as usize * 3) % SENDERS.len()], subject, body)
            }
            Kind::Html => {
                let (from, subject, text) = NEWSLETTERS[(i as usize / 7) % NEWSLETTERS.len()];
                fakeserver::synth_html(i, from, subject, text)
            }
            Kind::Attachment => fakeserver::synth_with_attachment(
                i,
                SENDERS[7],
                "Survey results (PDF)",
                "Hi Sam,\n\nThe survey report is attached. The summary is on page 2.\n\nHannah",
            ),
            Kind::Thread(from, subject, body, earlier) => fakeserver::synth_reply(i, from, subject, body, earlier),
        };
        let unread = (i + 8 > n && !i.is_multiple_of(3)) || i.is_multiple_of(11);
        let mut flags: Vec<&str> = Vec::new();
        if !unread {
            flags.push("\\Seen");
        }
        if i % 9 == 2 {
            flags.push("\\Flagged");
        }
        srv.add_message("INBOX", raw, &flags);
    }
    (thread_a, thread_b)
}

fn seed(srv: &FakeServer, args: &Args) {
    let (thread_a, thread_b) = seed_inbox(srv, args.messages);
    if let Some(dir) = &args.mails {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "eml")).collect();
        files.sort();
        for raw in files.iter().filter_map(|p| std::fs::read(p).ok()) {
            srv.add_message("INBOX", raw, &["\\Seen"]);
        }
    }
    // Sent: Sam's side of the threads plus an older message.
    let mut sent_i = 5000;
    let mut sent = |to: &str, subject: &str, body: &str, thread: &[u32]| {
        sent_i += 1;
        srv.add_message("Sent", from_sam(sent_i, to, subject, body, thread), &["\\Seen"]);
    };
    sent("Hannah Weber <hannah@example.org>", "Offsite venue", "Hi Hannah,\n\nThe venue confirmed both days. Catering is included.\n\nSam", &[]);
    if !thread_a.is_empty() {
        sent(SENDERS[0], "Re: Quarterly planning", "Thanks Ann, see you on the 15th.\n\nSam", &thread_a);
    }
    if !thread_b.is_empty() {
        sent(SENDERS[2], "Re: Trip to Lisbon", "Yes please! March is perfect.\n\nSam", &thread_b[..1]);
    }
    srv.add_message(
        "Drafts",
        from_sam(6001, "Bob Stone <bob@northwind.example>", "Re: Invoice 2026-118", "Hi Bob,\n\nThanks, the invoice is approved and will be paid this week.", &[]),
        &["\\Draft", "\\Seen"],
    );
    srv.add_message(
        "Drafts",
        from_sam(6002, "Emma Novak <emma@example.net>", "Sunday", "Hi Emma,\n\nThe lake sounds great. Should I bring", &[]),
        &["\\Draft", "\\Seen"],
    );
    if args.bulk > 0 {
        srv.create_folder("Bulk");
        for k in 0..args.bulk {
            let raw = fakeserver::synth_plain(
                10_000 + k,
                SENDERS[k as usize % SENDERS.len()],
                &format!("Bulk message {k}"),
                "A small synthetic message for memory and sync benchmarks.",
            );
            srv.add_message("Bulk", raw, if k.is_multiple_of(4) { &[] } else { &["\\Seen"] });
        }
    }
}

fn store_account(srv: &FakeServer, db_path: &Path, key: &Path) -> Result<(), String> {
    lite_mail_core::crypto::set_key_file(key.to_path_buf());
    let db = lite_compat::Db::open_file(db_path).map_err(|e| e.to_string())?;
    db.migrate(lite_mail_core::MIGRATIONS).map_err(|e| e.to_string())?;
    let mut account = srv.account();
    account.verified_at = Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    lite_mail_core::mail::save_account(&db, "local", &account).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let cfg = Config { imap_port: args.imap_port, smtp_port: args.smtp_port, ..Config::default() };
    let srv = FakeServer::start(cfg);
    seed(&srv, &args);
    if let (Some(db), Some(key)) = (&args.db, &args.key) {
        if let Err(e) = store_account(&srv, db, key) {
            eprintln!("storing the account failed: {e}");
            return ExitCode::FAILURE;
        }
        println!("account fake-account stored in {}", db.display());
    }
    println!(
        "fake mail server: IMAP 127.0.0.1:{} SMTP 127.0.0.1:{} user sam@example.com password test ({} messages in INBOX{})",
        srv.imap_port(),
        srv.smtp_port(),
        args.messages,
        if args.bulk > 0 { format!(", {} in Bulk", args.bulk) } else { String::new() }
    );
    loop {
        std::thread::park();
    }
}
