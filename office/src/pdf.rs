//! A PDF of drawn pages: what Impress exports and Calc prints. Each page is a picture
//! made by the app's own painter, so the paper shows what the screen does.

use lite_ui::tiny_skia::Pixmap;

pub struct Pdf {
    out: Vec<u8>,
    at: Vec<usize>,
    pages: usize,
    title: String,
}

impl Pdf {
    pub fn new(title: &str) -> Pdf {
        // The catalog, the page tree and the title take 1 to 3 and are written last.
        Pdf { out: b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec(), at: vec![0; 3], pages: 0, title: title.into() }
    }

    fn object(&mut self, id: usize, body: &[u8]) {
        self.at.resize(self.at.len().max(id), 0);
        self.at[id - 1] = self.out.len();
        self.out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        self.out.extend_from_slice(body);
        self.out.extend_from_slice(b"\nendobj\n");
    }

    /// Adds an opaque page of `w` by `h` points.
    pub fn page(&mut self, pm: &Pixmap, w: f32, h: f32) -> Result<(), String> {
        let rgb: Vec<u8> = pm.data().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92).encode(&rgb, pm.width(), pm.height(), image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
        drop(rgb);
        let id = 4 + self.pages * 3;
        self.pages += 1;
        self.object(id, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R /Resources << /XObject << /S {} 0 R >> >> >>", id + 1, id + 2).as_bytes());
        let draw = format!("q {w} 0 0 {h} 0 0 cm /S Do Q");
        self.object(id + 1, format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()).as_bytes());
        let mut img = format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n", pm.width(), pm.height(), jpeg.len()).into_bytes();
        img.extend_from_slice(&jpeg);
        img.extend_from_slice(b"\nendstream");
        self.object(id + 2, &img);
        Ok(())
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.object(1, b"<< /Type /Catalog /Pages 2 0 R >>");
        let kids: Vec<String> = (0..self.pages).map(|i| format!("{} 0 R", 4 + i * 3)).collect();
        self.object(2, format!("<< /Type /Pages /Count {} /Kids [{}] >>", self.pages, kids.join(" ")).as_bytes());
        // A title in any script: UTF-16 with its mark.
        let hex: String = self.title.encode_utf16().map(|u| format!("{u:04X}")).collect();
        self.object(3, format!("<< /Title <FEFF{hex}> /Producer (Lite) >>").as_bytes());
        let start = self.out.len();
        let n = self.at.len() + 1;
        self.out.extend_from_slice(format!("xref\n0 {n}\n0000000000 65535 f \n").as_bytes());
        for a in &self.at {
            self.out.extend_from_slice(format!("{a:010} 00000 n \n").as_bytes());
        }
        self.out.extend_from_slice(format!("trailer\n<< /Size {n} /Root 1 0 R /Info 3 0 R >>\nstartxref\n{start}\n%%EOF\n").as_bytes());
        self.out
    }
}
