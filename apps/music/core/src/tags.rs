//! Tag reading (and, only when the user asks, writing) for local audio files,
//! through the pure-Rust `lofty` crate: ID3v2/ID3v1 (MP3, WAV, AIFF), Vorbis
//! comments (FLAC, Ogg Vorbis, Opus), MP4 atoms (M4A/AAC/ALAC), APE, RIFF
//! INFO. Embedded pictures are returned so the caller can cache the front
//! cover; the duration comes from the stream properties.

use std::path::Path;

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, PictureType};
use lofty::prelude::*;
use lofty::tag::items::Timestamp;
use lofty::tag::Tag;

/// File extensions the library indexes (lower-case).
pub const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "m4b", "mp4", "aac", "alac", "wav", "wave",
    "aif", "aiff", "ape", "wv", "mpc",
];

pub fn is_audio_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// The MIME type a browser `<audio>` element wants for a file.
pub fn mime_for(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/ogg; codecs=opus",
        "m4a" | "m4b" | "mp4" | "alac" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" | "wave" => "audio/wav",
        "aif" | "aiff" => "audio/aiff",
        "wv" => "audio/x-wavpack",
        "ape" => "audio/x-ape",
        _ => "application/octet-stream",
    }
}

/// An embedded picture: its bytes and the file extension for its format.
#[derive(Debug, Clone)]
pub struct Cover {
    pub data: Vec<u8>,
    pub ext: &'static str,
}

#[derive(Debug, Clone, Default)]
pub struct TrackTags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: i64,
    pub track_no: i64,
    pub disc_no: i64,
    pub duration_ms: i64,
    pub bitrate: i64,
    pub cover: Option<Cover>,
}

fn clean(s: Option<impl AsRef<str>>) -> String {
    s.map(|v| {
        v.as_ref()
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(300)
            .collect()
    })
    .unwrap_or_default()
}

fn picture_ext(mime: Option<&MimeType>, data: &[u8]) -> Option<&'static str> {
    match mime {
        Some(MimeType::Png) => Some("png"),
        Some(MimeType::Jpeg) => Some("jpg"),
        Some(MimeType::Gif) => Some("gif"),
        Some(MimeType::Bmp) => Some("bmp"),
        _ => sniff_image(data),
    }
}

