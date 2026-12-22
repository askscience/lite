//! The core of lite-scanprint. Printing and scanning without drivers, the same
//! on every distribution:
//!
//! - [`mdns`]: devices that announce themselves on the network (DNS-SD),
//!   without avahi; [`discover`]: what they are, and `ipp-usb`'s USB ones;
//! - [`direct`]: a printer spoken to in IPP over HTTP; [`printers`]: the
//!   printers of this user, with the queues of CUPS where there is one;
//! - [`doc`], [`raster`]: a document in a form the printer takes (its PDF as it
//!   is, or its pages as PWG or Apple raster);
//! - [`jobs`]: what was printed without CUPS, which keeps its own queue;
//! - [`escl`]: network and `ipp-usb` scanners; [`sane`]: the older ones,
//!   through `scanimage` where it is installed; [`scan`]: one over both;
//! - [`pages`]: scanned pages kept until saved;
//! - [`admin`], [`testpage`]: LiteAura's, for CUPS queues and the test page.
//!
//! `discover`, `admin`, `sane`, `pages` and `testpage` began as LiteAura's
//! `plugins/scanprint`; this copy is Lite's own.

pub mod admin;
pub mod direct;
pub mod discover;
pub mod doc;
pub mod escl;
pub mod jobs;
pub mod mdns;
pub mod pages;
pub mod printers;
pub mod raster;
pub mod sane;
pub mod scan;
#[cfg(any(test, feature = "sim"))]
pub mod sim;
pub mod testpage;

pub use shiny_print::{media_label, parse_pages, Error, Job, JobState, Marker, PrintOptions, Printer, PrinterState, Sides};

/// The HTTP client for printers and scanners. Their TLS certificates are
/// signed by themselves (CUPS trusts them the same way), so they are taken as
/// they come: this client never talks to anything but devices.
pub(crate) fn http() -> &'static reqwest::blocking::Client {
    static C: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(concat!("Lite-ScanPrint/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(4))
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default()
    })
}
