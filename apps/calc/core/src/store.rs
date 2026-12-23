//! Telling spreadsheet files apart and reading them: .xlsx, .ods, CSV. (LiteAura's
//! table of spreadsheets is the user's files here.)

use lite_compat::errors::AppError;

use crate::workbook::Workbook;


/// What kind of spreadsheet file the bytes are: `xlsx`, `ods`, or None.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    if archive.by_name("xl/workbook.xml").is_ok() {
        return Some("xlsx");
    }
    if archive.by_name("content.xml").is_ok() {
        return Some("ods");
    }
    None
}

/// Read a spreadsheet file (`.xlsx` or `.ods`) into a workbook.
pub fn import_bytes(bytes: &[u8]) -> Result<Workbook, AppError> {
    let wb = match sniff(bytes) {
        Some("xlsx") => crate::xlsx::import(bytes),
        Some(_) => crate::ods_io::import(bytes),
        None => Err("not an .xlsx or .ods file".into()),
    };
    wb.map_err(|e| AppError::BadRequest(format!("Import failed: {e}")))
}

/// A CSV text as a one-sheet workbook (`;` files are decimal-comma).
pub fn import_csv(text: &str, name: &str) -> Workbook {
    let first = text.lines().next().unwrap_or("");
    let (mut commas, mut semis, mut quoted) = (0, 0, false);
    for c in first.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => commas += 1,
            ';' if !quoted => semis += 1,
            _ => {}
        }
    }
    let delim = if semis > commas { ';' } else { ',' };
    let mut sheet = crate::workbook::Sheet::named(name);
    let (mut row, mut col) = (1u32, 0u32);
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let push = |row: u32, col: u32, field: &mut String, sheet: &mut crate::workbook::Sheet| {
        let v = std::mem::take(field);
        let v = v.trim();
        if !v.is_empty() && row <= crate::engine::MAX_ROWS && col < crate::engine::MAX_COLS && sheet.cells.len() < crate::workbook::MAX_CELLS {
            // Decimal-comma numbers in a `;` file read as numbers.
            let stored = if delim == ';' && v.contains(',') && !v.contains('.') && v.replace(',', ".").parse::<f64>().is_ok() {
                v.replace(',', ".")
            } else {
                v.to_string()
            };
            sheet.cells.insert(crate::engine::ref_name(crate::engine::Pos { row, col }), stored);
        }
    };
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            quoted = true;
        } else if c == delim {
            push(row, col, &mut field, &mut sheet);
            col += 1;
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            push(row, col, &mut field, &mut sheet);
            row += 1;
            col = 0;
        } else {
            field.push(c);
        }
    }
    push(row, col, &mut field, &mut sheet);
    sheet.fit();
    Workbook { sheets: vec![sheet], ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_reads_both_delimiters() {
        let wb = import_csv("Nome;Importo\nPane;2,50\n\"a;b\";3\n", "Spesa");
        let s = &wb.sheets[0];
        assert_eq!(s.name, "Spesa");
        assert_eq!(s.cells["B2"], "2.50");
        assert_eq!(s.cells["A3"], "a;b");
        let wb = import_csv("name,amount\r\nbread,2.5", "x");
        assert_eq!(wb.sheets[0].cells["B2"], "2.5");
    }

    #[test]
    fn files_are_told_apart() {
        let wb = Workbook::default();
        assert_eq!(sniff(&crate::xlsx::export(&wb).unwrap()), Some("xlsx"));
        assert_eq!(sniff(&crate::ods_io::export(&wb).unwrap()), Some("ods"));
        assert_eq!(sniff(b"hello"), None);
    }
}
