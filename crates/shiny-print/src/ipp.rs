//! The IPP wire format (RFC 8010): a request is a version, an operation, a
//! request id and groups of attributes; the answer has the same shape with a
//! status code instead of the operation. Only what CUPS needs here is
//! encoded; every value kind is decoded, collections are skipped whole.

use std::collections::BTreeMap;

pub const OPERATION: u8 = 0x01;
pub const JOB: u8 = 0x02;
pub const END: u8 = 0x03;
pub const PRINTER: u8 = 0x04;

pub const PRINT_JOB: u16 = 0x0002;
pub const CANCEL_JOB: u16 = 0x0008;
pub const GET_JOB_ATTRIBUTES: u16 = 0x0009;
pub const GET_JOBS: u16 = 0x000A;
pub const GET_PRINTER_ATTRIBUTES: u16 = 0x000B;
pub const HOLD_JOB: u16 = 0x000C;
pub const RELEASE_JOB: u16 = 0x000D;
pub const RESTART_JOB: u16 = 0x000E;
pub const CUPS_GET_DEFAULT: u16 = 0x4001;
pub const CUPS_GET_PRINTERS: u16 = 0x4002;

const T_INTEGER: u8 = 0x21;
const T_BOOLEAN: u8 = 0x22;
const T_ENUM: u8 = 0x23;
const T_DATETIME: u8 = 0x31;
const T_RESOLUTION: u8 = 0x32;
const T_RANGE: u8 = 0x33;
const T_BEGIN_COLLECTION: u8 = 0x34;
const T_TEXT_LANG: u8 = 0x35;
const T_NAME_LANG: u8 = 0x36;
const T_END_COLLECTION: u8 = 0x37;
const T_TEXT: u8 = 0x41;
const T_NAME: u8 = 0x42;
const T_KEYWORD: u8 = 0x44;
const T_URI: u8 = 0x45;
const T_CHARSET: u8 = 0x47;
const T_LANGUAGE: u8 = 0x48;
const T_MIME: u8 = 0x49;

/// One attribute value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i32),
    Bool(bool),
    Enum(i32),
    /// Text, names, keywords, URIs, charsets, languages, MIME types.
    Text(String),
    Range(i32, i32),
    Resolution(i32, i32, u8),
    /// No value, unknown, unsupported, a date, a collection, raw octets.
    Other,
}

