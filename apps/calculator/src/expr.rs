//! The expression text, without drawing: what the screen shows, fixes before it is
//! evaluated, the sign flip of ±, and the kind of an evaluator error.
//!
//! What is typed is kept as plain evaluator text (`* / -`, `pi`, `sqrt(`).

/// The expression as the keys show it: × ÷ − instead of * / -, π for pi, √ and ∛
/// for sqrt and cbrt. Display only.
pub fn pretty(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + 8);
    let mut rest = src;
    while let Some(c) = rest.chars().next() {
        let (piece, len) = if rest.starts_with("pi") {
            ("π", 2)
        } else if rest.starts_with("sqrt(") {
            ("√(", 5)
        } else if rest.starts_with("cbrt(") {
            ("∛(", 5)
        } else {
            match c {
                '*' => ("×", 1),
                '/' => ("÷", 1),
                '-' => ("−", 1),
                _ => {
                    out.push(c);
                    rest = &rest[c.len_utf8()..];
                    continue;
                }
            }
        };
        out.push_str(piece);
        rest = &rest[len..];
    }
    out
}

/// Closes every bracket left open: `sin(30` → `sin(30)`.
pub fn close_parens(src: &str) -> String {
    let mut open = 0usize;
    for c in src.chars() {
        match c {
            '(' => open += 1,
            ')' if open > 0 => open -= 1,
            _ => {}
        }
    }
    let mut s = src.to_string();
    s.extend(std::iter::repeat(')').take(open));
    s
}

