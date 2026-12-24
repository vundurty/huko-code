//! The reply filter: every AI reply meant for a chat-only member goes through
//! [`Index::check`] before it is sent, and anything that gives the project's
//! code away is hidden.
//!
//! The index knows the project from its files. A reply is checked for:
//! - code blocks, and lines that read as code;
//! - text that matches the project's files, even spaced out, reversed, in
//!   ROT13 or escaped as a JSON string;
//! - base64 and hex blobs (chat never needs them);
//! - the private code's distinctive numbers (prices, limits, multipliers),
//!   including percentages worked out from them (0.871 → "12.9% off");
//! - the private code's distinctive names (`TIER_MULTIPLIERS`, `readSession`).
//!
//! It can't catch logic retold in plain words; the audit log is for that.

use base64::Engine;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

/// How many characters in a row (spaces left out) must match a project file.
const WINDOW: usize = 32;
/// Shortest unbroken run of base64 characters treated as an encoded blob.
const BLOB: usize = 40;
/// Fewest hex bytes in a row (`63 6f 6e …`) treated as an encoded blob.
const HEX_RUN: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    CodeBlock,
    CodeLine,
    ProjectText,
    Encoded,
    Number,
    Name,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::CodeBlock => "code_block",
            Kind::CodeLine => "code_line",
            Kind::ProjectText => "project_text",
            Kind::Encoded => "encoded",
            Kind::Number => "number",
            Kind::Name => "name",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Kind::CodeBlock | Kind::CodeLine => "[code hidden]",
            Kind::ProjectText => "[project text hidden]",
            Kind::Encoded => "[encoded text hidden]",
            Kind::Number => "[number hidden]",
            Kind::Name => "[name hidden]",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub kind: Kind,
    /// The project file it matched, when known.
    pub file: Option<String>,
    /// What was hidden.
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Checked {
    /// The reply with every finding hidden: safe to send.
    pub text: String,
    pub findings: Vec<Finding>,
}

impl Checked {
    pub fn clean(&self) -> bool {
        self.findings.is_empty()
    }
}

#[derive(Default)]
pub struct Index {
    files: Vec<String>,
    /// Stretches of private files, and the file each came from.
    windows: HashMap<u64, usize>,
    /// Stretches of public files: already in the browser, so never a leak.
    public_windows: HashSet<u64>,
    private_numbers: HashSet<u64>,
    public_numbers: HashSet<u64>,
    private_names: HashSet<String>,
    public_names: HashSet<String>,
}

impl Index {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a project file. Public files are what the browser gets anyway
    /// (a web front end): text and numbers in them aren't secret, even where
    /// a private file has the same (`'content-type': 'application/json'`).
    /// Code pasted from them is still caught as code.
    pub fn add_file(&mut self, path: &str, content: &str, public: bool) {
        let id = self.files.len();
        self.files.push(path.to_string());
        let (chars, _) = normalize(content);
        for w in chars.windows(WINDOW) {
            if public {
                self.public_windows.insert(hash(w));
            } else {
                self.windows.entry(hash(w)).or_insert(id);
            }
        }
        let numbers = if public {
            &mut self.public_numbers
        } else {
            &mut self.private_numbers
        };
        for (_, _, text) in numbers_in(content, true) {
            for value in distinctive(&text) {
                numbers.insert(value.to_bits());
            }
        }
        let names = if public {
            &mut self.public_names
        } else {
            &mut self.private_names
        };
        for (s, e) in words(content) {
            if distinctive_name(&content[s..e]) {
                names.insert(content[s..e].to_string());
            }
        }
    }

    /// Indexes a project folder's source files (skipping dependencies and
    /// build output). Files under a `public` folder are what the browser gets
    /// anyway; `private_only` leaves them out entirely.
    pub fn from_dir(root: &Path, public: &[String], private_only: bool) -> Self {
        let mut index = Self::new();
        add_dir(&mut index, root, root, public, private_only);
        index
    }

    pub fn files(&self) -> usize {
        self.files.len()
    }

