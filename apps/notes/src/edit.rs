//! The formatting helpers behind the format row and the list keys: the same rules
//! as LiteAura's `web/markdown.js` (wrapSelection, toggleLinePrefix, continueList,
//! indentLines, toggleTaskLine). Pure functions over the text and a selection given
//! as byte offsets; they return the new text and selection.

/// A text with a selection (byte offsets, `start <= end`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ed {
    pub value: String,
    pub start: usize,
    pub end: usize,
}

/// A block prefix the format row toggles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Prefix {
    H2,
    Quote,
    Bullet,
    Number,
    Task,
}

/// What a line starts with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pk {
    Heading(usize),
    Quote,
    Task(char),
    Bullet,
    /// The number and its delimiter (`.` or `)`).
    Number(u64, char),
}

fn ws_len(s: &str) -> usize {
    s.len() - s.trim_start().len()
}

/// The block prefix of a line: (indent length, prefix length, kind).
fn any_prefix(l: &str) -> Option<(usize, usize, Pk)> {
    let ind = ws_len(l);
    let r = &l[ind..];
    let hashes = r.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let ws = ws_len(&r[hashes..]);
        return (ws > 0).then_some((ind, hashes + ws, Pk::Heading(hashes)));
    }
    if let Some(rest) = r.strip_prefix('>') {
        let ws = rest.chars().next().filter(|c| c.is_whitespace()).map_or(0, char::len_utf8);
        return Some((ind, 1 + ws, Pk::Quote));
    }
    if let Some(m) = r.chars().next().filter(|c| matches!(c, '-' | '*' | '+')) {
        let ws = ws_len(&r[1..]);
        if ws == 0 {
            return None;
        }
        let rest = &r[1 + ws..];
        for b in ["[ ]", "[x]", "[X]"] {
            if let Some(after) = rest.strip_prefix(b) {
                let ws2 = ws_len(after);
                if ws2 > 0 {
                    return Some((ind, 1 + ws + 3 + ws2, Pk::Task(m)));
                }
            }
        }
        return Some((ind, 1 + ws, Pk::Bullet));
    }
    let digits = r.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        let delim = r[digits..].chars().next().filter(|c| matches!(c, '.' | ')'))?;
        let ws = ws_len(&r[digits + 1..]);
        if ws > 0 {
            let n = r[..digits].parse().unwrap_or(1);
            return Some((ind, digits + 1 + ws, Pk::Number(n, delim)));
        }
    }
    None
}

fn is_list_line(l: &str) -> bool {
    matches!(any_prefix(l), Some((_, _, Pk::Bullet | Pk::Task(_) | Pk::Number(..))))
}

/// The start and end of the lines the selection touches.
fn line_bounds(value: &str, start: usize, end: usize) -> (usize, usize) {
    let ls = value[..start].rfind('\n').map_or(0, |i| i + 1);
    let from = if end > start && value.as_bytes().get(end - 1) == Some(&b'\n') { end - 1 } else { end };
    let le = value[from..].find('\n').map_or(value.len(), |i| from + i);
    (ls, le)
}

/// Wraps the selection in `before`/`after` (bold, italic, code...), or removes the
/// wrapping when it is already there. With no selection the markers go around
/// `placeholder`, selected.
pub fn wrap_selection(value: &str, start: usize, end: usize, before: &str, after: &str, placeholder: &str) -> Ed {
    let sel = &value[start..end];
    if sel.len() >= before.len() + after.len() && sel.starts_with(before) && sel.ends_with(after) {
        let inner = &sel[before.len()..sel.len() - after.len()];
        let v = format!("{}{}{}", &value[..start], inner, &value[end..]);
        return Ed { value: v, start, end: start + inner.len() };
    }
    let outside = start >= before.len()
        && value.get(start - before.len()..start) == Some(before)
        && value.get(end..end + after.len()) == Some(after);
    if outside {
        let v = format!("{}{}{}", &value[..start - before.len()], sel, &value[end + after.len()..]);
        return Ed { value: v, start: start - before.len(), end: end - before.len() };
    }
    let text = if sel.is_empty() { placeholder } else { sel };
    let v = format!("{}{}{}{}{}", &value[..start], before, text, after, &value[end..]);
    Ed { value: v, start: start + before.len(), end: start + before.len() + text.len() }
}

