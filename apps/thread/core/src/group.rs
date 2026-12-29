//! Things born together are one point, so a level stays short.

use crate::{Moment, Open};
use std::collections::BTreeMap;

/// The most lines a level shows.
pub const LINES: usize = 10;
/// Things farther apart than this are not born together.
const CLOSE: i64 = 45 * 60;

/// How many things of an app make a group.
fn enough(app: &str) -> usize {
    if app == "photos" { 3 } else { 4 }
}

/// `things` (any order) as at most about `lines` points, oldest first.
pub fn gather(mut things: Vec<Moment>, lines: usize) -> Vec<Moment> {
    things.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    let mut out = pass(things, CLOSE, true, None);
    // Still too long: farther apart, then whatever their place, then two are enough.
    for (gap, place, least) in [(2 * CLOSE, true, None), (4 * CLOSE, false, None), (8 * CLOSE, false, Some(3)), (i64::MAX, false, Some(2))] {
        if out.len() <= lines {
            break;
        }
        out = pass(flat(out), gap, place, least);
    }
    out
}

/// What a point holds, as lines of its own: each thing when they are few, else smaller
/// points, tighter in time or simply parts of it.
pub fn open(inside: &[Moment]) -> Vec<Moment> {
    let all = flat(inside.to_vec());
    if all.len() <= LINES + 2 {
        return all;
    }
    // A group of several apps or places first falls apart into them.
    let parts = gather(all.clone(), LINES);
    if parts.len() > 1 {
        return parts;
    }
    for gap in [CLOSE / 3, CLOSE / 9, 60] {
        let parts = pass(all.clone(), gap, true, None);
        if (2..=LINES + 2).contains(&parts.len()) {
            return parts;
        }
    }
    let size = all.len().div_ceil(LINES - 1);
    all.chunks(size).map(|c| if c.len() == 1 { c[0].clone() } else { point(c.to_vec()) }).collect()
}

/// The single things behind the points.
fn flat(points: Vec<Moment>) -> Vec<Moment> {
    let mut v = Vec::new();
    for m in points {
        if m.is_group() { v.extend(m.inside) } else { v.push(m) }
    }
    v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    v
}

/// One pass: runs of the same app (and place), each thing within `gap` of the last.
/// Things of other apps in between do not break a run.
fn pass(things: Vec<Moment>, gap: i64, by_place: bool, least: Option<usize>) -> Vec<Moment> {
    let mut runs: Vec<Vec<Moment>> = Vec::new();
    let mut open: BTreeMap<(String, String), usize> = BTreeMap::new();
    for m in things {
        let key = (m.app.clone(), if by_place { m.place.clone() } else { String::new() });
        match open.get(&key) {
            Some(&i) if runs[i].last().is_some_and(|l| m.at.saturating_sub(l.at) <= gap && l.when == m.when) => runs[i].push(m),
            _ => {
                open.insert(key, runs.len());
                runs.push(vec![m]);
            }
        }
    }
    let mut out = Vec::new();
    for run in runs {
        if run.len() >= least.unwrap_or_else(|| enough(&run[0].app)) { out.push(point(run)) } else { out.extend(run) }
    }
    out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    out
}

/// One point for `run`. Its title is the place most of them share; empty when they
/// share none (the program then says only how many they are).
pub fn point(run: Vec<Moment>) -> Moment {
    let (first, last) = (&run[0], &run[run.len() - 1]);
    let picture = run.iter().rev().find_map(|m| m.picture.clone());
    Moment {
        id: format!("group:{}", first.id),
        app: first.app.clone(),
        title: main_place(&run).unwrap_or_default(),
        at: last.at,
        end: first.at,
        when: last.when,
        open: Open::Inside,
        place: first.place.clone(),
        picture,
        inside: run,
        ..Default::default()
    }
}

/// The place of at least half of them.
fn main_place(run: &[Moment]) -> Option<String> {
    let mut n: BTreeMap<&str, usize> = BTreeMap::new();
    for m in run.iter().filter(|m| !m.place.is_empty()) {
        *n.entry(&m.place).or_default() += 1;
    }
    n.into_iter().max_by_key(|x| x.1).filter(|x| x.1 * 2 >= run.len()).map(|x| x.0.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(app: &str, place: &str, at: i64) -> Moment {
        Moment { id: format!("{app}:{at}:{place}"), app: app.into(), place: place.into(), at, ..Default::default() }
    }

    #[test]
    fn born_together_is_one_point() {
        let mut v: Vec<Moment> = (0..94).map(|i| m("photos", "Site", 1000 + i * 20)).collect();
        v.push(m("notes", "", 1500));
        let g = gather(v, LINES);
        assert_eq!(g.len(), 2);
        assert_eq!(g[1].count(), 94);
        assert_eq!(g[1].title, "Site");
        assert_eq!(g[1].open, Open::Inside);
    }

    #[test]
    fn one_thing_stays_alone() {
        let g = gather(vec![m("notes", "", 1), m("files", "a", 2), m("files", "a", 90_000)], LINES);
        assert_eq!(g.iter().map(Moment::count).collect::<Vec<_>>(), [1, 1, 1]);
    }

    #[test]
    fn opening_goes_down_to_the_things() {
        let v: Vec<Moment> = (0..5000).map(|i| m("photos", "Site", 1000 + i)).collect();
        let (mut now, mut steps) = (point(v), 0);
        while now.is_group() {
            let parts = open(&now.inside);
            assert!((2..=LINES + 2).contains(&parts.len()));
            assert_eq!(parts.iter().map(Moment::count).sum::<usize>(), now.count());
            now = parts[0].clone();
            steps += 1;
        }
        assert!(steps <= 5, "{steps}");
    }

    #[test]
    fn a_level_stays_short_and_loses_nothing() {
        let apps = ["files", "photos", "mail", "notes", "tasks"];
        let v: Vec<Moment> = (0..5000).map(|i| m(apps[i % 5], &format!("p{}", i % 40), i as i64 * 17)).collect();
        let g = gather(v, LINES);
        assert!(g.len() <= LINES, "{}", g.len());
        assert_eq!(g.iter().map(Moment::count).sum::<usize>(), 5000);
    }
}