impl Value {
    pub fn as_int(&self) -> Option<i32> {
        match self {
            Value::Int(v) | Value::Enum(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

/// One group of an answer: its tag and its attributes (each with all its values).
#[derive(Debug, Clone, Default)]
pub struct Group {
    pub tag: u8,
    pub attrs: BTreeMap<String, Vec<Value>>,
}

impl Group {
    pub fn first(&self, name: &str) -> Option<&Value> {
        self.attrs.get(name).and_then(|v| v.first())
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.first(name).and_then(Value::as_str).map(str::to_string)
    }

    pub fn int(&self, name: &str) -> Option<i32> {
        self.first(name).and_then(Value::as_int)
    }

    pub fn bool(&self, name: &str) -> Option<bool> {
        self.first(name).and_then(Value::as_bool)
    }

    pub fn texts(&self, name: &str) -> Vec<String> {
        self.attrs.get(name).map(|v| v.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
    }

    pub fn ints(&self, name: &str) -> Vec<i32> {
        self.attrs.get(name).map(|v| v.iter().filter_map(Value::as_int).collect()).unwrap_or_default()
    }
}

/// A decoded answer.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub request_id: u32,
    pub groups: Vec<Group>,
}

impl Response {
    /// `successful-ok` and its variants (0x0000-0x00FF).
    pub fn ok(&self) -> bool {
        self.status < 0x0100
    }

    pub fn groups(&self, tag: u8) -> impl Iterator<Item = &Group> {
        self.groups.iter().filter(move |g| g.tag == tag)
    }

    /// `status-message` of the operation group, when the printer gave one.
    pub fn message(&self) -> Option<String> {
        self.groups(OPERATION).find_map(|g| g.text("status-message"))
    }
}

/// A request being built.
pub struct Request {
    buf: Vec<u8>,
    group: Option<u8>,
}

impl Request {
    /// A request with the mandatory charset and language already in.
    pub fn new(operation: u16, request_id: u32) -> Self {
        let mut buf = Vec::with_capacity(256);
        buf.extend_from_slice(&[2, 0]);
        buf.extend_from_slice(&operation.to_be_bytes());
        buf.extend_from_slice(&request_id.to_be_bytes());
        let mut r = Self { buf, group: None };
        r.group(OPERATION);
        r.value(T_CHARSET, "attributes-charset", b"utf-8");
        r.value(T_LANGUAGE, "attributes-natural-language", b"en");
        r
    }

    pub fn group(&mut self, tag: u8) -> &mut Self {
        if self.group != Some(tag) {
            self.buf.push(tag);
            self.group = Some(tag);
        }
        self
    }

    fn value(&mut self, tag: u8, name: &str, value: &[u8]) -> &mut Self {
        self.buf.push(tag);
        self.buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
        self.buf.extend_from_slice(name.as_bytes());
        self.buf.extend_from_slice(&(value.len() as u16).to_be_bytes());
        self.buf.extend_from_slice(value);
        self
    }

    pub fn uri(&mut self, name: &str, v: &str) -> &mut Self {
        self.value(T_URI, name, v.as_bytes())
    }

    pub fn name(&mut self, name: &str, v: &str) -> &mut Self {
        self.value(T_NAME, name, clip(v, 255).as_bytes())
    }

    pub fn keyword(&mut self, name: &str, v: &str) -> &mut Self {
        self.value(T_KEYWORD, name, v.as_bytes())
    }

    /// One keyword attribute with several values.
    pub fn keywords(&mut self, name: &str, values: &[&str]) -> &mut Self {
        for (i, v) in values.iter().enumerate() {
            self.value(T_KEYWORD, if i == 0 { name } else { "" }, v.as_bytes());
        }
        self
    }

    pub fn mime(&mut self, name: &str, v: &str) -> &mut Self {
        self.value(T_MIME, name, v.as_bytes())
    }

    pub fn integer(&mut self, name: &str, v: i32) -> &mut Self {
        self.value(T_INTEGER, name, &v.to_be_bytes())
    }

    pub fn boolean(&mut self, name: &str, v: bool) -> &mut Self {
        self.value(T_BOOLEAN, name, &[u8::from(v)])
    }

    /// One rangeOfInteger attribute with several ranges.
    pub fn ranges(&mut self, name: &str, ranges: &[(i32, i32)]) -> &mut Self {
        for (i, (a, b)) in ranges.iter().enumerate() {
            let mut v = [0u8; 8];
            v[..4].copy_from_slice(&a.to_be_bytes());
            v[4..].copy_from_slice(&b.to_be_bytes());
            self.value(T_RANGE, if i == 0 { name } else { "" }, &v);
        }
        self
    }

    /// The encoded request, ending its last group.
    pub fn finish(mut self) -> Vec<u8> {
        self.buf.push(END);
        self.buf
    }
}

fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Decode an answer.
pub fn decode(data: &[u8]) -> Result<Response, String> {
    let mut r = Reader { data, at: 0 };
    let _version = r.u16()?;
    let status = r.u16()?;
    let request_id = r.u32()?;
    let mut groups: Vec<Group> = Vec::new();
    let mut last_name = String::new();
    loop {
        let tag = r.u8()?;
        if tag == END {
            break;
        }
        if tag < 0x10 {
            groups.push(Group { tag, attrs: BTreeMap::new() });
            last_name.clear();
            continue;
        }
        let name = r.bytes()?;
        let value = r.bytes()?;
        if tag == T_BEGIN_COLLECTION {
            // Skip the whole collection (members and nested ones).
            let mut depth = 1;
            while depth > 0 {
                let t = r.u8()?;
                let _ = r.bytes()?;
                let _ = r.bytes()?;
                match t {
                    T_BEGIN_COLLECTION => depth += 1,
                    T_END_COLLECTION => depth -= 1,
                    _ => {}
                }
            }
        }
        let decoded = decode_value(tag, value);
        let Some(group) = groups.last_mut() else {
            return Err("attribute outside a group".into());
        };
        if !name.is_empty() {
            last_name = String::from_utf8_lossy(name).into_owned();
        }
        if last_name.is_empty() {
            return Err("additional value without an attribute".into());
        }
        group.attrs.entry(last_name.clone()).or_default().push(decoded);
    }
    Ok(Response { status, request_id, groups })
}

fn decode_value(tag: u8, v: &[u8]) -> Value {
    let int = |b: &[u8]| -> Option<i32> { Some(i32::from_be_bytes(b.get(..4)?.try_into().ok()?)) };
    match tag {
        T_INTEGER => int(v).map(Value::Int).unwrap_or(Value::Other),
        T_ENUM => int(v).map(Value::Enum).unwrap_or(Value::Other),
        T_BOOLEAN => v.first().map(|b| Value::Bool(*b != 0)).unwrap_or(Value::Other),
        T_RANGE if v.len() == 8 => Value::Range(int(&v[..4]).unwrap_or(0), int(&v[4..]).unwrap_or(0)),
        T_RESOLUTION if v.len() == 9 => Value::Resolution(int(&v[..4]).unwrap_or(0), int(&v[4..8]).unwrap_or(0), v[8]),
        T_TEXT | T_NAME | T_KEYWORD | T_URI | 0x46 | T_CHARSET | T_LANGUAGE | T_MIME => {
            Value::Text(String::from_utf8_lossy(v).into_owned())
        }
        T_TEXT_LANG | T_NAME_LANG => {
            // A language length and tag, then the text.
            let lang = v.get(..2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize).unwrap_or(0);
            let rest = v.get(2 + lang..).unwrap_or(&[]);
            let text = rest.get(2..).unwrap_or(&[]);
            Value::Text(String::from_utf8_lossy(text).into_owned())
        }
        T_DATETIME => Value::Other,
        _ => Value::Other,
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.data.len()).ok_or("truncated IPP message")?;
        let s = &self.data[self.at..end];
        self.at = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn bytes(&mut self) -> Result<&'a [u8], String> {
        let n = self.u16()? as usize;
        self.take(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turn a request into an answer of the same shape (a fake printer).
    fn as_response(mut req: Vec<u8>, status: u16) -> Vec<u8> {
        req[2..4].copy_from_slice(&status.to_be_bytes());
        req
    }

    #[test]
    fn a_request_round_trips() {
        let mut r = Request::new(GET_JOBS, 7);
        r.uri("printer-uri", "ipp://localhost/").name("requesting-user-name", "eev").boolean("my-jobs", true);
        r.keywords("requested-attributes", &["job-id", "job-state"]);
        r.group(JOB).integer("copies", 2).ranges("page-ranges", &[(1, 3), (5, 5)]);
        let res = decode(&as_response(r.finish(), 0)).unwrap();
        assert!(res.ok());
        assert_eq!(res.request_id, 7);
        let op = res.groups(OPERATION).next().unwrap();
        assert_eq!(op.text("attributes-charset").as_deref(), Some("utf-8"));
        assert_eq!(op.text("requesting-user-name").as_deref(), Some("eev"));
        assert_eq!(op.bool("my-jobs"), Some(true));
        assert_eq!(op.texts("requested-attributes"), vec!["job-id", "job-state"]);
        let job = res.groups(JOB).next().unwrap();
        assert_eq!(job.int("copies"), Some(2));
        assert_eq!(job.attrs["page-ranges"], vec![Value::Range(1, 3), Value::Range(5, 5)]);
    }

    #[test]
    fn several_printer_groups_and_a_collection() {
        let mut bytes = vec![2, 0, 0, 0, 0, 0, 0, 1];
        let attr = |b: &mut Vec<u8>, tag: u8, name: &str, value: &[u8]| {
            b.push(tag);
            b.extend_from_slice(&(name.len() as u16).to_be_bytes());
            b.extend_from_slice(name.as_bytes());
            b.extend_from_slice(&(value.len() as u16).to_be_bytes());
            b.extend_from_slice(value);
        };
        for name in ["Office", "Home"] {
            bytes.push(PRINTER);
            attr(&mut bytes, T_NAME, "printer-name", name.as_bytes());
            attr(&mut bytes, T_BEGIN_COLLECTION, "media-col-default", b"");
            attr(&mut bytes, 0x4A, "", b"media-size");
            attr(&mut bytes, T_BEGIN_COLLECTION, "", b"");
            attr(&mut bytes, 0x4A, "", b"x-dimension");
            attr(&mut bytes, T_INTEGER, "", &21000i32.to_be_bytes());
            attr(&mut bytes, T_END_COLLECTION, "", b"");
            attr(&mut bytes, T_END_COLLECTION, "", b"");
            attr(&mut bytes, T_ENUM, "printer-state", &3i32.to_be_bytes());
            attr(&mut bytes, T_INTEGER, "marker-levels", &80i32.to_be_bytes());
            attr(&mut bytes, T_INTEGER, "", &(-1i32).to_be_bytes());
        }
        bytes.push(END);
        let res = decode(&bytes).unwrap();
        let printers: Vec<_> = res.groups(PRINTER).collect();
        assert_eq!(printers.len(), 2);
        assert_eq!(printers[1].text("printer-name").as_deref(), Some("Home"));
        assert_eq!(printers[0].int("printer-state"), Some(3));
        assert_eq!(printers[0].ints("marker-levels"), vec![80, -1]);
    }

    #[test]
    fn a_truncated_answer_is_an_error() {
        assert!(decode(&[2, 0, 0]).is_err());
        let mut r = Request::new(GET_JOBS, 1);
        r.name("requesting-user-name", "eev");
        let mut bytes = r.finish();
        bytes.truncate(bytes.len() - 4);
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn long_names_are_clipped_on_a_char_boundary() {
        let title = "è".repeat(200);
        let mut r = Request::new(PRINT_JOB, 1);
        r.name("job-name", &title);
        let res = decode(&r.finish()).unwrap();
        let name = res.groups(OPERATION).next().unwrap().text("job-name").unwrap();
        assert!(name.len() <= 255 && name.chars().all(|c| c == 'è'));
    }
}
