//! vCard 2.1 / 3.0 / 4.0 reading and 3.0 / 4.0 writing (RFC 2426, RFC 6350).
//!
//! Reading is lenient: folded lines, `itemN.` groups with Apple's
//! `X-ABLabel` custom labels, quoted-printable 2.1 values, base64 or `data:`
//! photos. Writing folds at 75 octets and escapes per the spec.

use base64::Engine;

use crate::model::{normalize_birthday, Address, Contact, Labeled};

/// One parsed card: the contact and its photo bytes, if any.
#[derive(Debug, Default)]
pub struct Card {
    pub contact: Contact,
    pub photo: Option<Vec<u8>>,
}

#[derive(Debug)]
struct Prop {
    group: String,
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    /// TYPE values, lowercased (`TYPE=WORK,VOICE`, `TYPE=work;TYPE=cell`, and
    /// 2.1's bare `;WORK;CELL`).
    fn types(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (k, v) in &self.params {
            if k == "type" || k.is_empty() {
                for t in v.split(',') {
                    let t = t.trim().trim_matches('"').to_lowercase();
                    if !t.is_empty() { out.push(t); }
                }
            }
        }
        out
    }

    fn param(&self, key: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

/// Undo line folding: a line starting with a space or tab continues the
/// previous one. Quoted-printable soft breaks (`=` at the end) join too.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if (line.starts_with(' ') || line.starts_with('\t')) && !lines.is_empty() {
            lines.last_mut().unwrap().push_str(&line[1..]);
        } else if lines.last().is_some_and(|l| l.ends_with('=') && l.to_ascii_uppercase().contains("QUOTED-PRINTABLE")) {
            let last = lines.last_mut().unwrap();
            last.pop();
            last.push_str(line);
        } else {
            lines.push(line.to_string());
        }
    }
    lines
}

