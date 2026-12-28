//! The messages between the app and the engine: a kind, then plain numbers and
//! counted strings, little end first.

pub const LAY: u8 = 1;
pub const LINK: u8 = 2;
pub const FONT: u8 = 3;
pub const WIDTH: u8 = 4;
pub const DONE: u8 = 5;

pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn new(kind: u8) -> Writer {
        Writer(vec![kind])
    }
    pub fn u32(&mut self, v: u32) {
        self.0.extend(v.to_le_bytes());
    }
    pub fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    pub fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.extend(s.as_bytes());
    }
}

pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(b: &'a [u8]) -> Reader<'a> {
        Reader(b)
    }
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    pub fn kind(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }
    pub fn u32(&mut self) -> Option<u32> {
        self.bytes(4)?.try_into().ok().map(u32::from_le_bytes)
    }
    pub fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
    /// A number; what is none counts as 0.
    pub fn f32(&mut self) -> Option<f32> {
        self.u32().map(f32::from_bits).map(|v| if v.is_finite() { v } else { 0.0 })
    }
    pub fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        self.bytes(n).map(|b| String::from_utf8_lossy(b).into_owned())
    }
}