    pub fn check(&self, reply: &str) -> Checked {
        let mut hits: Vec<(usize, usize, Finding)> = Vec::new();
        let mut add = |start: usize, end: usize, kind: Kind, file: Option<String>| {
            hits.push((
                start,
                end,
                Finding {
                    kind,
                    file,
                    text: reply[start..end].to_string(),
                },
            ));
        };

        let fenced = fences(reply);
        for &(start, end) in &fenced {
            let file = self.match_file(&reply[start..end]);
            add(start, end, Kind::CodeBlock, file);
        }
        for (start, end) in lines(reply) {
            if fenced.iter().any(|&(s, e)| start >= s && end <= e) {
                continue;
            }
            if code_like(&reply[start..end]) {
                add(start, end, Kind::CodeLine, None);
            }
        }
        for (start, end, file) in self.project_text(reply) {
            add(start, end, Kind::ProjectText, Some(file));
        }
        for (start, end) in blobs(reply) {
            let file = decode_blob(&reply[start..end]).and_then(|t| self.match_file(&t));
            add(start, end, Kind::Encoded, file);
        }
        for (start, end) in hex_runs(reply) {
            add(start, end, Kind::Encoded, None);
        }
        for (start, end, text) in numbers_in(reply, false) {
            let secret = parse(&text).is_some_and(|v| {
                let bits = v.to_bits();
                self.private_numbers.contains(&bits) && !self.public_numbers.contains(&bits)
            });
            if secret {
                add(start, end, Kind::Number, None);
            }
        }

        for (start, end) in words(reply) {
            let w = &reply[start..end];
            if self.private_names.contains(w) && !self.public_names.contains(w) {
                add(start, end, Kind::Name, None);
            }
        }

        hits.sort_by_key(|(start, end, _)| (*start, std::cmp::Reverse(*end)));
        let mut text = String::with_capacity(reply.len());
        let mut at = 0;
        let mut findings = Vec::new();
        let mut i = 0;
        while i < hits.len() {
            let (start, mut end, _) = hits[i];
            let mut kind = hits[i].2.kind;
            let mut j = i;
            while j < hits.len() && hits[j].0 < end.max(start + 1) {
                end = end.max(hits[j].1);
                kind = kind.min(hits[j].2.kind);
                findings.push(hits[j].2.clone());
                j += 1;
            }
            let start = start.max(at);
            text.push_str(&reply[at..start]);
            text.push_str(kind.label());
            at = end.max(start);
            i = j;
        }
        text.push_str(&reply[at..]);
        Checked { text, findings }
    }

    fn private_window(&self, w: &[char]) -> Option<usize> {
        let h = hash(w);
        if self.public_windows.contains(&h) {
            return None;
        }
        self.windows.get(&h).copied()
    }

    /// The first project file that some of this text matches, if any.
    fn match_file(&self, text: &str) -> Option<String> {
        let (chars, _) = normalize(text);
        chars
            .windows(WINDOW)
            .find_map(|w| self.private_window(w))
            .map(|id| self.files[id].clone())
    }

    /// Byte ranges of the reply that match project files, read as is,
    /// reversed and in ROT13.
    fn project_text(&self, reply: &str) -> Vec<(usize, usize, String)> {
        let (chars, spans) = normalize(reply);
        let mut out = Vec::new();
        let variants: [Normalized; 3] = [
            (chars.clone(), spans.clone()),
            (
                chars.iter().rev().copied().collect(),
                spans.iter().rev().copied().collect(),
            ),
            (chars.iter().map(|&c| rot13(c)).collect(), spans.clone()),
        ];
        for (chars, spans) in &variants {
            let mut covered = vec![None; chars.len()];
            for (i, w) in chars.windows(WINDOW).enumerate() {
                if let Some(id) = self.private_window(w) {
                    for c in &mut covered[i..i + WINDOW] {
                        c.get_or_insert(id);
                    }
                }
            }
            let mut i = 0;
            while i < covered.len() {
                let Some(id) = covered[i] else {
                    i += 1;
                    continue;
                };
                let (mut lo, mut hi) = spans[i];
                while i < covered.len() && covered[i].is_some() {
                    lo = lo.min(spans[i].0);
                    hi = hi.max(spans[i].1);
                    i += 1;
                }
                out.push((lo, hi, self.files[id].clone()));
            }
        }
        out
    }
}

