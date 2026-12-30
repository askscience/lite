//! A board: what the assistant builds for a request, a title and a few widgets. It is
//! written as a short JSON (`{"title": "...", "show": [{"todo": [...], "title": "..."}]}`)
//! that says what to show and never how: sizes, places and colours are decided here.

use serde_json::{json, Map, Value};

/// At most this many widgets; the grid has no room for more.
pub const MOST: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Map,
    Image,
    Days,
    Steps,
    Todo,
    Note,
    Chart,
    Event,
    People,
    Money,
    Weather,
    Photos,
    Timer,
    Music,
}

pub const KINDS: [(Kind, &str); 14] = [
    (Kind::Map, "map"),
    (Kind::Image, "image"),
    (Kind::Days, "days"),
    (Kind::Steps, "steps"),
    (Kind::Todo, "todo"),
    (Kind::Note, "note"),
    (Kind::Chart, "chart"),
    (Kind::Event, "event"),
    (Kind::People, "people"),
    (Kind::Money, "money"),
    (Kind::Weather, "weather"),
    (Kind::Photos, "photos"),
    (Kind::Timer, "timer"),
    (Kind::Music, "music"),
];

impl Kind {
    pub fn name(self) -> &'static str {
        KINDS.iter().find(|k| k.0 == self).map_or("", |k| k.1)
    }

    /// Columns and rows it likes.
    pub fn size(self) -> (usize, usize) {
        match self {
            Kind::Map | Kind::Image => (2, 2),
            Kind::Days | Kind::Steps => (1, 3),
            Kind::Todo | Kind::Note => (1, 2),
            Kind::Chart => (2, 1),
            _ => (1, 1),
        }
    }

    /// Its colour, 0xrrggbb.
    pub fn hue(self) -> u32 {
        match self {
            Kind::Map => 0x4fd1b5,
            Kind::Image => 0xff9d6e,
            Kind::Days | Kind::Steps => 0xffbe55,
            Kind::Todo => 0xff86ad,
            Kind::Note => 0xffd766,
            Kind::Chart => 0xab9aff,
            Kind::Event => 0x83b1ff,
            Kind::People => 0xcfa6ff,
            Kind::Money => 0x74e0a1,
            Kind::Weather => 0x7ccbff,
            Kind::Photos => 0x45b9cf,
            Kind::Timer => 0xff8a6e,
            Kind::Music => 0xa8e063,
        }
    }
}

/// A place on a map; `day` ties it to one of the days (from 0).
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub day: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Map(Vec<Spot>),
    /// A picture's file.
    Image(String),
    Days(Vec<(String, String)>),
    Steps(Vec<(String, String)>),
    /// Things to tick that live on the board.
    Todo(Vec<String>),
    /// A list of Tasks, by its name.
    List(String),
    Note(String),
    Chart(Vec<(String, f64)>, String),
    Event(String, String),
    People(Vec<(String, String)>),
    Money(Vec<(String, f64)>, String),
    Weather(String),
    Photos(String),
    /// Minutes.
    Timer(f64),
    Music(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    pub kind: Kind,
    pub title: String,
    pub what: What,
    /// The site its facts come from, or a word that says they are an estimate.
    pub from: String,
    /// As it was written.
    pub json: Value,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub title: String,
    pub show: Vec<Widget>,
}

/// How each kind is written, for the assistant.
pub const FORMAT: &str = r#"{"map": [["Name", latitude, longitude, day]]} places; with a day (1, 2...) those of the same day are joined by the real way along the roads, in this order: use day 1 for a route or a walk, no day for places on their own
{"days": [["Friday 12", "what happens"]]} up to 5 days
{"steps": [["18:30", "what to do"]]} up to 6, in order
{"todo": ["Passport", "Tickets"]} things to tick, up to 7; or {"todo": "Shopping"} for a list of the Tasks app by its name
{"note": "a few sentences"}
{"chart": [["Mon", 10]], "unit": "minutes"} up to 12 bars
{"event": ["20:00", "Saturday, at home"]} the big words first
{"people": ["Marta", ["Leo", "vegetarian"]]}
{"money": [["Flight", 180], ["Hotel", 210]], "unit": "€"} the total is added up by itself
{"weather": "Valencia"} the forecast of a town
{"photos": "Valencia"} the user's own photos found by these words
{"image": "/path/of/a/picture"}
{"timer": 25} minutes
{"music": "Song, Artist"} something to play"#;

