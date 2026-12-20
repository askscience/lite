//! The tool marks the glyph effect draws. LiteAura: `voiceDotGlyphs.js`.
//!
//! Each mark is a 5-row dot matrix (`#` lit, `.` dark); the grid centres it and
//! assembles it dot by dot while the tool runs. Tools are matched by prefix, so a
//! plugin's whole family shares a mark; an unknown tool still gets one (the spark).

/// The marks, in LiteAura's order: name and its five rows.
pub const GLYPHS: [(&str, [&str; 5]); 13] = [
    ("search", [".###..", "#...#.", "#...#.", ".###..", "....##"]),
    ("file", ["###.", "#.##", "#..#", "#..#", "####"]),
    ("term", ["#....", ".#...", "..#..", ".#...", "#.###"]),
    ("cloud", ["..##...", ".#..##.", "#.....#", "#.....#", ".#####."]),
    ("note", ["..##.", "..#.#", "..#..", "###..", "###.."]),
    ("image", ["#####", "#...#", "#..##", "#.###", "#####"]),
    ("mail", ["#####", "##.##", "#.#.#", "#...#", "#####"]),
    ("calendar", [".#.#.", "#####", "#...#", "#.#.#", "#####"]),
    ("pin", [".###.", "##.##", ".###.", "..#..", "..#.."]),
    ("gear", [".#.#.", "#####", "##.##", "#####", ".#.#."]),
    ("screen", ["#####", "#...#", "#####", "..#..", ".###."]),
    ("play", ["#...", "##..", "###.", "##..", "#..."]),
    ("spark", ["..#..", ".###.", "#####", ".###.", "..#.."]),
];

/// The position of the spark (the mark of an unknown tool) in [`GLYPHS`].
pub const SPARK: usize = 12;

/// First match wins, like LiteAura's table: a plugin's family shares a mark.
const BY_PREFIX: &[(&str, &str)] = &[
    ("web_search", "search"), ("map_search", "search"), ("search", "search"),
    ("generate_image", "image"), ("image_", "image"),
    ("generate_song", "note"), ("music_", "note"), ("radio_", "note"), ("studio_", "note"),
    ("youtube_", "play"), ("play_", "play"),
    ("mail_", "mail"), ("calendar_", "calendar"),
    ("weather", "cloud"), ("get_weather", "cloud"),
    ("navigate", "pin"), ("route_", "pin"), ("map_", "pin"), ("trip_", "pin"), ("plan_trip", "pin"),
    ("create_trip", "pin"), ("list_trips", "pin"), ("get_trip", "pin"), ("get_active_trip", "pin"),
    ("list_locations", "pin"), ("list_tracks", "note"),
    ("run_", "term"), ("shell", "term"), ("terminal", "term"), ("exec", "term"), ("command", "term"),
    ("file_", "file"), ("read_file", "file"), ("write_file", "file"), ("doc_", "file"), ("pdf_", "file"),
    ("slide_", "file"), ("calc_", "file"), ("diary_", "file"), ("generate_diary", "file"),
    ("get_diary", "file"), ("list_diary", "file"), ("read_", "file"), ("write_", "file"),
    ("settings", "gear"), ("theme_", "gear"), ("icon_", "gear"),
    ("desktop_", "screen"), ("window_", "screen"), ("workspace_", "screen"), ("show_plugin", "screen"),
];

/// The position in [`GLYPHS`] of a mark by name.
pub fn index(name: &str) -> Option<usize> {
    GLYPHS.iter().position(|(n, _)| *n == name)
}

/// The mark for a tool action, as a position in [`GLYPHS`]: `None` for an empty
/// action, the spark for an unknown one. LiteAura: `dotGlyph`.
pub fn dot_glyph(action: &str) -> Option<usize> {
    let key = action.trim();
    if key.is_empty() {
        return None;
    }
    let key = key.to_lowercase();
    for (prefix, glyph) in BY_PREFIX {
        if key.starts_with(prefix) {
            return index(glyph);
        }
    }
    Some(SPARK)
}

/// Whether dot (`gx`, `gy`) of mark `g` is lit.
#[inline]
pub fn lit(g: usize, gx: usize, gy: usize) -> bool {
    let rows = &GLYPHS[g].1;
    gy < 5 && gx < rows[gy].len() && rows[gy].as_bytes()[gx] == b'#'
}

/// Width of mark `g` in dots.
#[inline]
pub fn width(g: usize) -> usize {
    GLYPHS[g].1[0].len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_matches_liteaura() {
        let names: Vec<&str> = GLYPHS.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["search", "file", "term", "cloud", "note", "image", "mail", "calendar", "pin", "gear", "screen", "play", "spark"]);
        for (n, rows) in GLYPHS {
            assert!(rows.iter().all(|r| r.len() == rows[0].len()), "{n}: ragged rows");
        }
        assert_eq!(width(index("search").unwrap()), 6);
        assert_eq!(width(index("cloud").unwrap()), 7);
        assert_eq!(GLYPHS[SPARK].0, "spark");
        // Every prefix names a real mark.
        assert!(BY_PREFIX.iter().all(|(_, g)| index(g).is_some()));
    }

    #[test]
    fn prefixes_pick_marks() {
        let g = |a: &str| dot_glyph(a).map(|i| GLYPHS[i].0);
        assert_eq!(g(""), None);
        assert_eq!(g("   "), None);
        assert_eq!(g("web_search"), Some("search"));
        assert_eq!(g("Map_Search"), Some("search"));
        assert_eq!(g("generate_image"), Some("image"));
        assert_eq!(g("music_play"), Some("note"));
        assert_eq!(g("youtube_open"), Some("play"));
        assert_eq!(g("weather_today"), Some("cloud"));
        assert_eq!(g("get_weather"), Some("cloud"));
        assert_eq!(g("route_plan"), Some("pin"));
        assert_eq!(g("list_tracks"), Some("note"));
        assert_eq!(g("run_command"), Some("term"));
        assert_eq!(g("read_file"), Some("file"));
        assert_eq!(g("settings_set"), Some("gear"));
        assert_eq!(g("window_focus"), Some("screen"));
        assert_eq!(g("something_else"), Some("spark"));
        // Order matters: `map_search` is a search before `map_` is a pin.
        assert_eq!(g("map_route"), Some("pin"));
        assert!(lit(index("spark").unwrap(), 2, 0));
        assert!(!lit(index("spark").unwrap(), 0, 0));
    }
}
