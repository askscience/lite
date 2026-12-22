//! Pure helpers over transcripts, tags and peaks: grouping Whisper's words
//! into timed segments, cutting a transcript or a waveform to a trimmed
//! range, and normalising tags. No I/O, so everything here is unit tested.

use serde_json::{json, Value};

/// One word as Whisper hears it: text (with its leading space), start, end.
pub type Word = (String, f64, f64);

/// A run of words shown as one line with one clickable time.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// A silence this long starts a new segment.
const GAP_S: f64 = 1.5;
/// A sentence end after at least this much speech starts a new segment.
const SENTENCE_MIN_S: f64 = 4.0;
/// No segment runs longer than this.
const MAX_S: f64 = 25.0;

/// Group words into segments: a new one after a long pause, after a
/// sentence once the segment has some length, or when it grows too long.
pub fn segments(words: &[Word]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut cur: Option<Segment> = None;
    let mut prev_end_sentence = false;
    for (w, a, b) in words {
        let start_new = match &cur {
            None => true,
            Some(s) => {
                *a - s.end > GAP_S
                    || (prev_end_sentence && s.end - s.start >= SENTENCE_MIN_S)
                    || *b - s.start > MAX_S
            }
        };
        if start_new {
            if let Some(s) = cur.take() {
                out.push(finish(s));
            }
            cur = Some(Segment { start: *a, end: *b, text: String::new() });
        }
        let s = cur.as_mut().expect("segment");
        s.text.push_str(w);
        s.end = s.end.max(*b);
        let t = w.trim_end();
        prev_end_sentence = t.ends_with(['.', '?', '!', '…']);
    }
    if let Some(s) = cur {
        out.push(finish(s));
    }
    out.retain(|s| !s.text.is_empty());
    out
}

fn finish(mut s: Segment) -> Segment {
    s.text = s.text.split_whitespace().collect::<Vec<_>>().join(" ");
    s
}

/// The plain transcript: one segment a line.
pub fn plain_text(words: &[Word]) -> String {
    segments(words).into_iter().map(|s| s.text).collect::<Vec<_>>().join("\n")
}

/// Segments as JSON for the window and the model.
pub fn segments_json(words: &[Word]) -> Value {
    Value::Array(
        segments(words)
            .into_iter()
            .map(|s| json!({ "start": round3(s.start), "end": round3(s.end), "text": s.text }))
            .collect(),
    )
}

