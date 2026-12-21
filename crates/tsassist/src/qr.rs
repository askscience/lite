//! QR code modules for a URL, for UIs that draw it themselves.

/// A square QR code: `width` × `width` modules, row-major, `true` = dark.
/// No quiet zone; leave four modules of margin when drawing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    pub dark: Vec<bool>,
}

impl QrMatrix {
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.dark.get(y * self.width + x).copied().unwrap_or(false)
    }
}

pub fn qr_matrix(text: &str) -> Option<QrMatrix> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    Some(QrMatrix { width, dark })
}

#[cfg(test)]
mod tests {
    #[test]
    fn encodes_a_login_url() {
        let m = super::qr_matrix("https://login.tailscale.com/a/0123456789ab").unwrap();
        assert_eq!(m.dark.len(), m.width * m.width);
        assert!(m.is_dark(0, 0), "finder pattern corner");
    }
}
