//! What changed between two versions of the same thing.

use std::sync::Arc;

use wordcraft_doc::para::{InlineObject, Paragraph, OBJ};
use wordcraft_doc::props::CharProps;
use wordcraft_doc::{Block, Blocks};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    /// Old and new index: the same, or a pair where one became the other.
    Same(usize, usize),
    Pair(usize, usize),
    Del(usize),
    Ins(usize),
}

/// Steps the search may take before giving up on small matches.
const EFFORT: usize = 1200;

/// The shortest way from `n` old items to `m` new ones (Myers), only `Same`, `Del`, `Ins`.
pub fn diff(n: usize, m: usize, eq: impl Fn(usize, usize) -> bool) -> Vec<Op> {
    let mut a = 0;
    while a < n && a < m && eq(a, a) {
        a += 1;
    }
    let mut z = 0;
    while z < n - a && z < m - a && eq(n - 1 - z, m - 1 - z) {
        z += 1;
    }
    let mut out: Vec<Op> = (0..a).map(|i| Op::Same(i, i)).collect();
    middle(a, n - z, a, m - z, &eq, &mut out);
    out.extend((0..z).rev().map(|k| Op::Same(n - 1 - k, m - 1 - k)));
    out
}

fn middle(a0: usize, a1: usize, b0: usize, b1: usize, eq: &impl Fn(usize, usize) -> bool, out: &mut Vec<Op>) {
    let (n, m) = ((a1 - a0) as isize, (b1 - b0) as isize);
    let whole = |out: &mut Vec<Op>| {
        out.extend((a0..a1).map(Op::Del));
        out.extend((b0..b1).map(Op::Ins));
    };
    if n == 0 || m == 0 {
        return whole(out);
    }
    let max = ((n + m) as usize).min(EFFORT);
    let mid = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max as isize {
        trace.push(v[(mid - d - 1) as usize..=(mid + d + 1) as usize].to_vec());
        let mut k = -d;
        while k <= d {
            let at = (mid + k) as usize;
            let mut x = if k == -d || (k != d && v[at - 1] < v[at + 1]) { v[at + 1] } else { v[at - 1] + 1 };
            let mut y = x - k;
            while x < n && y < m && x >= 0 && y >= 0 && eq(a0 + x as usize, b0 + y as usize) {
                x += 1;
                y += 1;
            }
            v[at] = x;
            if x >= n && y >= m {
                // Back along the way taken.
                let mut back = Vec::new();
                let (mut x, mut y) = (n, m);
                for d in (0..=d).rev() {
                    let t = &trace[d as usize];
                    let get = |k: isize| t[(k + d + 1) as usize];
                    let k = x - y;
                    let pk = if k == -d || (k != d && get(k - 1) < get(k + 1)) { k + 1 } else { k - 1 };
                    let (px, py) = if d == 0 { (0, 0) } else { (get(pk), get(pk) - pk) };
                    while x > px && y > py {
                        x -= 1;
                        y -= 1;
                        back.push(Op::Same(a0 + x as usize, b0 + y as usize));
                    }
                    if d > 0 {
                        if x == px {
                            y -= 1;
                            back.push(Op::Ins(b0 + y as usize));
                        } else {
                            x -= 1;
                            back.push(Op::Del(a0 + x as usize));
                        }
                    }
                }
                out.extend(back.into_iter().rev());
                return;
            }
            k += 2;
        }
    }
    whole(out);
}

/// One letter, or object, of a paragraph.
pub struct Unit<'a> {
    pub off: usize,
    pub ch: char,
    pub obj: Option<&'a InlineObject>,
    pub props: &'a CharProps,
}

pub fn units(p: &Paragraph) -> Vec<Unit<'_>> {
    let mut objects = p.objects.iter();
    let mut runs = p.run_ranges().peekable();
    let empty: &CharProps = &p.mark;
    p.text
        .char_indices()
        .map(|(off, ch)| {
            while runs.peek().is_some_and(|(r, _)| r.end <= off) {
                runs.next();
            }
            Unit { off, ch, obj: if ch == OBJ { objects.next() } else { None }, props: runs.peek().map_or(empty, |r| r.1) }
        })
        .collect()
}

pub fn same_letter(a: &Unit, b: &Unit) -> bool {
    a.ch == b.ch && a.obj == b.obj && a.props.del.is_some() == b.props.del.is_some()
}

/// Where `q` holds the letters of a paragraph `g` that went into `p`: the place in the
/// text they start at (`true`, behind the letters of `p`) or end at (`false`, before).
pub fn joined(p: &Paragraph, g: &Paragraph, q: &Paragraph) -> Option<(usize, bool)> {
    let (a, c, b) = (units(p), units(g), units(q));
    let same = |x: &Unit, y: &Unit| same_letter(x, y) && x.props == y.props;
    let front = |a: &[Unit]| a.iter().zip(&b).take_while(|(x, y)| same(x, y)).count();
    let back = |a: &[Unit]| a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| same(x, y)).count();
    let (pf, pb) = (front(&a), back(&a));
    if pf + pb >= b.len() {
        return None;
    }
    let (after, before) = (back(&c).min(b.len() - pf), front(&c).min(b.len() - pb));
    let off = |k: usize| b.get(k).map_or(q.text.len(), |u| u.off);
    if after == 0 && before == 0 {
        None
    } else if after >= before {
        Some((off(b.len() - after), true))
    } else {
        Some((off(before), false))
    }
}

pub fn same_block(a: &Arc<Block>, b: &Arc<Block>) -> bool {
    Arc::ptr_eq(a, b) || a == b
}

