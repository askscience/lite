//! Reading the FLV stream ffmpeg writes for a live broadcast: its tags are what
//! RTMP carries, so [`crate::rtmp`] sends them as they are.

use std::io::{self, Read};

pub const AUDIO: u8 = 8;
pub const VIDEO: u8 = 9;
pub const DATA: u8 = 18;

/// A larger tag is no picture of ours.
const MOST: usize = 32 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub kind: u8,
    /// Milliseconds since the start.
    pub ms: u32,
    pub data: Vec<u8>,
}

impl Tag {
    /// What a decoder needs first (H.264's and AAC's sequence headers).
    pub fn is_header(&self) -> bool {
        match (self.kind, self.data.as_slice()) {
            (VIDEO, [a, 0, ..]) => a & 0x0f == 7,
            (AUDIO, [a, 0, ..]) => a >> 4 == 10,
            _ => false,
        }
    }

    /// A picture that needs none before it.
    pub fn is_key(&self) -> bool {
        self.kind == VIDEO && !self.is_header() && self.data.first().is_some_and(|a| a >> 4 == 1)
    }
}

/// The tags of an FLV stream, one after another.
pub struct Tags<R> {
    from: R,
    begun: bool,
}

impl<R: Read> Tags<R> {
    pub fn new(from: R) -> Tags<R> {
        Tags { from, begun: false }
    }

    /// The next one; `None` at the end of the stream.
    pub fn read(&mut self) -> io::Result<Option<Tag>> {
        let bad = |what| Err(io::Error::new(io::ErrorKind::InvalidData, what));
        if !self.begun {
            // "FLV", version, flags, header size; then the size before the first tag.
            let mut h = [0u8; 9];
            self.from.read_exact(&mut h)?;
            if &h[..3] != b"FLV" {
                return bad("not an FLV stream");
            }
            let extra = u32::from_be_bytes([h[5], h[6], h[7], h[8]]).saturating_sub(9).min(1024);
            io::copy(&mut (&mut self.from).take(extra as u64 + 4), &mut io::sink())?;
            self.begun = true;
        }
        let mut h = [0u8; 11];
        match self.from.read_exact(&mut h) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            r => r?,
        }
        let size = u32::from_be_bytes([0, h[1], h[2], h[3]]) as usize;
        if size > MOST {
            return bad("an FLV tag too large");
        }
        // The high byte of the time comes last.
        let ms = u32::from_be_bytes([h[7], h[4], h[5], h[6]]);
        let mut data = vec![0; size + 4];
        self.from.read_exact(&mut data)?;
        data.truncate(size);
        Ok(Some(Tag { kind: h[0] & 0x1f, ms, data }))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// `tags` as ffmpeg writes them.
    pub fn stream(tags: &[Tag]) -> Vec<u8> {
        let mut v = b"FLV\x01\x05\0\0\0\x09\0\0\0\0".to_vec();
        for t in tags {
            let (n, ms) = ((t.data.len() as u32).to_be_bytes(), t.ms.to_be_bytes());
            v.extend([t.kind, n[1], n[2], n[3], ms[1], ms[2], ms[3], ms[0], 0, 0, 0]);
            v.extend(&t.data);
            v.extend((t.data.len() as u32 + 11).to_be_bytes());
        }
        v
    }

    #[test]
    fn tags_come_back_with_their_long_times() {
        let tags = [
            Tag { kind: VIDEO, ms: 0, data: vec![0x17, 0, 0, 0, 0, 1] },
            Tag { kind: AUDIO, ms: 0, data: vec![0xaf, 0, 0x11, 0x90] },
            Tag { kind: VIDEO, ms: 0x0102_0304, data: vec![0x17, 1, 0, 0, 0, 9] },
            Tag { kind: VIDEO, ms: 0x0102_0305, data: vec![0x27, 1, 0, 0, 0, 9] },
        ];
        let bytes = stream(&tags);
        let mut r = Tags::new(&bytes[..]);
        for t in &tags {
            assert_eq!(r.read().unwrap().as_ref(), Some(t));
        }
        assert_eq!(r.read().unwrap(), None);
        let looks: Vec<_> = tags.iter().map(|t| (t.is_header(), t.is_key())).collect();
        assert_eq!(looks, [(true, false), (true, false), (false, true), (false, false)]);
        assert!(Tags::new(&b"nothing like it"[..]).read().is_err());
    }
}