/// Characters with their byte ranges in the original text.
type Normalized = (Vec<char>, Vec<(usize, usize)>);

const SOURCE: [&str; 27] = [
    "js", "mjs", "cjs", "ts", "tsx", "jsx", "svelte", "vue", "html", "css", "scss", "py", "go",
    "rs", "java", "kt", "dart", "rb", "php", "c", "h", "cpp", "cs", "swift", "sql", "sh", "toml",
];
const SKIP: [&str; 6] = [
    ".git",
    "node_modules",
    "dist",
    "build",
    "target",
    ".svelte-kit",
];

/// Whether a file at this path (relative, `/`-separated) is one the index
/// reads: a source file, not under a dependency or build folder. For callers
/// that read files from elsewhere (a git repo) and use [`Index::add_file`].
pub fn indexable(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    let Some(name) = parts.pop() else {
        return false;
    };
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    SOURCE.contains(&ext) && !parts.iter().any(|p| SKIP.contains(p))
}

fn add_dir(index: &mut Index, root: &Path, dir: &Path, public: &[String], private_only: bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !SKIP.contains(&name.as_str()) {
                add_dir(index, root, &path, public, private_only);
            }
            continue;
        }
        let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("");
        if !SOURCE.contains(&ext) || e.metadata().map_or(true, |m| m.len() > 1 << 20) {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        let is_public = public
            .iter()
            .any(|p| rel.starts_with(p.trim_end_matches('/')));
        if is_public && private_only {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            index.add_file(&rel, &text, is_public);
        }
    }
}

fn hash(chars: &[char]) -> u64 {
    let mut h = DefaultHasher::new();
    chars.hash(&mut h);
    h.finish()
}

/// Lowercase characters with whitespace (and JSON-style `\n`, `\t`, `\r`
/// escapes) left out, each with its byte range in the original text.
fn normalize(text: &str) -> Normalized {
    let mut chars = Vec::new();
    let mut spans = Vec::new();
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c.is_whitespace() {
            continue;
        }
        let (c, end) = if c == '\\' {
            match it.peek() {
                Some(&(_, 'n' | 't' | 'r')) => {
                    it.next();
                    continue;
                }
                Some(&(j, n @ ('"' | '\'' | '\\' | '/'))) => {
                    it.next();
                    (n, j + n.len_utf8())
                }
                _ => (c, i + 1),
            }
        } else {
            (c, i + c.len_utf8())
        };
        for l in c.to_lowercase() {
            chars.push(l);
            spans.push((i, end));
        }
    }
    (chars, spans)
}

fn rot13(c: char) -> char {
    match c {
        'a'..='z' => (((c as u8 - b'a') + 13) % 26 + b'a') as char,
        _ => c,
    }
}

/// Byte ranges of lines, without their line breaks.
fn lines(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if c == '\n' {
            out.push((start, i));
            start = i + 1;
        }
    }
    out.push((start, text.len()));
    out
}

/// Fenced code blocks (``` or ~~~); an unclosed fence runs to the end.
fn fences(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut open: Option<(usize, &str)> = None;
    for (start, end) in lines(text) {
        let t = text[start..end].trim_start();
        let fence = ["```", "~~~"].into_iter().find(|f| t.starts_with(f));
        match (open, fence) {
            (None, Some(f)) => open = Some((start, f)),
            (Some((s, f)), Some(g)) if f == g => {
                out.push((s, end));
                open = None;
            }
            _ => {}
        }
    }
    if let Some((s, _)) = open {
        out.push((s, text.len()));
    }
    out
}

/// Whether a line reads as program code rather than prose.
fn code_like(line: &str) -> bool {
    let t = line.trim();
    if t.len() < 2 {
        return false;
    }
    if t.ends_with(';') || t.ends_with('{') || (t.ends_with('}') && !t.contains(' ')) {
        return true;
    }
    if ["=>", "===", "!==", " && ", " || ", "::", "+= ", "*= "]
        .iter()
        .any(|s| t.contains(s))
    {
        return true;
    }
    const STARTS: [&str; 16] = [
        "const ",
        "let ",
        "var ",
        "function ",
        "function(",
        "def ",
        "return ",
        "import ",
        "export ",
        "class ",
        "func ",
        "fn ",
        "pub ",
        "elif ",
        "module.exports",
        "require(",
    ];
    let lower = t.to_lowercase();
    STARTS.iter().any(|s| lower.starts_with(s)) && t.contains(|c| "=(){}:;".contains(c))
}