fn text(v: &Value) -> Option<String> {
    let s = match v {
        Value::String(s) => s.split_whitespace().collect::<Vec<_>>().join(" "),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!s.is_empty()).then(|| s.chars().take(600).collect())
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().replace(',', ".").parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

fn list(kind: Kind, v: &Value, most: usize) -> Result<&[Value], String> {
    let l = v.as_array().filter(|l| !l.is_empty()).ok_or_else(|| format!("\"{}\" wants a list", kind.name()))?;
    if l.len() > most {
        return Err(format!("\"{}\" holds {most} at most", kind.name()));
    }
    Ok(l)
}

/// `[["a", "b"], "c"]`.
fn pairs(kind: Kind, v: &Value, most: usize) -> Result<Vec<(String, String)>, String> {
    list(kind, v, most)?
        .iter()
        .map(|x| match x {
            Value::Array(l) => l.first().and_then(text).map(|a| (a, l.get(1).and_then(text).unwrap_or_default())),
            _ => text(x).map(|a| (a, String::new())),
        })
        .collect::<Option<_>>()
        .ok_or_else(|| format!("\"{}\" wants pairs of words: [[\"...\", \"...\"]]", kind.name()))
}

fn amounts(kind: Kind, v: &Value, most: usize) -> Result<Vec<(String, f64)>, String> {
    list(kind, v, most)?
        .iter()
        .map(|x| Some((text(x.get(0)?)?, number(x.get(1)?).filter(|n| *n >= 0.0)?)))
        .collect::<Option<_>>()
        .ok_or_else(|| format!("\"{}\" wants names with a number: [[\"...\", 10]]", kind.name()))
}

fn what(kind: Kind, v: &Value, unit: String) -> Result<What, String> {
    let words = || text(v).ok_or_else(|| format!("\"{}\" wants a few words", kind.name()));
    Ok(match kind {
        Kind::Map => What::Map(
            list(kind, v, 24)?
                .iter()
                .map(|x| {
                    let (lat, lon) = (number(x.get(1)?)?, number(x.get(2)?)?);
                    let day = x.get(3).and_then(number).filter(|d| *d >= 1.0).map(|d| d as usize - 1);
                    (lat.abs() <= 85.0 && lon.abs() <= 180.0).then_some(())?;
                    Some(Spot { name: text(x.get(0)?)?, lat, lon, day })
                })
                .collect::<Option<_>>()
                .ok_or("\"map\" wants places with latitude and longitude: [[\"Harbour\", 39.45, -0.32]]")?,
        ),
        Kind::Image => What::Image(words()?),
        Kind::Days => What::Days(pairs(kind, v, 5)?),
        Kind::Steps => What::Steps(pairs(kind, v, 6)?),
        Kind::Todo if v.is_string() => What::List(words()?),
        Kind::Todo => What::Todo(list(kind, v, 7)?.iter().map(|x| text(if x.is_array() { &x[0] } else { x })).collect::<Option<_>>().ok_or("\"todo\" wants words: [\"Passport\"]")?),
        Kind::Note => What::Note(words()?),
        Kind::Chart => What::Chart(amounts(kind, v, 12)?, unit),
        Kind::Event => match v {
            Value::Array(l) if !l.is_empty() => {
                let p = l.iter().map(text).collect::<Option<Vec<_>>>().ok_or("\"event\" wants words: [\"20:00\", \"Saturday\"]")?;
                What::Event(p[0].clone(), p[1..].join(", "))
            }
            _ => What::Event(words()?, String::new()),
        },
        Kind::People => What::People(pairs(kind, v, 8)?),
        Kind::Money => What::Money(amounts(kind, v, 8)?, unit),
        Kind::Weather => What::Weather(words()?),
        Kind::Photos => What::Photos(words()?),
        Kind::Timer => What::Timer(number(v).filter(|n| *n > 0.0 && *n <= 600.0).ok_or("\"timer\" wants the minutes, up to 600")?),
        Kind::Music => What::Music(match v {
            Value::Array(l) => l.iter().filter_map(text).collect::<Vec<_>>().join(", "),
            _ => words()?,
        }),
    })
}

impl Widget {
    fn read(v: &Value) -> Result<Widget, String> {
        let o = v.as_object().ok_or("each widget is an object")?;
        let mut found = o.iter().filter_map(|(k, v)| KINDS.iter().find(|x| x.1 == k).map(|x| (x.0, v)));
        let names = || KINDS.map(|k| k.1).join(", ");
        let (kind, val) = found.next().ok_or_else(|| format!("no known widget in {{{}}}: there are {}", o.keys().cloned().collect::<Vec<_>>().join(", "), names()))?;
        if found.next().is_some() {
            return Err("one widget shows one thing: write two".into());
        }
        let own = |k: &str| o.get(k).and_then(text).unwrap_or_default();
        Ok(Widget { kind, title: own("title"), what: what(kind, val, own("unit"))?, from: own("from").chars().take(28).collect(), json: v.clone() })
    }

    /// The same thing under any title.
    fn same(&self, o: &Widget) -> bool {
        self.what == o.what
    }
}

impl Board {
    pub fn read(v: &Value) -> Result<Board, String> {
        let show = v["show"].as_array().filter(|l| !l.is_empty()).ok_or("\"show\" wants a list of widgets")?;
        if show.len() > MOST {
            return Err(format!("{MOST} widgets at most"));
        }
        let show = show.iter().enumerate().map(|(i, w)| Widget::read(w).map_err(|e| format!("widget {}: {e}", i + 1))).collect::<Result<_, _>>()?;
        Ok(Board { title: text(&v["title"]).ok_or("the board wants a \"title\"")?, show })
    }

    pub fn parse(s: &str) -> Option<Board> {
        Board::read(&serde_json::from_str(s).ok()?).ok()
    }

    pub fn json(&self) -> Value {
        json!({ "title": self.title, "show": self.show.iter().map(|w| w.json.clone()).collect::<Vec<_>>() })
    }

    /// Without the widget at `i`; `None` when it was the last one.
    pub fn without(&self, i: usize) -> Option<Board> {
        let mut b = self.clone();
        (b.show.len() > 1 && i < b.show.len()).then(|| b.show.remove(i))?;
        Some(b)
    }

    /// What is new or changed since `was`: how much of a board, and its main colour.
    pub fn changed(&self, was: Option<&Board>) -> (f32, Option<Kind>) {
        let new: Vec<Kind> = self.show.iter().filter(|w| !was.is_some_and(|b| b.show.iter().any(|o| o.kind == w.kind && o.same(w)))).map(|w| w.kind).collect();
        ((new.len() as f32 / 7.0).min(1.0), new.first().copied())
    }

    /// What tells a widget from the others of its board, the same while it changes:
    /// its kind, and which one of that kind it is.
    pub fn names(&self) -> Vec<(Kind, usize)> {
        self.show.iter().enumerate().map(|(i, w)| (w.kind, self.show[..i].iter().filter(|o| o.kind == w.kind).count())).collect()
    }
}

/// Where a widget goes: column, row, columns, rows.
pub type Place = (usize, usize, usize, usize);

/// Places the widgets on a grid: each where it first fits, smaller when it must; then
/// they grow into the holes. Of a few ways (tall lists shorter, then a lower map, the large ones first) the
/// one that cuts least. `None`: no room.
pub fn pack(kinds: &[Kind], cols: usize, rows: usize) -> Vec<Option<Place>> {
    let mut given: Vec<usize> = (0..kinds.len()).collect();
    let mut best = (usize::MAX, Vec::new());
    for large in [false, true] {
        if large {
            given.sort_by_key(|i| std::cmp::Reverse(kinds[*i].size().0 * kinds[*i].size().1));
        }
        for short in 0..3 {
            let out = place(kinds, &given, short, cols, rows);
            let lost = kinds.iter().zip(&out).map(|(k, p)| match p {
                None => 40,
                Some((_, _, w, h)) => match k {
                    Kind::Days | Kind::Steps | Kind::Todo if *h < 2 => 10,
                    _ => usize::from(w * h < k.size().0 * k.size().1),
                },
            });
            let lost = lost.sum();
            if lost < best.0 {
                best = (lost, out);
            }
        }
    }
    best.1
}

fn place(kinds: &[Kind], order: &[usize], short: usize, cols: usize, rows: usize) -> Vec<Option<Place>> {
    let mut grid = vec![vec![usize::MAX; cols]; rows];
    let free = |g: &Vec<Vec<usize>>, x: usize, y: usize, w: usize, h: usize| x + w <= cols && y + h <= rows && (y..y + h).all(|r| (x..x + w).all(|c| g[r][c] == usize::MAX));
    let take = |g: &mut Vec<Vec<usize>>, (x, y, w, h): Place, i: usize| (y..y + h).for_each(|r| g[r][x..x + w].fill(i));
    let mut out: Vec<Option<Place>> = vec![None; kinds.len()];
    for &i in order {
        let (w, h) = kinds[i].size();
        let h = match (short, kinds[i]) {
            (2, Kind::Map | Kind::Image) => 1,
            (1.., _) => h.min(2),
            _ => h,
        };
        out[i] = [(w, h), (1, h.min(2)), (1, 1)].into_iter().find_map(|(w, h)| (0..rows).flat_map(|y| (0..cols).map(move |x| (x, y))).find(|&(x, y)| free(&grid, x, y, w, h)).map(|(x, y)| (x, y, w, h)));
        if let Some(p) = out[i] {
            take(&mut grid, p, i);
        }
    }
    for turn in 0..2 * cols.max(rows) {
        // At the end what is above a hole reaches as low as the others.
        let last = turn >= cols.max(rows);
        let low = out.iter().flatten().map(|p| p.1 + p.3).max().unwrap_or(0);
        for (i, p) in out.iter_mut().enumerate() {
            let Some((x, y, w, h)) = p.as_mut() else { continue };
            let like = kinds[i].size();
            if last {
                if *y + *h >= low || !free(&grid, *x, *y + *h, *w, 1) {
                    continue;
                }
                *h += 1;
            } else if *w * *h + (*w).min(*h) > 2 * like.0 * like.1 {
                continue;
            } else if free(&grid, *x + *w, *y, 1, *h) {
                *w += 1;
            } else if free(&grid, *x, *y + *h, *w, 1) {
                *h += 1;
            } else if *x > 0 && free(&grid, *x - 1, *y, 1, *h) {
                (*x, *w) = (*x - 1, *w + 1);
            } else {
                continue;
            }
            take(&mut grid, (*x, *y, *w, *h), i);
        }
    }
    out
}

/// One point of a thread of boards.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Point {
    pub id: i64,
    /// The first point of its thread.
    pub root: i64,
    pub up: Option<i64>,
    /// The strand it is on.
    pub lane: i64,
    pub chat: String,
    /// The question of the chat it answers.
    pub turn: i64,
    pub name: String,
    /// What the assistant said with it.
    pub said: String,
    /// It is only words: the board is the one before.
    pub words: bool,
    pub board: Board,
    /// What was done on it: ticks and the like.
    pub state: Map<String, Value>,
    pub at: i64,
}

