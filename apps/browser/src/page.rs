//! The little scripts the browser runs in a page: the ad filter's cosmetic
//! CSS, reading and filling a login form. And the tab icon the shell saved.

use std::path::Path;

/// YouTube's video ads come from the same addresses as the videos, so no
/// filter rule can stop them: this script takes them out of what the player is
/// told, and skips the ones that start anyway.
pub const YOUTUBE_ADS: &str = include_str!("../js/youtube-ads.js");

/// Follows the ad filter: its scripts are in every page while it is on.
pub fn set_filter_scripts(on: bool) {
    crate::ffi::page_script("lite:youtube-ads", on.then_some(YOUTUBE_ADS));
}

/// Adds the cosmetic filter's CSS to the page (once per document).
pub fn inject_css(css: &str) -> String {
    let css = serde_json::to_string(css).unwrap_or_else(|_| "\"\"".into());
    format!(
        "(function(){{if(document.getElementById('lite-browser-cosmetic'))return;\
var s=document.createElement('style');s.id='lite-browser-cosmetic';s.textContent={css};\
(document.head||document.documentElement).appendChild(s);}})();"
    )
}

/// The classes and ids used in the page (for the generic cosmetic rules), as
/// JSON `{c: [...], i: [...]}`, at most 4000 of each.
pub const CLASS_IDS: &str = r#"(function(){
var c=new Set(),i=new Set(),n=0;
var all=document.querySelectorAll('[class],[id]');
for(var k=0;k<all.length&&n<20000;k++,n++){var e=all[k];
if(e.id&&i.size<4000)i.add(e.id);
if(e.classList&&c.size<4000)for(var j=0;j<e.classList.length;j++)c.add(e.classList[j]);}
return JSON.stringify({c:Array.from(c),i:Array.from(i)});
})()"#;

/// The color a site gives itself (`<meta name="theme-color">`, the one for the light or
/// the dark as the page has it), as `rgb(r, g, b)`; empty without one.
pub const SITE_COLOR: &str = r#"(function(){
var m=[].slice.call(document.querySelectorAll('meta[name="theme-color"]')).find(function(e){
return !e.media||matchMedia(e.media).matches;});
if(!m||!m.content)return '';
var s=document.createElement('span').style;s.color=m.content;if(!s.color)return '';
var c=document.createElement('canvas');c.width=c.height=1;var x=c.getContext('2d');
if(!x)return '';x.fillStyle=s.color;x.fillRect(0,0,1,1);var d=x.getImageData(0,0,1,1).data;
return d[3]<128?'':'rgb('+d[0]+', '+d[1]+', '+d[2]+')';
})()"#;

/// The tint of what [`SITE_COLOR`] gave; none for a grey, white or black.
pub fn site_tint(color: &str) -> Option<lite_ui::Tint> {
    let inner = color.trim().strip_prefix("rgb(")?.strip_suffix(')')?;
    let mut it = inner.split(',').map(|v| v.trim().parse::<u8>());
    let (Some(Ok(r)), Some(Ok(g)), Some(Ok(b)), None) = (it.next(), it.next(), it.next(), it.next()) else { return None };
    colored(lite_ui::Tint::of_color(lite_ui::rgba(r, g, b, 1.0)))
}

/// A tint strong enough to be one.
pub fn colored(t: lite_ui::Tint) -> Option<lite_ui::Tint> {
    (t.chroma >= 0.015).then_some(t)
}

/// Reads the login form the user filled: a JSON string
/// `{found, origin, username, password}` (found is false without a password field).
pub const READ_LOGIN: &str = r#"(function(){
var pw=[].slice.call(document.querySelectorAll('input[type=password]')).filter(function(e){return e.offsetParent!==null||e.value;});
if(!pw.length)return JSON.stringify({found:false});
var p=pw.find(function(e){return e.value;})||pw[0];
var form=p.form||document;
var user='';
var ins=[].slice.call(form.querySelectorAll('input'));
var at=ins.indexOf(p);
for(var i=at-1;i>=0;i--){var t=(ins[i].type||'text').toLowerCase();
if(['text','email','tel',''].indexOf(t)>=0&&ins[i].value){user=ins[i].value;break;}}
return JSON.stringify({found:true,origin:location.origin,username:user,password:p.value});
})()"#;

/// Fills the page's login form with a saved login and tells the page's
/// scripts (frameworks listen for input events, not value changes).
pub fn fill_login(username: &str, password: &str) -> String {
    let u = serde_json::to_string(username).unwrap_or_default();
    let p = serde_json::to_string(password).unwrap_or_default();
    format!(
        r#"(function(u,p){{
function set(e,v){{var d=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');d.set.call(e,v);
e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));}}
var pw=[].slice.call(document.querySelectorAll('input[type=password]')).filter(function(e){{return e.offsetParent!==null;}});
if(!pw.length)return 'none';
var f=pw[0];var ins=[].slice.call((f.form||document).querySelectorAll('input'));var at=ins.indexOf(f);
for(var i=at-1;i>=0;i--){{var t=(ins[i].type||'text').toLowerCase();
if(['text','email','tel',''].indexOf(t)>=0&&ins[i].offsetParent!==null){{if(u)set(ins[i],u);break;}}}}
set(f,p);return 'ok';
}})({u},{p})"#
    )
}

/// The tab's icon, saved by the shell as a PNG.
pub fn load_icon(path: &str) -> Option<lite_ui::tiny_skia::Pixmap> {
    if path.is_empty() {
        return None;
    }
    lite_ui::image::load_icon(Path::new(path), 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_youtube_script_only_touches_youtube() {
        let gate = YOUTUBE_ADS.find("host !== 'youtube.com'").expect("host gate");
        assert!(gate < YOUTUBE_ADS.find("window.fetch").expect("fetch patch"));
        assert!(YOUTUBE_ADS.contains("adPlacements") && YOUTUBE_ADS.trim_end().ends_with("})();"));
    }

    #[test]
    fn a_site_gives_its_color_unless_it_is_a_grey() {
        assert!(site_tint("rgb(90, 40, 200)").is_some());
        for c in ["", "rgb(255, 255, 255)", "rgb(18, 18, 18)", "red", "rgb(1, 2)", "rgb(300, 0, 0)"] {
            assert_eq!(site_tint(c), None, "{c}");
        }
    }

    #[test]
    fn scripts_escape_what_they_carry() {
        let s = fill_login("a\"b", "</script>'x");
        assert!(s.contains(r#""a\"b""#));
        assert!(inject_css("a{}\n'b'").contains(r#""a{}\n'b'""#));
    }
}
