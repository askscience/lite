//! Which track goes where: buses that gather tracks, sends to them, and the
//! order the strips run in so that each one has all its input when its turn
//! comes. Live playback and the export work it out the same way.

use crate::engine::{Arrangement, ArrangementTrack, BUS};
use crate::mods::{EAR, MAX_MODS};

/// A send, with its bus as a place in the list of tracks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct To {
    pub bus: usize,
    pub level: f64,
    pub pre: bool,
}

/// Where one track goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Way {
    /// The bus it goes into; `None`: the mix.
    pub out: Option<usize>,
    pub to: Vec<To>,
    /// The tracks whose effects listen to this one.
    pub heard: Vec<usize>,
    /// The effects and followers ([`EAR`]) of this one that listen: their
    /// place, and to which track.
    pub hears: Vec<(usize, usize)>,
}

impl Way {
    /// The tracks that need this one done before them.
    fn next(&self) -> impl Iterator<Item = usize> + '_ {
        self.out.iter().copied().chain(self.to.iter().map(|t| t.bus)).chain(self.heard.iter().copied())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Routes {
    pub ways: Vec<Way>,
    /// The tracks, each after all that feed it; in the project's own order
    /// when nothing is routed, so such a project sums as it always did.
    pub order: Vec<usize>,
}

fn bus(a: &Arrangement, id: &str) -> Option<usize> {
    a.tracks.iter().position(|t| t.id == id && t.kind == BUS)
}

/// Whether `from` reaches `to` through what `ways` has so far.
fn reaches(ways: &[Way], from: usize, to: usize) -> bool {
    let mut seen = vec![false; ways.len()];
    let mut next = vec![from];
    while let Some(i) = next.pop() {
        if i == to {
            return true;
        }
        if !std::mem::replace(&mut seen[i], true) {
            next.extend(ways[i].next());
        }
    }
    false
}

/// What is in place `slot` of strip `i` listens to `from`, unless that closes
/// a circle.
fn hear(ways: &mut [Way], i: usize, slot: usize, from: Option<usize>) {
    if let Some(from) = from.filter(|from| !reaches(ways, i, *from)) {
        ways[from].heard.push(i);
        ways[i].hears.push((slot, from));
    }
}

impl Routes {
    /// A way that would close a circle, or whose bus is gone, is left out:
    /// that track goes to the mix.
    pub fn of(a: &Arrangement) -> Routes {
        let n = a.tracks.len();
        let mut ways = vec![Way::default(); n];
        for (i, t) in a.tracks.iter().enumerate() {
            if let Some(b) = t.out.as_deref().and_then(|id| bus(a, id)).filter(|b| !reaches(&ways, *b, i)) {
                ways[i].out = Some(b);
            }
        }
        for (i, t) in a.tracks.iter().enumerate() {
            for s in &t.to {
                if let Some(b) = bus(a, &s.bus).filter(|b| !reaches(&ways, *b, i)) {
                    ways[i].to.push(To { bus: b, level: s.level, pre: s.pre });
                }
            }
        }
        for (i, t) in a.tracks.iter().enumerate() {
            for (slot, e) in t.fx.iter().enumerate().filter(|(_, e)| crate::fx::listens(&e.kind)) {
                let from = e.side.as_deref().and_then(|id| a.tracks.iter().position(|t| t.id == id));
                hear(&mut ways, i, slot, from);
            }
            for (nth, m) in t.mods.iter().enumerate().take(MAX_MODS).filter(|(_, m)| m.follows()) {
                let from = m.side.as_deref().and_then(|id| a.tracks.iter().position(|t| t.id == id));
                hear(&mut ways, i, EAR + nth, from);
            }
        }
        let mut waits = vec![0usize; n];
        for w in &ways {
            w.next().for_each(|b| waits[b] += 1);
        }
        let mut order = Vec::with_capacity(n);
        let mut done = vec![false; n];
        while let Some(i) = (0..n).find(|i| !done[*i] && waits[*i] == 0) {
            done[i] = true;
            order.push(i);
            ways[i].next().for_each(|b| waits[b] -= 1);
        }
        Routes { ways, order }
    }

    /// Whether everything goes straight to the mix, and nothing listens.
    pub fn is_plain(&self) -> bool {
        self.ways.iter().all(|w| *w == Way::default())
    }

    /// The same ways, whatever their levels.
    pub fn is_like(&self, o: &Routes) -> bool {
        let same = |a: &Way, b: &Way| a.out == b.out && a.hears == b.hears && a.to.len() == b.to.len() && a.to.iter().zip(&b.to).all(|(a, b)| (a.bus, a.pre) == (b.bus, b.pre));
        self.order == o.order && self.ways.len() == o.ways.len() && self.ways.iter().zip(&o.ways).all(|(a, b)| same(a, b))
    }

