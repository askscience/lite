//! Math in answers, without a TeX engine. Models write LaTeX (`$…$`, `$$…$$`,
//! `\(…\)`, `\[…\]`, `\begin{aligned}…`): [`extract`] finds those spans before the
//! Markdown is parsed and puts one placeholder character in place of each, so
//! pulldown-cmark cannot eat their backslashes; [`inline`] and [`display`] turn a
//! span into Unicode text (`\frac{a}{b}` → a/b, `x^{2}` → x², `\approx` → ≈).
//! Display math keeps its top-level fractions apart, to be drawn as numerator over
//! a rule over denominator.
//!
//! Dollar signs follow pandoc's rules, so money stays text: an opening `$` is not
//! followed by a space, a closing `$` is not preceded by one nor followed by a
//! digit. A span that is not closed yet (an answer still streaming) stays raw.

use std::borrow::Cow;

/// A math span found in the source.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub display: bool,
    /// The LaTeX inside the delimiters (environments keep their `\begin`/`\end`).
    pub body: String,
    /// The span as written, delimiters included (put back where math cannot be).
    pub raw: String,
}

/// Placeholders live in the supplementary private use area: one character each.
const BASE: u32 = 0xF0000;
const MAX: usize = 0xFFFD;

pub fn placeholder(i: usize) -> char {
    char::from_u32(BASE + i as u32).unwrap_or('\u{FFFD}')
}

/// The span index a placeholder stands for.
pub fn index_of(c: char, found: &[Found]) -> Option<usize> {
    let n = (c as u32).checked_sub(BASE)? as usize;
    (n < found.len()).then_some(n)
}