/// The format of an image from its first bytes (JPEG, PNG, GIF, WebP).
pub fn sniff_image(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if data.starts_with(b"GIF8") {
        Some("gif")
    } else if data.len() > 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// "1", "1/12", "01" → 1.
fn leading_number(s: &str) -> i64 {
    let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().unwrap_or(0)
}

/// Read one file's tags and stream properties.
pub fn read_tags(path: &Path) -> Result<TrackTags, String> {
    let tagged = lofty::read_from_path(path).map_err(|e| e.to_string())?;
    let props = tagged.properties();
    let mut out = TrackTags {
        duration_ms: props.duration().as_millis().min(i64::MAX as u128) as i64,
        bitrate: props.audio_bitrate().unwrap_or(0) as i64,
        ..Default::default()
    };
    // The format's main tag first, then whatever else the file carries
    // (an MP3 with only ID3v1, a FLAC with an ID3v2 block in front).
    let mut tags: Vec<&Tag> = Vec::new();
    if let Some(primary) = tagged.primary_tag() {
        tags.push(primary);
    }
    for tag in tagged.tags() {
        if !tags.iter().any(|t| std::ptr::eq(*t, tag)) {
            tags.push(tag);
        }
    }
    for tag in tags {
        if out.title.is_empty() {
            out.title = clean(tag.title());
        }
        if out.artist.is_empty() {
            out.artist = clean(tag.artist());
        }
        if out.album.is_empty() {
            out.album = clean(tag.album());
        }
        if out.album_artist.is_empty() {
            out.album_artist = clean(tag.get_string(ItemKey::AlbumArtist));
        }
        if out.genre.is_empty() {
            out.genre = clean(tag.genre());
        }
        if out.year == 0 {
            out.year = tag
                .date()
                .map(|d| d.year as i64)
                .or_else(|| tag.get_string(ItemKey::Year).map(leading_number))
                .or_else(|| tag.get_string(ItemKey::OriginalReleaseDate).map(leading_number))
                .unwrap_or(0);
        }
        if out.track_no == 0 {
            out.track_no = tag
                .track()
                .map(i64::from)
                .or_else(|| tag.get_string(ItemKey::TrackNumber).map(leading_number))
                .unwrap_or(0);
        }
        if out.disc_no == 0 {
            out.disc_no = tag
                .disk()
                .map(i64::from)
                .or_else(|| tag.get_string(ItemKey::DiscNumber).map(leading_number))
                .unwrap_or(0);
        }
        if out.cover.is_none() {
            let pictures = tag.pictures();
            let front = pictures
                .iter()
                .find(|p| p.pic_type() == PictureType::CoverFront)
                .or_else(|| pictures.first());
            if let Some(pic) = front {
                if !pic.data().is_empty() && pic.data().len() <= 16 * 1024 * 1024 {
                    if let Some(ext) = picture_ext(pic.mime_type(), pic.data()) {
                        out.cover = Some(Cover { data: pic.data().to_vec(), ext });
                    }
                }
            }
        }
    }
    // Some ID3 genres are "(17)" or "17": the ID3v1 numeric table.
    out.genre = normalise_genre(&out.genre);
    Ok(out)
}

const ID3V1_GENRES: &[&str] = &[
    "Blues", "Classic Rock", "Country", "Dance", "Disco", "Funk", "Grunge", "Hip-Hop", "Jazz",
    "Metal", "New Age", "Oldies", "Other", "Pop", "R&B", "Rap", "Reggae", "Rock", "Techno",
    "Industrial", "Alternative", "Ska", "Death Metal", "Pranks", "Soundtrack", "Euro-Techno",
    "Ambient", "Trip-Hop", "Vocal", "Jazz+Funk", "Fusion", "Trance", "Classical", "Instrumental",
    "Acid", "House", "Game", "Sound Clip", "Gospel", "Noise", "Alternative Rock", "Bass", "Soul",
    "Punk", "Space", "Meditative", "Instrumental Pop", "Instrumental Rock", "Ethnic", "Gothic",
    "Darkwave", "Techno-Industrial", "Electronic", "Pop-Folk", "Eurodance", "Dream",
    "Southern Rock", "Comedy", "Cult", "Gangsta", "Top 40", "Christian Rap", "Pop/Funk", "Jungle",
    "Native American", "Cabaret", "New Wave", "Psychedelic", "Rave", "Showtunes", "Trailer",
    "Lo-Fi", "Tribal", "Acid Punk", "Acid Jazz", "Polka", "Retro", "Musical", "Rock & Roll",
    "Hard Rock",
];

pub fn normalise_genre(raw: &str) -> String {
    let s = raw.trim();
    let inner = s.strip_prefix('(').and_then(|r| r.split_once(')')).map(|(n, rest)| (n, rest.trim()));
    if let Some((num, rest)) = inner {
        if !rest.is_empty() {
            return rest.to_string();
        }
        if let Ok(n) = num.parse::<usize>() {
            return ID3V1_GENRES.get(n).map(|g| g.to_string()).unwrap_or_default();
        }
    }
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(n) = s.parse::<usize>() {
            return ID3V1_GENRES.get(n).map(|g| g.to_string()).unwrap_or_default();
        }
    }
    s.to_string()
}

/// Values the user asked to write into a file's tags. `None` leaves a field
/// alone; `Some("")` (or 0) removes it.
#[derive(Debug, Clone, Default)]
pub struct TagEdits {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    /// The licence's name (written as the copyright message) and its URL
    /// (the copyright URL, and the licence field where the format has one):
    /// set for tracks downloaded from Discover.
    pub license: Option<String>,
    pub license_url: Option<String>,
}

impl TagEdits {
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.artist.is_none()
            && self.album.is_none()
            && self.album_artist.is_none()
            && self.genre.is_none()
            && self.year.is_none()
            && self.track_no.is_none()
            && self.disc_no.is_none()
            && self.license.is_none()
            && self.license_url.is_none()
    }
}

