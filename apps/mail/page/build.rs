//! Compiles litehtml (vendor/litehtml, BSD) and the bridge to it.

fn main() {
    let musl = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "musl");
    let root = "vendor/litehtml";
    let sources = |dir: &str, ext: &str| -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(dir).expect(dir).flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == ext)).collect();
        v.sort();
        v
    };
    cc::Build::new()
        .files(sources(&format!("{root}/src/gumbo"), "c"))
        .include(format!("{root}/src/gumbo/include"))
        .include(format!("{root}/src/gumbo/include/gumbo"))
        .flag_if_supported("-std=c99")
        .define("_POSIX_C_SOURCE", "200809L")
        .warnings(false)
        .opt_level_str("s")
        .compile("gumbo");
    cc::Build::new()
        .cpp(true)
        // On musl the runtime goes inside the program: a small Alpine, and every other
        // distribution, has none for it.
        .cpp_link_stdlib(if musl { None } else { Some("stdc++") })
        .std("c++17")
        .files(sources(&format!("{root}/src"), "cpp"))
        .file("src/bridge.cpp")
        .include(format!("{root}/include"))
        .include(format!("{root}/include/litehtml"))
        .include(format!("{root}/src/gumbo/include"))
        .warnings(false)
        .opt_level_str("s")
        .compile("litehtml");
    if musl {
        let cxx = cc::Build::new().cpp(true).get_compiler();
        let found = cxx.to_command().arg("-print-file-name=libstdc++.a").output().expect("a C++ compiler for musl");
        let lib = std::path::PathBuf::from(String::from_utf8_lossy(&found.stdout).trim());
        let dir = lib.parent().filter(|_| lib.is_absolute()).expect("libstdc++.a of the musl C++ compiler");
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=stdc++");
    }
    println!("cargo:rerun-if-changed=src/bridge.cpp");
    println!("cargo:rerun-if-changed={root}");
}
