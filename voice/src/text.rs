//! Text made ready to be spoken: Markdown marks and code dropped, links
//! read by their words, addresses left out, and the result cut into
//! sentences short enough to start speaking at once.

/// The longest piece synthesized in one go (characters).
pub const MAX_PIECE: usize = 280;

/// What a voice should read of `text` (Markdown or plain).
pub fn speakable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_code = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code || t.starts_with("|---") || t.starts_with("| ---") {
            continue;
        }
        let t = t.trim_start_matches(['#', '>']).trim_start();
        let t = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")).unwrap_or(t);
        let words = inline(t);
        let words = words.trim();
        if words.is_empty() {
            continue;
        }
        out.push_str(words);
        // A line without its own stop still ends a thought.
        if !words.ends_with(['.', '!', '?', ':', ';', ',']) {
            out.push('.');
        }
        out.push(' ');
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One line: links by their words, no URLs, no emphasis marks or backticks.
fn inline(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let chars: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // [words](address) → words
        if c == '[' {
            if let Some(close) = chars[i..].iter().position(|&x| x == ']').map(|p| p + i) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close..].iter().position(|&x| x == ')').map(|p| p + close) {
                        out.extend(&chars[i + 1..close]);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        // Bare addresses are not read out.
        if (c == 'h' || c == 'w') && (starts(&chars[i..], "http://") || starts(&chars[i..], "https://") || starts(&chars[i..], "www.")) {
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
            continue;
        }
        if matches!(c, '*' | '_' | '`' | '|' | '~') {
            // `snake_case` keeps its words apart.
            if c == '_' && i > 0 && chars[i - 1].is_alphanumeric() && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric()) {
                out.push(' ');
            } else if c == '|' {
                out.push(',');
            }
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn starts(chars: &[char], s: &str) -> bool {
    let mut it = chars.iter();
    s.chars().all(|c| it.next() == Some(&c))
}

/// Sentences of at most [`MAX_PIECE`] characters (longer ones cut at a
/// comma or a space), short ones kept together.
pub fn pieces(text: &str) -> Vec<String> {
    let mut sentences: Vec<String> = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        cur.push(c);
        let end = matches!(c, '.' | '!' | '?' | ';' | '…') && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
        if end {
            sentences.push(std::mem::take(&mut cur).trim().to_string());
        }
    }
    if !cur.trim().is_empty() {
        sentences.push(cur.trim().to_string());
    }
    let mut out: Vec<String> = Vec::new();
    for s in sentences.into_iter().filter(|s| !s.is_empty()) {
        for part in split_long(&s) {
            match out.last_mut() {
                // A very short sentence travels with its neighbour.
                Some(last) if (last.chars().count() < 25 || part.chars().count() < 25) && last.chars().count() + part.chars().count() < MAX_PIECE => {
                    last.push(' ');
                    last.push_str(&part);
                }
                _ => out.push(part),
            }
        }
    }
    out
}

fn split_long(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s.trim();
    while rest.chars().count() > MAX_PIECE {
        let limit = rest.char_indices().nth(MAX_PIECE).map(|(b, _)| b).unwrap_or(rest.len());
        let head = &rest[..limit];
        let cut = head.rfind([',', ';', ':']).map(|p| p + 1).or_else(|| head.rfind(' ')).filter(|&p| p > 20).unwrap_or(limit);
        out.push(rest[..cut].trim().to_string());
        rest = rest[cut..].trim_start();
    }
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_reads_as_words() {
        let md = "# Weather\n\nTomorrow is **sunny** in [Rome](https://example.com/rome).\n\n```sh\nrm -rf /\n```\n- take `sunglasses`\n- see https://meteo.example.com\n";
        assert_eq!(speakable(md), "Weather. Tomorrow is sunny in Rome. take sunglasses. see.");
    }

    #[test]
    fn sentences_are_cut_and_joined() {
        let p = pieces("Hi. This is the first real sentence of the answer, long enough. Ok! And another one here?");
        assert!(p[0].starts_with("Hi. This is the first real sentence"));
        assert_eq!(p.len(), 1);
        let p = pieces("This is the first real sentence of the answer, long enough. And this is the second real sentence of it, long too.");
        assert_eq!(p.len(), 2);
        let long = "word, ".repeat(100);
        for piece in pieces(&long) {
            assert!(piece.chars().count() <= MAX_PIECE);
        }
        assert!(pieces("").is_empty());
        assert_eq!(pieces("3.5 apples"), vec!["3.5 apples"]);
    }
}
