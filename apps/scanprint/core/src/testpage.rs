//! The test page: one A4 PDF made here, with the printer's name, the time,
//! colour patches, a grey ramp and a frame near the page's edges, so one
//! sheet shows whether colour, greys and margins come out right.
//!
//! Text is set in the PDF's standard Helvetica (no font to embed), so it is
//! limited to Latin-1; anything else in a printer's name prints as `?`.

/// A4 in points.
const W: f32 = 595.0;
const H: f32 = 842.0;

/// The test page for `printer` (its shown name), stamped with `when`.
pub fn pdf(printer: &str, when: &str) -> Vec<u8> {
    let mut c = String::new();
    // Frame 1 cm in from every edge, and corner ticks at 5 mm.
    c.push_str("0.6 w 0 0 0 RG 28.35 28.35 538.3 785.3 re S\n");
    for (x, y) in [(14.2, 14.2), (W - 14.2, 14.2), (14.2, H - 14.2), (W - 14.2, H - 14.2)] {
        c.push_str(&format!("{} {} m {} {} l S {} {} m {} {} l S\n", x - 6.0, y, x + 6.0, y, x, y - 6.0, x, y + 6.0));
    }
    // Title and details.
    text(&mut c, 64.0, 760.0, 28.0, "Lite test page");
    text(&mut c, 64.0, 728.0, 13.0, &format!("Printer: {printer}"));
    if !when.trim().is_empty() {
        text(&mut c, 64.0, 710.0, 13.0, &format!("Printed: {}", when.trim()));
    }
    text(&mut c, 64.0, 680.0, 11.0, "If this page looks right, the printer works: colours below, greys from white");
    text(&mut c, 64.0, 666.0, 11.0, "to black, and a frame 1 cm from every edge.");
    // Colour patches: cyan, magenta, yellow, black, red, green, blue.
    let colours = [(0.0, 0.68, 0.94), (0.93, 0.0, 0.55), (1.0, 0.95, 0.0), (0.0, 0.0, 0.0), (0.9, 0.1, 0.1), (0.1, 0.65, 0.2), (0.1, 0.3, 0.85)];
    for (i, (r, g, b)) in colours.iter().enumerate() {
        let x = 64.0 + i as f32 * 68.0;
        c.push_str(&format!("{r} {g} {b} rg {x} 520 60 110 re f\n"));
    }
    // Grey ramp, 11 steps.
    for i in 0..11 {
        let v = 1.0 - i as f32 / 10.0;
        let x = 64.0 + i as f32 * 42.5;
        c.push_str(&format!("{v} {v} {v} rg {x} 430 42.5 60 re f\n"));
    }
    c.push_str("0 0 0 RG 0.6 w 64 430 467.5 60 re S\n");
    // Fine lines: 0.25 pt to 2 pt.
    for (i, w) in [0.25, 0.5, 1.0, 2.0].iter().enumerate() {
        let y = 380.0 - i as f32 * 14.0;
        c.push_str(&format!("0 0 0 RG {w} w 64 {y} m 531.5 {y} l S\n"));
    }
    text(&mut c, 64.0, 280.0, 9.0, "Made by Lite Scan & Print.");
    document(&c)
}

fn text(c: &mut String, x: f32, y: f32, size: f32, s: &str) {
    c.push_str(&format!("0 0 0 rg BT /F1 {size} Tf {x} {y} Td ({}) Tj ET\n", escape(s)));
}

/// A PDF string literal's body, in WinAnsi (Latin-1 for these characters).
fn escape(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '(' | ')' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            ' '..='~' => out.push(ch),
            '\u{a0}'..='\u{ff}' => out.push_str(&format!("\\{:03o}", ch as u32)),
            _ => out.push('?'),
        }
    }
    out
}

/// Wrap one page's content stream in a complete PDF.
fn document(content: &str) -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {W} {H}] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"),
        format!("<< /Length {} >>\nstream\n{content}endstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_pdf_with_the_printer_named() {
        let pdf = pdf("Office (2nd floor)", "10 Dec 2026 12:00");
        let s = String::from_utf8_lossy(&pdf);
        assert!(s.starts_with("%PDF-1.4"));
        assert!(s.contains("Office \\(2nd floor\\)"));
        assert!(s.trim_end().ends_with("%%EOF"));
        // The xref offset points at "xref".
        let at: usize = s.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(s[at..].starts_with("xref"));
    }

    #[test]
    fn text_outside_latin1_prints_as_question_marks() {
        assert_eq!(escape("Café Ж"), "Caf\\351 ?");
    }
}