/// Gives every selected line the block prefix `kind`; when they all have it
/// already, removes it.
pub fn toggle_line_prefix(value: &str, start: usize, end: usize, kind: Prefix) -> Ed {
    let prefix = match kind {
        Prefix::H2 => "## ",
        Prefix::Quote => "> ",
        Prefix::Bullet => "- ",
        Prefix::Number => "1. ",
        Prefix::Task => "- [ ] ",
    };
    let (ls, le) = line_bounds(value, start, end);
    let lines: Vec<&str> = value[ls..le].split('\n').collect();
    let has = |l: &str| match any_prefix(l) {
        Some((_, _, pk)) => match kind {
            Prefix::Number => matches!(pk, Pk::Number(..)),
            Prefix::Task => matches!(pk, Pk::Task(_)),
            Prefix::Bullet => pk == Pk::Bullet,
            Prefix::H2 => pk == Pk::Heading(2),
            Prefix::Quote => pk == Pk::Quote,
        },
        None => false,
    };
    let filled: Vec<&&str> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    let all = !filled.is_empty() && filled.iter().all(|l| has(l));
    let mut n = 0;
    let out: Vec<String> = lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() && lines.len() > 1 {
                return l.to_string();
            }
            let (indent, rest) = match any_prefix(l) {
                Some((ind, len, _)) => (&l[..ind], &l[ind + len..]),
                None => {
                    let ind = ws_len(l);
                    (&l[..ind], &l[ind..])
                }
            };
            if all {
                return format!("{indent}{rest}");
            }
            n += 1;
            if kind == Prefix::Number {
                format!("{indent}{n}. {rest}")
            } else {
                format!("{indent}{prefix}{rest}")
            }
        })
        .collect();
    let block = out.join("\n");
    let v = format!("{}{}{}", &value[..ls], block, &value[le..]);
    if start == end && lines.len() == 1 {
        let caret = (start as isize + block.len() as isize - (le - ls) as isize).max(ls as isize) as usize;
        return Ed { value: v, start: caret, end: caret };
    }
    Ed { start: ls, end: ls + block.len(), value: v }
}

/// Enter inside a list item continues the list (the next number, a fresh box);
/// Enter on an empty item ends it. `None` when the cursor is not in a list item.
pub fn continue_list(value: &str, start: usize, end: usize) -> Option<Ed> {
    if start != end {
        return None;
    }
    let ls = value[..start].rfind('\n').map_or(0, |i| i + 1);
    let line = &value[ls..start];
    let (ind, len, pk) = any_prefix(line)?;
    let next = match pk {
        Pk::Heading(_) => return None,
        Pk::Number(n, d) => format!("{}{d} ", n + 1),
        Pk::Task(m) => format!("{m} [ ] "),
        Pk::Bullet | Pk::Quote => line[ind..ind + len].to_string(),
    };
    let rest = &line[ind + len..];
    if rest.trim().is_empty() {
        let v = format!("{}{}", &value[..ls], &value[start..]);
        return Some(Ed { value: v, start: ls, end: ls });
    }
    let insert = format!("\n{}{}", &line[..ind], next);
    let v = format!("{}{}{}", &value[..start], insert, &value[end..]);
    let caret = start + insert.len();
    Some(Ed { value: v, start: caret, end: caret })
}

/// Tab and Shift+Tab on list lines: indent or outdent them by two spaces.
pub fn indent_lines(value: &str, start: usize, end: usize, out: bool) -> Option<Ed> {
    let (ls, le) = line_bounds(value, start, end);
    let lines: Vec<&str> = value[ls..le].split('\n').collect();
    if !lines.iter().all(|l| l.trim().is_empty() || is_list_line(l)) {
        return None;
    }
    let mut delta0: isize = 0;
    let moved: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(k, l)| {
            if out {
                let cut = if l.starts_with("  ") {
                    2
                } else if l.starts_with(' ') || l.starts_with('\t') {
                    1
                } else {
                    0
                };
                if k == 0 {
                    delta0 = -(cut as isize);
                }
                l[cut..].to_string()
            } else {
                if k == 0 {
                    delta0 = 2;
                }
                format!("  {l}")
            }
        })
        .collect();
    let block = moved.join("\n");
    let v = format!("{}{}{}", &value[..ls], block, &value[le..]);
    if start == end {
        let caret = (start as isize + delta0).max(ls as isize) as usize;
        return Some(Ed { value: v, start: caret, end: caret });
    }
    Some(Ed { start: ls, end: ls + block.len(), value: v })
}