/// Write `edits` into the file's main tag (creating it when the file has
/// none). Only ever called on an explicit request from the user.
pub fn write_tags(path: &Path, edits: &TagEdits) -> Result<(), String> {
    let mut tagged = lofty::read_from_path(path).map_err(|e| e.to_string())?;
    if tagged.primary_tag().is_none() {
        let tag_type = tagged.primary_tag_type();
        tagged.insert_tag(Tag::new(tag_type));
    }
    let tag = tagged
        .primary_tag_mut()
        .ok_or_else(|| "this file cannot hold tags".to_string())?;
    let text = |tag: &mut Tag, value: &Option<String>, set: fn(&mut Tag, String), remove: fn(&mut Tag)| {
        if let Some(v) = value {
            let v = v.trim();
            if v.is_empty() {
                remove(tag);
            } else {
                set(tag, v.to_string());
            }
        }
    };
    text(tag, &edits.title, |t, v| t.set_title(v), |t| t.remove_title());
    text(tag, &edits.artist, |t, v| t.set_artist(v), |t| t.remove_artist());
    text(tag, &edits.album, |t, v| t.set_album(v), |t| t.remove_album());
    text(tag, &edits.genre, |t, v| t.set_genre(v), |t| t.remove_genre());
    if let Some(v) = &edits.album_artist {
        if v.trim().is_empty() {
            tag.remove_key(ItemKey::AlbumArtist);
        } else {
            tag.insert_text(ItemKey::AlbumArtist, v.trim().to_string());
        }
    }
    if let Some(year) = edits.year {
        if year > 0 && year < 10000 {
            tag.set_date(Timestamp { year: year as u16, ..Default::default() });
        } else {
            tag.remove_date();
        }
    }
    if let Some(n) = edits.track_no {
        if n > 0 {
            tag.set_track(n as u32);
        } else {
            tag.remove_track();
        }
    }
    if let Some(n) = edits.disc_no {
        if n > 0 {
            tag.set_disk(n as u32);
        } else {
            tag.remove_disk();
        }
    }
    if let Some(v) = edits.license.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        tag.insert_text(ItemKey::CopyrightMessage, v.to_string());
    }
    if let Some(v) = edits.license_url.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        // A URL frame where the format has one (ID3 WCOP), a text field
        // elsewhere; formats with neither simply skip it.
        let _ = tag.insert(lofty::tag::TagItem::new(ItemKey::CopyrightUrl, lofty::tag::ItemValue::Locator(v.to_string())));
        let _ = tag.insert_text(ItemKey::License, v.to_string());
    }
    tag.save_to_path(path, WriteOptions::default()).map_err(|e| e.to_string())
}

/// "01 - Artist - Title.mp3" → (Some("Artist"), "Title"); used when a file has
/// no title tag, both for display and for the online lookup.
pub fn guess_from_filename(path: &Path) -> (Option<String>, String) {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").replace('_', " ");
    // Drop a leading track number ("01 ", "01. ", "1 - ").
    let trimmed = stem.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = if trimmed.len() != stem.len() {
        trimmed.trim_start_matches(['.', '-', ' ', ')']).trim()
    } else {
        stem.trim()
    };
    let rest = if rest.is_empty() { stem.trim() } else { rest };
    match rest.split_once(" - ") {
        Some((a, t)) if !a.trim().is_empty() && !t.trim().is_empty() => {
            (Some(a.trim().to_string()), t.trim().to_string())
        }
        _ => (None, rest.to_string()),
    }
}

#[cfg(test)]
pub mod fixtures {
    //! Small, valid audio files built in memory for the tests: a PCM WAV, an
    //! MPEG-1 Layer III stream of silent frames and a FLAC stream header.

