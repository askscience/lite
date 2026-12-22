//! Makes a dictionary from a `word count` list, without a download:
//! `cargo run -p lite-keyboard-core --example dictionary -- it words/it.txt DIR`
//! (for scripts/keyboard-test.py).

use lite_keyboard_core::{languages, prepare, store::Store};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [lang, list, dir] = a.as_slice() else {
        eprintln!("usage: dictionary LANG LIST DIR");
        std::process::exit(2);
    };
    let lang = languages::find(lang).expect("a language with a dictionary");
    let text = std::fs::read_to_string(list).expect("the word list");
    let words = prepare::prepare(lang, prepare::parse_counts(&text));
    println!("{}", Store::new(dir.into()).save(lang, words).expect("saved"));
}