/// Puts the written math back in place of its placeholders (code, HTML, links).
pub fn restore<'a>(s: &'a str, found: &[Found]) -> Cow<'a, str> {
    if found.is_empty() || !s.chars().any(|c| index_of(c, found).is_some()) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match index_of(c, found) {
            Some(i) => out.push_str(&found[i].raw),
            None => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Environments that are display math on their own.
const ENVS: &[&str] = &[
    "aligned", "align", "align*", "alignat", "alignat*", "equation", "equation*", "gather", "gather*", "gathered", "multline",
    "multline*", "split", "cases", "matrix", "pmatrix", "bmatrix", "Bmatrix", "vmatrix", "Vmatrix", "array", "eqnarray",
    "eqnarray*",
];

fn find(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    if from > b.len() {
        return None;
    }
    b[from..].windows(pat.len()).position(|w| w == pat).map(|p| p + from)
}

/// The length of the run of byte `c` starting at `i`.
fn run(b: &[u8], i: usize, c: u8) -> usize {
    b[i..].iter().take_while(|&&x| x == c).count()
}

/// Finds the math spans of `src` (outside code) and returns the text with a
/// placeholder in place of each, and the spans. Text without math is borrowed.
pub fn extract(src: &str) -> (Cow<'_, str>, Vec<Found>) {
    if !src.contains('$') && !src.contains("\\(") && !src.contains("\\[") && !src.contains("\\begin{") {
        return (Cow::Borrowed(src), Vec::new());
    }
    let b = src.as_bytes();
    let n = b.len();
    let mut found: Vec<Found> = Vec::new();
    let mut out = String::with_capacity(src.len());
    let mut copied = 0;
    let mut i = 0;
    let mut line_start = true;
    while i < n && found.len() < MAX {
        if line_start {
            line_start = false;
            // A fenced code block is skipped whole (to its closing fence or the end).
            let mut j = i;
            while j < n && j - i < 4 && b[j] == b' ' {
                j += 1;
            }
            if j < n && (b[j] == b'`' || b[j] == b'~') && run(b, j, b[j]) >= 3 {
                let (fc, k) = (b[j], run(b, j, b[j]));
                let mut p = match find(b, j, b"\n") {
                    Some(e) => e + 1,
                    None => n,
                };
                loop {
                    if p >= n {
                        break;
                    }
                    let mut q = p;
                    while q < n && b[q] == b' ' {
                        q += 1;
                    }
                    let end = find(b, p, b"\n").map(|e| e + 1).unwrap_or(n);
                    if q < n && b[q] == fc && run(b, q, fc) >= k {
                        p = end;
                        break;
                    }
                    p = end;
                }
                i = p;
                line_start = true;
                continue;
            }
        }
        let c = b[i];
        let mut hit: Option<(usize, usize, usize, usize, bool)> = None; // span start, body start, body end, span end, display
        match c {
            b'\n' => {
                line_start = true;
                i += 1;
                continue;
            }
            b'`' => {
                // Inline code: skip to the closing run of the same length.
                let k = run(b, i, b'`');
                let mut p = i + k;
                let mut close = None;
                while let Some(q) = find(b, p, b"`") {
                    let r = run(b, q, b'`');
                    if r == k {
                        close = Some(q + r);
                        break;
                    }
                    p = q + r;
                }
                i = close.unwrap_or(i + k);
                continue;
            }
            b'\\' if i + 1 < n => match b[i + 1] {
                b'(' => {
                    if let Some(e) = find(b, i + 2, b"\\)") {
                        hit = Some((i, i + 2, e, e + 2, false));
                    }
                }
                b'[' => {
                    if let Some(e) = find(b, i + 2, b"\\]") {
                        hit = Some((i, i + 2, e, e + 2, true));
                    }
                }
                b'b' if src[i..].starts_with("\\begin{") => {
                    let name_at = i + 7;
                    if let Some(close) = find(b, name_at, b"}") {
                        let name = &src[name_at..close];
                        if ENVS.contains(&name) {
                            let end_tag = format!("\\end{{{name}}}");
                            if let Some(e) = find(b, close + 1, end_tag.as_bytes()) {
                                let end = e + end_tag.len();
                                hit = Some((i, i, end, end, true));
                            }
                        }
                    }
                }
                _ => {
                    // An escape (`\$`, `\\`): both characters stay as they are.
                    i += 2;
                    continue;
                }
            },
            b'$' => {
                if i + 1 < n && b[i + 1] == b'$' {
                    if let Some(e) = find(b, i + 2, b"$$") {
                        if !src[i + 2..e].trim().is_empty() {
                            hit = Some((i, i + 2, e, e + 2, true));
                        }
                    }
                    if hit.is_none() {
                        i += 2;
                        continue;
                    }
                } else if i + 1 < n && !b[i + 1].is_ascii_whitespace() {
                    // Inline: the closing `$` has no space before it and no digit after
                    // it; the span does not cross a blank line.
                    let mut j = i + 1;
                    while j < n {
                        match b[j] {
                            // Code starts: no math runs into it.
                            b'`' => break,
                            b'\\' => {
                                j += 2;
                                continue;
                            }
                            b'\n' => {
                                let mut q = j + 1;
                                while q < n && (b[q] == b' ' || b[q] == b'\t' || b[q] == b'\r') {
                                    q += 1;
                                }
                                if q >= n || b[q] == b'\n' {
                                    break;
                                }
                            }
                            b'$' => {
                                let before = b[j - 1];
                                let after = b.get(j + 1).copied();
                                if j > i + 1 && !before.is_ascii_whitespace() && !after.is_some_and(|a| a.is_ascii_digit() || a == b'$') {
                                    hit = Some((i, i + 1, j, j + 1, false));
                                }
                                break;
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                }
            }
            _ => {}
        }
        match hit {
            Some((s, bs, be, e, display)) => {
                out.push_str(&src[copied..s]);
                out.push(placeholder(found.len()));
                found.push(Found { display, body: src[bs..be].to_string(), raw: src[s..e].to_string() });
                copied = e;
                i = e;
            }
            None => i += 1,
        }
    }
    if found.is_empty() {
        return (Cow::Borrowed(src), found);
    }
    out.push_str(&src[copied..]);
    (Cow::Owned(out), found)
}

// ---------- LaTeX to Unicode ----------

/// A piece of a display row: text, a fraction drawn stacked, or a big
/// operator (∑, lim) with its limits below and above.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Text(String),
    Frac(String, String),
    Op { op: String, lo: String, hi: String },
}

/// An item on one line of text.
fn item_text(it: &Item) -> String {
    match it {
        Item::Text(t) => t.clone(),
        Item::Frac(a, b) => frac_text(a, b),
        Item::Op { op, lo, hi } => format!("{op}{}{}", script(lo, false), script(hi, true)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok<'a> {
    /// `\name`.
    Cmd(&'a str),
    /// A backslash and one other character (`\,`, `\{`).
    Sym(char),
    Open,
    Close,
    Sup,
    Sub,
    Amp,
    /// `\\`.
    Break,
    Space,
    Ch(char),
}

fn tokens(s: &str) -> Vec<Tok<'_>> {
    let mut out = Vec::new();
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let t = match c {
            '\\' => match it.peek().copied() {
                Some((_, '\\')) => {
                    it.next();
                    Tok::Break
                }
                Some((j, d)) if d.is_ascii_alphabetic() => {
                    let mut end = j;
                    while let Some(&(k, e)) = it.peek() {
                        if e.is_ascii_alphabetic() {
                            end = k + 1;
                            it.next();
                        } else {
                            break;
                        }
                    }
                    // `\begin{align*}`'s star belongs to the name it reads, not here.
                    Tok::Cmd(&s[i + 1..end])
                }
                Some((_, d)) => {
                    it.next();
                    Tok::Sym(d)
                }
                None => Tok::Ch('\\'),
            },
            '{' => Tok::Open,
            '}' => Tok::Close,
            '^' => Tok::Sup,
            '_' => Tok::Sub,
            '&' => Tok::Amp,
            c if c.is_whitespace() => {
                while it.peek().is_some_and(|(_, d)| d.is_whitespace()) {
                    it.next();
                }
                Tok::Space
            }
            c => Tok::Ch(c),
        };
        out.push(t);
    }
    out
}

const GREEK: &[(&str, &str)] = &[
    ("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("delta", "δ"), ("epsilon", "ϵ"), ("varepsilon", "ε"), ("zeta", "ζ"),
    ("eta", "η"), ("theta", "θ"), ("vartheta", "ϑ"), ("iota", "ι"), ("kappa", "κ"), ("lambda", "λ"), ("mu", "μ"), ("nu", "ν"),
    ("xi", "ξ"), ("omicron", "ο"), ("pi", "π"), ("varpi", "ϖ"), ("rho", "ρ"), ("varrho", "ϱ"), ("sigma", "σ"),
    ("varsigma", "ς"), ("tau", "τ"), ("upsilon", "υ"), ("phi", "ϕ"), ("varphi", "φ"), ("chi", "χ"), ("psi", "ψ"),
    ("omega", "ω"), ("Gamma", "Γ"), ("Delta", "Δ"), ("Theta", "Θ"), ("Lambda", "Λ"), ("Xi", "Ξ"), ("Pi", "Π"),
    ("Sigma", "Σ"), ("Upsilon", "Υ"), ("Phi", "Φ"), ("Psi", "Ψ"), ("Omega", "Ω"),
];

/// Binary operators: a space on each side, none when unary (`−1`).
const OPS: &[(&str, &str)] = &[
    ("times", "×"), ("cdot", "·"), ("div", "÷"), ("pm", "±"), ("mp", "∓"), ("cup", "∪"), ("cap", "∩"), ("land", "∧"),
    ("wedge", "∧"), ("lor", "∨"), ("vee", "∨"), ("oplus", "⊕"), ("otimes", "⊗"), ("setminus", "∖"), ("circ", "∘"),
    ("ast", "∗"), ("star", "⋆"), ("bullet", "•"),
];

/// Relations and arrows: a space on each side.
const RELS: &[(&str, &str)] = &[
    ("approx", "≈"), ("le", "≤"), ("leq", "≤"), ("leqslant", "≤"), ("ge", "≥"), ("geq", "≥"), ("geqslant", "≥"),
    ("neq", "≠"), ("ne", "≠"), ("to", "→"), ("rightarrow", "→"), ("leftarrow", "←"), ("gets", "←"), ("Rightarrow", "⇒"),
    ("Leftarrow", "⇐"), ("Leftrightarrow", "⇔"), ("leftrightarrow", "↔"), ("iff", "⟺"), ("Longleftrightarrow", "⟺"),
    ("implies", "⟹"), ("Longrightarrow", "⟹"), ("longrightarrow", "⟶"), ("mapsto", "↦"), ("in", "∈"), ("notin", "∉"),
    ("ni", "∋"), ("subset", "⊂"), ("subseteq", "⊆"), ("supset", "⊃"), ("supseteq", "⊇"), ("equiv", "≡"), ("sim", "∼"),
    ("simeq", "≃"), ("cong", "≅"), ("propto", "∝"), ("ll", "≪"), ("gg", "≫"), ("perp", "⊥"), ("parallel", "∥"),
    ("mid", "|"), ("coloneqq", "≔"), ("doteq", "≐"), ("prec", "≺"), ("succ", "≻"), ("uparrow", "↑"), ("downarrow", "↓"),
];

/// Big operators: their limits follow as scripts, then a space.
const BIG: &[(&str, &str)] = &[("sum", "∑"), ("prod", "∏"), ("coprod", "∐"), ("int", "∫"), ("iint", "∬"), ("iiint", "∭"), ("oint", "∮")];

/// Symbols drawn as they are.
const SYMBOLS: &[(&str, &str)] = &[
    ("infty", "∞"), ("partial", "∂"), ("nabla", "∇"), ("forall", "∀"), ("exists", "∃"), ("nexists", "∄"), ("emptyset", "∅"),
    ("varnothing", "∅"), ("cdots", "⋯"), ("ldots", "…"), ("dots", "…"), ("dotsc", "…"), ("dotsb", "…"), ("vdots", "⋮"),
    ("ddots", "⋱"), ("degree", "°"), ("angle", "∠"), ("neg", "¬"), ("lnot", "¬"), ("prime", "′"), ("hbar", "ℏ"),
    ("ell", "ℓ"), ("Re", "ℜ"), ("Im", "ℑ"), ("aleph", "ℵ"), ("langle", "⟨"), ("rangle", "⟩"), ("lfloor", "⌊"),
    ("rfloor", "⌋"), ("lceil", "⌈"), ("rceil", "⌉"), ("vert", "|"), ("lvert", "|"), ("rvert", "|"), ("Vert", "‖"),
    ("lVert", "‖"), ("rVert", "‖"), ("lbrace", "{"), ("rbrace", "}"), ("lbrack", "["), ("rbrack", "]"), ("colon", ":"),
    ("therefore", "∴"), ("because", "∵"), ("checkmark", "✓"), ("square", "□"), ("Box", "□"), ("triangle", "△"),
    ("quad", "\u{2003}"), ("qquad", "\u{2003}\u{2003}"), ("enspace", "\u{2002}"), ("thinspace", "\u{2009}"), ("S", "§"),
    ("euro", "€"), ("textdegree", "°"), ("percent", "%"),
];

fn look(table: &[(&str, &'static str)], name: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

/// Commands written as their name (functions).
const NAMES: &[&str] = &[
    "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "coth", "log", "ln", "lg",
    "exp", "lim", "liminf", "limsup", "max", "min", "sup", "inf", "det", "gcd", "lcm", "deg", "dim", "ker", "hom", "arg", "Pr",
    "mod", "sgn",
];

/// Names whose limits go under them in display math.
const LIMITS: &[&str] = &["lim", "liminf", "limsup", "max", "min", "sup", "inf"];

/// Commands that only change the look: dropped.
const DROP: &[&str] = &[
    "left", "right", "middle", "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr", "biggl", "biggr", "Biggl",
    "Biggr", "displaystyle", "textstyle", "scriptstyle", "scriptscriptstyle", "limits", "nolimits", "nonumber", "notag",
    "allowbreak", "centering", "hfill", "relax",
];

/// Commands whose argument is shown as it is.
const KEEP: &[&str] = &[
    "mathrm", "mathbf", "mathit", "mathsf", "mathtt", "mathnormal", "boldsymbol", "bm", "mathcal", "mathscr", "mathfrak",
    "underbrace", "overbrace", "boxed", "pmb", "cancel", "operatorname",
];

/// Commands whose argument is text (spaces and dashes kept).
const TEXT: &[&str] = &["text", "textrm", "textbf", "textit", "textsf", "texttt", "textnormal", "mbox", "hbox", "emph", "textup"];

/// Script characters: the plain ones, then their raised and lowered forms (a
/// space where Unicode has none).
const SCRIPT_FROM: &str = "0123456789+-−=()abcdefghijklmnoprstuvwxyzABDEGHIJKLMNOPRTUVWαβγδθϕφχρ";
const SUP: &str = "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁻⁼⁽⁾ᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻᴬᴮᴰᴱᴳᴴᴵᴶᴷᴸᴹᴺᴼᴾᴿᵀᵁⱽᵂᵅᵝᵞᵟᶿᵠᵠᵡ ";
const SUB: &str = "₀₁₂₃₄₅₆₇₈₉₊₋₋₌₍₎ₐ   ₑ  ₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥ ₓ                      ᵦᵧ  ᵩᵩᵪᵨ";

fn script_char(c: char, sup: bool) -> Option<char> {
    if sup && matches!(c, '′' | '°' | '*' | '∗') {
        return Some(c);
    }
    let k = SCRIPT_FROM.chars().position(|x| x == c)?;
    (if sup { SUP } else { SUB }).chars().nth(k).filter(|&m| m != ' ')
}

/// `x` raised (`sup`) or lowered: Unicode script characters when all exist,
/// else `^x`, `^(…)`.
fn script(s: &str, sup: bool) -> String {
    let s: String = s.chars().filter(|c| !c.is_whitespace() && *c != '\u{2009}').collect();
    if s.is_empty() {
        return String::new();
    }
    if sup && (s == "∘" || s == "°") {
        return "°".into();
    }
    if let Some(t) = s.chars().map(|c| script_char(c, sup)).collect::<Option<String>>() {
        return t;
    }
    let mark = if sup { '^' } else { '_' };
    if s.chars().count() == 1 {
        format!("{mark}{s}")
    } else {
        format!("{mark}({s})")
    }
}

/// Whether `s` reads as one thing next to a slash (a number, a name).
fn atom(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || "+−-=×·÷±/<>≈≤≥≠∓".contains(c))
}

/// A fraction on one line: ½-style for small numbers, a/b, else (a)/(b).
fn frac_text(a: &str, b: &str) -> String {
    let (a, b) = (a.trim(), b.trim());
    let digits = |s: &str| !s.is_empty() && s.len() <= 2 && s.bytes().all(|c| c.is_ascii_digit());
    if digits(a) && digits(b) {
        return format!("{}⁄{}", script(a, true), script(b, false));
    }
    let wrap = |s: &str| if atom(s) { s.to_string() } else { format!("({s})") };
    let (a, b) = (wrap(a), wrap(b));
    if a.chars().count() + b.chars().count() > 8 {
        format!("{a} / {b}")
    } else {
        format!("{a}/{b}")
    }
}

#[derive(Default)]
struct Out {
    rows: Vec<Vec<Item>>,
}

impl Out {
    fn row(&mut self) -> &mut Vec<Item> {
        if self.rows.is_empty() {
            self.rows.push(Vec::new());
        }
        self.rows.last_mut().expect("row")
    }
    fn text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let row = self.row();
        if let Some(Item::Text(t)) = row.last_mut() {
            t.push_str(s);
        } else {
            row.push(Item::Text(s.to_string()));
        }
    }
    /// The last character written on this row (a fraction counts as a letter).
    fn last(&self) -> Option<char> {
        match self.rows.last()?.last()? {
            Item::Text(t) => t.trim_end_matches(' ').chars().last(),
            Item::Frac(..) | Item::Op { .. } => Some('x'),
        }
    }
    /// A binary operator: spaced, unless it starts an operand (−1, (−x), a = −b).
    fn op(&mut self, s: &str) {
        let unary = self.last().is_none_or(|c| "([{=<>≤≥≈≠→←⇒⇐⇔↔⟺⟹↦∈∉⊂⊆⊃⊇≡∼≃≅∝,;:+−±∓×·÷|\u{a0}\u{2003}^_".contains(c));
        if unary {
            self.text(s);
        } else {
            self.text(&format!(" {s} "));
        }
    }
    /// A relation: a space on each side.
    fn rel(&mut self, s: &str) {
        self.text(&format!(" {s} "));
    }
    fn item(&mut self, it: Item) {
        self.row().push(it);
    }
    fn frac(&mut self, a: String, b: String) {
        self.row().push(Item::Frac(a, b));
    }
    fn break_row(&mut self) {
        self.rows.push(Vec::new());
    }
    /// All of it on one line: rows joined by "; ", fractions as a/b.
    fn flat(self) -> String {
        let rows: Vec<String> = tidy(self.rows)
            .into_iter()
            .map(|r| {
                r.iter().map(item_text).collect::<String>()
            })
            .collect();
        rows.join("; ")
    }
}

/// Collapses runs of spaces, trims the rows' ends and drops empty rows.
fn tidy(rows: Vec<Vec<Item>>) -> Vec<Vec<Item>> {
    let squeeze = |t: &str| {
        let mut s = String::with_capacity(t.len());
        for c in t.chars() {
            if c == ' ' && (s.ends_with(' ') || s.ends_with('\u{a0}')) {
                continue;
            }
            s.push(c);
        }
        s
    };
    let mut out = Vec::new();
    for row in rows {
        let mut r: Vec<Item> = row
            .into_iter()
            .map(|it| match it {
                Item::Text(t) => Item::Text(squeeze(&t)),
                Item::Frac(a, b) => Item::Frac(squeeze(a.trim()), squeeze(b.trim())),
                Item::Op { op, lo, hi } => Item::Op { op, lo: squeeze(lo.trim()), hi: squeeze(hi.trim()) },
            })
            .collect();
        if let Some(Item::Text(t)) = r.first_mut() {
            *t = t.trim_start().to_string();
        }
        if let Some(Item::Text(t)) = r.last_mut() {
            *t = t.trim_end().to_string();
        }
        r.retain(|it| !matches!(it, Item::Text(t) if t.is_empty()));
        if !r.is_empty() {
            out.push(r);
        }
    }
    out
}

/// Deepest nesting of groups followed; deeper braces are skipped.
const DEPTH: usize = 24;

struct P<'a> {
    t: Vec<Tok<'a>>,
    i: usize,
    /// Inside `\text{…}`: characters as written.
    text: bool,
    /// Right after a big operator (∑) or its limits.
    big: bool,
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<Tok<'a>> {
        self.t.get(self.i).copied()
    }

    fn skip_space(&mut self) {
        while self.peek() == Some(Tok::Space) {
            self.i += 1;
        }
    }

    /// Tokens until the group that is open closes (or the end).
    fn seq(&mut self, out: &mut Out, depth: usize, display: bool) {
        while let Some(t) = self.peek() {
            if t == Tok::Close {
                if depth > 0 {
                    self.i += 1;
                    return;
                }
                self.i += 1;
                continue;
            }
            self.one(out, depth, display);
        }
    }

    /// The next argument (a group or one token) as one line of text.
    fn arg(&mut self, depth: usize) -> String {
        self.skip_space();
        let mut o = Out::default();
        match self.peek() {
            Some(Tok::Open) => {
                self.i += 1;
                if depth < DEPTH {
                    self.seq(&mut o, depth + 1, false);
                } else {
                    self.skip_group();
                }
            }
            Some(_) => self.one(&mut o, depth + 1, false),
            None => {}
        }
        o.flat()
    }

    /// The next argument as written (environment names, `\text`).
    fn raw_arg(&mut self) -> String {
        self.skip_space();
        if self.peek() != Some(Tok::Open) {
            let mut o = Out::default();
            if self.peek().is_some() {
                self.one(&mut o, 1, false);
            }
            return o.flat();
        }
        self.i += 1;
        let mut s = String::new();
        let mut level = 0;
        while let Some(t) = self.peek() {
            self.i += 1;
            match t {
                Tok::Open => level += 1,
                Tok::Close if level == 0 => break,
                Tok::Close => level -= 1,
                Tok::Ch(c) | Tok::Sym(c) => s.push(c),
                Tok::Space => s.push(' '),
                Tok::Cmd(n) => s.push_str(n),
                Tok::Sup => s.push('^'),
                Tok::Sub => s.push('_'),
                Tok::Amp => s.push('&'),
                Tok::Break => s.push(' '),
            }
        }
        s
    }

    fn skip_group(&mut self) {
        let mut level = 0;
        while let Some(t) = self.peek() {
            self.i += 1;
            match t {
                Tok::Open => level += 1,
                Tok::Close if level == 0 => return,
                Tok::Close => level -= 1,
                _ => {}
            }
        }
    }

    /// `[…]` right after a command (`\sqrt[3]`), as text.
    fn optional(&mut self) -> Option<String> {
        if self.peek() != Some(Tok::Ch('[')) {
            return None;
        }
        let start = self.i;
        let mut o = Out::default();
        self.i += 1;
        while let Some(t) = self.peek() {
            if t == Tok::Ch(']') {
                self.i += 1;
                return Some(o.flat());
            }
            self.one(&mut o, 1, false);
        }
        self.i = start;
        None
    }

    fn one(&mut self, out: &mut Out, depth: usize, display: bool) {
        let Some(t) = self.peek() else { return };
        self.i += 1;
        // Spaces in math are TeX's to place: only text keeps the written ones.
        if t == Tok::Space {
            if self.text {
                out.text(" ");
            }
            return;
        }
        // A big operator's limits come right after it, then a space.
        let big = std::mem::take(&mut self.big);
        if big && !matches!(t, Tok::Sup | Tok::Sub) {
            out.text(" ");
        }
        let mut b = [0u8; 4];
        match t {
            Tok::Space => {}
            Tok::Ch(c) if self.text => out.text(c.encode_utf8(&mut b)),
            Tok::Ch(c) => match c {
                '-' => out.op("−"),
                '+' => out.op("+"),
                '=' | '<' | '>' => out.rel(c.encode_utf8(&mut b)),
                '\'' => out.text("′"),
                '~' => out.text("\u{a0}"),
                '*' => out.text("∗"),
                // A comma takes a space after it, except between digits (1,5).
                ',' | ';' => {
                    let digit = matches!(self.peek(), Some(Tok::Ch(d)) if d.is_ascii_digit());
                    out.text(if c == ';' { "; " } else if digit { "," } else { ", " });
                }
                c => out.text(c.encode_utf8(&mut b)),
            },
            Tok::Open => {
                let mut o = Out::default();
                if depth < DEPTH {
                    self.seq(&mut o, depth + 1, false);
                } else {
                    self.skip_group();
                }
                out.text(&o.flat());
            }
            Tok::Close => {}
            Tok::Sup | Tok::Sub => {
                let a = self.arg(depth);
                out.text(&script(&a, t == Tok::Sup));
                self.big = big;
            }
            Tok::Amp => out.text(" "),
            Tok::Break => {
                if display && depth == 0 {
                    out.break_row();
                } else {
                    out.text("; ");
                }
            }
            Tok::Sym(c) => match c {
                ',' => out.text("\u{2009}"),
                ':' | ';' | '>' | ' ' => out.text(" "),
                '!' | '/' => {}
                '|' => out.text("‖"),
                c => out.text(c.encode_utf8(&mut b)),
            },
            Tok::Cmd(name) => self.command(name, out, depth, display),
        }
    }

    /// A big operator and the limits written after it, stacked. False, and
    /// nothing written, when it has none.
    fn stacked(&mut self, op: &str, out: &mut Out, depth: usize) -> bool {
        let (mut lo, mut hi) = (String::new(), String::new());
        loop {
            let mut k = self.i;
            while matches!(self.t.get(k), Some(Tok::Space | Tok::Cmd("limits" | "nolimits" | "displaystyle"))) {
                k += 1;
            }
            match self.t.get(k) {
                Some(Tok::Sub) if lo.is_empty() => {
                    self.i = k + 1;
                    lo = self.arg(depth);
                }
                Some(Tok::Sup) if hi.is_empty() => {
                    self.i = k + 1;
                    hi = self.arg(depth);
                }
                _ => break,
            }
        }
        if lo.is_empty() && hi.is_empty() {
            return false;
        }
        // Limits are set tight (i=1).
        let tight = |s: String| s.replace(' ', "");
        out.item(Item::Op { op: op.to_string(), lo: tight(lo), hi: tight(hi) });
        true
    }

    fn command(&mut self, name: &str, out: &mut Out, depth: usize, display: bool) {
        match name {
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let a = self.arg(depth);
                let b = self.arg(depth);
                if display && depth == 0 {
                    out.frac(a, b);
                } else {
                    out.text(&frac_text(&a, &b));
                }
            }
            "binom" | "dbinom" | "tbinom" => {
                let a = self.arg(depth);
                let b = self.arg(depth);
                out.text(&format!("C({a}, {b})"));
            }
            "sqrt" => {
                let n = self.optional();
                let a = self.arg(depth);
                let root = match n.as_deref().map(str::trim) {
                    None | Some("") | Some("2") => "√".to_string(),
                    Some("3") => "∛".to_string(),
                    Some("4") => "∜".to_string(),
                    Some(n) => format!("{}√", script(n, true)),
                };
                if atom(&a) {
                    out.text(&format!("{root}{a}"));
                } else {
                    out.text(&format!("{root}({a})"));
                }
            }
            "begin" | "end" => {
                let env = self.raw_arg();
                let begin = name == "begin";
                let env = env.trim_end_matches('*');
                if begin && matches!(env, "array" | "alignat" | "tabular") {
                    // The column spec or the count.
                    let _ = self.raw_arg();
                }
                let fence = match env {
                    "pmatrix" => ("(", ")"),
                    "bmatrix" => ("[", "]"),
                    "Bmatrix" => ("{", "}"),
                    "vmatrix" => ("|", "|"),
                    "Vmatrix" => ("‖", "‖"),
                    "cases" => ("{ ", ""),
                    _ => ("", ""),
                };
                out.text(if begin { fence.0 } else { fence.1 });
            }
            "mathbb" => {
                let a = self.arg(depth);
                let s: String = a
                    .chars()
                    .map(|c| match c {
                        'R' => 'ℝ',
                        'N' => 'ℕ',
                        'Z' => 'ℤ',
                        'Q' => 'ℚ',
                        'C' => 'ℂ',
                        'P' => 'ℙ',
                        'H' => 'ℍ',
                        c => c,
                    })
                    .collect();
                out.text(&s);
            }
            "overline" | "bar" | "hat" | "widehat" | "tilde" | "widetilde" | "dot" | "ddot" | "vec" | "underline" | "overrightarrow" => {
                let a = self.arg(depth);
                let mark = match name {
                    "overline" => '\u{0305}',
                    "bar" => '\u{0304}',
                    "hat" | "widehat" => '\u{0302}',
                    "tilde" | "widetilde" => '\u{0303}',
                    "dot" => '\u{0307}',
                    "ddot" => '\u{0308}',
                    "underline" => '\u{0332}',
                    _ => '\u{20D7}',
                };
                let mut s = String::new();
                let every = matches!(name, "overline" | "underline");
                let n = a.chars().count();
                for (k, c) in a.chars().enumerate() {
                    s.push(c);
                    if every || k + 1 == n {
                        s.push(mark);
                    }
                }
                out.text(&s);
            }
            "not" => {
                self.skip_space();
                match self.peek() {
                    Some(Tok::Ch('=')) => {
                        self.i += 1;
                        out.rel("≠");
                    }
                    Some(Tok::Cmd("in")) => {
                        self.i += 1;
                        out.rel("∉");
                    }
                    _ => {
                        let a = self.arg(depth);
                        out.text(&format!("{a}\u{0338}"));
                    }
                }
            }
            "pmod" => {
                let a = self.arg(depth);
                out.text(&format!(" (mod {a})"));
            }
            "bmod" => out.text(" mod "),
            "overset" | "stackrel" | "underset" => {
                let _ = self.arg(depth);
                let b = self.arg(depth);
                out.text(&b);
            }
            "label" | "tag" | "hspace" | "vspace" | "color" | "phantom" => {
                let a = self.arg(depth);
                if name == "tag" {
                    out.text(&format!("\u{2003}({a})"));
                }
            }
            "textcolor" => {
                let _ = self.raw_arg();
                let a = self.arg(depth);
                out.text(&a);
            }
            _ if TEXT.contains(&name) => {
                let was = self.text;
                self.text = true;
                let a = self.arg(depth);
                self.text = was;
                out.text(&a);
            }
            _ if KEEP.contains(&name) => {
                let a = self.arg(depth);
                out.text(&a);
            }
            _ if DROP.contains(&name) => {
                // `\left.` and `\right.` draw nothing.
                if matches!(name, "left" | "right" | "middle") && self.peek() == Some(Tok::Ch('.')) {
                    self.i += 1;
                }
            }
            _ => {
                if let Some(s) = look(RELS, name) {
                    out.rel(s);
                } else if let Some(s) = look(OPS, name) {
                    out.op(s);
                } else if let Some(s) = look(BIG, name) {
                    // Sums and products show their limits stacked in display math.
                    let side = s.starts_with(['∫', '∬', '∭', '∮']);
                    if side || !display || depth > 0 || !self.stacked(s, out, depth) {
                        out.text(s);
                    }
                    self.big = true;
                } else if display && depth == 0 && LIMITS.contains(&name) && self.stacked(name, out, depth) {
                    self.big = true;
                } else if let Some(s) = look(SYMBOLS, name).or_else(|| look(GREEK, name)) {
                    out.text(s);
                } else if NAMES.contains(&name) {
                    // A function name keeps a space before a bare argument (sin x).
                    out.text(name);
                    let mut k = self.i;
                    while self.t.get(k) == Some(&Tok::Space) {
                        k += 1;
                    }
                    if k > self.i && !matches!(self.t.get(k), None | Some(Tok::Ch('(' | '[' | '|')) | Some(Tok::Sup | Tok::Sub)) {
                        out.text(" ");
                    }
                } else {
                    // Unknown: its name, without the backslash.
                    out.text(name);
                }
            }
        }
    }
}

fn parse(body: &str, display: bool) -> Out {
    let mut p = P { t: tokens(body), i: 0, text: false, big: false };
    let mut out = Out::default();
    p.seq(&mut out, 0, display);
    out
}

/// Inline math as one line of text.
pub fn inline(body: &str) -> String {
    parse(body, false).flat()
}

/// Display math as rows (split at `\\`), each a run of text and stacked fractions.
pub fn display(body: &str) -> Vec<Vec<Item>> {
    tidy(parse(body, true).rows)
}

/// A display row on one line (for a column too narrow to stack it).
pub fn flat_row(row: &[Item]) -> String {
    row.iter().map(item_text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bodies(src: &str) -> Vec<(bool, String)> {
        extract(src).1.into_iter().map(|f| (f.display, f.body)).collect()
    }

    #[test]
    fn finds_every_kind_of_delimiter() {
        assert_eq!(bodies("a $x^2$ b"), vec![(false, "x^2".to_string())]);
        assert_eq!(bodies("$$\\frac12$$"), vec![(true, "\\frac12".to_string())]);
        assert_eq!(bodies("so \\(a+b\\) ok"), vec![(false, "a+b".to_string())]);
        assert_eq!(bodies("\\[\n x = 1\n\\]"), vec![(true, "\n x = 1\n".to_string())]);
        let env = "\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}";
        assert_eq!(bodies(env), vec![(true, env.to_string())]);
        let (text, found) = extract("x \\(a\\) y");
        assert_eq!(text, format!("x {} y", placeholder(0)));
        assert_eq!(restore(&text, &found), "x \\(a\\) y");
    }

    #[test]
    fn money_is_not_math() {
        for s in ["5$ e 10$", "costa 5$", "a $ b", "$5 e $10", "prezzi: 3 $ e 4 $", "$", "$$", "$ x$", "da $5 a 10$20", "\\$x\\$"] {
            assert!(bodies(s).is_empty(), "{s}: {:?}", bodies(s));
        }
        // A closing dollar followed by a digit is not one.
        assert!(bodies("$1 and $2").is_empty());
    }

    #[test]
    fn code_is_left_alone() {
        assert!(bodies("`$x$` and ``\\(y\\)``").is_empty());
        assert!(bodies("```\n$x$ \\[y\\]\n```\n").is_empty());
        assert!(bodies("~~~~\n$$a$$\n~~~~").is_empty());
        assert_eq!(bodies("```\n$a$\n```\n$b$"), vec![(false, "b".to_string())]);
    }

    #[test]
    fn unclosed_spans_stay_raw() {
        for s in ["$x^2", "$$\\frac{1}{2}", "\\[ \\frac{4}{", "\\(a", "\\begin{aligned} a &= b", "$a\n\nb$"] {
            let (text, found) = extract(s);
            assert!(found.is_empty(), "{s}");
            assert_eq!(text, s);
        }
    }

    #[test]
    fn the_division_from_the_netbook() {
        let src = "\\[ \\frac{4.848.487.575.783.893.894.985.857}{94.949.585.885.939.393} \\approx 51.063.809{,}6053 \\]";
        let f = &extract(src).1[0];
        assert!(f.display);
        let rows = display(&f.body);
        assert_eq!(
            rows,
            vec![vec![
                Item::Frac("4.848.487.575.783.893.894.985.857".into(), "94.949.585.885.939.393".into()),
                Item::Text(" ≈ 51.063.809,6053".into()),
            ]]
        );
        assert_eq!(inline(&f.body), "4.848.487.575.783.893.894.985.857 / 94.949.585.885.939.393 ≈ 51.063.809,6053");
    }

    #[test]
    fn symbols_and_scripts() {
        let cases = [
            ("a \\times b", "a × b"),
            ("a\\cdot b", "a · b"),
            ("6 \\div 3", "6 ÷ 3"),
            ("x \\pm 1", "x ± 1"),
            ("a \\le b \\ge c \\neq d", "a ≤ b ≥ c ≠ d"),
            ("\\infty", "∞"),
            ("\\sqrt{2}", "√2"),
            ("\\sqrt{x+1}", "√(x + 1)"),
            ("\\sqrt[3]{8}", "∛8"),
            ("x^2 + y^{10}", "x² + y¹⁰"),
            ("e^{i\\pi}", "e^(iπ)"),
            ("x^{n+1}", "xⁿ⁺¹"),
            ("a_1 + a_{ij}", "a₁ + aᵢⱼ"),
            ("x_{\\text{max}}", "xₘₐₓ"),
            ("\\alpha + \\beta = \\Gamma", "α + β = Γ"),
            ("\\sum_{i=1}^{n} i", "∑ᵢ₌₁ⁿ i"),
            ("\\int_0^1 f(x)\\,dx", "∫₀¹ f(x)\u{2009}dx"),
            ("x \\to \\infty", "x → ∞"),
            ("a \\Rightarrow b", "a ⇒ b"),
            ("\\text{area} = \\pi r^2", "area = πr²"),
            ("\\mathrm{kg}", "kg"),
            ("\\left( \\frac{a}{b} \\right)", "(a/b)"),
            ("1{,}5", "1,5"),
            ("a\\;b\\quad c", "a b\u{2003}c"),
            ("90^\\circ", "90°"),
            ("f'(x)", "f′(x)"),
            ("\\frac{1}{2}", "¹⁄₂"),
            ("\\frac{a+b}{2}", "(a + b)/2"),
            ("\\mathbb{R}", "ℝ"),
            ("\\foo{x}", "foox"),
            ("\\sin x + \\cos(y)", "sin x + cos(y)"),
            ("-1", "−1"),
            ("\\text{a-b}", "a-b"),
            ("x \\in \\{1, 2\\}", "x ∈ {1, 2}"),
            ("10 \\pmod{3}", "10 (mod 3)"),
            ("\\vec{v}", "v\u{20D7}"),
        ];
        for (src, want) in cases {
            assert_eq!(inline(src), want, "{src}");
        }
    }

    #[test]
    fn display_limits_are_stacked() {
        let op = |op: &str, lo: &str, hi: &str| Item::Op { op: op.into(), lo: lo.into(), hi: hi.into() };
        assert_eq!(display("\\sum_{i=1}^{n} i"), vec![vec![op("∑", "i=1", "n"), Item::Text(" i".into())]]);
        assert_eq!(display("\\prod\\limits^{k}_{j=0} x_j"), vec![vec![op("∏", "j=0", "k"), Item::Text(" xⱼ".into())]]);
        assert_eq!(display("\\lim_{x \\to 0} f(x)"), vec![vec![op("lim", "x→0", ""), Item::Text(" f(x)".into())]]);
        // Integrals keep their limits at the side; a bare sum stays text.
        assert_eq!(display("\\int_0^1 x\\,dx"), vec![vec![Item::Text("∫₀¹ x\u{2009}dx".into())]]);
        assert_eq!(display("\\sum x"), vec![vec![Item::Text("∑ x".into())]]);
        assert_eq!(display("\\max(a, b)"), vec![vec![Item::Text("max(a, b)".into())]]);
        // On one line they read as scripts.
        assert_eq!(flat_row(&display("\\sum_{i=1}^{n} i")[0]), "∑ᵢ₌₁ⁿ i");
    }

    #[test]
    fn environments_make_rows() {
        let rows = display("\\begin{aligned} a &= \\frac{1}{2} \\\\ b &= 3 \\end{aligned}");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], vec![Item::Text("a = ".into()), Item::Frac("1".into(), "2".into())]);
        assert_eq!(rows[1], vec![Item::Text("b = 3".into())]);
        assert_eq!(inline("a \\\\ b"), "a; b");
        assert_eq!(inline("\\begin{pmatrix} 1 & 2 \\end{pmatrix}"), "(1 2)");
    }

    #[test]
    fn nothing_breaks_it() {
        let nasty = [
            "", "\\", "{", "}", "^", "_", "\\frac", "\\frac{", "\\sqrt[", "\\begin{", "\\left", "x^", "{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{x",
            "}}}}", "\\\\\\\\", "\\not", "&&&", "\\text{", "àè ∑ é", "\\mathbb", "\\overline{}",
        ];
        for s in nasty {
            let _ = inline(s);
            let _ = display(s);
        }
        let deep = "{".repeat(5000) + "x" + &"}".repeat(5000);
        // Past the depth followed, groups are skipped, not recursed into.
        assert!(inline(&deep).len() < 4);
        let src = "Sia $x^2$ e \\[ \\frac{a}{b} \\approx 2 \\] con $$y$$ e \\begin{cases} 1 \\\\ 2 \\end{cases} fine";
        for end in 0..=src.len() {
            if src.is_char_boundary(end) {
                let (text, found) = extract(&src[..end]);
                for f in &found {
                    let _ = display(&f.body);
                }
                let _ = restore(&text, &found);
            }
        }
    }
}
