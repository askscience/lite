//! One small element taken apart to change some of it: its start tag, and its children
//! in the order its schema wants them.

use lite_office::xml::{attrs, set_attr, unescape, Xml};

pub struct Bit {
    name: String,
    tag: String,
    /// Name and text.
    kids: Vec<(String, String)>,
    changed: bool,
}

impl Bit {
    /// `raw` (or an empty element when it is none), called `name` from now on.
    pub fn of(raw: &str, name: &str) -> Bit {
        let Some(x) = Xml::parse(raw).filter(|x| !x.els.is_empty()) else { return Bit { name: name.into(), tag: format!("<{name}>"), kids: Vec::new(), changed: false } };
        let own = x.name(0);
        let open = x.tag(0).trim_end_matches('>').trim_end_matches('/').trim_end();
        Bit { name: name.into(), tag: format!("<{name}{}>", &open[1 + own.len()..]), kids: x.children(0).map(|c| (x.name(c).to_string(), x.whole(c).to_string())).collect(), changed: own != name }
    }

    pub fn attr(&mut self, name: &str, value: Option<&str>) {
        let new = set_attr(&self.tag, name, value);
        self.changed |= new != self.tag;
        self.tag = new;
    }

    pub fn child(&self, names: &[&str]) -> Option<&str> {
        self.kids.iter().find(|k| names.contains(&k.0.as_str())).map(|k| k.1.as_str())
    }

    pub fn get(&self, name: &str) -> Option<String> {
        attrs(&self.tag).find(|a| a.0 == name).map(|a| unescape(a.1).into_owned())
    }

    /// The children, by name and text.
    pub fn kids(&self) -> &[(String, String)] {
        &self.kids
    }

    /// Another text for child `i`; past the last one it is added.
    pub fn put(&mut self, i: usize, xml: &str) {
        let name = Xml::parse(xml).filter(|x| !x.els.is_empty()).map(|x| x.name(0).to_string()).unwrap_or_default();
        match self.kids.get_mut(i) {
            Some(k) => *k = (name, xml.into()),
            None => self.kids.push((name, xml.into())),
        }
        self.changed = true;
    }

    /// Puts `xml` in place of the children `group` names, before all that `after` names.
    pub fn set(&mut self, group: &[&str], after: &[&str], xml: &str) {
        let at = self.kids.iter().position(|k| group.contains(&k.0.as_str()));
        self.kids.retain(|k| !group.contains(&k.0.as_str()));
        let at = at.unwrap_or_else(|| self.kids.iter().position(|k| after.contains(&k.0.as_str())).unwrap_or(self.kids.len()));
        if !xml.is_empty() {
            self.kids.insert(at.min(self.kids.len()), (group.first().map(|g| g.to_string()).unwrap_or_default(), xml.into()));
        }
        self.changed = true;
    }

    pub fn changed(&self) -> bool {
        self.changed
    }

    pub fn is_bare(&self) -> bool {
        self.kids.is_empty() && self.tag == format!("<{}>", self.name)
    }

    pub fn done(&self) -> String {
        if self.kids.is_empty() {
            return format!("{}/>", self.tag.trim_end_matches('>'));
        }
        format!("{}{}</{}>", self.tag, self.kids.iter().map(|k| k.1.as_str()).collect::<String>(), self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taken_apart_and_put_together() {
        let mut b = Bit::of("<a:rPr lang=\"it\"><a:ln/><a:latin typeface=\"X\"/></a:rPr>", "a:endParaRPr");
        b.attr("b", Some("1"));
        b.set(&["a:solidFill", "a:noFill"], &["a:highlight", "a:latin"], "<a:solidFill/>");
        assert_eq!(b.done(), "<a:endParaRPr lang=\"it\" b=\"1\"><a:ln/><a:solidFill/><a:latin typeface=\"X\"/></a:endParaRPr>");
        b.set(&["a:solidFill", "a:noFill"], &[], "<a:noFill/>");
        b.set(&["a:ln"], &[], "");
        assert_eq!(b.done(), "<a:endParaRPr lang=\"it\" b=\"1\"><a:noFill/><a:latin typeface=\"X\"/></a:endParaRPr>");
        let mut n = Bit::of("", "a:rPr");
        assert!(n.is_bare() && !n.changed());
        n.attr("i", Some("1"));
        assert_eq!(n.done(), "<a:rPr i=\"1\"/>");
        assert_eq!(Bit::of("<a:p lvl='1' />", "a:p").done(), "<a:p lvl='1'/>");
    }
}
