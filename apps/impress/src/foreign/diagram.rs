//! Diagrams whose program left no drawing of them (those of Office 2007 have none): their
//! texts in boxes, in one of a few plain arrangements by the name of the layout.

use std::collections::HashMap;

use lite_office::xml::Xml;

use super::letters;

/// A text of the diagram and what hangs below it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// Its `dgm:t` in the part, if it has text at all.
    pub e: Option<usize>,
    pub text: String,
    pub below: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Tree,
    Row,
    Chevrons,
    Column,
    Ring,
    /// Around the first one.
    Hub,
    Grid,
}

/// The arrangement nearest to the layout of this name.
pub fn way(name: &str) -> Way {
    let n = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    let has = |v: &[&str]| v.iter().any(|k| n.contains(k));
    if has(&["orgchart", "hierarchy"]) {
        Way::Tree
    } else if has(&["radial"]) {
        Way::Hub
    } else if has(&["cycle"]) {
        Way::Ring
    } else if has(&["chevron"]) {
        Way::Chevrons
    } else if n.starts_with('v') || has(&["vertical", "increasing", "pyramid", "funnel"]) {
        Way::Column
    } else if n.starts_with('h') || has(&["process", "arrow", "venn", "timeline"]) {
        Way::Row
    } else {
        Way::Grid
    }
}

/// The texts of the data part `x`, and the outermost ones.
pub fn nodes(x: &Xml) -> (Vec<Node>, Vec<usize>) {
    let (mut all, mut ids, mut docs) = (Vec::new(), HashMap::new(), Vec::new());
    for p in x.child(0, "dgm:ptLst").into_iter().flat_map(|l| x.children(l)).filter(|p| x.name(*p) == "dgm:pt") {
        let Some(id) = x.attr(p, "modelId") else { continue };
        match x.attr(p, "type").as_deref() {
            None | Some("node" | "asst") => {
                let e = x.child(p, "dgm:t");
                ids.insert(id.into_owned(), all.len());
                all.push(Node { e, text: e.map(|e| letters(x, e)).unwrap_or_default(), below: Vec::new() });
            }
            Some("doc") => docs.push(id.into_owned()),
            _ => {}
        }
    }
    let mut links: Vec<(f64, usize)> = x
        .child(0, "dgm:cxnLst")
        .into_iter()
        .flat_map(|l| x.children(l))
        .filter(|c| x.name(*c) == "dgm:cxn" && x.attr(*c, "type").is_none_or(|t| t == "parOf"))
        .map(|c| (x.attr(c, "srcOrd").and_then(|o| o.parse().ok()).unwrap_or(0.0), c))
        .collect();
    links.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut tops, mut held) = (Vec::new(), vec![false; all.len()]);
    for (_, c) in links {
        let (Some(from), Some(to)) = (x.attr(c, "srcId"), x.attr(c, "destId")) else { continue };
        let Some(&to) = ids.get(&*to) else { continue };
        // Each hangs in one place, and never below itself.
        if held[to] {
            continue;
        }
        if docs.iter().any(|d| *d == *from) {
            tops.push(to);
        } else if let Some(&from) = ids.get(&*from).filter(|f| !under(&all, to, **f)) {
            all[from].below.push(to);
        } else {
            continue;
        }
        held[to] = true;
    }
    (all, tops)
}

/// Whether `what` is `top` or hangs below it.
fn under(all: &[Node], top: usize, what: usize) -> bool {
    let mut rest = vec![top];
    while let Some(i) = rest.pop() {
        if i == what {
            return true;
        }
        rest.extend(&all[i].below);
    }
    false
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// The nodes whose text it shows and how deep each is; none in a line between boxes.
    pub nodes: Vec<(usize, u8)>,
    pub shape: &'static str,
    /// Left, top, width, height.
    pub b: [f64; 4],
}

/// Everything from `i` down, in reading order.
fn whole(all: &[Node], i: usize) -> Vec<(usize, u8)> {
    let (mut out, mut rest) = (Vec::new(), vec![(i, 0u8)]);
    while let Some((i, d)) = rest.pop() {
        out.push((i, d));
        rest.extend(all[i].below.iter().rev().map(|k| (*k, d.saturating_add(1).min(8))));
    }
    out
}

