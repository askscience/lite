//! An icon that is not in its set's `index.json` is never found: the file is there and
//! the button stays empty.

use std::collections::HashSet;
use std::path::Path;

#[test]
fn every_icon_is_in_its_index() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../icons");
    for set in ["base", "infinity", "infinity-dark", "frostedglass"] {
        let dir = root.join(set);
        let index: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("index.json")).unwrap()).unwrap();
        let names: HashSet<&str> = index["names"].as_object().unwrap().values().flat_map(|g| g.as_array().unwrap()).filter_map(|n| n.as_str()).collect();
        for group in std::fs::read_dir(&dir).unwrap().flatten().filter(|g| g.path().is_dir()) {
            for f in std::fs::read_dir(group.path()).unwrap().flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|e| e == "svg")) {
                let name = format!("{}/{}", group.file_name().to_string_lossy(), f.file_stem().unwrap().to_string_lossy());
                assert!(names.contains(name.as_str()), "{set}/{name} is missing from index.json");
            }
        }
    }
}
