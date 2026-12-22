//! Whose formatting a paragraph keeps when paragraphs join or are pasted.
//!
//! The engine gives a joined paragraph the formatting of the first one and a pasted end
//! that of the clipboard. Where nothing of the first one is left, or the clipboard ends
//! with a paragraph's mark, that puts a style on text that had another: cutting a line
//! above a heading made plain text of the heading. A paragraph's look goes with its mark.

use serde_json::Value;
use wordcraft_doc::props::{CharProps, ParaProps};
use wordcraft_doc::{Block, Document, Path, Pos};
use wordcraft_engine::Session;

type Look = (ParaProps, CharProps);

fn look(d: &Document, p: &Pos) -> Option<Look> {
    d.para_at(p).map(|p| (p.props.clone(), p.mark.clone()))
}

/// The end of the paragraph's text from `off` on.
fn rest(d: &Document, p: &Pos) -> Option<String> {
    d.para_at(p).and_then(|q| q.text.get(p.off..)).map(String::from)
}

fn blocks(d: &Document, p: &Pos) -> usize {
    // The number of the last block beside `p`.
    let mut n = p.path.last();
    while d.para(p.story, &p.path.with_last(n + 1)).is_some() || beyond(d, p, n + 1) {
        n += 1;
    }
    n
}

/// Whether block `n` beside `p` is there, as a table.
fn beyond(d: &Document, p: &Pos, n: usize) -> bool {
    let mut v = p.path.with_last(n).0;
    v.extend([0, 0, 0]);
    d.para(p.story, &Path(v)).is_some()
}

/// Two paragraphs about to become one of which only the second's text is left.
struct Join {
    at: Pos,
    fewer: usize,
    was: usize,
    text: String,
    look: Look,
}

fn join(s: &Session, id: &str) -> Option<Join> {
    let d = &s.doc;
    let (a, b) = s.sel.ordered();
    let made = |a: Pos, b: Pos| {
        let same = a.off == 0 && a.story == b.story && a.path != b.path && a.path.parent() == b.path.parent();
        let was = blocks(d, &b);
        same.then(|| Some(Join { fewer: b.path.last() - a.path.last(), was, text: rest(d, &b)?, look: look(d, &b)?, at: a.clone() })).flatten()
    };
    let deletes = matches!(id, "edit.cut" | "text.delete" | "text.backspace" | "text.deleteWordBack" | "text.deleteWordForward");
    if !deletes {
        return None;
    }
    if a != b {
        return made(a, b);
    }
    // At a paragraph's edge, beside an empty one.
    let empty = |p: &Pos| d.para_at(p).is_some_and(|p| p.text.is_empty() && p.section.is_none());
    match id {
        "text.backspace" | "text.deleteWordBack" if a.off == 0 && a.path.last() > 0 => {
            let before = Pos { off: 0, path: a.path.with_last(a.path.last() - 1), ..a.clone() };
            empty(&before).then(|| made(before, a)).flatten()
        }
        "text.delete" | "text.deleteWordForward" if empty(&a) => {
            let next = Pos { off: 0, path: a.path.with_last(a.path.last() + 1), ..a.clone() };
            d.para_at(&next).is_some().then(|| made(a, next)).flatten()
        }
        _ => None,
    }
}

/// A paste of whole paragraphs into the paragraph the caret is in.
struct Paste {
    at: Pos,
    text: String,
    look: Look,
    first: Option<(String, Look)>,
}

fn paste(s: &Session, id: &str, params: &Value) -> Option<Paste> {
    if id != "edit.paste" {
        return None;
    }
    let (at, end) = s.sel.ordered();
    // The app's own clipboard, unless another program's text is given.
    let own = s.clipboard.as_ref().filter(|_| params.get("html").is_none() && params["text"].as_str().is_none_or(|t| t.replace('\r', "") == s.clipboard_text.replace('\r', "")));
    let first = own.filter(|f| at.off == 0 && f.blocks.len() > 1).and_then(|f| match f.blocks.first() {
        Some(Block::Para(p)) => Some((p.text.clone(), (p.props.clone(), p.mark.clone()))),
        _ => None,
    });
    Some(Paste { text: rest(&s.doc, &end)?, look: look(&s.doc, &end)?, at, first })
}

