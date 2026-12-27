//! The catalogue the release pipeline writes (scripts/release/appstream.py)
//! reads back the way the store needs it: every Lite app, translated, with
//! its tier and its icon in the library.

use std::io::Read;
use std::path::Path;
use std::process::Command;

use lite_store_core::appstream::{xml, Lang};

#[test]
fn reads_the_generated_catalogue() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let out = std::env::temp_dir().join(format!("lite-store-catalog-{}", std::process::id()));
    let run = Command::new("python3").arg(root.join("scripts/release/appstream.py")).arg("catalog").arg(&out).output();
    let Ok(run) = run else {
        eprintln!("python3 missing: skipped");
        return;
    };
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(out.join("lite.xml.gz")).unwrap()).read_to_string(&mut text).unwrap();
    std::fs::remove_dir_all(&out).unwrap();

    let it = xml::read_all(&text, &Lang::new("it_IT.UTF-8"), "lite").unwrap();
    let notes = it.iter().find(|c| c.pkgname == "lite-notes").expect("lite-notes");
    assert_eq!(notes.pkgname, "lite-notes");
    assert_eq!(notes.lite_tier, "minimal");
    assert_eq!(notes.lite_icon, "apps/notes");
    assert_eq!(notes.launchable, "lite-notes.desktop");
    assert!(notes.summary.contains("note"), "Italian summary: {}", notes.summary);
    assert!(!notes.description.is_empty());
    assert!(!notes.releases.is_empty());
    let store = it.iter().find(|c| c.pkgname == "lite-store").expect("lite-store");
    assert_eq!(store.summary, "Trova, installa e aggiorna le app");

    // Every screenshot says its size, a JPEG's too, and its address changes with it.
    let shots: Vec<_> = it.iter().flat_map(|c| &c.screenshots).collect();
    assert!(shots.iter().any(|s| s.url.contains(".jpg")) && shots.iter().any(|s| s.url.contains(".png")));
    assert!(shots.iter().all(|s| s.width > 200 && s.height > 200 && s.url.contains("?v=")), "{shots:?}");

    let en = xml::read_all(&text, &Lang::new("C"), "lite").unwrap();
    assert_eq!(en.iter().find(|c| c.pkgname == "lite-store").unwrap().summary, "Find, install and update apps");
    assert_eq!(en.len(), it.len());
    assert!(en.iter().all(|c| !c.summary.contains(": ")), "summaries without the name prefix");
}
