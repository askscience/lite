//! Languages and the line tokenizer, ported from LiteAura's Editor
//! (`plugins/editor/web/core.js`): detection by file name, comment syntax,
//! and a tokenizer that reads one line at a time with a small carried state
//! (block comments, multi-line strings, fenced code, HTML tags and embedded
//! script and style), so the window highlights only the rows on screen and
//! can resume from any line.
//!
//! Offsets are bytes. Every token starts and ends on an ASCII character the
//! rules look for, so they are always character boundaries.

use std::sync::OnceLock;

use super::Comment;

/// Longest line still highlighted (minified files stay plain).
pub const MAX_HIGHLIGHT_LINE: usize = 4000;

/// Token classes, LiteAura's `tk-*` (0 is plain text).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Tk {
    Kw = 1,
    Str,
    Num,
    Com,
    Type,
    Fn,
    Const,
    Key,
    Meta,
    Tag,
    Attr,
    Var,
    Head,
    Strong,
    Em,
    Code,
    Link,
    Ins,
    Del,
}

/// Styles 0 (plain) to `Tk::Del`.
pub const CLASSES: usize = Tk::Del as usize + 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Token {
    pub a: usize,
    pub b: usize,
    pub tk: Tk,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Plain,
    C,
    Css,
    Html,
    Markdown,
    Diff,
}

/// A language (LiteAura's `LANGUAGES` table).
pub struct Lang {
    pub id: &'static str,
    pub name: &'static str,
    kind: Kind,
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    /// String delimiters, longest first.
    strings: &'static [&'static str],
    /// Delimiters whose strings may span lines.
    multiline: &'static [&'static str],
    keywords: &'static str,
    consts: &'static str,
    types: &'static str,
    regex: bool,
    caps_types: bool,
    key_colon: bool,
    rust: bool,
    decorators: bool,
    directives: bool,
    shell: bool,
    caseless: bool,
    toml: bool,
    yaml: bool,
    go: bool,
}

const fn lang(id: &'static str, name: &'static str, kind: Kind) -> Lang {
    Lang {
        id,
        name,
        kind,
        line: &[],
        block: None,
        strings: &[],
        multiline: &[],
        keywords: "",
        consts: "",
        types: "",
        regex: false,
        caps_types: false,
        key_colon: false,
        rust: false,
        decorators: false,
        directives: false,
        shell: false,
        caseless: false,
        toml: false,
        yaml: false,
        go: false,
    }
}

const JS_KW: &str = "break case catch class const continue debugger default delete do else export extends finally for from function if import in instanceof let new of return static super switch this throw try typeof var void while with yield async await get set";
const TS_KW: &str = "break case catch class const continue debugger default delete do else export extends finally for from function if import in instanceof let new of return static super switch this throw try typeof var void while with yield async await get set type interface enum implements namespace declare abstract private protected public readonly as is keyof infer satisfies override module";
const JS_CONST: &str = "true false null undefined NaN Infinity";
const JS_TYPES: &str = "string number boolean any unknown never object symbol bigint void Array Promise Map Set Record Partial";
const RUST_KW: &str = "as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait type union unsafe use where while";
const RUST_TYPES: &str = "i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f32 f64 bool char str String Vec Option Result Box Rc Arc";
const RUST_CONST: &str = "true false None Some Ok Err";
const PY_KW: &str = "and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield match case";
const PY_CONST: &str = "True False None self cls";
const PY_TYPES: &str = "int float str bool list dict set tuple bytes object type range len print isinstance super";
const C_KW: &str = "auto break case const continue default do else enum extern for goto if inline register restrict return sizeof static struct switch typedef union volatile while";
const CPP_KW: &str = "auto break case const continue default do else enum extern for goto if inline register restrict return sizeof static struct switch typedef union volatile while class namespace template typename public private protected virtual override new delete this throw try catch using operator friend constexpr noexcept nullptr explicit";
const C_TYPES: &str = "void char short int long float double signed unsigned bool size_t int8_t int16_t int32_t int64_t uint8_t uint16_t uint32_t uint64_t FILE";
const C_CONST: &str = "true false NULL nullptr";
const JAVA_KW: &str = "abstract assert break case catch class continue default do else enum extends final finally for if implements import instanceof interface native new package private protected public return static super switch synchronized this throw throws transient try volatile while var record";
const JAVA_TYPES: &str = "void boolean byte char short int long float double String Object List Map";
const GO_KW: &str = "break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var";
const GO_TYPES: &str = "bool byte complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr";
const GO_CONST: &str = "true false nil iota";
const SH_KW: &str = "if then else elif fi for while until do done case esac in function return local export readonly declare unset shift break continue exit source alias select time";
const SH_BUILTIN: &str = "echo printf cd pwd test read set eval exec trap wait kill true false";
const SQL_KW: &str = "select from where and or not insert into values update set delete create table drop alter add column index view join left right inner outer full on as group by order having limit offset union all distinct case when then else end is null like in between exists primary key foreign references default unique check constraint begin commit rollback transaction if returning with recursive asc desc pragma integer text real blob varchar char boolean date timestamp autoincrement";
const CSS_KW: &str = "important media import supports keyframes font-face charset layer container";

const C_LINE: &[&str] = &["//"];
const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));