    /// The tracks heard, with mutes and solos. A bus that is soloed opens what
    /// goes into it; a track that is soloed opens the buses after it.
    pub fn open(&self, a: &Arrangement) -> Vec<bool> {
        let t = &a.tracks;
        if !t.iter().any(|t| t.solo) {
            return t.iter().map(|t| !t.mute).collect();
        }
        let mut on: Vec<bool> = t.iter().map(|t| t.solo).collect();
        // Up: from the last strip back to the first, what goes into a soloed one.
        for i in self.order.iter().rev() {
            on[*i] |= self.ways[*i].out.is_some_and(|b| on[b]);
        }
        // Down: the buses a heard track needs to come out.
        for i in &self.order {
            if on[*i] {
                self.ways[*i].out.iter().copied().chain(self.ways[*i].to.iter().map(|t| t.bus)).for_each(|b| on[b] = true);
            }
        }
        on.iter().zip(t).map(|(on, t)| *on && !t.mute).collect()
    }
}

/// Whether track `from` may go into `to`: a bus, and no circle.
pub fn may(a: &Arrangement, from: usize, to: usize) -> bool {
    a.tracks.get(to).is_some_and(|t| t.kind == BUS) && !reaches(&Routes::of(a).ways, to, from)
}

/// Whether an effect of track `at` may listen to track `from`: no circle.
pub fn may_hear(a: &Arrangement, at: usize, from: usize) -> bool {
    from < a.tracks.len() && !reaches(&Routes::of(a).ways, at, from)
}

/// Takes a removed track out of every one that went into it or listened to it.
pub fn forget(tracks: &mut [ArrangementTrack], id: &str) {
    for t in tracks {
        t.fx.iter_mut().filter(|e| e.side.as_deref() == Some(id)).for_each(|e| e.side = None);
        t.mods.iter_mut().filter(|m| m.side.as_deref() == Some(id)).for_each(|m| m.side = None);
        let send = format!("to.{id}");
        t.automation.lanes.retain(|l| l.param != send);
        t.mods.iter_mut().for_each(|m| m.to.retain(|x| x.param != send));
        if t.out.as_deref() == Some(id) {
            t.out = None;
        }
        t.to.retain(|s| s.bus != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::BusSend;

    /// Tracks by name: `(id, kind, out, sends)`.
    fn song(list: &[(&str, &str, &str, &[&str])]) -> Arrangement {
        let tracks = list
            .iter()
            .map(|(id, kind, out, to)| ArrangementTrack {
                id: (*id).into(),
                kind: (*kind).into(),
                out: (!out.is_empty()).then(|| (*out).into()),
                to: to.iter().map(|b| BusSend { bus: (*b).into(), level: 0.5, pre: false }).collect(),
                ..ArrangementTrack::default()
            })
            .collect();
        Arrangement { tracks, ..Arrangement::default() }
    }

    #[test]
    fn strips_run_after_what_feeds_them() {
        let plain = Routes::of(&song(&[("a", "instrument", "", &[]), ("b", "bus", "", &[]), ("c", "audio", "", &[])]));
        assert!(plain.is_plain() && plain.order == [0, 1, 2], "nothing routed: the project's own order");
        let r = Routes::of(&song(&[("drums", "bus", "all", &[]), ("all", "bus", "", &[]), ("kick", "instrument", "drums", &["echo"]), ("echo", "bus", "all", &[])]));
        assert_eq!(r.order, [2, 0, 3, 1]);
        assert_eq!((r.ways[2].out, r.ways[2].to[0].bus), (Some(0), 3));
    }

    #[test]
    fn a_circle_or_a_lost_bus_goes_to_the_mix() {
        let a = song(&[("x", "bus", "y", &[]), ("y", "bus", "x", &["y"]), ("k", "instrument", "gone", &["k", "gone"])]);
        let r = Routes::of(&a);
        assert_eq!(r.order.len(), 3, "every strip runs");
        assert_eq!((r.ways[0].out, r.ways[1].out), (Some(1), None));
        assert!(r.ways[1].to.is_empty() && r.ways[2] == Way::default());
        assert!(!may(&a, 1, 0) && !may(&a, 1, 1) && !may(&a, 0, 2) && may(&a, 2, 0));
    }

    #[test]
    fn an_effect_waits_for_what_it_listens_to() {
        let mut a = song(&[("bass", "instrument", "", &[]), ("kick", "instrument", "drums", &[]), ("drums", "bus", "", &[])]);
        let ear = |id: &str| crate::engine::EffectConfig { kind: "compressor".into(), side: Some(id.into()), ..Default::default() };
        a.tracks[0].fx = vec![crate::engine::EffectConfig::default(), ear("kick")];
        let r = Routes::of(&a);
        assert_eq!((r.order.as_slice(), r.ways[0].hears.as_slice(), r.ways[1].heard.as_slice()), (&[1, 0, 2][..], &[(1, 1)][..], &[0][..]));
        assert!(!r.is_plain());
        assert!(!may_hear(&a, 1, 0) && !may_hear(&a, 0, 0) && !may_hear(&a, 1, 2) && may_hear(&a, 0, 2));
        // The kick cannot listen to the group it goes into.
        a.tracks[1].fx = vec![ear("drums")];
        assert!(Routes::of(&a).ways[1].hears.is_empty());
        forget(&mut a.tracks, "kick");
        assert!(a.tracks[0].fx[1].side.is_none() && Routes::of(&a).ways[0].hears.is_empty());
    }

    #[test]
    fn solo_opens_the_way_there_and_back() {
        let mut a = song(&[("drums", "bus", "", &[]), ("kick", "instrument", "drums", &[]), ("hat", "instrument", "drums", &[]), ("bass", "instrument", "", &[])]);
        let open = |a: &Arrangement| Routes::of(a).open(a);
        assert_eq!(open(&a), [true; 4]);
        a.tracks[0].solo = true;
        assert_eq!(open(&a), [true, true, true, false]);
        (a.tracks[0].solo, a.tracks[1].solo) = (false, true);
        assert_eq!(open(&a), [true, true, false, false]);
        a.tracks[0].mute = true;
        assert_eq!(open(&a), [false, true, false, false], "a muted bus is silent all the same");
    }
}