/// Boxes and lines in a room of `w` by `h`.
pub fn arrange(all: &[Node], tops: &[usize], way: Way, w: f64, h: f64) -> Vec<Spot> {
    let n = tops.len() as f64;
    if tops.is_empty() || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let spot = |k: usize, shape: &'static str, b: [f64; 4]| Spot { nodes: whole(all, tops[k]), shape, b };
    match way {
        Way::Tree => tree(all, tops, w, h),
        Way::Row | Way::Chevrons => {
            // Chevrons reach into each other, boxes stand apart.
            let step = w / n;
            let (shape, wide) = if way == Way::Chevrons { ("chevron", step * 1.08) } else { ("roundRect", step * 0.9) };
            let high = if way == Way::Chevrons { h.min(wide * 0.5) } else { h.min(wide * 1.2) };
            let room = if tops.len() > 1 { (w - wide) / (n - 1.0) } else { 0.0 };
            (0..tops.len()).map(|k| spot(k, shape, [room * k as f64, (h - high) / 2.0, wide.min(w), high])).collect()
        }
        Way::Column => (0..tops.len()).map(|k| spot(k, "roundRect", [0.0, h / n * k as f64, w, h / n * 0.9])).collect(),
        Way::Ring | Way::Hub => {
            let (hub, round): (Option<usize>, Vec<usize>) = if way == Way::Hub && !all[tops[0]].below.is_empty() { (Some(tops[0]), all[tops[0]].below.clone()) } else { (None, tops.to_vec()) };
            let k = round.len() as f64;
            let room = w.min(h);
            let alone = round.len() < 2 && hub.is_none();
            let size = if alone { room } else { (room * 0.36).min(room * 1.9 / k).max(room * 0.05) };
            let far = if alone { 0.0 } else { (room - size) / 2.0 };
            let at = |i: f64| (std::f64::consts::TAU * i / k - std::f64::consts::FRAC_PI_2).sin_cos();
            let mut out: Vec<Spot> = round.iter().enumerate().map(|(i, t)| {
                let (sn, cs) = at(i as f64);
                Spot { nodes: whole(all, *t), shape: "ellipse", b: [w / 2.0 + cs * far - size / 2.0, h / 2.0 + sn * far - size / 2.0, size, size] }
            }).collect();
            if let Some(t) = hub {
                let size = (2.0 * far - size).max(size * 0.5) * 0.9;
                out.insert(0, Spot { nodes: vec![(t, 0)], shape: "ellipse", b: [(w - size) / 2.0, (h - size) / 2.0, size, size] });
            }
            out
        }
        Way::Grid => {
            // As many columns as make the boxes largest; they are 5 by 3.
            let size = |c: usize| (w / c as f64 * 0.9).min(h / tops.len().div_ceil(c) as f64 * 0.9 / 0.6);
            let cols = (1..=tops.len()).max_by(|a, b| size(*a).total_cmp(&size(*b)).then(b.cmp(a))).unwrap_or(1);
            let wide = size(cols);
            let (dx, dy) = (wide / 0.9, wide * 0.6 / 0.9);
            let rows = tops.len().div_ceil(cols);
            let top = (h - dy * rows as f64) / 2.0;
            (0..tops.len()).map(|k| {
                let row = k / cols;
                let here = if row + 1 == rows { tops.len() - row * cols } else { cols };
                let left = (w - dx * here as f64) / 2.0;
                spot(k, "rect", [left + dx * (k % cols) as f64 + (dx - wide) / 2.0, top + dy * row as f64 + (dy - wide * 0.6) / 2.0, wide, wide * 0.6])
            }).collect()
        }
    }
}

/// Each one centered over what hangs below it.
fn tree(all: &[Node], tops: &[usize], w: f64, h: f64) -> Vec<Spot> {
    // Children come after their parent: seen from the end, leaves come first.
    let order: Vec<(usize, u8)> = tops.iter().flat_map(|t| whole(all, *t)).collect();
    let deep = f64::from(order.iter().map(|o| o.1).max().unwrap_or(0)) + 1.0;
    let mut wide = vec![0.0f64; all.len()];
    for (i, _) in order.iter().rev() {
        wide[*i] = all[*i].below.iter().map(|k| wide[*k]).sum::<f64>().max(1.0);
    }
    let cell = w / tops.iter().map(|t| wide[*t]).sum::<f64>();
    // Between two rows half the height of one.
    let row = h / (deep * 1.5 - 0.5);
    let bw = (cell * 0.88).min(row * 2.2);
    let bh = row.min(bw * 0.7);
    let thick = (bh * 0.03).max(0.5);
    let y = |d: u8| (row * 1.5 * f64::from(d)) + (row - bh) / 2.0;
    let mut left = vec![0.0; all.len()];
    let mut x = 0.0;
    for t in tops {
        left[*t] = x;
        x += wide[*t] * cell;
    }
    let (mut boxes, mut lines) = (Vec::new(), Vec::new());
    for (i, d) in &order {
        let middle = |i: usize, left: &[f64]| left[i] + wide[i] * cell / 2.0;
        let mut x = left[*i];
        for k in &all[*i].below {
            left[*k] = x;
            x += wide[*k] * cell;
        }
        let m = middle(*i, &left);
        boxes.push(Spot { nodes: vec![(*i, 0)], shape: "rect", b: [m - bw / 2.0, y(*d), bw, bh] });
        let below = &all[*i].below;
        let (Some(a), Some(b)) = (below.first(), below.last()) else { continue };
        let (from, to) = (y(*d) + bh, y(d + 1));
        let half = (from + to) / 2.0;
        let mut put = |x: f64, y: f64, w: f64, h: f64| lines.push(Spot { nodes: Vec::new(), shape: "rect", b: [x, y, w, h] });
        put(m - thick / 2.0, from, thick, half - from);
        let (a, b) = (middle(*a, &left).min(m), middle(*b, &left).max(m));
        put(a - thick / 2.0, half - thick / 2.0, b - a + thick, thick);
        for k in below {
            put(middle(*k, &left) - thick / 2.0, half, thick, to - half);
        }
    }
    lines.extend(boxes);
    lines
}