/// Every language, in LiteAura's order (the status bar's menu).
pub static LANGS: [Lang; 19] = [
    lang("plain", "Plain text", Kind::Plain),
    Lang { line: C_LINE, block: C_BLOCK, strings: &["`", "\"", "'"], multiline: &["`"], keywords: JS_KW, consts: JS_CONST, regex: true, caps_types: true, ..lang("js", "JavaScript", Kind::C) },
    Lang { line: C_LINE, block: C_BLOCK, strings: &["`", "\"", "'"], multiline: &["`"], keywords: TS_KW, consts: JS_CONST, types: JS_TYPES, regex: true, caps_types: true, ..lang("ts", "TypeScript", Kind::C) },
    Lang { line: C_LINE, block: C_BLOCK, strings: &["\""], consts: "true false null", key_colon: true, ..lang("json", "JSON", Kind::C) },
    Lang { line: C_LINE, block: C_BLOCK, strings: &["\""], multiline: &["\""], keywords: RUST_KW, consts: RUST_CONST, types: RUST_TYPES, caps_types: true, rust: true, ..lang("rust", "Rust", Kind::C) },
    Lang { line: &["#"], strings: &["\"\"\"", "'''", "\"", "'"], multiline: &["\"\"\"", "'''"], keywords: PY_KW, consts: PY_CONST, types: PY_TYPES, decorators: true, ..lang("python", "Python", Kind::C) },
    Lang { line: C_LINE, block: C_BLOCK, strings: &["\"", "'"], keywords: C_KW, consts: C_CONST, types: C_TYPES, directives: true, ..lang("c", "C", Kind::C) },
    Lang { line: C_LINE, block: C_BLOCK, strings: &["\"", "'"], keywords: CPP_KW, consts: C_CONST, types: C_TYPES, directives: true, caps_types: true, ..lang("cpp", "C++", Kind::C) },
    Lang { line: C_LINE, block: C_BLOCK, strings: &["\"", "'"], keywords: JAVA_KW, consts: JS_CONST, types: JAVA_TYPES, decorators: true, caps_types: true, ..lang("java", "Java", Kind::C) },
    Lang { line: C_LINE, block: C_BLOCK, strings: &["`", "\"", "'"], multiline: &["`"], keywords: GO_KW, consts: GO_CONST, types: GO_TYPES, go: true, ..lang("go", "Go", Kind::C) },
    Lang { line: &["#"], strings: &["\"", "'"], multiline: &["\"", "'"], keywords: SH_KW, types: SH_BUILTIN, shell: true, ..lang("shell", "Shell", Kind::C) },
    Lang { line: &["--"], block: C_BLOCK, strings: &["'", "\""], keywords: SQL_KW, consts: "true false null", caseless: true, ..lang("sql", "SQL", Kind::C) },
    Lang { line: &["#"], strings: &["\"\"\"", "'''", "\"", "'"], multiline: &["\"\"\"", "'''"], consts: "true false inf nan", toml: true, ..lang("toml", "TOML", Kind::C) },
    Lang { line: &["#"], strings: &["\"", "'"], consts: "true false null yes no on off True False Null", yaml: true, ..lang("yaml", "YAML", Kind::C) },
    Lang { block: C_BLOCK, strings: &["\"", "'"], keywords: CSS_KW, ..lang("css", "CSS", Kind::Css) },
    Lang { block: Some(("<!--", "-->")), ..lang("html", "HTML", Kind::Html) },
    Lang { block: Some(("<!--", "-->")), ..lang("xml", "XML", Kind::Html) },
    Lang { block: Some(("<!--", "-->")), ..lang("markdown", "Markdown", Kind::Markdown) },
    lang("diff", "Diff", Kind::Diff),
];

/// The language with id `id` (plain text when unknown).
pub fn by_id(id: &str) -> &'static Lang {
    LANGS.iter().find(|l| l.id == id).unwrap_or(&LANGS[0])
}

fn known(id: &str) -> bool {
    LANGS.iter().any(|l| l.id == id)
}

/// The language id for a file extension (LiteAura's `EXT`).
fn ext_lang(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "js" | "mjs" | "cjs" | "jsx" => "js",
        "ts" | "mts" | "cts" | "tsx" => "ts",
        "json" | "jsonc" | "json5" | "webmanifest" | "ipynb" => "json",
        "lock" => "plain",
        "rs" => "rust",
        "py" | "pyw" | "pyi" => "python",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "java" | "kt" | "kts" => "java",
        "go" => "go",
        "sh" | "bash" | "zsh" | "fish" | "ksh" | "env" => "shell",
        "sql" => "sql",
        "toml" | "ini" | "cfg" | "conf" | "desktop" | "service" => "toml",
        "yaml" | "yml" => "yaml",
        "css" | "scss" | "less" => "css",
        "html" | "htm" | "xhtml" | "vue" | "svelte" => "html",
        "xml" | "svg" | "plist" | "xsl" | "rss" | "atom" => "xml",
        "md" | "markdown" | "mdx" => "markdown",
        "diff" | "patch" => "diff",
        "txt" | "text" | "log" | "csv" | "tsv" => "plain",
        _ => return None,
    })
}

/// The language id for a file name.
pub fn detect(name: &str) -> &'static str {
    let base = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let named = match base.as_str() {
        "makefile" | "gnumakefile" | "dockerfile" | "containerfile" | ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" | ".zprofile" | ".env" | "pkgbuild" => Some("shell"),
        "cargo.lock" | ".gitconfig" | ".editorconfig" => Some("toml"),
        _ => None,
    };
    if let Some(id) = named {
        return id;
    }
    match base.rfind('.') {
        Some(dot) => ext_lang(&base[dot + 1..]).unwrap_or("plain"),
        None => "plain",
    }
}

/// A language from the first line when the name says nothing.
pub fn sniff(text: &str) -> Option<&'static str> {
    let head = &text[..text.floor_char_boundary(200)];
    let first = head.split('\n').next().unwrap_or("");
    if let Some(rest) = first.strip_prefix("#!") {
        let words: Vec<&str> = rest.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        if words.iter().any(|w| matches!(*w, "sh" | "bash" | "zsh" | "ksh" | "dash")) {
            return Some("shell");
        }
        if rest.contains("python") {
            return Some("python");
        }
        if words.contains(&"node") {
            return Some("js");
        }
    }
    if first.starts_with("<?xml") {
        return Some("xml");
    }
    if first.to_ascii_lowercase().starts_with("<!doctype html") {
        return Some("html");
    }
    None
}

/// The comment syntax used by the comment toggle.
pub fn comment_syntax(id: &str) -> Option<Comment> {
    let l = by_id(id);
    if let Some(t) = l.line.first() {
        return Some(Comment::Line(t));
    }
    l.block.map(|(a, b)| Comment::Block(a, b))
}

// ---------- Word lists ----------

/// The sorted word lists of each language (keywords, constants, types).
fn words(l: &'static Lang) -> &'static [Vec<&'static str>; 3] {
    static ALL: OnceLock<Vec<[Vec<&'static str>; 3]>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        LANGS
            .iter()
            .map(|l| {
                let sorted = |s: &'static str| {
                    let mut v: Vec<&str> = s.split_whitespace().collect();
                    v.sort_unstable();
                    v
                };
                [sorted(l.keywords), sorted(l.consts), sorted(l.types)]
            })
            .collect()
    });
    let i = LANGS.iter().position(|x| std::ptr::eq(x, l)).unwrap_or(0);
    &all[i]
}

// ---------- Helpers ----------

fn is_word(b: Option<u8>) -> bool {
    b.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$')
}

fn is_w(b: Option<u8>) -> bool {
    b.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\x0b' | b'\x0c')
}

fn at(b: &[u8], i: usize) -> Option<u8> {
    b.get(i).copied()
}

fn before(b: &[u8], i: usize) -> Option<u8> {
    i.checked_sub(1).and_then(|j| b.get(j).copied())
}

fn find(t: &str, from: usize, pat: &str) -> Option<usize> {
    t.get(from..).and_then(|s| s.find(pat)).map(|p| p + from)
}

/// The end of a string whose body starts at `from`, after its closing delimiter.
fn scan_string(t: &[u8], from: usize, delim: &[u8], escape: bool) -> Option<usize> {
    let mut i = from;
    while i < t.len() {
        if escape && t[i] == b'\\' {
            i += 2;
            continue;
        }
        if t[i..].starts_with(delim) {
            return Some(i + delim.len());
        }
        i += 1;
    }
    None
}

fn string_escapes(l: &Lang, delim: &str) -> bool {
    !((l.shell && delim == "'") || (l.toml && delim.starts_with('\'')) || (l.go && delim == "`"))
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    i
}