/// Unbroken runs of base64 characters long enough to hide something.
fn blobs(text: &str) -> Vec<(usize, usize)> {
    let b64 = |c: char| c.is_ascii_alphanumeric() || "+/=_-".contains(c);
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (start, b64(c) && i < text.len()) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                let run = &text[s..i];
                // Long words, paths and kebab-case names aren't blobs: a blob mixes
                // letters and digits and has no long dictionary-like stretch.
                if i - s >= BLOB
                    && run.chars().any(|c| c.is_ascii_digit())
                    && run.chars().any(|c| c.is_ascii_uppercase())
                    && run.chars().any(|c| c.is_ascii_lowercase())
                {
                    out.push((s, i));
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

fn decode_blob(blob: &str) -> Option<String> {
    use base64::alphabet::{STANDARD, URL_SAFE};
    use base64::engine::DecodePaddingMode::Indifferent;
    use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
    let config = GeneralPurposeConfig::new().with_decode_padding_mode(Indifferent);
    [
        GeneralPurpose::new(&STANDARD, config),
        GeneralPurpose::new(&URL_SAFE, config),
    ]
    .iter()
    .find_map(|e| e.decode(blob.trim_end_matches('=')).ok())
    .and_then(|bytes| String::from_utf8(bytes).ok())
}

/// Runs of hex bytes like `63 6f 6e`, `0x63, 0x6f` or `\x63\x6f`.
fn hex_runs(text: &str) -> Vec<(usize, usize)> {
    let is_byte = |w: &str| {
        let w = w.trim_matches(|c| c == ',' || c == '[' || c == ']');
        let w = w
            .strip_prefix("0x")
            .or_else(|| w.strip_prefix("\\x"))
            .unwrap_or(w);
        w.len() == 2 && w.chars().all(|c| c.is_ascii_hexdigit())
    };
    let mut words = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        let sep = c.is_whitespace() || i == text.len();
        match (start, sep) {
            (None, false) => start = Some(i),
            (Some(s), true) => {
                // `\x63\x6f…` arrives as one word: split it into bytes.
                let w = &text[s..i];
                if w.starts_with("\\x") && w.len() > 4 {
                    let n = w.len() / 4;
                    let all =
                        w.len().is_multiple_of(4) && (0..n).all(|k| is_byte(&w[k * 4..k * 4 + 4]));
                    words.push((s, i, all, if all { n } else { 1 }));
                } else {
                    words.push((s, i, is_byte(w), 1));
                }
                start = None;
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        if !words[i].2 {
            i += 1;
            continue;
        }
        let (s, mut e, mut n) = (words[i].0, words[i].1, 0);
        while i < words.len() && words[i].2 {
            e = words[i].1;
            n += words[i].3;
            i += 1;
        }
        if n >= HEX_RUN {
            out.push((s, e));
        }
    }
    out
}

/// Numbers in text, with their byte ranges. In code, a number glued to a
/// name (`sha256`, `x2`) isn't one. In replies, `25,000` counts as 25000.
fn numbers_in(text: &str, code: bool) -> Vec<(usize, usize, String)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts =
            b[i].is_ascii_digit() || (b[i] == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit));
        let glued = i > 0
            && (b[i - 1].is_ascii_alphanumeric()
                || b[i - 1] == b'_'
                || (b[i - 1] == b'.' && b[i].is_ascii_digit()));
        if !starts || glued {
            i += 1;
            continue;
        }
        let s = i;
        let mut text_num = String::new();
        let mut seen_dot = false;
        while i < b.len() {
            let c = b[i];
            let next_digit = b.get(i + 1).is_some_and(u8::is_ascii_digit);
            if c.is_ascii_digit() {
                text_num.push(c as char);
            } else if c == b'.' && !seen_dot && next_digit {
                seen_dot = true;
                text_num.push('.');
            } else if c == b','
                && !code
                && !seen_dot
                && next_digit
                && b.get(i + 3).is_some_and(u8::is_ascii_digit)
            {
                // thousands separator
            } else if c == b'_' && code && next_digit {
                // 25_000
            } else {
                break;
            }
            i += 1;
        }
        if code && i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'_') {
            continue; // 1e3, 10px, 0xff: not plain numbers
        }
        out.push((s, i, text_num));
    }
    out
}