/// The largest size, up to `most`, at which each text goes into its room (width, height).
pub fn size(texts: &[(Vec<&str>, f64, f64)], most: f64) -> f64 {
    let fits = |s: f64| {
        texts.iter().all(|(t, w, h)| {
            let per = (w / (s * 0.54)).max(0.01);
            let lines: f64 = t.iter().map(|t| (t.chars().count() as f64 / per * 1.1).ceil().max(1.0)).sum();
            lines * s * 1.25 <= *h && t.iter().flat_map(|t| t.split_whitespace()).all(|t| t.chars().count() as f64 <= per)
        })
    };
    let mut s = most;
    while s > most / 12.0 && !fits(s) {
        s *= 0.94;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &str = "<dgm:dataModel><dgm:ptLst><dgm:pt modelId=\"d\" type=\"doc\"/><dgm:pt modelId=\"1\"><dgm:t><a:p><a:r><a:t>Top &amp; all</a:t></a:r></a:p></dgm:t></dgm:pt><dgm:pt modelId=\"2\"><dgm:t/></dgm:pt><dgm:pt modelId=\"3\" type=\"asst\"/><dgm:pt modelId=\"s\" type=\"sibTrans\"/></dgm:ptLst><dgm:cxnLst><dgm:cxn srcId=\"1\" destId=\"3\" srcOrd=\"1\"/><dgm:cxn srcId=\"1\" destId=\"2\" srcOrd=\"0\"/><dgm:cxn srcId=\"d\" destId=\"1\" srcOrd=\"0\"/><dgm:cxn srcId=\"3\" destId=\"1\" srcOrd=\"0\"/><dgm:cxn type=\"presOf\" srcId=\"1\" destId=\"2\"/></dgm:cxnLst></dgm:dataModel>";

    #[test]
    fn the_texts_and_how_they_hang() {
        let x = Xml::parse(DATA).unwrap();
        let (all, tops) = nodes(&x);
        assert_eq!((all.len(), tops.as_slice(), all[0].text.as_str(), all[0].below.as_slice()), (3, &[0][..], "Top & all", &[1, 2][..]));
        assert!(all[2].below.is_empty(), "a circle");
    }

    #[test]
    fn everything_stays_inside_and_apart() {
        let many = |n: usize| (0..n).map(|_| Node::default()).collect::<Vec<_>>();
        let mut deep = many(7);
        (deep[0].below, deep[1].below, deep[2].below) = (vec![1, 2], vec![3, 4, 5], vec![6]);
        for w in [Way::Tree, Way::Row, Way::Chevrons, Way::Column, Way::Ring, Way::Hub, Way::Grid] {
            for (all, tops) in [(many(1), vec![0]), (many(5), (0..5).collect()), (deep.clone(), vec![0])] {
                let v = arrange(&all, &tops, w, 300.0, 200.0);
                let said: std::collections::BTreeSet<usize> = v.iter().flat_map(|s| s.nodes.iter().map(|n| n.0)).collect();
                assert_eq!(said.len(), all.len(), "{w:?}");
                for s in &v {
                    assert!(s.b[2] > 0.0 && s.b[3] > 0.0 && s.b[0] > -0.1 && s.b[1] > -0.1 && s.b[0] + s.b[2] < 300.1 && s.b[1] + s.b[3] < 200.1, "{w:?} {:?}", s.b);
                }
                let boxes: Vec<&Spot> = v.iter().filter(|s| !s.nodes.is_empty() && !matches!(s.shape, "ellipse" | "chevron")).collect();
                for (i, a) in boxes.iter().enumerate() {
                    for b in &boxes[i + 1..] {
                        assert!(a.b[0] + a.b[2] <= b.b[0] + 0.1 || b.b[0] + b.b[2] <= a.b[0] + 0.1 || a.b[1] + a.b[3] <= b.b[1] + 0.1 || b.b[1] + b.b[3] <= a.b[1] + 0.1, "{w:?}");
                    }
                }
            }
        }
        assert!(arrange(&[], &[], Way::Tree, 1.0, 1.0).is_empty());
    }

    #[test]
    fn names_and_sizes() {
        for (n, w) in [("urn:microsoft.com/office/officeart/2005/8/layout/orgChart1", Way::Tree), ("x/HorizontalMultiLevelHierarchy", Way::Tree), ("x/radial3", Way::Hub), ("x/cycle2", Way::Ring), ("x/vProcess5", Way::Column), ("x/hList1", Way::Row), ("x/chevron1", Way::Chevrons), ("x/default", Way::Grid), ("", Way::Grid)] {
            assert_eq!(way(n), w, "{n}");
        }
        assert_eq!(size(&[(vec!["a"], 100.0, 100.0)], 20.0), 20.0);
        assert!(size(&[(vec!["a longer text in a small room"], 30.0, 20.0)], 20.0) < 6.0);
    }
}
