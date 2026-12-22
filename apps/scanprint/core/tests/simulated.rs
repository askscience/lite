//! Printing and scanning end to end against the simulators on localhost: no
//! real device is ever looked for (`LITE_MDNS_ADDR`, `LITE_CUPS_SOCKET` and
//! `LITE_SCANIMAGE` name simulated or missing ones).
#![cfg(feature = "sim")]

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use lite_scanprint_core::jobs::Jobs;
use lite_scanprint_core::pages::{Format, Pages};
use lite_scanprint_core::printers::{self, Book};
use lite_scanprint_core::sane::{ModeKind, ScanError, SourceKind};
use lite_scanprint_core::scan::{self, Ask};
use lite_scanprint_core::sim::Sim;
use lite_scanprint_core::{discover, raster, testpage, JobState, PrintOptions, Sides};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lite-scanprint-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// One test: they share the environment.
#[test]
fn everything_with_the_simulators() {
    let sim = Sim::start(&["image/pwg-raster", "image/jpeg"]);
    std::env::set_var("LITE_MDNS_ADDR", sim.mdns.to_string());
    std::env::set_var("LITE_CUPS_SOCKET", "/nonexistent/cups.sock");
    std::env::set_var("LITE_SCANIMAGE", "/nonexistent/scanimage");
    let d = dir("all");

    // Found, added, listed.
    let found = discover::find_printers();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].uri.as_str(), found[0].name.as_str(), found[0].location.as_str()), (sim.printer().as_str(), "Lite Simulator", "Desk"));
    let mut book = Book::load(&d.join("printers.json"));
    let id = book.add(&found[0], &[]).unwrap();
    assert_eq!(id, "Lite_Simulator");
    assert!(book.not_added(found.clone(), &[]).is_empty());
    let list = book.list();
    assert_eq!(list.len(), 1);
    let p = &list[0];
    assert!(p.printer.is_default && p.printer.color && p.printer.duplex && !p.is_cups());
    assert_eq!(p.printer.markers.iter().map(|m| m.level).collect::<Vec<_>>(), [Some(72), Some(18)]);

    // Printed as raster, two-sided, two copies.
    let mut jobs = Jobs::load(&d.join("jobs.json"));
    let pdf = Arc::new(testpage::pdf("Sim", "now"));
    let o = PrintOptions { title: "Test page".into(), copies: 2, sides: Some(Sides::LongEdge), color: Some(true), ..Default::default() };
    let mut steps = Vec::new();
    let job = printers::print(p, pdf.clone(), &o, &mut jobs, &mut |i, n| {
        steps.push((i, n));
        true
    })
    .unwrap();
    assert_eq!(steps, [(0, 1), (1, 1)]);
    {
        let s = sim.state.lock().unwrap();
        let got = &s.printed[0];
        assert_eq!((got.title.as_str(), got.format.as_str(), got.media.as_str(), got.sides.as_str(), got.copies), ("Test page", "image/pwg-raster", "iso_a4_210x297mm", "two-sided-long-edge", 2));
        let page = raster::pwg_read(&got.data).unwrap().remove(0);
        assert_eq!((page.width, page.height, page.color), (2480, 3508, true));
    }

    // The queue follows it to its end.
    let q = printers::queue(&book, &mut jobs, false);
    assert_eq!((q.len(), q[0].id, q[0].state), (1, job, JobState::Printing));
    sim.state.lock().unwrap().done = true;
    assert_eq!(jobs.refresh().len(), 1);
    assert!(!jobs.active());
    assert_eq!(printers::queue(&book, &mut jobs, true)[0].state, JobState::Completed);
    sim.state.lock().unwrap().done = false;
    let job = printers::print(p, pdf.clone(), &o, &mut jobs, &mut |_, _| true).unwrap();
    jobs.cancel(&id, job).unwrap();
    assert_eq!(printers::queue(&book, &mut jobs, true)[0].state, JobState::Canceled);

    // One that reads PDF gets the PDF.
    sim.state.lock().unwrap().formats.push("application/pdf".into());
    let list = book.list();
    printers::print(&list[0], pdf.clone(), &o, &mut jobs, &mut |_, _| panic!("nothing to draw")).unwrap();
    assert_eq!(sim.state.lock().unwrap().printed[2].data, *pdf);

    // A stopped job never reaches the printer.
    let o = PrintOptions { pages: vec![(1, 1)], ..o };
    assert!(printers::print(&list[0], pdf, &o, &mut jobs, &mut |_, _| false).is_err());
    assert_eq!(sim.state.lock().unwrap().printed.len(), 3);

    // Gone, it is offline; its queue stays.
    book.printers[0].uri = "ipp://127.0.0.1:1/ipp/print".into();
    assert_eq!(book.list()[0].printer.reasons, ["offline"]);

    // Scanning: preview, a part of the glass, the feeder, black and white.
    let s = scan::list().unwrap();
    assert_eq!((s.len(), s[0].device.as_str(), s[0].name.as_str()), (1, sim.scanner().as_str(), "Lite Simulator MFP"));
    let r = scan::open(&s[0].device).unwrap();
    let no = AtomicBool::new(false);
    let mut pages = Pages::open(d.join("scan")).unwrap();
    r.preview(&mut pages, 1, &no).unwrap();
    let v = pages.preview().unwrap();
    assert_eq!((v.width, v.height), (637, 877));
    let part = Ask { resolution: 150, area: Some([0.0, 0.0, 0.5, 0.25]), ..Ask::default() };
    let made = r.page(&mut pages, &part, &no).unwrap();
    assert_eq!((made[0].width, made[0].height, made[0].dpi, made[0].ext.as_str()), (637, 438, 150, "jpg"));
    assert_eq!(image::open(pages.file(&made[0])).unwrap().to_rgb8().get_pixel(10, 200).0.map(|v| v > 128), [true, false, false]);
    let made = r.page(&mut pages, &Ask { source: Some(SourceKind::Feeder), mode: Some(ModeKind::Lineart), resolution: 75, ..Ask::default() }, &no).unwrap();
    assert_eq!(made.len(), 3);
    assert_eq!(r.page(&mut pages, &Ask { source: Some(SourceKind::Feeder), ..Ask::default() }, &no), Err(ScanError::NoPaper));
    let pdf = pages.save(&d.join("out"), "Scan", Format::Pdf).unwrap();
    assert_eq!(lite_scanprint_core::doc::page_count(&Arc::new(std::fs::read(&pdf[0]).unwrap())), 4);
    let stop = AtomicBool::new(true);
    assert_eq!(r.page(&mut pages, &part, &stop), Err(ScanError::Cancelled));
    // The assistant's scan leaves the window's pages alone.
    std::env::set_var("XDG_CACHE_HOME", d.join("cache"));
    let made = scan::scan_and_save(&r, &Ask { resolution: 75, ..Ask::default() }, &d, Format::Jpeg, "Page", &no).unwrap();
    assert_eq!(made, [d.join("Documents/Scans/Page.jpg")]);
    assert_eq!(pages.list().len(), 4);
    let _ = std::fs::remove_dir_all(d);
}