/// The checklist box of a line: the byte offset of its `[` and whether it is ticked.
pub fn task_box(line: &str) -> Option<(usize, bool)> {
    let ind = ws_len(line);
    let r = &line[ind..];
    if !r.starts_with(['-', '*', '+']) {
        return None;
    }
    let ws = ws_len(&r[1..]);
    if ws == 0 {
        return None;
    }
    let at = ind + 1 + ws;
    let b = line.get(at..at + 3)?;
    let done = match b {
        "[ ]" => false,
        "[x]" | "[X]" => true,
        _ => return None,
    };
    let after = &line[at + 3..];
    (after.is_empty() || after.starts_with(char::is_whitespace)).then_some((at, done))
}

/// Ticks or unticks (`done == None`: toggles) the checklist item on line `index`.
/// Returns the byte range of the box in the body and its new text, or `None`
/// when the line holds no box.
pub fn toggle_task_line(body: &str, index: usize, done: Option<bool>) -> Option<(usize, usize, &'static str)> {
    let mut off = 0;
    for (i, line) in body.split('\n').enumerate() {
        if i == index {
            let (at, was) = task_box(line)?;
            let now = done.unwrap_or(!was);
            return Some((off + at, off + at + 3, if now { "[x]" } else { "[ ]" }));
        }
        off += line.len() + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(v: &str, s: usize, e: usize) -> Ed {
        Ed { value: v.into(), start: s, end: e }
    }

    #[test]
    fn wraps_and_unwraps() {
        assert_eq!(wrap_selection("a word b", 2, 6, "**", "**", "x"), ed("a **word** b", 4, 8));
        assert_eq!(wrap_selection("a **word** b", 4, 8, "**", "**", "x"), ed("a word b", 2, 6));
        assert_eq!(wrap_selection("a **word** b", 2, 10, "**", "**", "x"), ed("a word b", 2, 6));
        assert_eq!(wrap_selection("ab", 1, 1, "*", "*", "testo"), ed("a*testo*b", 2, 7));
    }

    #[test]
    fn line_prefixes() {
        assert_eq!(toggle_line_prefix("milk", 2, 2, Prefix::Task), ed("- [ ] milk", 8, 8));
        assert_eq!(toggle_line_prefix("- [ ] milk", 8, 8, Prefix::Task), ed("milk", 2, 2));
        assert_eq!(toggle_line_prefix("a\nb", 0, 3, Prefix::Number), ed("1. a\n2. b", 0, 9));
        assert_eq!(toggle_line_prefix("- a", 3, 3, Prefix::Number), ed("1. a", 4, 4));
        assert_eq!(toggle_line_prefix("", 0, 0, Prefix::Bullet), ed("- ", 2, 2));
        assert_eq!(toggle_line_prefix("## T", 4, 4, Prefix::H2), ed("T", 1, 1));
    }

    #[test]
    fn lists_continue_and_end() {
        assert_eq!(continue_list("- a", 3, 3), Some(ed("- a\n- ", 6, 6)));
        assert_eq!(continue_list("  9) z", 6, 6), Some(ed("  9) z\n  10) ", 13, 13)));
        assert_eq!(continue_list("- [x] done", 10, 10), Some(ed("- [x] done\n- [ ] ", 17, 17)));
        assert_eq!(continue_list("x\n- ", 4, 4), Some(ed("x\n", 2, 2)));
        assert_eq!(continue_list("plain", 5, 5), None);
        assert_eq!(continue_list("# Title", 7, 7), None);
    }

    #[test]
    fn indents_list_lines_only() {
        assert_eq!(indent_lines("- a", 3, 3, false), Some(ed("  - a", 5, 5)));
        assert_eq!(indent_lines("  - a", 5, 5, true), Some(ed("- a", 3, 3)));
        assert_eq!(indent_lines("text", 1, 1, false), None);
    }

    #[test]
    fn ticks_boxes() {
        let body = "x\n- [ ] milk\n  * [X] eggs";
        assert_eq!(toggle_task_line(body, 1, None), Some((4, 7, "[x]")));
        assert_eq!(toggle_task_line(body, 2, None), Some((17, 20, "[ ]")));
        assert_eq!(toggle_task_line(body, 0, None), None);
        assert_eq!(task_box("- [ ]"), Some((2, false)));
        assert_eq!(task_box("- [ ]x"), None);
    }
}