/// The transcript as text with a `[m:ss]` time before each segment (what
/// the model reads, so it can quote where something was said).
pub fn timed_text(words: &[Word]) -> String {
    segments(words)
        .into_iter()
        .map(|s| format!("[{}] {}", clock(s.start), s.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `m:ss`, or `h:mm:ss` from an hour.
pub fn clock(secs: f64) -> String {
    let t = secs.max(0.0).floor() as u64;
    let (h, m, s) = (t / 3600, (t / 60) % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Parse stored words (`[[w, a, b], ...]`); anything malformed is skipped.
pub fn parse_words(s: &str) -> Vec<Word> {
    let Ok(Value::Array(a)) = serde_json::from_str::<Value>(s) else {
        return Vec::new();
    };
    a.iter()
        .filter_map(|w| Some((w.get(0)?.as_str()?.to_string(), w.get(1)?.as_f64()?, w.get(2)?.as_f64()?)))
        .collect()
}

pub fn words_to_string(words: &[Word]) -> String {
    Value::Array(words.iter().map(|(w, a, b)| json!([w, round3(*a), round3(*b)])).collect()).to_string()
}

/// The words inside `[start, end]`, moved so `start` becomes 0 (a trim).
pub fn cut_words(words: &[Word], start: f64, end: f64) -> Vec<Word> {
    words
        .iter()
        .filter(|(_, a, b)| *a >= start - 0.05 && *b <= end + 0.05)
        .map(|(w, a, b)| (w.clone(), (a - start).max(0.0), (b - start).max(0.0).min(end - start)))
        .collect()
}

/// The peak buckets inside `[start, end]` of a stored peaks object.
pub fn cut_peaks(peaks: &str, start: f64, end: f64) -> String {
    let Ok(v) = serde_json::from_str::<Value>(peaks) else {
        return String::new();
    };
    let rate = v.get("rate").and_then(Value::as_f64).unwrap_or(0.0);
    let (Some(min), Some(max)) = (v.get("min").and_then(Value::as_array), v.get("max").and_then(Value::as_array)) else {
        return String::new();
    };
    if rate <= 0.0 {
        return String::new();
    }
    let n = min.len().min(max.len());
    let a = ((start * rate).floor().max(0.0) as usize).min(n);
    let b = ((end * rate).ceil().max(0.0) as usize).clamp(a, n);
    json!({ "rate": rate, "min": &min[a..b], "max": &max[a..b] }).to_string()
}

/// Check and tidy peaks sent by the window: `{ rate, min, max }` with
/// int8 values. Returns `None` for anything else.
pub fn clean_peaks(v: &Value) -> Option<String> {
    let rate = v.get("rate")?.as_f64()?;
    if !(1.0..=1000.0).contains(&rate) {
        return None;
    }
    let to_i8 = |a: &Vec<Value>| -> Vec<i64> {
        a.iter().map(|x| x.as_f64().unwrap_or(0.0).round().clamp(-127.0, 127.0) as i64).collect()
    };
    let min = to_i8(v.get("min")?.as_array()?);
    let max = to_i8(v.get("max")?.as_array()?);
    // Ten hours at 20 buckets a second is the most kept.
    if min.len() > 720_000 || max.len() > 720_000 {
        return None;
    }
    Some(json!({ "rate": rate, "min": min, "max": max }).to_string())
}

/// Tags from a JSON value (array or comma/space separated string):
/// lowercase, without `#`, unique, in order.
pub fn tags_from_value(v: Option<&Value>) -> Vec<String> {
    let raw: Vec<String> = match v {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Some(Value::String(s)) => s.split([',', ' ', ';']).map(str::to_string).collect(),
        _ => Vec::new(),
    };
    let mut out: Vec<String> = Vec::new();
    for t in raw {
        let t: String = t.trim().trim_start_matches('#').to_lowercase().chars().filter(|c| !c.is_whitespace()).take(40).collect();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
        if out.len() >= 20 {
            break;
        }
    }
    out
}

/// Stored form of tags: " a b ".
pub fn store_tags(tags: &[String]) -> String {
    if tags.is_empty() {
        String::new()
    } else {
        format!(" {} ", tags.join(" "))
    }
}

pub fn load_tags(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

/// Letters and digits only, lower case, accents folded for the common
/// Latin letters: how a search query and a text are compared.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// Where `query` first occurs in the transcript: the segment holding it.
pub fn find_segment(words: &[Word], query: &str) -> Option<Segment> {
    let q = fold(query.trim());
    if q.is_empty() {
        return None;
    }
    segments(words).into_iter().find(|s| fold(&s.text).contains(&q))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str, a: f64, b: f64) -> Word {
        (t.into(), a, b)
    }

    #[test]
    fn pauses_and_sentences_split_segments() {
        let words = vec![
            w(" Ciao", 0.0, 0.4),
            w(" a", 0.5, 0.6),
            w(" tutti.", 0.6, 4.5),
            w(" Oggi", 4.7, 5.0),
            w(" parliamo", 5.0, 5.6),
            w(" dopo", 8.0, 8.4),
        ];
        let s = segments(&words);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].text, "Ciao a tutti.");
        assert_eq!(s[1].text, "Oggi parliamo");
        assert_eq!(s[1].start, 4.7);
        assert_eq!(s[2].text, "dopo");
        assert_eq!(plain_text(&words), "Ciao a tutti.\nOggi parliamo\ndopo");
        assert!(timed_text(&words).starts_with("[0:00] Ciao a tutti.\n[0:04] Oggi"));
    }

    #[test]
    fn a_short_sentence_does_not_split() {
        let words = vec![w(" Sì.", 0.0, 0.3), w(" Va", 0.4, 0.6), w(" bene.", 0.6, 0.9)];
        assert_eq!(segments(&words).len(), 1);
    }

    #[test]
    fn trimming_moves_words_and_peaks() {
        let words = vec![w(" a", 0.5, 0.9), w(" b", 2.0, 2.4), w(" c", 5.0, 5.5)];
        let cut = cut_words(&words, 1.0, 4.0);
        assert_eq!(cut, vec![w(" b", 1.0, 1.4)]);
        let peaks = json!({ "rate": 10, "min": (0..60).map(|i| -i).collect::<Vec<i64>>(), "max": (0..60).collect::<Vec<i64>>() }).to_string();
        let p: Value = serde_json::from_str(&cut_peaks(&peaks, 1.0, 2.0)).unwrap();
        assert_eq!(p["max"].as_array().unwrap().len(), 10);
        assert_eq!(p["max"][0], 10);
        assert_eq!(cut_peaks("", 0.0, 1.0), "");
    }

    #[test]
    fn words_round_trip_and_bad_input_is_ignored() {
        let words = vec![w(" uno", 0.1234, 0.5)];
        let s = words_to_string(&words);
        assert_eq!(parse_words(&s), vec![w(" uno", 0.123, 0.5)]);
        assert!(parse_words("nope").is_empty());
        assert!(parse_words("[[1,2]]").is_empty());
    }

    #[test]
    fn tags_are_normalised() {
        let t = tags_from_value(Some(&json!("#Work, idea  work")));
        assert_eq!(t, vec!["work", "idea"]);
        assert_eq!(store_tags(&t), " work idea ");
        assert_eq!(load_tags(" work idea "), t);
        assert!(store_tags(&[]).is_empty());
    }

    #[test]
    fn peaks_are_checked() {
        assert!(clean_peaks(&json!({ "rate": 20, "min": [-200, 3.4], "max": [5, 300] })).unwrap().contains("[-127,3]"));
        assert!(clean_peaks(&json!({ "rate": 0, "min": [], "max": [] })).is_none());
        assert!(clean_peaks(&json!({ "min": [] })).is_none());
    }

    #[test]
    fn search_finds_the_segment_ignoring_accents() {
        let words = vec![w(" Perché", 0.0, 0.4), w(" no.", 0.4, 5.0), w(" Città", 7.0, 7.5)];
        let s = find_segment(&words, "citta").unwrap();
        assert_eq!(s.start, 7.0);
        assert!(find_segment(&words, "  ").is_none());
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock(65.9), "1:05");
    }
}
