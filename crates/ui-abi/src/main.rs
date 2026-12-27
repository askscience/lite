//! The compatibility id of the shared lite-ui library (docs/packaging.md).
//!
//!     ui-abi <repository root> <what builds it>
//!
//! A program built against one lite-ui runs with another only while everything the
//! compiler copied from the library into the program still holds: the layout of the
//! types, the signatures, and the code of generic and inline functions. The id is a
//! hash of exactly that, of the compiler and of the library's dependencies. A change
//! inside an ordinary function leaves it as it is, and then the library is updated
//! alone; any other change gives a new id, and every program is released again.
//! It errs towards a new id: a needless rebuild costs time, a wrong match crashes.

use quote::ToTokens;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use syn::{Attribute, Block, ImplItem, Item, ReturnType, Signature, Visibility};

fn test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| a.path().is_ident("test") || (a.path().is_ident("cfg") && a.meta.to_token_stream().to_string().contains("test")))
}

fn inline(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| a.path().is_ident("inline"))
}

/// Whether the body is copied into the caller, or decides a type the caller holds.
fn body_counts(sig: &Signature, attrs: &[Attribute]) -> bool {
    let generic = sig.generics.params.iter().any(|p| !matches!(p, syn::GenericParam::Lifetime(_)));
    let opaque = |t: String| t.contains("impl ");
    let takes = sig.inputs.iter().any(|i| opaque(i.to_token_stream().to_string()));
    let gives = matches!(&sig.output, ReturnType::Type(_, t) if opaque(t.to_token_stream().to_string()));
    generic || takes || gives || inline(attrs) || sig.constness.is_some() || sig.asyncness.is_some()
}

fn empty() -> Block {
    syn::parse_str("{}").expect("an empty block")
}

/// Doc comments are attributes: they change nothing.
fn plain(mut tokens: String) -> String {
    while let Some(at) = tokens.find("# [doc =") {
        let rest = &tokens[at..];
        let mut quoted = false;
        let mut escaped = false;
        let end = rest.char_indices().skip(2).find_map(|(i, c)| {
            match c {
                _ if escaped => escaped = false,
                '\\' if quoted => escaped = true,
                '"' => quoted = !quoted,
                ']' if !quoted => return Some(i + 1),
                _ => {}
            }
            None
        });
        let Some(end) = end else { break };
        let space = usize::from(tokens[at + end..].starts_with(' '));
        tokens.replace_range(at..at + end + space, "");
    }
    tokens.trim().to_string()
}

