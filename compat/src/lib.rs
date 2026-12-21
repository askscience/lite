//! The parts of LiteAura's plugin SDK that cores ported to Lite use, without the
//! LiteAura host: the error type, small text helpers, with the `db` feature the
//! synchronous SQLite layer (plus a migration runner), and with the `office`
//! feature the OpenDocument codecs (ODT, ODS, ODP).
//!
//! `scripts/port-plugin.py` rewrites `shiny_plugin_sdk::errors`, `::util`, `::db`,
//! `::odt`, `::ods`, `::odp`, `::odp_spec`, `::services::is_family_child` and `::services::percent_encode` paths in a
//! detached core to `lite_compat`. Copied from LiteAura's `crates/shiny-plugin-sdk`.

#[cfg(feature = "db")]
pub mod db;
#[cfg(not(feature = "db"))]
#[path = "value.rs"]
pub mod db;
pub mod errors;
pub mod services;
pub mod util;
#[cfg(feature = "office")]
pub mod odp;
#[cfg(feature = "office")]
pub mod odp_spec;
#[cfg(feature = "office")]
pub mod ods;
#[cfg(feature = "office")]
pub mod odt;

pub use db::Value as DbValue;
#[cfg(feature = "db")]
pub use db::Db;
pub use errors::AppError;

/// Largest `content.xml` an OpenDocument codec reads.
#[cfg(feature = "office")]
pub const MAX_ODF_CONTENT_XML: usize = 32 * 1024 * 1024;

/// Reads one ZIP entry as UTF-8 with a hard size cap (declared size first, then
/// the actual read).
#[cfg(feature = "office")]
pub fn read_zip_text_capped(
    bytes: &[u8],
    entry: &str,
    max: usize,
) -> Result<String, AppError> {
    use std::io::Read;

    let reader = std::io::Cursor::new(bytes.to_vec());
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|e| AppError::BadRequest(format!("not a valid ODF archive: {e}")))?;
    let mut file = archive
        .by_name(entry)
        .map_err(|e| AppError::BadRequest(format!("missing {entry}: {e}")))?;
    if file.size() as usize > max {
        return Err(AppError::BadRequest(format!(
            "{entry} is too large to open"
        )));
    }
    let mut buf = Vec::new();
    file.by_ref()
        .take(max as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| AppError::BadRequest(format!("failed to read {entry}: {e}")))?;
    if buf.len() > max {
        return Err(AppError::BadRequest(format!(
            "{entry} expands beyond the size limit"
        )));
    }
    String::from_utf8(buf)
        .map_err(|e| AppError::BadRequest(format!("{entry} is not valid UTF-8: {e}")))
}