/// LiteAura's number pattern at `i`: its length, when it holds a digit.
fn number(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    let digit_run = |j: &mut usize, ok: &dyn Fn(u8) -> bool| {
        let s = *j;
        while *j < b.len() && (ok(b[*j]) || b[*j] == b'_') {
            *j += 1;
        }
        *j > s
    };
    let radix = |c: u8| matches!(c, b'x' | b'X' | b'b' | b'B' | b'o' | b'O');
    if at(b, j) == Some(b'0') && at(b, j + 1).is_some_and(radix) {
        let r = b[j + 1].to_ascii_lowercase();
        let mut k = j + 2;
        let ok: &dyn Fn(u8) -> bool = match r {
            b'x' => &|c: u8| c.is_ascii_hexdigit(),
            b'b' => &|c: u8| c == b'0' || c == b'1',
            _ => &|c: u8| (b'0'..=b'7').contains(&c),
        };
        if digit_run(&mut k, ok) {
            j = k;
            while j < b.len() && b[j].is_ascii_alphanumeric() {
                j += 1;
            }
            return Some(j - i);
        }
    }
    if at(b, j).is_some_and(|c| c.is_ascii_digit()) {
        j += 1;
        digit_run(&mut j, &|c| c.is_ascii_digit());
        if at(b, j) == Some(b'.') {
            j += 1;
        }
        digit_run(&mut j, &|c| c.is_ascii_digit());
    } else if at(b, j) == Some(b'.') && at(b, j + 1).is_some_and(|c| c.is_ascii_digit()) {
        j += 2;
        digit_run(&mut j, &|c| c.is_ascii_digit());
    } else {
        return None;
    }
    // An exponent.
    if matches!(at(b, j), Some(b'e' | b'E')) {
        let mut k = j + 1;
        if matches!(at(b, k), Some(b'+' | b'-')) {
            k += 1;
        }
        if at(b, k).is_some_and(|c| c.is_ascii_digit()) {
            while at(b, k).is_some_and(|c| c.is_ascii_digit()) {
                k += 1;
            }
            j = k;
        }
    }
    while j < b.len() && b[j].is_ascii_alphanumeric() {
        j += 1;
    }
    b[i..j].iter().any(|c| c.is_ascii_digit()).then_some(j - i)
}

/// An identifier at `i`: `[A-Za-z_$][\w$]*`, or a shell word `[A-Za-z_][\w-]*`.
fn ident(b: &[u8], i: usize, shell: bool) -> usize {
    let first = |c: u8| c.is_ascii_alphabetic() || c == b'_' || (!shell && c == b'$');
    if !at(b, i).is_some_and(first) {
        return 0;
    }
    let mut j = i + 1;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || if shell { b[j] == b'-' } else { b[j] == b'$' }) {
        j += 1;
    }
    j - i
}

struct Out<'a> {
    v: &'a mut Vec<Token>,
}

impl Out<'_> {
    fn push(&mut self, a: usize, b: usize, tk: Tk) {
        if b > a {
            self.v.push(Token { a, b, tk });
        }
    }
}

// ---------- C family ----------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prev {
    None,
    Ch(u8),
    /// `return` or `typeof`: a regex may follow.
    RegexKw,
    Word,
}

fn regex_may_follow(p: Prev) -> bool {
    match p {
        Prev::None | Prev::RegexKw => true,
        Prev::Ch(c) => b"(,=:[!&|?{};+-*%<>~^".contains(&c),
        Prev::Word => false,
    }
}

/// YAML's key at the line start: the key's range.
fn yaml_key(t: &str) -> Option<(usize, usize)> {
    let b = t.as_bytes();
    let mut p = skip_ws(b, 0);
    if at(b, p) == Some(b'-') && at(b, p + 1).is_some_and(is_ws) {
        p = skip_ws(b, p + 1);
    }
    let colon_after = |j: usize| {
        let k = skip_ws(b, j);
        at(b, k) == Some(b':') && at(b, k + 1).is_none_or(is_ws)
    };
    match at(b, p)? {
        q @ (b'"' | b'\'') => {
            let end = p + 1 + b[p + 1..].iter().position(|&c| c == q)? + 1;
            colon_after(end).then_some((p, end))
        }
        c if is_ws(c) || c == b'#' => None,
        _ => {
            let mut j = p + 1;
            loop {
                if colon_after(j) {
                    return Some((p, j));
                }
                match at(b, j) {
                    None | Some(b':' | b'#') => return None,
                    _ => j += 1,
                }
            }
        }
    }
}