/// How alike two blocks are, 0 to 1.
pub fn alike(a: &Block, b: &Block) -> f32 {
    match (a, b) {
        (Block::Para(a), Block::Para(b)) => para_alike(a, b),
        (Block::Table(a), Block::Table(b)) => {
            let first = |t: &wordcraft_doc::table::Table| t.rows.first().cloned();
            if a.rows.iter().any(|r| b.rows.contains(r)) {
                0.9
            } else if first(a).map(|r| r.cells.len()) == first(b).map(|r| r.cells.len()) || a.rows.len() == b.rows.len() {
                0.5
            } else {
                0.2
            }
        }
        _ => 0.0,
    }
}

pub fn para_alike(a: &Paragraph, b: &Paragraph) -> f32 {
    if a.text.is_empty() && b.text.is_empty() {
        return if a.props == b.props { 0.6 } else { 0.3 };
    }
    let most = a.text.chars().count().max(b.text.chars().count()) as f32;
    let start = a.text.chars().zip(b.text.chars()).take_while(|(x, y)| x == y).count();
    let end = a.text.chars().rev().zip(b.text.chars().rev()).take_while(|(x, y)| x == y).count();
    // Something for being in the same place: a line typed over is still that line.
    ((start + end) as f32 / most).clamp(0.02, 1.0)
}

/// How the old blocks became the new ones.
pub fn blocks(a: &Blocks, b: &Blocks) -> Vec<Op> {
    pairs(diff(a.len(), b.len(), |i, j| same_block(&a[i], &b[j])), |i, j| alike(&a[i], &b[j]))
}

/// Joins deletions and insertions next to each other into pairs, by likeness.
pub fn pairs(ops: Vec<Op>, like: impl Fn(usize, usize) -> f32) -> Vec<Op> {
    let mut out = Vec::with_capacity(ops.len());
    let mut i = 0;
    while i < ops.len() {
        if matches!(ops[i], Op::Same(..) | Op::Pair(..)) {
            out.push(ops[i]);
            i += 1;
            continue;
        }
        let (mut del, mut ins) = (Vec::new(), Vec::new());
        while i < ops.len() {
            match ops[i] {
                Op::Del(a) => del.push(a),
                Op::Ins(b) => ins.push(b),
                _ => break,
            }
            i += 1;
        }
        hunk(&del, &ins, &like, &mut out);
    }
    out
}

fn hunk(del: &[usize], ins: &[usize], like: &impl Fn(usize, usize) -> f32, out: &mut Vec<Op>) {
    let (n, m) = (del.len(), ins.len());
    if n * m > 40_000 {
        // Too many to weigh: one after the other.
        for k in 0..n.max(m) {
            match (del.get(k), ins.get(k)) {
                (Some(a), Some(b)) => out.push(Op::Pair(*a, *b)),
                (Some(a), None) => out.push(Op::Del(*a)),
                (None, Some(b)) => out.push(Op::Ins(*b)),
                _ => {}
            }
        }
        return;
    }
    // The pairing with the most likeness that keeps the order.
    let at = |i: usize, j: usize| i * (m + 1) + j;
    let mut best = vec![0.0f32; (n + 1) * (m + 1)];
    let mut w = vec![0.0f32; n * m];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            // A pair is worth a little even with nothing in common: its place is kept.
            let l = like(del[i], ins[j]);
            w[i * m + j] = if l > 0.0 { l + 0.05 } else { 0.0 };
            best[at(i, j)] = (w[i * m + j] + best[at(i + 1, j + 1)]).max(best[at(i + 1, j)]).max(best[at(i, j + 1)]);
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && w[i * m + j] > 0.0 && best[at(i, j)] <= w[i * m + j] + best[at(i + 1, j + 1)] {
            out.push(Op::Pair(del[i], ins[j]));
            i += 1;
            j += 1;
        } else if i < n && (j == m || best[at(i, j)] <= best[at(i + 1, j)]) {
            out.push(Op::Del(del[i]));
            i += 1;
        } else {
            out.push(Op::Ins(ins[j]));
            j += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(a: &str, b: &str) -> (Vec<Op>, usize) {
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let ops = diff(a.len(), b.len(), |i, j| a[i] == b[j]);
        // Replayed, the steps give the new text from the old.
        let (mut old, mut new) = (0, String::new());
        for o in &ops {
            match *o {
                Op::Same(i, j) => {
                    assert_eq!((i, a[i]), (old, b[j]));
                    old += 1;
                    new.push(a[i]);
                }
                Op::Del(i) => {
                    assert_eq!(i, old);
                    old += 1;
                }
                Op::Ins(j) => new.push(b[j]),
                Op::Pair(..) => unreachable!(),
            }
        }
        assert_eq!((old, new), (a.len(), b.iter().collect::<String>()));
        let kept = ops.iter().filter(|o| matches!(o, Op::Same(..))).count();
        (ops, kept)
    }

    #[test]
    fn shortest_ways() {
        assert_eq!(run("", "").0, []);
        assert_eq!(run("abc", "abc").1, 3);
        assert_eq!(run("abcabba", "cbabac").1, 4);
        assert_eq!(run("the cat sat", "the big cat sits").1, 10);
        assert_eq!(run("a", "").1 + run("", "b").1 + run("x", "y").1, 0);
        run(&"ab".repeat(900), &"ba".repeat(1000));
    }

    #[test]
    fn a_split_pairs_with_its_longer_part() {
        let ops = vec![Op::Same(0, 0), Op::Del(1), Op::Ins(1), Op::Ins(2), Op::Same(2, 3)];
        let p = pairs(ops, |_, j| if j == 2 { 0.7 } else { 0.3 });
        assert_eq!(p, [Op::Same(0, 0), Op::Ins(1), Op::Pair(1, 2), Op::Same(2, 3)]);
    }
}