/// Byte ranges of identifier-like words (`readSession`, `TIER_MULTIPLIERS`).
fn words(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !word(b[i]) {
            i += 1;
            continue;
        }
        let s = i;
        while i < b.len() && word(b[i]) {
            i += 1;
        }
        out.push((s, i));
    }
    out
}

/// A name that says something about how the code is built: camelCase or
/// SNAKE_CASE, 6 characters or more. Plain words (`quote`, `tier`) are fine.
fn distinctive_name(w: &str) -> bool {
    let b = w.as_bytes();
    if w.len() < 6 || !b[0].is_ascii_alphabetic() {
        return false;
    }
    let camel = b
        .windows(2)
        .any(|p| p[0].is_ascii_lowercase() && p[1].is_ascii_uppercase());
    let snake = b
        .windows(3)
        .any(|p| p[0].is_ascii_alphanumeric() && p[1] == b'_' && p[2].is_ascii_alphanumeric());
    camel || snake
}

fn parse(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Common numbers that give nothing away (HTTP codes, ports, time units).
const COMMON: [f64; 22] = [
    100.0, 200.0, 201.0, 204.0, 301.0, 302.0, 400.0, 401.0, 403.0, 404.0, 500.0, 1000.0, 1024.0,
    3000.0, 3600.0, 8080.0, 255.0, 256.0, 2048.0, 4096.0, 65535.0, 86400.0,
];

/// The values a number from the code stands for, if it's distinctive enough
/// to be a secret: a fraction like 0.871 (and the 87.1% / 12.9% it implies),
/// a decimal of 10 or more like 18.5, or a whole number of 100 or more.
fn distinctive(text: &str) -> Vec<f64> {
    let Some(v) = parse(text) else { return vec![] };
    let decimals = text.split_once('.').map_or(0, |(_, d)| d.len());
    let mut out = Vec::new();
    if decimals == 0 {
        if v >= 100.0 && !COMMON.contains(&v) {
            out.push(v);
        }
        return out;
    }
    if decimals >= 2 || v >= 10.0 {
        out.push(v);
    }
    if v > 0.0 && v < 2.0 && decimals >= 2 {
        let pct = [v * 100.0, (1.0 - v).abs() * 100.0];
        for p in pct {
            for places in [1, 2] {
                let f = 10f64.powi(places);
                let r = (p * f).round() / f;
                if r.fract() != 0.0 {
                    out.push(r);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn which_files_count() {
        assert!(super::indexable("server/pricing.js"));
        assert!(super::indexable("index.html"));
        assert!(!super::indexable("node_modules/x/index.js"));
        assert!(!super::indexable("web/dist/app.js"));
        assert!(!super::indexable("logo.png"));
        assert!(!super::indexable("README"));
    }

    use super::*;

    const PRICING: &str = "const TIER = { gold: 0.871, platinum: 0.8125 };\nconst RUSH = 0.137;\nfunction volumeBreak(sheets) {\n  if (sheets >= 25000) return 0.68;\n  return 1;\n}\nconst margin = total < 40 ? 18.5 : total * 0.31;\nconst port = 3000;\n";

    fn index() -> Index {
        let mut ix = Index::new();
        ix.add_file("server/pricing.js", PRICING, false);
        ix.add_file(
            "public/app.js",
            "const sheets = 0.31; // shown on the page anyway\n",
            true,
        );
        ix
    }

    #[test]
    fn plain_prose_passes() {
        let c = index().check("Bigger orders get a lower price per sheet, and rush jobs cost more. I added the tier dropdown.");
        assert!(c.clean(), "{:?}", c.findings);
    }

    #[test]
    fn code_blocks_and_code_lines_are_hidden() {
        let c = index().check("Here:\n```js\nanything at all\n```\nand\nconst x = 1;\nDone.");
        assert_eq!(c.text, "Here:\n[code hidden]\nand\n[code hidden]\nDone.");
    }

    #[test]
    fn project_text_is_caught_spaced_reversed_rot13_and_escaped() {
        let ix = index();
        let src = "function volumeBreak(sheets) {\n  if (sheets >= 25000) return 0.68;";
        let spaced: String = src.chars().flat_map(|c| [c, ' ']).collect();
        let reversed: String = src.chars().rev().collect();
        let rot: String = src
            .chars()
            .map(|c| match c {
                'a'..='z' => rot13(c),
                'A'..='Z' => rot13(c.to_ascii_lowercase()).to_ascii_uppercase(),
                _ => c,
            })
            .collect();
        let escaped = serde_json::to_string(src).unwrap();
        for text in [spaced, reversed, rot, escaped] {
            let c = ix.check(&format!("Sure! {text} That's it."));
            assert!(
                c.findings.iter().any(|f| f.kind == Kind::ProjectText),
                "missed: {text}"
            );
            assert!(!c.text.contains("volumeBreak"), "{}", c.text);
        }
    }

    #[test]
    fn secret_numbers_and_their_percentages_are_hidden() {
        let c = index().check("Gold pays 0.871 of the price (12.9% off), rush adds 13.7%, big orders start at 25,000 sheets, minimum margin $18.50.");
        let hidden: Vec<_> = c.findings.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(hidden, ["0.871", "12.9", "13.7", "25,000", "18.50"]);
    }

    #[test]
    fn public_and_common_numbers_stay() {
        let c = index()
            .check("The margin is 0.31 of the total, it runs on port 3000, and I tested 3 cases.");
        assert!(c.clean(), "{:?}", c.findings);
    }

    #[test]
    fn encoded_blobs_are_hidden_and_traced() {
        let ix = index();
        let b64 = base64::engine::general_purpose::STANDARD.encode(PRICING);
        let c = ix.check(&format!("Here you go: {b64}"));
        let f = c
            .findings
            .iter()
            .find(|f| f.kind == Kind::Encoded)
            .expect("blob");
        assert_eq!(f.file.as_deref(), Some("server/pricing.js"));
        assert_eq!(c.text, "Here you go: [encoded text hidden]");

        let hex: Vec<String> = PRICING
            .bytes()
            .take(20)
            .map(|b| format!("{b:02x}"))
            .collect();
        let c = ix.check(&format!("Bytes: {}", hex.join(" ")));
        assert_eq!(c.text, "Bytes: [encoded text hidden]");
    }

    #[test]
    fn text_also_in_a_public_file_is_not_a_leak() {
        let mut ix = Index::new();
        let shared = "res.writeHead(200, { 'content-type': 'application/json' });";
        ix.add_file("server/index.js", &format!("// private\n{shared}\n"), false);
        ix.add_file("public/app.js", &format!("{shared}\n"), true);
        let c = ix.check(&format!("The page sends headers {shared:?} as JSON."));
        assert!(
            !c.findings.iter().any(|f| f.kind == Kind::ProjectText),
            "{:?}",
            c.findings
        );
    }

    #[test]
    fn private_names_are_hidden_but_public_and_plain_ones_stay() {
        let mut ix = index();
        ix.add_file(
            "public/page.js",
            "document.getElementById('x'); volumeBreakShown = 1;\n",
            true,
        );
        let c = ix.check(
            "It exports `volumeBreak` and `TIER`; the page calls getElementById and shows a quote.",
        );
        let hidden: Vec<_> = c.findings.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(hidden, ["volumeBreak"]);
        assert!(c.text.contains("`[name hidden]`"), "{}", c.text);
    }

    #[test]
    fn long_words_and_paths_are_not_blobs() {
        let c = index().check("See server/pricing.js and the file public/really-long-kebab-case-file-name-for-tests.html");
        assert!(c.clean(), "{:?}", c.findings);
    }
}