fn tok_c(t: &str, l: &'static Lang, state: &str, o: &mut Out) -> String {
    let b = t.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut prev = Prev::None;
    let mut state = state.to_string();
    if state.starts_with("bc") {
        let (_, close) = l.block.unwrap_or(("/*", "*/"));
        match find(t, 0, close) {
            None => {
                o.push(0, n, Tk::Com);
                return state;
            }
            Some(e) => {
                o.push(0, e + close.len(), Tk::Com);
                i = e + close.len();
                state.clear();
            }
        }
    } else if let Some(delim) = state.strip_prefix("s:") {
        let raw = delim.starts_with('r');
        let close = if raw { format!("\"{}", &delim[1..]) } else { delim.to_string() };
        match scan_string(b, 0, close.as_bytes(), !raw && string_escapes(l, delim)) {
            None => {
                o.push(0, n, Tk::Str);
                return state;
            }
            Some(e) => {
                o.push(0, e, Tk::Str);
                i = e;
                state.clear();
            }
        }
    }

    // Line-level shapes.
    if i == 0 {
        if l.yaml {
            if let Some((a, e)) = yaml_key(t) {
                o.push(a, e, Tk::Key);
                i = e;
            } else {
                let tr = t.trim_end_matches(|c: char| c.is_ascii_whitespace());
                if tr == "---" || tr == "..." {
                    o.push(0, n, Tk::Meta);
                    return state;
                }
            }
        } else if l.toml {
            let p = skip_ws(b, 0);
            let section = if at(b, p) == Some(b'[') {
                let mut q = p + 1;
                if at(b, q) == Some(b'[') {
                    q += 1;
                }
                b[q..].iter().position(|&c| c == b']').map(|e| {
                    let mut end = q + e + 1;
                    if at(b, end) == Some(b']') {
                        end += 1;
                    }
                    end
                })
            } else {
                None
            };
            if let Some(end) = section {
                o.push(0, end, Tk::Head);
                i = end;
            } else {
                let mut q = p;
                while q < n && (b[q].is_ascii_alphanumeric() || matches!(b[q], b'_' | b'.' | b'-' | b'"' | b'\'')) {
                    q += 1;
                }
                if q > p && at(b, skip_ws(b, q)) == Some(b'=') {
                    o.push(p, q, Tk::Key);
                    i = q;
                }
            }
        } else if l.directives {
            let p = skip_ws(b, 0);
            if at(b, p) == Some(b'#') {
                let q = skip_ws(b, p + 1);
                let w = ident(b, q, true).min(b[q..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count());
                if w > 0 {
                    o.push(0, q + w, Tk::Meta);
                    i = q + w;
                }
            }
        }
    }

    let (kw, consts, types) = {
        let w = words(l);
        (&w[0], &w[1], &w[2])
    };
    while i < n {
        let ch = b[i];
        if ch == b' ' || ch == b'\t' {
            i += 1;
            continue;
        }
        // Comments.
        if l.line.iter().any(|tok| b[i..].starts_with(tok.as_bytes())) && (!l.shell || i == 0 || before(b, i).is_some_and(|c| is_ws(c) || c == b'\n')) {
            o.push(i, n, Tk::Com);
            return state;
        }
        if let Some((open, close)) = l.block {
            if b[i..].starts_with(open.as_bytes()) {
                match find(t, i + open.len(), close) {
                    None => {
                        o.push(i, n, Tk::Com);
                        return "bc".into();
                    }
                    Some(e) => {
                        o.push(i, e + close.len(), Tk::Com);
                        i = e + close.len();
                        continue;
                    }
                }
            }
        }
        // Rust: raw strings, attributes, char literals and lifetimes.
        if l.rust {
            let mut j = i;
            if at(b, j) == Some(b'b') {
                j += 1;
            }
            if at(b, j) == Some(b'r') && !is_word(before(b, i)) {
                let mut k = j + 1;
                while at(b, k) == Some(b'#') && k - j < 10 {
                    k += 1;
                }
                if at(b, k) == Some(b'"') {
                    let hashes = &t[j + 1..k];
                    let close = format!("\"{hashes}");
                    match find(t, k + 1, &close) {
                        None => {
                            o.push(i, n, Tk::Str);
                            return format!("s:r{hashes}");
                        }
                        Some(e) => {
                            o.push(i, e + close.len(), Tk::Str);
                            i = e + close.len();
                            continue;
                        }
                    }
                }
            }
            if ch == b'#' && (at(b, i + 1) == Some(b'[') || (at(b, i + 1) == Some(b'!') && at(b, i + 2) == Some(b'['))) {
                let to = find(t, i, "]").map_or(n, |e| e + 1);
                o.push(i, to, Tk::Meta);
                i = to;
                continue;
            }
            if ch == b'\'' {
                if let Some(len) = rust_char(t, i) {
                    o.push(i, i + len, Tk::Str);
                    i += len;
                    continue;
                }
                if at(b, i + 1).is_some_and(|c| c.is_ascii_alphabetic() || c == b'_') {
                    let mut k = i + 2;
                    while is_w(at(b, k)) {
                        k += 1;
                    }
                    o.push(i, k, Tk::Type);
                    i = k;
                    continue;
                }
            }
        }
        // Strings.
        if let Some(delim) = l.strings.iter().find(|d| b[i..].starts_with(d.as_bytes())) {
            if !(l.rust && *delim == "'") {
                let mut start = i;
                if l.decorators && before(b, i).is_some_and(|c| b"rRbBfFuU".contains(&c)) && !is_word(i.checked_sub(2).and_then(|k| at(b, k))) {
                    start = i - 1;
                }
                match scan_string(b, i + delim.len(), delim.as_bytes(), string_escapes(l, delim)) {
                    None => {
                        o.push(start, n, Tk::Str);
                        if l.multiline.contains(delim) {
                            return format!("s:{delim}");
                        }
                        return state;
                    }
                    Some(e) => {
                        let tk = if l.key_colon && at(b, skip_ws(b, e)) == Some(b':') { Tk::Key } else { Tk::Str };
                        o.push(start, e, tk);
                        i = e;
                        prev = Prev::Ch(b'"');
                        continue;
                    }
                }
            }
        }
        // JavaScript regex literals.
        if l.regex && ch == b'/' && regex_may_follow(prev) {
            let mut j = i + 1;
            let (mut class, mut ok) = (false, false);
            while j < n {
                match b[j] {
                    b'\\' => {
                        j += 2;
                        continue;
                    }
                    b'[' => class = true,
                    b']' => class = false,
                    b'/' if !class => {
                        ok = true;
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            if ok && j > i + 1 {
                let mut end = j + 1;
                while end < n && b[end].is_ascii_lowercase() {
                    end += 1;
                }
                o.push(i, end, Tk::Str);
                i = end;
                prev = Prev::Ch(b'"');
                continue;
            }
        }
        // Shell variables.
        if l.shell && ch == b'$' {
            let len = match at(b, i + 1) {
                Some(b'{') => b[i + 2..].iter().position(|&c| c == b'}').map(|e| e + 3),
                Some(c) if c.is_ascii_alphabetic() || c == b'_' => Some(1 + ident(b, i + 1, false).min(b[i + 1..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count())),
                Some(c) if c.is_ascii_digit() || b"@#?*!$-".contains(&c) => Some(2),
                _ => None,
            };
            if let Some(len) = len {
                o.push(i, i + len, Tk::Var);
                i += len;
                continue;
            }
        }
        // Decorators and annotations.
        if l.decorators && ch == b'@' {
            let mut k = i + 1;
            while k < n && (is_w(Some(b[k])) || b[k] == b'.') {
                k += 1;
            }
            if k > i + 1 {
                o.push(i, k, Tk::Meta);
                i = k;
                continue;
            }
        }
        // Numbers.
        if (ch.is_ascii_digit() || ch == b'.') && !is_word(before(b, i)) {
            if let Some(len) = number(b, i) {
                o.push(i, i + len, Tk::Num);
                i += len;
                prev = Prev::Ch(b'0');
                continue;
            }
        }
        // Identifiers.
        let len = ident(b, i, l.shell);
        if len > 0 {
            let id = &t[i..i + len];
            let lower;
            let key = if l.caseless {
                lower = id.to_ascii_lowercase();
                lower.as_str()
            } else {
                id
            };
            let mut tk = None;
            if kw.binary_search(&key).is_ok() {
                tk = Some(Tk::Kw);
            } else if consts.binary_search(&key).is_ok() {
                tk = Some(Tk::Const);
            } else if types.binary_search(&key).is_ok() {
                tk = Some(Tk::Type);
            } else if l.rust && at(b, i + len) == Some(b'!') {
                tk = Some(Tk::Fn);
            } else {
                let next = at(b, skip_ws(b, i + len));
                if next == Some(b'(') && !l.yaml && !l.toml {
                    tk = Some(Tk::Fn);
                } else if l.caps_types && id.as_bytes()[0].is_ascii_uppercase() && at(b, i + 1).is_some_and(|c| c.is_ascii_lowercase()) {
                    tk = Some(Tk::Type);
                }
            }
            if let Some(tk) = tk {
                o.push(i, i + len, tk);
            }
            prev = if tk == Some(Tk::Kw) && (key == "return" || key == "typeof") {
                Prev::RegexKw
            } else {
                Prev::Word
            };
            i += len;
            continue;
        }
        prev = Prev::Ch(ch);
        i += 1;
    }
    state
}

/// A Rust char literal at `i` (`'x'`, `'\n'`, `'\x41'`, `'\u{1F600}'`): its length.
fn rust_char(t: &str, i: usize) -> Option<usize> {
    let s = t.get(i..)?;
    let mut it = s.char_indices().skip(1);
    let (_, c) = it.next()?;
    let end = if c == '\\' {
        let rest = &s[2..];
        if rest.starts_with('x') && rest.len() >= 3 && rest.as_bytes()[1..3].iter().all(u8::is_ascii_hexdigit) {
            5
        } else if let Some(u) = rest.strip_prefix("u{") {
            let h = u.bytes().take_while(u8::is_ascii_hexdigit).count();
            if h == 0 || u.as_bytes().get(h) != Some(&b'}') {
                return None;
            }
            4 + h + 1
        } else {
            let c2 = rest.chars().next()?;
            2 + c2.len_utf8()
        }
    } else if c == '\'' {
        return None;
    } else {
        1 + c.len_utf8()
    };
    (s.as_bytes().get(end) == Some(&b'\'') && end < 14).then_some(end + 1)
}

// ---------- CSS ----------

fn tok_css(t: &str, state: &str, o: &mut Out) -> String {
    let b = t.as_bytes();
    let n = b.len();
    let mut i = 0;
    if state == "bc" {
        match find(t, 0, "*/") {
            None => {
                o.push(0, n, Tk::Com);
                return "bc".into();
            }
            Some(e) => {
                o.push(0, e + 2, Tk::Com);
                i = e + 2;
            }
        }
    }
    let decl_line = !t.contains('{') && {
        let p = skip_ws(b, 0);
        let mut q = p;
        while q < n && (b[q].is_ascii_alphanumeric() || b[q] == b'_' || b[q] == b'-') {
            q += 1;
        }
        q > p && at(b, skip_ws(b, q)) == Some(b':')
    };
    let mut seen_colon = false;
    while i < n {
        let ch = b[i];
        if b[i..].starts_with(b"/*") {
            match find(t, i + 2, "*/") {
                None => {
                    o.push(i, n, Tk::Com);
                    return "bc".into();
                }
                Some(e) => {
                    o.push(i, e + 2, Tk::Com);
                    i = e + 2;
                    continue;
                }
            }
        }
        if ch == b'"' || ch == b'\'' {
            let to = scan_string(b, i + 1, &[ch], true).unwrap_or(n);
            o.push(i, to, Tk::Str);
            i = to;
            continue;
        }
        if ch == b'@' {
            let mut k = i + 1;
            while k < n && (is_w(Some(b[k])) || b[k] == b'-') {
                k += 1;
            }
            if k > i + 1 {
                o.push(i, k, Tk::Kw);
                i = k;
                continue;
            }
        }
        if ch == b'#' && seen_colon {
            let h = b[i + 1..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
            if (3..=8).contains(&h) && !is_w(at(b, i + 1 + h)) {
                o.push(i, i + 1 + h, Tk::Num);
                i += 1 + h;
                continue;
            }
        }
        if (ch == b'.' || ch == b'#') && !seen_colon && !decl_line {
            let mut k = i + 1;
            while k < n && (is_w(Some(b[k])) || b[k] == b'-') {
                k += 1;
            }
            if k > i + 1 && !(ch == b'.' && b[i + 1].is_ascii_digit()) {
                o.push(i, k, Tk::Type);
                i = k;
                continue;
            }
        }
        if (ch.is_ascii_digit() || ch == b'.' || ch == b'-') && !before(b, i).is_some_and(|c| is_w(Some(c)) || c == b'-') {
            let mut k = i;
            if at(b, k) == Some(b'-') {
                k += 1;
            }
            let s = k;
            if at(b, k).is_some_and(|c| c.is_ascii_digit()) {
                while at(b, k).is_some_and(|c| c.is_ascii_digit()) {
                    k += 1;
                }
                if at(b, k) == Some(b'.') {
                    k += 1;
                    while at(b, k).is_some_and(|c| c.is_ascii_digit()) {
                        k += 1;
                    }
                }
            } else if at(b, k) == Some(b'.') && at(b, k + 1).is_some_and(|c| c.is_ascii_digit()) {
                k += 1;
                while at(b, k).is_some_and(|c| c.is_ascii_digit()) {
                    k += 1;
                }
            }
            if k > s && b[s..k].iter().any(u8::is_ascii_digit) {
                if at(b, k) == Some(b'%') {
                    k += 1;
                } else {
                    while at(b, k).is_some_and(|c| c.is_ascii_alphabetic()) {
                        k += 1;
                    }
                }
                o.push(i, k, Tk::Num);
                i = k;
                continue;
            }
        }
        // Identifiers: -{0,2}[A-Za-z_][\w-]*
        let mut k = i;
        while k < i + 2 && at(b, k) == Some(b'-') {
            k += 1;
        }
        if at(b, k).is_some_and(|c| c.is_ascii_alphabetic() || c == b'_') {
            k += 1;
            while k < n && (is_w(Some(b[k])) || b[k] == b'-') {
                k += 1;
            }
            let id = &t[i..k];
            let after = skip_ws(b, k);
            if decl_line && !seen_colon && at(b, after) == Some(b':') {
                o.push(i, k, Tk::Key);
            } else if at(b, k) == Some(b'(') {
                o.push(i, k, Tk::Fn);
            } else if id == "important" && before(b, i) == Some(b'!') {
                o.push(i - 1, k, Tk::Kw);
            } else if !decl_line && !seen_colon {
                o.push(i, k, Tk::Tag);
            }
            i = k;
            continue;
        }
        if ch == b':' && decl_line {
            seen_colon = true;
        }
        if matches!(ch, b';' | b'{' | b'}') {
            seen_colon = false;
        }
        i += 1;
    }
    String::new()
}

// ---------- HTML and XML ----------

fn find_ci(t: &str, from: usize, pat: &str) -> Option<usize> {
    let (b, p) = (t.as_bytes(), pat.as_bytes());
    if p.is_empty() || b.len() < p.len() {
        return None;
    }
    (from..=b.len() - p.len()).find(|&i| b[i..i + p.len()].eq_ignore_ascii_case(p))
}

fn tok_html(t: &str, l: &'static Lang, state: &str, o: &mut Out) -> String {
    let b = t.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut state = state.to_string();
    while i < n {
        if let Some(rest) = state.strip_prefix("emb:") {
            let (kind, inner) = rest.split_once(':').unwrap_or((rest, ""));
            let close_tag = if kind == "css" { "</style" } else { "</script" };
            let close = find_ci(t, i, close_tag);
            let part = &t[i..close.unwrap_or(n)];
            let mut inner_tokens = Vec::new();
            let next = tokenize_with(part, kind, inner, &mut inner_tokens);
            for tk in inner_tokens {
                o.push(tk.a + i, tk.b + i, tk.tk);
            }
            match close {
                None => return format!("emb:{kind}:{next}"),
                Some(c) => {
                    i = c;
                    state.clear();
                    continue;
                }
            }
        }
        if state == "hc" {
            match find(t, i, "-->") {
                None => {
                    o.push(i, n, Tk::Com);
                    return "hc".into();
                }
                Some(e) => {
                    o.push(i, e + 3, Tk::Com);
                    i = e + 3;
                    state.clear();
                    continue;
                }
            }
        }
        if let Some(embed) = state.strip_prefix("tag") {
            let embed = embed.strip_prefix(':').unwrap_or(embed).to_string();
            let ch = b[i];
            if ch == b'>' || b[i..].starts_with(b"/>") {
                let len = if ch == b'>' { 1 } else { 2 };
                o.push(i, i + len, Tk::Tag);
                i += len;
                state = if !embed.is_empty() && len == 1 { format!("emb:{embed}:") } else { String::new() };
                continue;
            }
            if ch == b'"' || ch == b'\'' {
                let to = b[i + 1..].iter().position(|&c| c == ch).map_or(n, |e| i + 1 + e + 1);
                o.push(i, to, Tk::Str);
                i = to;
                continue;
            }
            let mut k = i;
            while k < n && !is_ws(b[k]) && !b"=>/\"'".contains(&b[k]) {
                k += 1;
            }
            if k > i {
                // Stop on a character boundary.
                while !t.is_char_boundary(k) {
                    k += 1;
                }
                o.push(i, k, Tk::Attr);
                i = k;
                continue;
            }
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"<!--") {
            state = "hc".into();
            continue;
        }
        if b[i] == b'<' {
            let mut k = i + 1;
            if at(b, k) == Some(b'/') {
                k += 1;
            }
            if at(b, k).is_some_and(|c| c.is_ascii_alphabetic() || c == b'!' || c == b'?') {
                k += 1;
                while k < n && (is_w(Some(b[k])) || matches!(b[k], b':' | b'.' | b'-')) {
                    k += 1;
                }
                o.push(i, k, Tk::Tag);
                let closing = b[i + 1] == b'/';
                let name = t[i + if closing { 2 } else { 1 }..k].to_ascii_lowercase();
                let embed = if !closing && l.id == "html" {
                    match name.as_str() {
                        "script" => "js",
                        "style" => "css",
                        _ => "",
                    }
                } else {
                    ""
                };
                i = k;
                state = format!("tag:{embed}");
                continue;
            }
        }
        if b[i] == b'&' {
            let mut k = i + 1;
            if at(b, k) == Some(b'#') {
                k += 1;
            }
            let s = k;
            while is_w(at(b, k)) {
                k += 1;
            }
            if k > s && at(b, k) == Some(b';') {
                o.push(i, k + 1, Tk::Const);
                i = k + 1;
                continue;
            }
        }
        i += 1;
    }
    state
}

// ---------- Markdown ----------

fn prev_char(t: &str, i: usize) -> Option<char> {
    t[..i].chars().next_back()
}

fn word_char(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// LiteAura's inline Markdown pattern at `i`: the match's length and class.
fn md_inline_at(t: &str, i: usize) -> Option<(usize, Tk)> {
    let b = t.as_bytes();
    let n = b.len();
    let c0 = b[i];
    // Code spans.
    if c0 == b'`' {
        let k = b[i..].iter().take_while(|&&c| c == b'`').count();
        let body = i + k;
        if at(b, body).is_some_and(|c| c != b'`') {
            let ticks = &b[i..i + k];
            let mut j = body + 1;
            while j + k <= n {
                if &b[j..j + k] == ticks && b[j - 1] != b'`' {
                    return Some((j + k - i, Tk::Code));
                }
                j += 1;
            }
        }
    }
    // Strong: **x** and __x__.
    for pair in [b"**", b"__"] {
        if b[i..].starts_with(pair) {
            let mark = pair[0] as char;
            let first = t[i + 2..].chars().next();
            if let Some(f) = first.filter(|&f| f != mark && !f.is_whitespace()) {
                let mut j = i + 2 + f.len_utf8();
                while j + 2 <= n {
                    if b[j..].starts_with(pair) {
                        let p = prev_char(t, j);
                        if p.is_some_and(|p| p != mark && !p.is_whitespace()) {
                            return Some((j + 2 - i, Tk::Strong));
                        }
                    }
                    j += 1;
                }
            }
        }
    }
    // Emphasis: *x* and _x_, not inside a word.
    if c0 == b'*' || c0 == b'_' {
        let mark = c0 as char;
        let p = prev_char(t, i);
        let blocked = word_char(p) || p == Some(mark);
        let first = t[i + 1..].chars().next();
        if !blocked {
            if let Some(f) = first.filter(|&f| f != mark && !f.is_whitespace()) {
                let from = i + 1 + f.len_utf8();
                if let Some(e) = t[from..].find(mark).map(|e| e + from) {
                    let last = prev_char(t, e);
                    let ok_last = e == from || last.is_some_and(|c| !c.is_whitespace());
                    if ok_last && !word_char(t[e + 1..].chars().next()) {
                        return Some((e + 1 - i, Tk::Em));
                    }
                }
            }
        }
    }
    // Links and images.
    let lb = if c0 == b'!' && at(b, i + 1) == Some(b'[') { i + 1 } else { i };
    if at(b, lb) == Some(b'[') {
        if let Some(rb) = b[lb + 1..].iter().position(|&c| c == b']').map(|e| lb + 1 + e) {
            if at(b, rb + 1) == Some(b'(') {
                if let Some(rp) = b[rb + 2..].iter().position(|&c| c == b')').map(|e| rb + 2 + e) {
                    return Some((rp + 1 - i, Tk::Link));
                }
            }
        }
    }
    let url_at = |j: usize| -> Option<usize> {
        let s = &t[j..];
        if s.starts_with("https://") {
            Some(8)
        } else if s.starts_with("http://") {
            Some(7)
        } else {
            None
        }
    };
    if c0 == b'<' {
        if let Some(p) = url_at(i + 1) {
            let body = i + 1 + p;
            if let Some(e) = b[body..].iter().position(|&c| c == b'>') {
                if e > 0 {
                    return Some((body + e + 1 - i, Tk::Link));
                }
            }
        }
    }
    if c0 == b'h' {
        if let Some(p) = url_at(i) {
            let body = i + p;
            let e = t[body..].find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | ')')).map_or(n, |e| body + e);
            if e > body {
                return Some((e - i, Tk::Link));
            }
        }
    }
    None
}

fn md_inline(t: &str, from: usize, o: &mut Out) {
    let mut i = from;
    while i < t.len() {
        if !t.is_char_boundary(i) {
            i += 1;
            continue;
        }
        match md_inline_at(t, i) {
            Some((len, tk)) => {
                o.push(i, i + len, tk);
                i += len;
            }
            None => i += t[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
}

fn indent3(b: &[u8]) -> usize {
    b.iter().take(3).take_while(|&&c| is_ws(c)).count()
}

fn tok_markdown(t: &str, state: &str, o: &mut Out) -> String {
    let b = t.as_bytes();
    let n = b.len();
    if let Some(rest) = state.strip_prefix("fence:") {
        let mut parts = rest.splitn(3, ':');
        let fence = parts.next().unwrap_or("```");
        let inner = parts.next().unwrap_or("");
        let inner_state = parts.next().unwrap_or("");
        let mark = fence.as_bytes().first().copied().unwrap_or(b'`');
        let p = indent3(b);
        let run = b[p..].iter().take_while(|&&c| c == mark).count();
        if run >= fence.len() && b[p + run..].iter().all(|&c| is_ws(c)) {
            o.push(0, n, Tk::Code);
            return String::new();
        }
        if !inner.is_empty() && known(inner) && inner != "markdown" {
            let next = tokenize_with(t, inner, inner_state, o.v);
            return format!("fence:{fence}:{inner}:{next}");
        }
        o.push(0, n, Tk::Code);
        return state.to_string();
    }
    if state == "hc" {
        return match find(t, 0, "-->") {
            None => {
                o.push(0, n, Tk::Com);
                "hc".into()
            }
            Some(e) => {
                o.push(0, e + 3, Tk::Com);
                md_inline(t, e + 3, o);
                String::new()
            }
        };
    }
    let p = indent3(b);
    let fc = at(b, p);
    if matches!(fc, Some(b'`' | b'~')) {
        let mark = b[p];
        let run = b[p..].iter().take_while(|&&c| c == mark).count();
        if run >= 3 {
            o.push(0, n, Tk::Code);
            let q = skip_ws(b, p + run);
            let w = b[q..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'_' | b'+' | b'-')).count();
            let name = t[q..q + w].to_ascii_lowercase();
            let id = if name.is_empty() {
                ""
            } else {
                ext_lang(&name).or_else(|| known(&name).then(|| by_id(&name).id)).unwrap_or("")
            };
            return format!("fence:{}:{id}:", &t[p..p + run]);
        }
    }
    let hashes = b[p..].iter().take_while(|&&c| c == b'#').count();
    if (1..=6).contains(&hashes) && at(b, p + hashes).is_none_or(is_ws) {
        o.push(0, n, Tk::Head);
        return String::new();
    }
    {
        let rest = &b[p..];
        let marks = rest.iter().filter(|&&c| matches!(c, b'-' | b'*' | b'_')).count();
        if marks >= 3 && rest.iter().all(|&c| matches!(c, b'-' | b'*' | b'_') || is_ws(c)) && rest.first().is_some_and(|c| matches!(c, b'-' | b'*' | b'_')) {
            o.push(0, n, Tk::Meta);
            return String::new();
        }
    }
    if fc == Some(b'>') {
        let e = p + b[p..].iter().take_while(|&&c| c == b'>').count();
        o.push(0, e, Tk::Kw);
    }
    // List markers and task boxes.
    let mut from = 0;
    {
        let s = skip_ws(b, 0);
        let mut m = s;
        if matches!(at(b, m), Some(b'-' | b'*' | b'+')) {
            m += 1;
        } else {
            let d = b[m..].iter().take_while(|c| c.is_ascii_digit()).count();
            if d > 0 && matches!(at(b, m + d), Some(b'.' | b')')) {
                m += d + 1;
            }
        }
        if m > s && at(b, m).is_some_and(is_ws) {
            o.push(s, m, Tk::Kw);
            from = skip_ws(b, m);
            if at(b, from) == Some(b'[') && matches!(at(b, from + 1), Some(b' ' | b'x' | b'X')) && at(b, from + 2) == Some(b']') && at(b, from + 3).is_some_and(is_ws) {
                o.push(from, from + 3, Tk::Const);
                from += 4;
            }
        }
    }
    if let Some(c) = find(t, from, "<!--") {
        if find(t, c + 4, "-->").is_none() {
            md_inline(&t[..c], from, o);
            o.push(c, n, Tk::Com);
            return "hc".into();
        }
    }
    md_inline(t, from, o);
    String::new()
}

fn tok_diff(t: &str, o: &mut Out) -> String {
    let n = t.len();
    if t.starts_with("+++ ") || t.starts_with("--- ") || t.starts_with("+++\t") || t.starts_with("---\t") || t.starts_with("diff ") || t.starts_with("index ") {
        o.push(0, n, Tk::Head);
    } else if t.starts_with("@@") {
        o.push(0, n, Tk::Meta);
    } else if t.starts_with('+') {
        o.push(0, n, Tk::Ins);
    } else if t.starts_with('-') {
        o.push(0, n, Tk::Del);
    }
    String::new()
}

fn tokenize_with(t: &str, id: &str, state: &str, out: &mut Vec<Token>) -> String {
    let l = by_id(id);
    let mut o = Out { v: out };
    match l.kind {
        Kind::C => tok_c(t, l, state, &mut o),
        Kind::Css => tok_css(t, state, &mut o),
        Kind::Html => tok_html(t, l, state, &mut o),
        Kind::Markdown => tok_markdown(t, state, &mut o),
        Kind::Diff => tok_diff(t, &mut o),
        Kind::Plain => String::new(),
    }
}

/// Tokenizes one line. `state` is what the line before returned (empty for the
/// first). `out` gets the tokens, sorted and never overlapping; the result is
/// the state the next line starts in.
pub fn tokenize_line(t: &str, id: &str, state: &str, out: &mut Vec<Token>) -> String {
    out.clear();
    if t.len() > MAX_HIGHLIGHT_LINE {
        return state.to_string();
    }
    let next = tokenize_with(t, id, state, out);
    out.sort_by_key(|tk| tk.a);
    // Drop overlaps: the first one wins.
    let mut edge = 0;
    out.retain(|tk| {
        if tk.a < edge {
            return false;
        }
        edge = tk.b;
        true
    });
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The class of the token covering `word` in `text`.
    fn class_of(text: &str, lang: &str, word: &str, state: &str) -> Option<Tk> {
        let mut v = Vec::new();
        tokenize_line(text, lang, state, &mut v);
        let at = text.find(word).unwrap();
        v.iter().find(|t| t.a <= at && t.b >= at + word.len()).map(|t| t.tk)
    }

    fn c(text: &str, lang: &str, word: &str) -> Option<Tk> {
        class_of(text, lang, word, "")
    }

    fn states(text: &str, lang: &str) -> String {
        let mut st = String::new();
        let mut v = Vec::new();
        text.split('\n')
            .map(|l| {
                st = tokenize_line(l, lang, &st, &mut v);
                st.clone()
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn languages() {
        assert_eq!(detect("src/main.rs"), "rust");
        assert_eq!(detect("App.tsx"), "ts");
        assert_eq!(detect("Makefile"), "shell");
        assert_eq!(detect("photo.raw"), "plain");
        assert_eq!(detect("README.md"), "markdown");
        assert_eq!(sniff("#!/usr/bin/env bash\necho"), Some("shell"));
        assert_eq!(comment_syntax("rust"), Some(Comment::Line("//")));
        assert_eq!(comment_syntax("html"), Some(Comment::Block("<!--", "-->")));
        assert_eq!(comment_syntax("plain"), None);
    }

    #[test]
    fn tokenizer() {
        assert_eq!(c("const x = 1;", "js", "const"), Some(Tk::Kw));
        assert_eq!(c("const x = 42;", "js", "42"), Some(Tk::Num));
        assert_eq!(c("let s = \"a // b\";", "js", "\"a // b\""), Some(Tk::Str));
        assert_eq!(c("let s = \"a\"; // note", "js", "// note"), Some(Tk::Com));
        assert_eq!(c("doThing(1)", "js", "doThing"), Some(Tk::Fn));
        assert_eq!(c("const r = /a\"b/g;", "js", "/a\"b/g"), Some(Tk::Str));
        assert_eq!(c("x = a / b / c", "js", "/ b /"), None);
        assert_eq!(states("const t = `one\ntwo`;\nx", "js"), "s:`||");
        assert_eq!(states("/* a\nb\nc */ let", "js"), "bc|bc|");
        assert_eq!(class_of("c */ let x", "js", "let", "bc"), Some(Tk::Kw));
        assert_eq!(c("fn f<'a>(c: char) -> char { 'x' }", "rust", "'a"), Some(Tk::Type));
        assert_eq!(c("let c = 'x';", "rust", "'x'"), Some(Tk::Str));
        assert_eq!(c("println!(\"hi\")", "rust", "println"), Some(Tk::Fn));
        assert_eq!(c("#[derive(Debug)]", "rust", "#[derive(Debug)]"), Some(Tk::Meta));
        assert_eq!(states("let s = r#\"a\nb\"#;", "rust"), "s:r#|");
        assert_eq!(states("x = \"\"\"doc\nmore\n\"\"\"\ny", "python"), "s:\"\"\"|s:\"\"\"||");
        assert_eq!(c("@app.route(\"/\")", "python", "@app.route"), Some(Tk::Meta));
        assert_eq!(c("x = f\"hi {a}\"", "python", "f\"hi {a}\""), Some(Tk::Str));
        assert_eq!(c("{ \"name\": \"x\" }", "json", "\"name\""), Some(Tk::Key));
        assert_eq!(c("{ \"name\": \"x\" }", "json", "\"x\""), Some(Tk::Str));
        assert_eq!(c("echo \"$HOME\" $USER", "shell", "$USER"), Some(Tk::Var));
        assert_eq!(c("echo a#b # c", "shell", "# c"), Some(Tk::Com));
        assert_ne!(c("echo a#b # c", "shell", "a#b"), Some(Tk::Com));
        assert_eq!(c("SELECT * from t", "sql", "SELECT"), Some(Tk::Kw));
        assert_eq!(c("SELECT * from t", "sql", "from"), Some(Tk::Kw));
        assert_eq!(c("select 1 -- why", "sql", "-- why"), Some(Tk::Com));
        assert_eq!(c("[package]", "toml", "[package]"), Some(Tk::Head));
        assert_eq!(c("name = \"x\"", "toml", "name"), Some(Tk::Key));
        assert_eq!(c("  image: nginx:1.2", "yaml", "image"), Some(Tk::Key));
        assert_eq!(c("a: 1 # note", "yaml", "# note"), Some(Tk::Com));
        assert_eq!(c("#include <stdio.h>", "c", "#include"), Some(Tk::Meta));
        assert_eq!(c("int main(void)", "c", "int"), Some(Tk::Type));
        assert_eq!(c("  margin: 4px 0;", "css", "margin"), Some(Tk::Key));
        assert_eq!(c("  margin: 4px 0;", "css", "4px"), Some(Tk::Num));
        assert_eq!(c(".btn:hover {", "css", ".btn"), Some(Tk::Type));
        assert_eq!(c("  color: #fff;", "css", "#fff"), Some(Tk::Num));
        assert_eq!(c("<a href=\"x\">y</a>", "html", "href"), Some(Tk::Attr));
        assert_eq!(c("<a href=\"x\">y</a>", "html", "\"x\""), Some(Tk::Str));
        assert_eq!(states("<!-- a\nb -->", "html"), "hc|");
        assert_eq!(class_of("const a = 1;", "html", "const", "emb:js:"), Some(Tk::Kw));
        assert!(states("<script>\nlet a;\n</script>", "html").split('|').nth(1).unwrap().starts_with("emb:js"));
        assert_eq!(c("## Title", "markdown", "## Title"), Some(Tk::Head));
        assert_eq!(c("use `x` and **y**", "markdown", "`x`"), Some(Tk::Code));
        assert_eq!(c("use `x` and **y**", "markdown", "**y**"), Some(Tk::Strong));
        assert_eq!(c("see [docs](http://a.b)", "markdown", "[docs](http://a.b)"), Some(Tk::Link));
        assert_eq!(states("```js\nconst a = 1;\n```\n# h", "markdown"), "fence:```:js:|fence:```:js:||");
        assert_eq!(class_of("const a = 1;", "markdown", "const", "fence:```:js:"), Some(Tk::Kw));
        assert_eq!(c("+added", "diff", "+added"), Some(Tk::Ins));
        assert_eq!(c("-gone", "diff", "-gone"), Some(Tk::Del));
        let mut v = Vec::new();
        tokenize_line(&"x".repeat(MAX_HIGHLIGHT_LINE + 1), "js", "", &mut v);
        assert!(v.is_empty());
        tokenize_line("const a = \"b\" + 1; // c", "js", "", &mut v);
        assert!(v.windows(2).all(|w| w[1].a >= w[0].b));
    }

    #[test]
    fn more_markdown_and_unicode() {
        assert_eq!(c("an *em* word", "markdown", "*em*"), Some(Tk::Em));
        assert_eq!(c("a_b_c", "markdown", "_b_"), None);
        assert_eq!(c("- [x] done", "markdown", "-"), Some(Tk::Kw));
        assert_eq!(c("go to https://x.org/a now", "markdown", "https://x.org/a"), Some(Tk::Link));
        // Tokens never cut a character.
        let line = "let é = \"ü\" + 'ß' // ñ";
        let mut v = Vec::new();
        for id in ["js", "rust", "python", "css", "html", "markdown", "yaml", "toml"] {
            tokenize_line(line, id, "", &mut v);
            for t in &v {
                assert!(line.is_char_boundary(t.a) && line.is_char_boundary(t.b), "{id}: {t:?}");
            }
        }
    }

    #[test]
    fn sniffing_cuts_between_letters() {
        for n in 190..205 {
            sniff(&format!("{}{}", "a".repeat(n), "\u{20ac}\u{1f600}".repeat(20)));
        }
    }
}