impl Point {
    pub fn below(&self, all: &[Point]) -> (f32, Option<Kind>) {
        if self.words {
            return (0.0, None);
        }
        self.board.changed(self.up.and_then(|u| all.iter().find(|p| p.id == u)).map(|p| &p.board))
    }
}

/// From the first point to `id`.
pub fn path(all: &[Point], id: i64) -> Vec<i64> {
    let mut v = Vec::new();
    let mut at = Some(id);
    while let Some(p) = at.and_then(|i| all.iter().find(|p| p.id == i)).filter(|p| !v.contains(&p.id)) {
        v.push(p.id);
        at = p.up;
    }
    v.reverse();
    v
}

/// The end of the strand `id` is on.
pub fn tip(all: &[Point], id: i64) -> i64 {
    let mut at = id;
    while let Some(n) = all.iter().find(|p| p.up == Some(at) && all.iter().any(|o| o.id == at && o.lane == p.lane) && p.id > at) {
        at = n.id;
    }
    at
}

/// The strand of a new point after `up`: the same one, or a new one when that goes on.
pub fn lane(all: &[Point], up: Option<i64>) -> i64 {
    let Some(p) = up.and_then(|u| all.iter().find(|p| p.id == u)) else { return 0 };
    if all.iter().any(|o| o.up == Some(p.id)) { all.iter().map(|o| o.lane).max().unwrap_or(0) + 1 } else { p.lane }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str) -> Result<Board, String> {
        Board::read(&serde_json::from_str(s).unwrap())
    }

    #[test]
    fn every_kind_reads_as_the_format_says() {
        for line in FORMAT.lines() {
            let v = line[..=line.find('}').unwrap()].replace("latitude, longitude, day", "39.4, -0.3, 1");
            let b = read(&format!("{{\"title\": \"T\", \"show\": [{v}]}}")).unwrap_or_else(|e| panic!("{v}: {e}"));
            assert_eq!(Board::read(&b.json()).unwrap(), b);
        }
        assert_eq!(FORMAT.lines().count(), KINDS.len());
    }

    #[test]
    fn mistakes_are_told() {
        assert!(read(r#"{"title": "T", "show": []}"#).unwrap_err().contains("list of widgets"));
        assert!(read(r#"{"show": [{"note": "a"}]}"#).unwrap_err().contains("title"));
        assert!(read(r#"{"title": "T", "show": [{"table": 1}]}"#).unwrap_err().contains("weather"));
        assert!(read(r#"{"title": "T", "show": [{"note": "a"}, {"money": ["Hotel"]}]}"#).unwrap_err().starts_with("widget 2"));
        assert!(read(r#"{"title": "T", "show": [{"map": [["Far", 120, 0]]}]}"#).is_err());
        assert!(read(r#"{"title": "T", "show": [{"timer": 0}]}"#).is_err());
        assert!(read(r#"{"title": "T", "show": [{"note": "a", "timer": 3}]}"#).is_err());
    }

    #[test]
    fn widgets_fill_the_grid_and_never_overlap() {
        use Kind::*;
        for (cols, rows) in [(4, 3), (2, 6), (3, 4)] {
            for kinds in [vec![Map, Days, Todo, Money, Weather, Photos], vec![Event, Steps, Todo, People, Timer, Music], vec![Chart, Days, Todo, Timer, Music, Note], vec![Note], vec![Timer, Weather], vec![Map; 9], KINDS[..9].iter().map(|k| k.0).collect()] {
                let out = pack(&kinds, cols, rows);
                let mut seen = vec![vec![0; cols]; rows];
                for (i, p) in out.iter().enumerate() {
                    let Some((x, y, w, h)) = *p else { continue };
                    assert!(x + w <= cols && y + h <= rows && w * h > 0, "{i}");
                    (y..y + h).for_each(|r| (x..x + w).for_each(|c| seen[r][c] += 1));
                }
                assert!(seen.iter().flatten().all(|n| *n < 2));
                assert!(out[0].is_some());
            }
        }
        // The board of the approved drawing.
        let out = pack(&[Map, Days, Todo, Money, Weather, Photos], 4, 3);
        assert_eq!((out[0], out[1], out[2]), (Some((0, 0, 2, 2)), Some((2, 0, 1, 3)), Some((3, 0, 1, 2))));
        assert!(out.iter().all(Option::is_some));
        // A few: no hole under the first. Many: the list to tick keeps its room.
        let out = pack(&[Event, Steps, Note, Todo], 4, 3);
        assert!(out.iter().all(|p| p.is_some_and(|p| p.1 + p.3 == 3)), "{out:?}");
        let out = pack(&[Map, Days, Money, Steps, Todo, Weather], 4, 3);
        assert!(out.iter().all(Option::is_some) && out[4].unwrap().3 >= 2, "{out:?}");
    }

    #[test]
    fn a_thread_and_its_strands() {
        let p = |id, up, lane| Point { id, up, lane, ..Default::default() };
        let mut all = vec![p(1, None, 0), p(2, Some(1), 0), p(3, Some(2), 0)];
        assert_eq!((path(&all, 3), tip(&all, 1), lane(&all, Some(3)), lane(&all, Some(1)), lane(&all, None)), (vec![1, 2, 3], 3, 0, 1, 0));
        all.push(p(4, Some(1), 1));
        all.push(p(5, Some(4), 1));
        assert_eq!((path(&all, 5), tip(&all, 4), tip(&all, 1), lane(&all, Some(2))), (vec![1, 4, 5], 5, 3, 2));
    }

    #[test]
    fn what_changed() {
        let a = read(r#"{"title": "T", "show": [{"note": "a"}, {"timer": 5}]}"#).unwrap();
        let b = read(r#"{"title": "T", "show": [{"note": "a", "title": "New"}, {"timer": 9}]}"#).unwrap();
        assert_eq!(b.changed(Some(&a)), (1.0 / 7.0, Some(Kind::Timer)));
        assert_eq!(a.changed(None).1, Some(Kind::Note));
        assert_eq!(a.without(0).unwrap().without(0), None);
    }
}