/// Index of the `(` matching the `)` at `close`.
fn opening_of(s: &[u8], close: usize) -> Option<usize> {
    let mut depth = 0i32;
    for i in (0..=close).rev() {
        match s[i] {
            b')' => depth += 1,
            b'(' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// A unary minus can stand at `i`: the start, or after an operator or `(`.
fn unary_at(s: &[u8], i: usize) -> bool {
    i == 0 || b"+-*/^%(".contains(&s[i - 1])
}

fn digits(t: &[u8]) -> usize {
    t.iter().take_while(|c| c.is_ascii_digit()).count()
}

/// `\d*\.?\d+(e[+-]?\d+)?`, the whole of `t`.
fn is_number(t: &[u8]) -> bool {
    let a = digits(t);
    let mut i = a;
    let mut frac = 0;
    if t.get(i) == Some(&b'.') {
        i += 1;
        frac = digits(&t[i..]);
        if frac == 0 {
            return false;
        }
        i += frac;
    }
    if a == 0 && frac == 0 {
        return false;
    }
    if t.get(i) == Some(&b'e') {
        i += 1;
        if matches!(t.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let d = digits(&t[i..]);
        if d == 0 {
            return false;
        }
        i += d;
    }
    i == t.len()
}

/// A number, `\d+.`, `pi` or `e`: what ± can flip.
fn is_tail(t: &[u8]) -> bool {
    t == b"pi" || t == b"e" || is_number(t) || (t.len() > 1 && t.ends_with(b".") && t[..t.len() - 1].iter().all(u8::is_ascii_digit))
}

/// Flips the sign of the last number (or bracket), like ± on a pocket calculator:
/// `5` → `-5`, `5+3` → `5+(-3)`, and back. An expression ending in an operator gets
/// a minus to start the next number.
pub fn toggle_sign(src: &str) -> String {
    let s = src.as_bytes();
    let n = s.len();
    // `(-3)` at the end → `3`.
    if n >= 4 && s[n - 1] == b')' {
        if let Some(k) = src[..n - 1].rfind("(-") {
            let inner = &s[k + 2..n - 1];
            if inner == b"pi" || inner == b"e" || is_number(inner) {
                return format!("{}{}", &src[..k], &src[k + 2..n - 1]);
            }
        }
    }
    if s.last() == Some(&b')') {
        let Some(open) = opening_of(s, n - 1) else { return format!("{src}-") };
        let group = &src[open..];
        // `-(2+3)` → `(2+3)`.
        if open > 0 && s[open - 1] == b'-' && unary_at(s, open - 1) {
            return format!("{}{}", &src[..open - 1], group);
        }
        // `(-(2+3))` → `(2+3)`.
        let inner = &group[1..group.len() - 1];
        if inner.starts_with("-(") && opening_of(inner.as_bytes(), inner.len() - 1) == Some(1) {
            return format!("{}{}", &src[..open], &inner[1..]);
        }
        if unary_at(s, open) && (open == 0 || s[open - 1] == b'(') {
            return format!("{}-{}", &src[..open], group);
        }
        return format!("{}(-{})", &src[..open], group);
    }
    // The longest number at the end.
    let Some(at) = (0..n).find(|&i| is_tail(&s[i..])) else { return format!("{src}-") };
    let tail = &src[at..];
    if at > 0 && s[at - 1] == b'-' && unary_at(s, at - 1) {
        return format!("{}{}", &src[..at - 1], tail);
    }
    if at == 0 {
        return format!("-{src}");
    }
    if s[at - 1] == b'(' {
        return format!("{}-{}", &src[..at], tail);
    }
    format!("{}(-{})", &src[..at], tail)
}

/// The negation of a result's text: `8` → `-8`, `-8` → `8`.
pub fn negate_text(text: &str) -> String {
    match text.strip_prefix('-') {
        Some(rest) => rest.to_string(),
        None => format!("-{text}"),
    }
}

/// Which kind of mistake an evaluator error describes: the last part of a
/// `plugin.calculator.error.*` key. The evaluator speaks English to the AI; the
/// window says it in the interface language.
pub fn error_kind(message: &str) -> &'static str {
    let m = message.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| m.contains(w));
    if any(&["division by zero", "modulo by zero"]) {
        "divideByZero"
    } else if any(&["too long", "too many tokens", "nested too deeply"]) {
        "tooLong"
    } else if any(&["too large", "not a finite"]) {
        "tooLarge"
    } else if any(&["unexpected end", "expected ')'", "expected ','"]) {
        "incomplete"
    } else if any(&["non-positive", "negative number", "log base", "not defined", "non-negative integer"]) {
        "domain"
    } else {
        "invalid"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_shows_the_keys() {
        assert_eq!(pretty("2*pi-8/4"), "2×π−8÷4");
        assert_eq!(pretty(""), "");
        assert_eq!(pretty("sqrt(2)+cbrt(8)"), "√(2)+∛(8)");
    }

    #[test]
    fn closes_brackets() {
        assert_eq!(close_parens("sin(30"), "sin(30)");
        assert_eq!(close_parens("((2+3)*(4"), "((2+3)*(4))");
        assert_eq!(close_parens("2+3)"), "2+3)");
    }

    #[test]
    fn plus_minus_flips_and_flips_back() {
        let flips = [
            ("5", "-5"),
            ("5+3", "5+(-3)"),
            ("5-3", "5-(-3)"),
            ("2*-5", "2*5"),
            ("(5", "(-5"),
            ("2.5", "-2.5"),
            ("2pi", "2(-pi)"),
            ("(2+3)", "-(2+3)"),
            ("4*(2+3)", "4*(-(2+3))"),
            ("5+", "5+-"),
            ("", "-"),
        ];
        for (from, to) in flips {
            assert_eq!(toggle_sign(from), to, "± on {from}");
            if !from.is_empty() && !from.ends_with('+') && from != "2*-5" {
                assert_eq!(toggle_sign(to), from, "± twice on {from}");
            }
        }
    }

    #[test]
    fn negates_and_names_errors() {
        assert_eq!(negate_text("8"), "-8");
        assert_eq!(negate_text("-8"), "8");
        assert_eq!(error_kind("division by zero"), "divideByZero");
        assert_eq!(error_kind("unexpected end of expression"), "incomplete");
        assert_eq!(error_kind("expected ')'"), "incomplete");
        assert_eq!(error_kind("sqrt of a negative number"), "domain");
        assert_eq!(error_kind("tan is not defined at 90 degrees"), "domain");
        assert_eq!(error_kind("factorial argument too large"), "tooLarge");
        assert_eq!(error_kind("unknown symbol \"x\""), "invalid");
    }
}
