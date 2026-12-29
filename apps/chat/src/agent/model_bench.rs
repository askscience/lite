//! Seven turns of one conversation against a real model, with the real app
//! servers in a private home: how long each takes, how much of the prompt the
//! server read again, and which tools ran. Not part of the test runs:
//! `LITE_BENCH_URL=http://127.0.0.1:8791/v1 LITE_BENCH_THINK=low cargo test -p
//! lite-chat model_bench -- --ignored --nocapture` (build the apps first).

use super::*;

const TURNS: [&str; 7] = [
    "Ciao! Presentati in una frase.",
    "Quanto fa il 17% di 2340, e poi aggiungi l'IVA al 22% al risultato?",
    "Aggiungi una nota intitolata Spesa con scritto: latte, pane, uova.",
    "Crea un'attività: chiamare il dentista domani alle 10.",
    "Che note ho salvato?",
    "Scrivi una mail breve e cortese per rimandare a lunedì la riunione di venerdì.",
    "Che ore sono a Tokyo adesso?",
];

#[test]
#[ignore]
fn model_bench() {
    let _serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.into());
    let ep = || Endpoint { base: var("LITE_BENCH_URL", "http://127.0.0.1:8791/v1"), key: String::new(), model: var("LITE_BENCH_MODEL", "local") };
    let think = Think::of_level(&var("LITE_BENCH_THINK", "off"));
    let (_env, _sb, entries, labels) = sandbox(&["calculator", "calendar", "clock", "notes", "tasks"]).expect("the apps are built");
    let pool: SharedPool = Arc::new(Mutex::new(None));
    let (mut log, mut apps, mut allowed) = (Vec::new(), Vec::new(), Vec::new());
    let (mut total, mut read) = (0.0, 0);
    for (n, text) in TURNS.iter().enumerate() {
        let now = chrono::Local::now().format("%A %Y-%m-%d %H:%M (UTC)").to_string();
        let inp = TurnInput {
            think,
            lang: "it".into(),
            log: std::mem::take(&mut log),
            apps: std::mem::take(&mut apps),
            allowed: std::mem::take(&mut allowed),
            context: prompt::context_lines(&now, &[], "Italian"),
            ..input(ep(), text, (entries.clone(), labels.clone()))
        };
        let started = Instant::now();
        let mut asks = 0;
        let r = run_turn(inp, &pool, |s, h| {
            if let Seen::Ask(k) = s {
                asks += 1;
                eprintln!("  asked: {k:?}");
                answer(h, s, asks, if matches!(k, AskKind::Approval) { Reply::Allow } else if matches!(k, AskKind::Plan) { Reply::Approve } else { Reply::Option(0) });
            }
        });
        let secs = started.elapsed().as_secs_f64();
        total += secs;
        eprintln!("\n== {} {secs:.1}s | {text}", n + 1);
        for s in &r.end.stats {
            let u = s.usage.unwrap_or_default();
            read += u.prompt.saturating_sub(u.cached);
            eprintln!("  request: prompt {} (cached {}), wrote {}, {:.1}s, tools {} chars", u.prompt, u.cached, u.completion, s.ms as f64 / 1000.0, s.tools_chars);
        }
        for t in r.tools() {
            eprintln!("  tool: {} ok={} {}", t["action"], t["ok"], t["params"]);
        }
        eprintln!("  apps {:?} thinking {} chars error {:?}\n  > {}", r.end.apps, r.end.thinking.len(), r.end.error, r.end.reply.replace('\n', " / "));
        (log, apps, allowed) = (r.end.log, r.end.apps, r.end.allowed);
    }
    eprintln!("\nTOTAL {total:.1}s, prompt tokens read {read}");
}