/// What of `items` a program built against the library depends on.
fn surface(items: Vec<Item>, out: &mut Vec<String>) {
    for item in items {
        let kept = match item {
            Item::Fn(mut f) => {
                if test_only(&f.attrs) || (!body_counts(&f.sig, &f.attrs) && matches!(f.vis, Visibility::Inherited)) {
                    continue;
                }
                if !body_counts(&f.sig, &f.attrs) {
                    *f.block = empty();
                }
                Item::Fn(f)
            }
            Item::Impl(mut i) => {
                if test_only(&i.attrs) {
                    continue;
                }
                let generic = i.generics.params.iter().any(|p| !matches!(p, syn::GenericParam::Lifetime(_)));
                let of_trait = i.trait_.is_some();
                if !generic {
                    i.items.retain_mut(|m| match m {
                        ImplItem::Fn(f) => {
                            if test_only(&f.attrs) {
                                return false;
                            }
                            if body_counts(&f.sig, &f.attrs) {
                                return true;
                            }
                            f.block = empty();
                            of_trait || !matches!(f.vis, Visibility::Inherited)
                        }
                        _ => true,
                    });
                }
                Item::Impl(i)
            }
            Item::Mod(mut m) => {
                if test_only(&m.attrs) {
                    continue;
                }
                match m.content.take() {
                    Some((_, inner)) => {
                        out.push(format!("mod {} {{", m.ident));
                        surface(inner, out);
                        out.push("}".into());
                        continue;
                    }
                    None => Item::Mod(m),
                }
            }
            Item::Struct(s) if test_only(&s.attrs) => continue,
            Item::Use(u) if test_only(&u.attrs) => continue,
            // Types, traits, constants, statics, macros: whole.
            other => other,
        };
        out.push(plain(kept.to_token_stream().to_string()));
    }
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `name version` of every package `root` depends on, itself left out.
fn dependencies(lock: &str, root: &str) -> Result<BTreeSet<String>, String> {
    let lock: toml::Table = lock.parse().map_err(|e| format!("Cargo.lock: {e}"))?;
    let mut all: BTreeMap<&str, Vec<(&str, Vec<&str>)>> = BTreeMap::new();
    for p in lock.get("package").and_then(|p| p.as_array()).ok_or("Cargo.lock has no packages")? {
        let text = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or_default();
        let deps = p.get("dependencies").and_then(|d| d.as_array()).map(|d| d.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
        all.entry(text("name")).or_default().push((text("version"), deps));
    }
    let mut seen = BTreeSet::new();
    let mut next = vec![root.to_string()];
    while let Some(spec) = next.pop() {
        // "name" or "name version" when there are several.
        let mut words = spec.split_whitespace();
        let name = words.next().unwrap_or_default();
        let version = words.next();
        for (v, deps) in all.get(name).into_iter().flatten() {
            if version.is_none_or(|w| w == *v) && seen.insert(format!("{name} {v}")) {
                next.extend(deps.iter().map(|d| d.to_string()));
            }
        }
    }
    seen.retain(|s| !s.starts_with(&format!("{root} ")));
    Ok(seen)
}

/// The version the library is compiled as, whatever its package says: Cargo puts it into the
/// name of every symbol, so with each new version no program would find the library's
/// functions. scripts/shared-build.sh sets the same. To be changed only together with a
/// release of every program.
const COMPILED_AS: &str = "0.1.2";

/// The manifest as it is when the library is compiled.
fn compiled(manifest: &str) -> String {
    let mut done = false;
    manifest
        .split_inclusive('\n')
        .map(|l| {
            if !done && l.starts_with("version = ") {
                done = true;
                return format!("version = \"{COMPILED_AS}\"\n");
            }
            l.to_string()
        })
        .collect()
}

fn id(root: &Path, built_by: &str) -> Result<String, String> {
    let read = |p: PathBuf| std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()));
    let mut hash = Sha256::new();
    hash.update(built_by);
    let mut files = Vec::new();
    sources(&root.join("ui/src"), &mut files);
    files.sort();
    if files.is_empty() {
        return Err("no sources under ui/src".into());
    }
    for f in files {
        let parsed = syn::parse_file(&read(f.clone())?).map_err(|e| format!("{}: {e}", f.display()))?;
        if parsed.attrs.iter().any(|a| a.path().is_ident("cfg")) && test_only(&parsed.attrs) {
            continue;
        }
        let mut out = Vec::new();
        surface(parsed.items, &mut out);
        hash.update(f.strip_prefix(root).unwrap_or(&f).to_string_lossy().as_bytes());
        hash.update(out.join("\n"));
    }
    // Its features decide the symbols too.
    hash.update(compiled(&read(root.join("ui/Cargo.toml"))?));
    hash.update(read(root.join("ui/features/Cargo.toml"))?);
    for d in dependencies(&read(root.join("Cargo.lock"))?, "lite-ui")? {
        hash.update(d);
    }
    Ok(hash.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, built_by] = args.as_slice() else {
        eprintln!("usage: ui-abi <repository root> <what builds it>");
        std::process::exit(2);
    };
    match id(Path::new(root), built_by) {
        Ok(id) => println!("{id}"),
        Err(e) => {
            eprintln!("ui-abi: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(source: &str) -> String {
        let mut out = Vec::new();
        surface(syn::parse_file(source).unwrap().items, &mut out);
        out.join("\n")
    }

    const BASE: &str = "pub struct A { x: u32 } impl A { pub fn get(&self) -> u32 { self.x } fn hidden(&self) {} } pub fn pick<T>(t: T) -> T { t }";

    #[test]
    fn a_change_inside_an_ordinary_function_keeps_the_id() {
        for same in [
            BASE.replace("{ self.x }", "{ self.x + 1 }"),
            BASE.replace("fn hidden(&self) {}", "fn hidden(&self) { let _ = 1; } fn another() {}"),
            BASE.replace("pub struct A", "/// Words with ] and \" in them.\npub struct A"),
            format!("{BASE} #[cfg(test)] mod tests {{ fn t() {{}} }}"),
        ] {
            assert_eq!(of(BASE), of(&same), "{same}");
        }
    }

    #[test]
    fn what_programs_copy_changes_the_id() {
        for other in [
            BASE.replace("x: u32", "x: u64"),
            BASE.replace("x: u32", "x: u32, y: u8"),
            BASE.replace("-> u32", "-> u64"),
            BASE.replace("-> T { t }", "-> T { drop(1); t }"),
            BASE.replace("pub fn get", "#[inline] pub fn get"),
            format!("{BASE} pub const N: u32 = 1;"),
        ] {
            assert_ne!(of(BASE), of(&other), "{other}");
        }
    }
}
