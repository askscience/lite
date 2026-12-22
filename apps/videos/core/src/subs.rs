//! Subtitles as cues: SubRip (`.srt`) and WebVTT read into times and plain
//! lines, for the player to draw itself (LiteAura's browser read WebVTT
//! tracks; Lite's player has no browser under it).

/// One subtitle: shown from `start` to `end` seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// `01:02:03,456`, `01:02:03.456` or `02:03.456` in seconds.
fn time(s: &str) -> Option<f64> {
    let s = s.trim();
    let (hms, frac) = match s.rsplit_once([',', '.']) {
        Some((a, b)) if b.len() <= 3 && b.chars().all(|c| c.is_ascii_digit()) => (a, format!("0.{b}").parse::<f64>().ok()?),
        _ => (s, 0.0),
    };
    let mut total = 0.0;
    for part in hms.split(':') {
        total = total * 60.0 + part.trim().parse::<f64>().ok()?;
    }
    Some(total + frac)
}

/// Drops markup: `<i>`, `<c.yellow>`, `<00:01.000>`, `{\an8}`; decodes the
/// few entities WebVTT uses.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut depth_angle = false;
    let mut depth_brace = false;
    for c in line.chars() {
        match c {
            '<' => depth_angle = true,
            '>' if depth_angle => depth_angle = false,
            '{' => depth_brace = true,
            '}' if depth_brace => depth_brace = false,
            _ if depth_angle || depth_brace => {}
            _ => out.push(c),
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&lrm;", "").replace("&rlm;", "")
}

/// Reads SubRip or WebVTT (told apart by the content), in time order.
pub fn parse(text: &str) -> Vec<Cue> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    for block in text.split("\n\n") {
        let mut lines = block.lines().map(str::trim_end).filter(|l| !l.is_empty()).peekable();
        // The timing line: the first with an arrow (SRT numbers and VTT ids before it).
        let mut timing = None;
        while let Some(l) = lines.next() {
            if l.contains("-->") {
                timing = Some(l);
                break;
            }
            if l.starts_with("NOTE") || l.starts_with("STYLE") || l.starts_with("REGION") {
                break;
            }
        }
        let Some(timing) = timing else { continue };
        let Some((a, b)) = timing.split_once("-->") else { continue };
        // VTT settings follow the end time (`00:01.000 line:90%`).
        let b = b.split_whitespace().next().unwrap_or("");
        let (Some(start), Some(end)) = (time(a), time(b)) else { continue };
        let body: Vec<String> = lines.map(plain).filter(|l| !l.trim().is_empty()).collect();
        if body.is_empty() || end <= start {
            continue;
        }
        cues.push(Cue { start, end, text: body.join("\n") });
    }
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

/// The cue shown at `t` seconds (the latest that started, when they overlap).
pub fn at(cues: &[Cue], t: f64) -> Option<usize> {
    let n = cues.partition_point(|c| c.start <= t);
    (0..n).rev().take(8).find(|&i| cues[i].end > t)
}

/// When what [`at`] gives next changes after `t` (a cue starts or ends).
pub fn next_change(cues: &[Cue], t: f64) -> Option<f64> {
    let n = cues.partition_point(|c| c.start <= t);
    let next_start = cues.get(n).map(|c| c.start);
    let end = at(cues, t).map(|i| cues[i].end);
    match (next_start, end) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// A language code from a subtitle file name (`film.it.srt` → `it`,
/// `film.eng.forced.vtt` → `eng`), empty when none.
pub fn lang_of(file: &str) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(a, _)| a);
    let parts: Vec<&str> = stem.split('.').skip(1).collect();
    for part in parts.iter().rev().take(3) {
        let p = part.to_ascii_lowercase();
        if (2..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_lowercase()) {
            return p;
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hello</i> there\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,000\r\n{\\an8}Line one\r\nLine two\r\n";
    const VTT: &str = "WEBVTT\n\nNOTE a comment\n\nintro\n00:01.000 --> 00:02.000 line:90%\nFirst &amp; <c.yellow>best</c>\n\n01:00:00.000 --> 01:00:01.000\nLate\n";

    #[test]
    fn srt_is_read_without_markup() {
        let c = parse(SRT);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], Cue { start: 1.0, end: 2.5, text: "Hello there".into() });
        assert_eq!(c[1].text, "Line one\nLine two");
    }

    #[test]
    fn vtt_is_read_with_settings_and_entities() {
        let c = parse(VTT);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].text, "First & best");
        assert_eq!(c[0].start, 1.0);
        assert_eq!(c[1].start, 3600.0);
    }

    #[test]
    fn cue_lookup_and_changes() {
        let c = parse(SRT);
        assert_eq!(at(&c, 0.5), None);
        assert_eq!(at(&c, 1.2), Some(0));
        assert_eq!(at(&c, 2.7), None);
        assert_eq!(at(&c, 3.5), Some(1));
        assert_eq!(next_change(&c, 0.0), Some(1.0));
        assert_eq!(next_change(&c, 1.2), Some(2.5));
        assert_eq!(next_change(&c, 2.6), Some(3.0));
        assert_eq!(next_change(&c, 5.0), None);
    }

    #[test]
    fn languages_from_file_names() {
        assert_eq!(lang_of("film.it.srt"), "it");
        assert_eq!(lang_of("film.eng.forced.vtt"), "eng");
        assert_eq!(lang_of("Film 1968.srt"), "");
        assert_eq!(lang_of("abc.srt"), "");
    }
}