fn parse_line(line: &str) -> Option<Prop> {
    // The value starts at the first ':' outside double quotes.
    let mut in_quotes = false;
    let mut split = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => { split = Some(i); break; }
            _ => {}
        }
    }
    let i = split?;
    let (head, value) = (&line[..i], &line[i + 1..]);
    let mut parts = Vec::new();
    let mut cur = String::new();
    in_quotes = false;
    for c in head.chars() {
        match c {
            '"' => { in_quotes = !in_quotes; cur.push(c); }
            ';' if !in_quotes => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let mut name = parts.remove(0);
    let mut group = String::new();
    if let Some((g, n)) = name.clone().split_once('.') {
        group = g.to_lowercase();
        name = n.to_string();
    }
    let params = parts.into_iter().map(|p| match p.split_once('=') {
        Some((k, v)) => (k.trim().to_lowercase(), v.trim().trim_matches('"').to_string()),
        None => (String::new(), p.trim().to_string()),
    }).collect();
    Some(Prop { group, name: name.trim().to_uppercase(), params, value: value.to_string() })
}

fn decode_qp(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'=' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(b) = u8::from_str_radix(hex, 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Unescape one text value (`\n`, `\,`, `\;`, `\\`).
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Split a structured value on unescaped `sep`, unescaping each component.
fn split_escaped(s: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for c in s.chars() {
        if esc { cur.push('\\'); cur.push(c); esc = false; continue; }
        if c == '\\' { esc = true; continue; }
        if c == sep { out.push(unescape(&cur)); cur.clear(); continue; }
        cur.push(c);
    }
    if esc { cur.push('\\'); }
    out.push(unescape(&cur));
    out
}

/// The label of a typed value: the first meaningful TYPE, or an Apple
/// `X-ABLabel` for its item group.
fn label_for(p: &Prop, ab_labels: &[(String, String)]) -> String {
    if !p.group.is_empty() {
        if let Some((_, l)) = ab_labels.iter().find(|(g, _)| *g == p.group) {
            let l = l.trim_start_matches("_$!<").trim_end_matches(">!$_");
            return crate::model::norm_label(l);
        }
    }
    let types = p.types();
    for t in &types {
        match t.as_str() {
            "home" | "work" | "fax" | "pager" | "main" | "other" | "school" => return t.clone(),
            "cell" | "mobile" | "iphone" => return "mobile".into(),
            _ => {}
        }
    }
    String::new()
}

/// Parse every card in a .vcf text. Cards without anything that names them
/// are skipped.
pub fn parse(text: &str) -> Vec<Card> {
    let text = text.trim_start_matches('\u{feff}');
    let lines = unfold(text);
    let mut cards = Vec::new();
    let mut props: Option<Vec<Prop>> = None;
    for line in lines {
        if line.trim().is_empty() { continue; }
        let Some(mut p) = parse_line(&line) else { continue };
        if p.param("encoding").is_some_and(|e| e.eq_ignore_ascii_case("quoted-printable"))
            || p.params.iter().any(|(k, v)| k.is_empty() && v.eq_ignore_ascii_case("quoted-printable"))
        {
            p.value = decode_qp(&p.value);
        }
        match (p.name.as_str(), p.value.trim().to_uppercase().as_str()) {
            ("BEGIN", "VCARD") => props = Some(Vec::new()),
            ("END", "VCARD") => {
                if let Some(ps) = props.take() {
                    let card = build(ps);
                    if !card.contact.is_blank() { cards.push(card); }
                }
            }
            _ => if let Some(ps) = props.as_mut() { ps.push(p) },
        }
    }
    cards
}

fn decode_photo(p: &Prop) -> Option<Vec<u8>> {
    let v = p.value.trim();
    let b64 = if let Some(rest) = v.strip_prefix("data:") {
        rest.split_once(',').map(|(meta, data)| if meta.contains("base64") { data } else { "" })?
    } else if p.param("encoding").is_some_and(|e| matches!(e.to_lowercase().as_str(), "b" | "base64"))
        || p.params.iter().any(|(k, v)| k.is_empty() && v.eq_ignore_ascii_case("base64"))
    {
        v
    } else {
        return None; // a URL: not fetched
    };
    let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(clean.as_bytes()).ok()
        .or_else(|| base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean.trim_end_matches('=').as_bytes()).ok())
        .filter(|b| !b.is_empty())
}

fn build(props: Vec<Prop>) -> Card {
    let ab_labels: Vec<(String, String)> = props.iter()
        .filter(|p| p.name == "X-ABLABEL" && !p.group.is_empty())
        .map(|p| (p.group.clone(), unescape(&p.value)))
        .collect();
    let mut c = Contact::default();
    let mut photo = None;
    let mut fn_name = String::new();
    for p in &props {
        match p.name.as_str() {
            "FN" => fn_name = unescape(&p.value),
            "N" => {
                let parts = split_escaped(&p.value, ';');
                let get = |i: usize| parts.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
                c.family_name = get(0);
                c.given_name = get(1);
                c.middle_name = get(2);
                c.prefix = get(3);
                c.suffix = get(4);
            }
            "NICKNAME" => c.nickname = split_escaped(&p.value, ',').into_iter().next().unwrap_or_default(),
            "ORG" => {
                let parts = split_escaped(&p.value, ';');
                c.company = parts.first().cloned().unwrap_or_default();
                c.department = parts.get(1).cloned().unwrap_or_default();
            }
            "TITLE" => c.title = unescape(&p.value),
            "BDAY" => c.birthday = normalize_birthday(&p.value).unwrap_or_default(),
            "NOTE" => {
                let n = unescape(&p.value);
                if c.notes.is_empty() { c.notes = n } else { c.notes = format!("{}\n{}", c.notes, n) }
            }
            "EMAIL" => c.emails.push(Labeled { label: label_for(p, &ab_labels), value: unescape(&p.value).trim().to_string() }),
            "TEL" => {
                let v = unescape(&p.value);
                let v = v.trim().strip_prefix("tel:").unwrap_or(v.trim()).to_string();
                c.phones.push(Labeled { label: label_for(p, &ab_labels), value: v });
            }
            "URL" => c.urls.push(Labeled { label: label_for(p, &ab_labels), value: unescape(&p.value).trim().to_string() }),
            "ADR" => {
                let parts = split_escaped(&p.value, ';');
                let get = |i: usize| parts.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
                let street = [get(0), get(1), get(2)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
                c.addresses.push(Address {
                    label: label_for(p, &ab_labels),
                    street, city: get(3), region: get(4), postal_code: get(5), country: get(6),
                });
            }
            "CATEGORIES" => c.groups.extend(split_escaped(&p.value, ',').into_iter().map(|s| s.trim().to_string())),
            "PHOTO" => if photo.is_none() { photo = decode_photo(p) },
            "UID" => c.uid = unescape(&p.value).trim().to_string(),
            "X-LITEAURA-FAVORITE" => c.favorite = p.value.trim() == "1",
            _ => {}
        }
    }
    if c.given_name.is_empty() && c.family_name.is_empty() && c.middle_name.is_empty() && !fn_name.trim().is_empty()
        && fn_name.trim() != c.company
    {
        let (g, f) = crate::model::split_name(&fn_name);
        c.given_name = g;
        c.family_name = f;
    }
    // Run the result through the same cleaning as user input.
    let mut out = Contact { uid: c.uid.clone(), favorite: c.favorite, ..Default::default() };
    let _ = out.apply(crate::model::ContactInput {
        prefix: Some(c.prefix), given_name: Some(c.given_name), middle_name: Some(c.middle_name),
        family_name: Some(c.family_name), suffix: Some(c.suffix), nickname: Some(c.nickname),
        company: Some(c.company), department: Some(c.department), title: Some(c.title),
        birthday: Some(c.birthday), notes: Some(c.notes), favorite: None,
        emails: Some(c.emails), phones: Some(c.phones), addresses: Some(c.addresses),
        urls: Some(c.urls), groups: Some(c.groups), account_id: None, name: None,
    });
    Card { contact: out, photo }
}

/* ── Writing ──────────────────────────────────────────────────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version { V3, V4 }

impl Version {
    pub fn parse(s: &str) -> Self {
        if s.trim().starts_with('4') { Version::V4 } else { Version::V3 }
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "").replace(',', "\\,").replace(';', "\\;")
}

/// Fold a content line at 75 octets without splitting a UTF-8 character.
fn fold_line(line: &str, out: &mut String) {
    let mut width = 0;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if width + len > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(ch);
        width += len;
    }
    out.push_str("\r\n");
}

const STANDARD_LABELS: &[&str] = &["home", "work", "mobile", "fax", "pager", "main", "other", "school"];

/// The TYPE parameter for a label, or an Apple item group for a custom one.
fn typed(name: &str, label: &str, extra_type: Option<&str>, v: Version, item: &mut usize, lines: &mut Vec<String>, value: &str) {
    let label = label.trim();
    let std_label = STANDARD_LABELS.contains(&label.to_lowercase().as_str());
    let mut types: Vec<String> = Vec::new();
    if let Some(t) = extra_type { types.push(t.into()); }
    if std_label {
        let l = label.to_lowercase();
        types.push(if l == "mobile" { "cell".into() } else { l });
    }
    let types: Vec<String> = types.into_iter().map(|t| if v == Version::V3 { t.to_uppercase() } else { t }).collect();
    let param = if types.is_empty() { String::new() } else { format!(";TYPE={}", types.join(",")) };
    if !label.is_empty() && !std_label {
        *item += 1;
        lines.push(format!("item{item}.{name}{param}:{value}"));
        lines.push(format!("item{item}.X-ABLabel:{}", escape(label)));
    } else {
        lines.push(format!("{name}{param}:{value}"));
    }
}

/// Serialize one contact. `photo` is JPEG bytes.
pub fn write(c: &Contact, photo: Option<&[u8]>, v: Version) -> String {
    let mut lines: Vec<String> = vec!["BEGIN:VCARD".into(), format!("VERSION:{}", if v == Version::V4 { "4.0" } else { "3.0" })];
    let mut item = 0usize;
    let fn_value = { let f = c.full_name(); if f.is_empty() { c.display_name() } else { f } };
    lines.push(format!("FN:{}", escape(&fn_value)));
    lines.push(format!("N:{};{};{};{};{}", escape(&c.family_name), escape(&c.given_name),
        escape(&c.middle_name), escape(&c.prefix), escape(&c.suffix)));
    if !c.nickname.is_empty() { lines.push(format!("NICKNAME:{}", escape(&c.nickname))); }
    if !c.company.is_empty() || !c.department.is_empty() {
        let org = if c.department.is_empty() { escape(&c.company) } else { format!("{};{}", escape(&c.company), escape(&c.department)) };
        lines.push(format!("ORG:{org}"));
    }
    if !c.title.is_empty() { lines.push(format!("TITLE:{}", escape(&c.title))); }
    if !c.birthday.is_empty() {
        let b = match (v, c.birthday.strip_prefix("--")) {
            (Version::V4, Some(md)) => format!("--{}", md.replace('-', "")),
            (Version::V3, Some(md)) => format!("--{md}"),
            _ => c.birthday.clone(),
        };
        lines.push(format!("BDAY:{b}"));
    }
    for e in &c.emails {
        let extra = if v == Version::V3 { Some("internet") } else { None };
        typed("EMAIL", &e.label, extra, v, &mut item, &mut lines, &escape(&e.value));
    }
    for p in &c.phones {
        // 4.0's default TEL type is a tel: URI; the number is kept exactly as
        // written instead (VALUE=text), which every reader accepts.
        let name = if v == Version::V4 { "TEL;VALUE=text" } else { "TEL" };
        typed(name, &p.label, None, v, &mut item, &mut lines, &escape(&p.value));
    }
    for a in &c.addresses {
        let value = format!(";;{};{};{};{};{}", escape(&a.street), escape(&a.city), escape(&a.region),
            escape(&a.postal_code), escape(&a.country));
        typed("ADR", &a.label, None, v, &mut item, &mut lines, &value);
    }
    for u in &c.urls { typed("URL", &u.label, None, v, &mut item, &mut lines, &u.value); }
    if !c.groups.is_empty() {
        lines.push(format!("CATEGORIES:{}", c.groups.iter().map(|g| escape(g)).collect::<Vec<_>>().join(",")));
    }
    if !c.notes.is_empty() { lines.push(format!("NOTE:{}", escape(&c.notes))); }
    if let Some(bytes) = photo {
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        lines.push(match v {
            Version::V4 => format!("PHOTO:data:image/jpeg;base64,{b64}"),
            Version::V3 => format!("PHOTO;ENCODING=b;TYPE=JPEG:{b64}"),
        });
    }
    if c.favorite { lines.push("X-LITEAURA-FAVORITE:1".into()); }
    if !c.uid.is_empty() { lines.push(format!("UID:{}", c.uid)); }
    let rev = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    lines.push(format!("REV:{rev}"));
    lines.push("END:VCARD".into());
    let mut out = String::new();
    for l in lines { fold_line(&l, &mut out); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPLE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Rossi;Mário;;Dr.;\r\nFN:Dr. Mário Rossi\r\n\
ORG:ACME S.p.A.;Sales\r\nTITLE:Manager\r\nEMAIL;type=INTERNET;type=WORK;type=pref:mario@acme.example\r\n\
item1.EMAIL;type=INTERNET:mario@home.example\r\nitem1.X-ABLabel:_$!<Other>!$_\r\n\
item2.TEL:+39 06 1234\r\nitem2.X-ABLabel:Studio\r\nTEL;type=CELL;type=VOICE:+39 333 1234567\r\n\
ADR;type=HOME:;;Via Roma 1;Roma;RM;00100;Italia\r\nBDAY:1980-02-29\r\n\
NOTE:Line one\\nLine two\\, with comma\r\nCATEGORIES:Lavoro,Amici\r\n\
PHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ\r\n SkZJRg==\r\nUID:abc-123\r\nEND:VCARD\r\n";

    #[test]
    fn parses_an_apple_card() {
        let cards = parse(APPLE);
        assert_eq!(cards.len(), 1);
        let c = &cards[0].contact;
        assert_eq!(c.family_name, "Rossi");
        assert_eq!(c.given_name, "Mário");
        assert_eq!(c.prefix, "Dr.");
        assert_eq!(c.company, "ACME S.p.A.");
        assert_eq!(c.department, "Sales");
        assert_eq!(c.emails[0], Labeled { label: "work".into(), value: "mario@acme.example".into() });
        assert_eq!(c.emails[1].label, "other");
        assert_eq!(c.phones[0], Labeled { label: "Studio".into(), value: "+39 06 1234".into() });
        assert_eq!(c.phones[1].label, "mobile");
        assert_eq!(c.addresses[0].city, "Roma");
        assert_eq!(c.addresses[0].postal_code, "00100");
        assert_eq!(c.birthday, "1980-02-29");
        assert_eq!(c.notes, "Line one\nLine two, with comma");
        assert_eq!(c.groups, vec!["Lavoro", "Amici"]);
        assert_eq!(c.uid, "abc-123");
        assert_eq!(cards[0].photo.as_deref(), Some(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46][..]));
    }

    #[test]
    fn parses_v4_and_v21() {
        let v4 = "BEGIN:VCARD\nVERSION:4.0\nFN:Anna Bianchi\nTEL;VALUE=uri;TYPE=\"cell,voice\":tel:+39-333\nBDAY:--0415\n\
PHOTO:data:image/png;base64,iVBORw0K\nEND:VCARD\n";
        let c = &parse(v4)[0];
        assert_eq!(c.contact.given_name, "Anna");
        assert_eq!(c.contact.family_name, "Bianchi");
        assert_eq!(c.contact.phones[0], Labeled { label: "mobile".into(), value: "+39-333".into() });
        assert_eq!(c.contact.birthday, "--04-15");
        assert!(c.photo.is_some());

        let v21 = "BEGIN:VCARD\r\nVERSION:2.1\r\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:Citt=C3=A0;Luca\r\n\
TEL;WORK;VOICE:0612\r\nEND:VCARD\r\n";
        let c = &parse(v21)[0].contact;
        assert_eq!(c.family_name, "Città");
        assert_eq!(c.phones[0].label, "work");
    }

    #[test]
    fn skips_blank_cards_and_reads_many() {
        let text = "BEGIN:VCARD\nVERSION:3.0\nEND:VCARD\nBEGIN:VCARD\nVERSION:3.0\nFN:A\nEND:VCARD\nBEGIN:VCARD\nFN:B\nEND:VCARD";
        let cards = parse(text);
        assert_eq!(cards.len(), 2);
    }

    #[test]
    fn roundtrips_both_versions() {
        let mut c = parse(APPLE).remove(0).contact;
        c.favorite = true;
        c.birthday = "--12-25".into();
        c.notes = "Ünïcödé ".repeat(20).trim().to_string();
        for v in [Version::V3, Version::V4] {
            let text = write(&c, Some(&[1, 2, 3]), v);
            assert!(text.lines().all(|l| l.len() <= 76), "folded at 75 octets");
            let back = parse(&text).remove(0);
            let b = &back.contact;
            assert_eq!(b.full_name(), c.full_name());
            assert_eq!(b.emails, c.emails);
            assert_eq!(b.phones.iter().map(|p| p.label.clone()).collect::<Vec<_>>(), c.phones.iter().map(|p| p.label.clone()).collect::<Vec<_>>());
            assert_eq!(b.addresses, c.addresses);
            assert_eq!(b.birthday, "--12-25");
            assert_eq!(b.notes, c.notes);
            assert_eq!(b.groups, c.groups);
            assert!(b.favorite);
            assert_eq!(b.uid, c.uid);
            assert_eq!(back.photo.as_deref(), Some(&[1u8, 2, 3][..]));
        }
    }
}