fn put(s: &mut Session, at: &Pos, l: Look) {
    if look(&s.doc, at).is_some_and(|o| o == l) {
        return;
    }
    if let Ok(p) = s.doc.para_mut(at.story, &at.path) {
        // Marks of tracked changes are not looks.
        let (ins, del) = (p.mark.ins, p.mark.del);
        (p.props, p.mark) = l;
        (p.mark.ins, p.mark.del) = (ins, del);
        p.touch();
    }
}

/// Runs a command; paragraphs keep the look of their own mark.
pub fn run(s: &mut Session, id: &str, params: &Value) -> Result<Value, wordcraft_engine::CmdError> {
    let (j, p) = (join(s, id), paste(s, id, params));
    let v = s.run(id, params)?;
    if let Some(j) = j {
        if s.doc.para_at(&j.at).is_some_and(|p| p.text == j.text) && blocks(&s.doc, &j.at) + j.fewer == j.was {
            put(s, &j.at, j.look);
        }
    }
    if let Some(p) = p {
        let end = s.sel.ordered().1;
        let later = end.story == p.at.story && end.path != p.at.path && end.path.parent() == p.at.path.parent();
        if later && end.off == 0 && rest(&s.doc, &end).as_ref() == Some(&p.text) {
            put(s, &end, p.look);
        }
        if let Some((_, l)) = p.first.filter(|f| later && s.doc.para_at(&p.at).is_some_and(|p| p.text == f.0)) {
            put(s, &p.at, l);
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_word_core::engine;
    use serde_json::json;
    use wordcraft_engine::Selection;

    fn session(md: &str) -> Session {
        let mut s = crate::doc::Doc::new("a", engine::markdown_to_doc(md), Default::default()).s;
        s.sel = Selection::caret(Pos::body(0, 0));
        s
    }

    fn styles(s: &Session) -> Vec<(String, Option<String>)> {
        s.doc.body.iter().filter_map(|b| b.as_para()).map(|p| (p.text.clone(), p.props.style.as_ref().map(|s| s.to_string()))).collect()
    }

    #[test]
    fn what_is_left_keeps_its_own_style() {
        let md = "One.\n\n# Head\n\nTwo.";
        let was = styles(&session(md));
        // Cut the line above the heading, and paste it at the end and before the heading.
        for back in [Pos::body(1, 0), Pos::body(0, 0)] {
            let mut s = session(md);
            s.sel = Selection { anchor: Pos::body(0, 0), focus: Pos::body(1, 0) };
            run(&mut s, "edit.cut", &json!({})).unwrap();
            assert_eq!(styles(&s), was[1..]);
            s.sel = Selection::caret(back.clone());
            run(&mut s, "edit.paste", &json!({})).unwrap();
            let mut want = was[1..].to_vec();
            want.insert(back.path.last(), was[0].clone());
            assert_eq!(styles(&s), want);
            run(&mut s, "edit.undo", &json!({})).unwrap();
            assert_eq!(styles(&s), was[1..]);
            run(&mut s, "edit.redo", &json!({})).unwrap();
            assert_eq!(styles(&s), want);
        }
        // The heading moved after the last line.
        let mut s = session(md);
        s.sel = Selection { anchor: Pos::body(1, 0), focus: Pos::body(2, 0) };
        run(&mut s, "edit.cut", &json!({})).unwrap();
        run(&mut s, "edit.paste", &json!({})).unwrap();
        assert_eq!(styles(&s), was);
    }

    #[test]
    fn an_empty_line_goes_without_a_trace() {
        let mut s = session("One.\n\n# Head");
        s.sel = Selection::caret(Pos::body(0, 4));
        run(&mut s, "text.newParagraph", &json!({})).unwrap();
        let with = s.doc.clone();
        run(&mut s, "text.delete", &json!({})).unwrap();
        assert_eq!(styles(&s)[1].1, styles(&session("One.\n\n# Head"))[1].1);
        s.doc = with;
        s.sel = Selection::caret(Pos::body(2, 0));
        run(&mut s, "text.backspace", &json!({})).unwrap();
        assert_eq!(styles(&s)[1], styles(&session("One.\n\n# Head"))[1]);
    }
}