    /// A mono 16-bit PCM WAV of `ms` milliseconds of silence at 8 kHz.
    pub fn wav(ms: u32) -> Vec<u8> {
        let rate = 8000u32;
        let samples = rate * ms / 1000;
        let data_len = samples * 2;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // mono
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * 2).to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        v.resize(v.len() + data_len as usize, 0);
        v
    }

    /// `frames` MPEG-1 Layer III frames, 128 kbit/s, 44.1 kHz, stereo
    /// (417 bytes each, about 26 ms).
    pub fn mp3(frames: usize) -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..frames {
            v.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
            v.resize(v.len() + 413, 0);
        }
        v
    }

    /// A FLAC stream: the marker and a STREAMINFO block for `seconds` of
    /// 44.1 kHz 16-bit stereo, with no audio frames (enough for tags).
    pub fn flac(seconds: u64) -> Vec<u8> {
        let mut v = b"fLaC".to_vec();
        v.push(0x80); // last metadata block, type 0 (STREAMINFO)
        v.extend_from_slice(&[0, 0, 34]);
        v.extend_from_slice(&4096u16.to_be_bytes()); // min block size
        v.extend_from_slice(&4096u16.to_be_bytes()); // max block size
        v.extend_from_slice(&[0, 0, 0]); // min frame size
        v.extend_from_slice(&[0, 0, 0]); // max frame size
        let rate: u64 = 44100;
        let total = rate * seconds;
        // 20 bits rate, 3 bits channels-1, 5 bits bps-1, 36 bits total samples.
        let packed: u64 = (rate << 44) | (1u64 << 41) | (15u64 << 36) | total;
        v.extend_from_slice(&packed.to_be_bytes());
        v.extend_from_slice(&[0u8; 16]); // MD5
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::tag::TagType;

    fn write_with_tag(path: &Path, bytes: &[u8], tag_type: TagType, fill: impl Fn(&mut Tag)) {
        std::fs::write(path, bytes).unwrap();
        let mut tag = Tag::new(tag_type);
        fill(&mut tag);
        tag.save_to_path(path, WriteOptions::default()).unwrap();
    }

    fn png() -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        v.extend_from_slice(&[0, 0, 0, 13]);
        v.extend_from_slice(b"IHDR");
        v.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xDE]);
        v
    }

    #[test]
    fn id3v2_tags_and_cover_are_read_from_an_mp3() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.mp3");
        write_with_tag(&path, &fixtures::mp3(40), TagType::Id3v2, |t| {
            t.set_title("Blue in Green".into());
            t.set_artist("Miles Davis".into());
            t.set_album("Kind of Blue".into());
            t.set_genre("Jazz".into());
            t.set_track(3);
            t.set_disk(1);
            t.insert_text(ItemKey::AlbumArtist, "Miles Davis".into());
            t.set_date(Timestamp { year: 1959, ..Default::default() });
            t.push_picture(
                lofty::picture::Picture::unchecked(png())
                    .pic_type(PictureType::CoverFront)
                    .mime_type(MimeType::Png)
                    .build(),
            );
        });
        let tags = read_tags(&path).unwrap();
        assert_eq!(tags.title, "Blue in Green");
        assert_eq!(tags.artist, "Miles Davis");
        assert_eq!(tags.album, "Kind of Blue");
        assert_eq!(tags.album_artist, "Miles Davis");
        assert_eq!(tags.genre, "Jazz");
        assert_eq!(tags.year, 1959);
        assert_eq!(tags.track_no, 3);
        assert_eq!(tags.disc_no, 1);
        assert!(tags.duration_ms > 900 && tags.duration_ms < 1200, "duration {}", tags.duration_ms);
        let cover = tags.cover.expect("embedded cover");
        assert_eq!(cover.ext, "png");
        assert!(cover.data.starts_with(b"\x89PNG"));
    }

    #[test]
    fn vorbis_comments_are_read_from_a_flac() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.flac");
        write_with_tag(&path, &fixtures::flac(5), TagType::VorbisComments, |t| {
            t.set_title("Clair de lune".into());
            t.set_artist("Debussy".into());
            t.set_album("Suite bergamasque".into());
            t.insert_text(ItemKey::TrackNumber, "3/4".into());
        });
        let tags = read_tags(&path).unwrap();
        assert_eq!(tags.title, "Clair de lune");
        assert_eq!(tags.artist, "Debussy");
        assert_eq!(tags.album, "Suite bergamasque");
        assert_eq!(tags.track_no, 3);
        assert_eq!(tags.duration_ms, 5000);
    }

    #[test]
    fn a_wav_without_tags_still_has_a_duration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("01 - Nina Simone - Sinnerman.wav");
        std::fs::write(&path, fixtures::wav(1500)).unwrap();
        let tags = read_tags(&path).unwrap();
        assert!(tags.title.is_empty());
        assert_eq!(tags.duration_ms, 1500);
        assert_eq!(guess_from_filename(&path), (Some("Nina Simone".into()), "Sinnerman".into()));
    }

    #[test]
    fn tags_are_written_only_through_write_tags() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.mp3");
        std::fs::write(&path, fixtures::mp3(10)).unwrap();
        assert!(read_tags(&path).unwrap().title.is_empty());
        write_tags(
            &path,
            &TagEdits { title: Some("Found".into()), year: Some(2001), ..Default::default() },
        )
        .unwrap();
        let tags = read_tags(&path).unwrap();
        assert_eq!(tags.title, "Found");
        assert_eq!(tags.year, 2001);
    }

    #[test]
    fn id3v1_numeric_genres_and_filenames() {
        assert_eq!(normalise_genre("(8)"), "Jazz");
        assert_eq!(normalise_genre("17"), "Rock");
        assert_eq!(normalise_genre("(13)Pop"), "Pop");
        assert_eq!(normalise_genre("Shoegaze"), "Shoegaze");
        assert_eq!(guess_from_filename(Path::new("/m/Track_07.mp3")), (None, "Track 07".into()));
        assert_eq!(guess_from_filename(Path::new("/m/05. So What.flac")), (None, "So What".into()));
        assert!(is_audio_path(Path::new("a/B.FLAC")));
        assert!(!is_audio_path(Path::new("a/cover.jpg")));
    }
}
