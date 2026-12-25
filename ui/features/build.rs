// Nothing to do: with a build script Cargo also applies [build-dependencies],
// which holds the features of what runs during the build.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
}
