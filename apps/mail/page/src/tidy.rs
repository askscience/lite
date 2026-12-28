//! What of a mail reaches the layout engine: its tags, tables and styles, and
//! nothing that runs, embeds, sends or fetches by itself.

use lite_mail_core::html::{self, Token};

/// Dropped with all they hold.
const GONE: &[&str] = &["script", "noscript", "iframe", "frame", "frameset", "object", "embed", "applet", "svg", "math", "template", "audio", "video", "title", "textarea", "select", "xmp", "noembed", "noframes"];
/// Dropped themselves; what they hold stays.
const BARE: &[&str] = &["form", "input", "label", "fieldset", "base", "link", "meta", "source", "track", "param"];
/// Attributes that mean something to a drawn page.
const KEPT: &[&str] = &[
    "style", "class", "id", "dir", "lang", "align", "valign", "width", "height", "bgcolor", "background", "border", "cellpadding", "cellspacing", "colspan", "rowspan", "nowrap", "color", "face", "size", "type",
    "start", "value", "alt", "hspace", "vspace",
];
/// Deeper than any mail that somebody wrote.
const DEPTH: usize = 200;
const MAX: usize = 2 << 20;

/// What the presentational attributes of old mail mean, weaker than its own styles.
pub const BASE: &str = "body{margin:0;padding:0;color:#1b1c1f;font-family:Arial,sans-serif;font-size:14px;word-wrap:break-word}\
table{text-indent:0}table{border-color:#808080;font-size:inherit}table[align=center]{margin-left:auto;margin-right:auto}table[align=right]{margin-left:auto}\
center>table{margin-left:auto;margin-right:auto}td[nowrap],th[nowrap]{white-space:nowrap}\
td[align=center]>table,div[align=center]>table,center>div,td[align=center]>div,div[align=center]>div{margin-left:auto;margin-right:auto}img{max-width:100%}a{color:#1a5fd0}\
blockquote{margin:0 0 0 8px;padding-left:12px;border-left:2px solid #c9ccd3}";

pub struct Tidy {
    pub html: String,
    /// What its old attributes mean, to go under its own styles.
    pub sheet: String,
    /// Pictures from the web it names, spacers and trackers left out.
    pub remote: usize,
    /// The pictures of its `img` tags, whose `src` is `lm:` and the place here.
    pub images: Vec<Image>,
}

pub struct Image {
    pub url: String,
    pub alt: String,
    /// The width it asks for; 0 when it says none.
    pub width: f32,
    /// Its width comes from the style.
    pub fluid: bool,
}

fn num(attrs: &[(String, String)], k: &str) -> Option<f32> {
    html::attr(attrs, k)?.trim().trim_end_matches("px").parse().ok()
}

/// A picture nobody would see.
fn tracker(attrs: &[(String, String)]) -> bool {
    [num(attrs, "width"), num(attrs, "height")].into_iter().flatten().any(|v| v <= 2.0)
}

pub fn tidy(source: &str) -> Option<Tidy> {
    if source.len() > MAX {
        return None;
    }
    let mut out = String::with_capacity(source.len() + 1024);
    let (mut remote, mut depth, mut paddings) = (0, 0usize, Vec::<u32>::new());
    let mut gone: Option<(String, usize)> = None;
    let mut style = false;
    let mut images = Vec::new();
    for tok in html::tokenize(source) {
        if let Some((name, open)) = &mut gone {
            match &tok {
                Token::Start { name: n, self_closing: false, .. } if n == name => *open += 1,
                Token::End { name: n } if n == name => {
                    *open -= 1;
                    if *open == 0 {
                        gone = None;
                    }
                }
                _ => {}
            }
            continue;
        }
        match tok {
            Token::Start { name, attrs, self_closing } => {
                if GONE.contains(&name.as_str()) {
                    if !self_closing && name != "embed" && name != "frame" {
                        gone = Some((name, 1));
                    }
                    continue;
                }
                if BARE.contains(&name.as_str()) || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    continue;
                }
                let void = html::is_void(&name);
                if !void {
                    depth += 1;
                    if depth > DEPTH {
                        return None;
                    }
                }
                style = name == "style";
                out.push('<');
                out.push_str(&name);
                for (k, v) in &attrs {
                    let good = match k.as_str() {
                        "href" => name == "a" && ["http://", "https://", "mailto:"].iter().any(|p| v.trim().to_ascii_lowercase().starts_with(p)),
                        "src" if name == "img" => {
                            out.push_str(&format!(" src=\"lm:{}\"", images.len()));
                            images.push(Image {
                                url: v.trim().to_string(),
                                alt: html::attr(&attrs, "alt").unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" "),
                                width: num(&attrs, "width").unwrap_or(0.0).clamp(0.0, 2000.0),
                                fluid: ["style", "width"].iter().any(|k| html::attr(&attrs, k).is_some_and(|s| s.contains("width") || s.contains('%'))),
                            });
                            false
                        }
                        k => KEPT.contains(&k),
                    };
                    // A cell over a hundred thousand columns is no mail.
                    let wide = matches!(k.as_str(), "colspan" | "rowspan") && v.trim().parse::<u32>().map_or(true, |n| n > 1000);
                    if good && !wide {
                        out.push_str(&format!(" {k}=\"{}\"", html::escape(v.trim())));
                    }
                }
                out.push('>');
                if name == "img" && html::attr(&attrs, "src").is_some_and(|s| s.trim().starts_with("http")) && !tracker(&attrs) {
                    remote += 1;
                }
                let web = |k: &str| html::attr(&attrs, k).is_some_and(|s| s.contains("http") && (k == "background" || s.contains("url(")));
                if web("background") || web("style") {
                    remote += 1;
                }
                if name == "table" {
                    if let Some(p) = num(&attrs, "cellpadding").map(|p| p.clamp(0.0, 200.0) as u32) {
                        if !paddings.contains(&p) && paddings.len() < 64 {
                            paddings.push(p);
                        }
                    }
                }
            }
            Token::End { name } => {
                if BARE.contains(&name.as_str()) || GONE.contains(&name.as_str()) || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    continue;
                }
                style = false;
                depth = depth.saturating_sub(1);
                out.push_str(&format!("</{name}>"));
            }
            Token::Text(t) if style => out.push_str(&t.replace("<!--", "").replace("-->", "")),
            Token::Text(t) => out.push_str(&html::escape(&t)),
        }
    }
    let pads: String = paddings.iter().map(|p| format!("table[cellpadding=\"{p}\"]>tbody>tr>td,table[cellpadding=\"{p}\"]>tbody>tr>th{{padding:{p}px}}")).collect();
    Some(Tidy { html: format!("<!DOCTYPE html>{out}"), sheet: format!("{BASE}{pads}"), remote, images })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_stay_and_nothing_runs() {
        let t = tidy(r##"<html><head><style>.a{color:red}</style><title>x</title><meta http-equiv=refresh content="0;url=http://e"></head><body onload="x()" bgcolor="#eee"><script>alert(1)</script><a href="javascript:x()" class="a">A</a><a href="https://e.x/?a=1&amp;b=2">B</a><iframe src="http://e"></iframe><form action="http://e"><input name=q>in</form></body></html>"##).unwrap();
        for no in ["script", "alert", "onload", "iframe", "form", "input", "refresh", "javascript"] {
            assert!(!t.html.contains(no), "{no}: {}", t.html);
        }
        for yes in [".a{color:red}", r##"bgcolor="#eee""##, r#"href="https://e.x/?a=1&amp;b=2""#, "in"] {
            assert!(t.html.contains(yes), "{yes}: {}", t.html);
        }
    }

    #[test]
    fn pictures_are_counted_without_trackers() {
        let t = tidy(r#"<img src="https://a/x.png"><img src="https://a/t.gif" width=1 height=1><img src="cid:one">"#).unwrap();
        assert_eq!(t.remote, 1);
    }

    #[test]
    fn a_tower_of_tags_is_refused() {
        assert!(tidy(&"<div>".repeat(5000)).is_none());
    }
}
