//! Pattern permissions: `{tool, pattern, action}` rules from the global
//! config, checked before a tool runs.
//!
//! This module is text only: the glob matcher, the two readings of a bash
//! command, and the verdict for one call. It never runs or opens anything
//! (path spellings are resolved with [`canonicalize_lenient`], which only
//! follows links). The registry acts on the verdict.
//!
//! None of this is a security boundary while bash is available: a command
//! can read or write a file that a path rule covers.

use crate::tools::guard::canonicalize_lenient;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// The tools a rule can name, besides `*`.
pub const TOOLS: &[&str] = &["bash", "read", "write", "edit", "spreadsheet", "glob", "grep"];
/// Caps checked at startup, so a config cannot make every call slow.
pub const MAX_RULES: usize = 256;
pub const MAX_PATTERN_CHARS: usize = 1024;
/// An `allow` does not apply to a longer command.
const ALLOW_MAX_COMMAND_BYTES: usize = 64 * 1024;
/// How much of a pattern a message quotes.
const SHOWN_PATTERN_CHARS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Allow,
    Ask,
    Deny,
}

impl Action {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "allow" => Some(Action::Allow),
            "ask" => Some(Action::Ask),
            "deny" => Some(Action::Deny),
            _ => None,
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Action::Allow => "allow",
            Action::Ask => "ask",
            Action::Deny => "deny",
        }
    }
}

/// One rule as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// One of [`TOOLS`], or `*` for all of them.
    pub tool: String,
    pub pattern: String,
    pub action: Action,
    /// Shipped with temur, not from the user's config.
    pub builtin: bool,
}

impl Rule {
    fn covers(&self, tool: &str) -> bool {
        self.tool == "*" || self.tool == tool
    }

    /// `bash "git push *"`: the tool and pattern as written, cut to length.
    pub fn label(&self) -> String {
        let cut: String = self.pattern.chars().take(SHOWN_PATTERN_CHARS).collect();
        let more = if cut.len() < self.pattern.len() { "..." } else { "" };
        format!("{} \"{cut}{more}\"", self.tool)
    }

    /// How a message to the model or the user names whose rule it is.
    pub fn owner(&self) -> &'static str {
        if self.builtin {
            "a built-in permission rule"
        } else {
            "a permission rule"
        }
    }

    /// Whether this is an `allow` that in effect allows any bash command:
    /// its pattern can start with any program, or with one that runs other
    /// programs. Doctor warns about it.
    pub fn allows_any_command(&self) -> bool {
        if self.action != Action::Allow || !self.covers("bash") {
            return false;
        }
        let mut words = self.pattern.split_whitespace();
        let first = words.next().unwrap_or("");
        if first.contains(['*', '?']) {
            return true;
        }
        let program = first.rsplit('/').next().unwrap_or("");
        if program == "git" {
            // `git status *` is narrow; `git *` and `git -c ...` are not.
            return words.next().is_none_or(|w| w.starts_with('-') || w.contains(['*', '?']));
        }
        const RUNNERS: &[&str] = &[
            "make", "find", "xargs", "env", "sudo", "doas", "su", "sh", "bash", "dash", "ash", "zsh",
            "ksh", "busybox", "perl", "ruby", "node", "awk", "gawk", "lua", "php", "eval", "exec",
            "command",
        ];
        RUNNERS.contains(&program) || program.starts_with("python")
    }
}

/// `.env` files ask before `read` (and, through the stricter of the two
/// lists, before grep). They sit before the user's rules, so a user rule
/// for the same file wins.
fn builtin_rules() -> Vec<Rule> {
    [
        (".env", Action::Ask),
        (".env.*", Action::Ask),
        (".env.example", Action::Allow),
        (".env.sample", Action::Allow),
        (".env.template", Action::Allow),
    ]
    .into_iter()
    .map(|(pattern, action)| Rule {
        tool: "read".into(),
        pattern: pattern.into(),
        action,
        builtin: true,
    })
    .collect()
}

/// What the rules say about one call. The numbers are rule indexes in the
/// [`PermissionSet`] that answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Verdict {
    /// No rule applies: temur behaves as it does without rules.
    #[default]
    NoMatch,
    Allow,
    /// Every rule that asks. An approval covers exactly these.
    Ask(Vec<usize>),
    Deny(usize),
}

impl Verdict {
    /// The stricter of two verdicts: deny, ask, no match, allow. Two asks
    /// keep both sets of rules.
    fn stricter(self, other: Verdict) -> Verdict {
        use Verdict::*;
        match (self, other) {
            (Deny(r), _) | (_, Deny(r)) => Deny(r),
            (Ask(mut a), Ask(b)) => {
                for r in b {
                    if !a.contains(&r) {
                        a.push(r);
                    }
                }
                Ask(a)
            }
            (Ask(a), _) | (_, Ask(a)) => Ask(a),
            (NoMatch, _) | (_, NoMatch) => NoMatch,
            (Allow, Allow) => Allow,
        }
    }

    /// Whether a file with this verdict may be used in a call whose user
    /// approved the rules in `approved`.
    pub fn permits(&self, approved: &[usize]) -> bool {
        match self {
            Verdict::NoMatch | Verdict::Allow => true,
            Verdict::Ask(rules) => rules.iter().all(|r| approved.contains(r)),
            Verdict::Deny(_) => false,
        }
    }
}

// ------------------------------------------------------------- the matcher

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Lit(char),
    /// One character except `/`.
    One,
    /// One character of any kind.
    OneAny,
    /// Any run without `/`.
    Star,
    /// Any run.
    Any,
}

fn path_tokens(pattern: &str) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::new();
    for c in pattern.chars() {
        match (c, out.last()) {
            ('*', Some(Tok::Star | Tok::Any)) => {
                out.pop();
                out.push(Tok::Any);
            }
            ('*', _) => out.push(Tok::Star),
            ('?', _) => out.push(Tok::One),
            _ => out.push(Tok::Lit(c)),
        }
    }
    out
}

fn command_tokens(pattern: &str) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::new();
    for c in pattern.chars() {
        match (c, out.last()) {
            ('*', Some(Tok::Any)) => {}
            ('*', _) => out.push(Tok::Any),
            ('?', _) => out.push(Tok::OneAny),
            _ => out.push(Tok::Lit(c)),
        }
    }
    out
}

/// Match the whole text. The cost is at most pattern length times text
/// length: the set of live pattern positions is carried along the text, so
/// there is no backtracking and no recursion.
fn glob_match(pattern: &[Tok], text: &str) -> bool {
    let mut chars = text.chars();
    let mut p = pattern;
    while let [Tok::Lit(c), rest @ ..] = p {
        if chars.next() != Some(*c) {
            return false;
        }
        p = rest;
    }
    if p == [Tok::Any] {
        return true;
    }
    let n = p.len();
    // A run may be empty, so a live run also makes the next position live.
    let spread = |live: &mut [bool]| {
        for i in 0..n {
            if live[i] && matches!(p[i], Tok::Star | Tok::Any) {
                live[i + 1] = true;
            }
        }
    };
    let mut live = vec![false; n + 1];
    let mut next = vec![false; n + 1];
    live[0] = true;
    spread(&mut live);
    for c in chars {
        next.fill(false);
        for i in 0..n {
            if !live[i] {
                continue;
            }
            match p[i] {
                Tok::Lit(l) => next[i + 1] |= l == c,
                Tok::One => next[i + 1] |= c != '/',
                Tok::OneAny => next[i + 1] = true,
                Tok::Star => next[i] |= c != '/',
                Tok::Any => next[i] = true,
            }
        }
        spread(&mut next);
        if !next.contains(&true) {
            return false;
        }
        std::mem::swap(&mut live, &mut next);
    }
    live[n]
}

/// [`glob_match`], where a pattern ending in `<sep>` and a run also matches
/// without that ending: `dir/**` matches `dir`, `git *` matches `git`.
fn glob_match_or_bare(pattern: &[Tok], sep: char, text: &str) -> bool {
    if glob_match(pattern, text) {
        return true;
    }
    match pattern {
        [head @ .., Tok::Lit(s), Tok::Any] if *s == sep => glob_match(head, text),
        _ => false,
    }
}

// ------------------------------------------------------------------- paths

/// A path as text, `.` and `..` folded, no trailing slash. The root is "".
fn fold(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    parts.iter().map(|p| format!("/{p}")).collect()
}

/// One path in the two spellings rules are compared in. Lexical is only
/// compared with lexical and canonical with canonical.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spelled {
    lexical: String,
    canonical: String,
    /// A `..` is left in the canonical spelling (it follows a missing
    /// directory), so where the path leads is not known.
    unresolved: bool,
}

impl Spelled {
    fn new(path: &Path) -> Self {
        let canon = canonicalize_lenient(path);
        Spelled {
            lexical: fold(path),
            canonical: fold(&canon),
            unresolved: canon.components().any(|c| c == Component::ParentDir),
        }
    }
}

/// `text` relative to `base`, when it is `base` or lies under it.
fn under<'a>(text: &'a str, base: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(base)?;
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix('/')
    }
}

#[derive(Debug, Clone)]
enum PathPattern {
    /// No `/`: the file name, at any depth.
    Name(Vec<Tok>),
    /// The leading part with no wildcard, held as a path, and the rest.
    Under { base: Spelled, rest: Vec<Tok> },
    /// `@outside`.
    Outside,
}

impl PathPattern {
    fn new(pattern: &str, root: &Path, home: Option<&Path>) -> Result<Self, String> {
        if pattern == "@outside" {
            return Ok(PathPattern::Outside);
        }
        if !pattern.contains('/') {
            return Ok(PathPattern::Name(path_tokens(pattern)));
        }
        let (mut base, tail) = if let Some(t) = pattern.strip_prefix("~/") {
            let home = home.ok_or("the pattern starts with ~/ but HOME is not set")?;
            (home.to_path_buf(), t)
        } else if pattern.starts_with('/') {
            (PathBuf::from("/"), pattern)
        } else {
            (root.to_path_buf(), pattern)
        };
        let parts: Vec<&str> = tail.split('/').filter(|p| !p.is_empty()).collect();
        let fixed = parts.iter().take_while(|p| !p.contains(['*', '?'])).count();
        for p in &parts[..fixed] {
            base.push(p);
        }
        Ok(PathPattern::Under {
            base: Spelled::new(&base),
            rest: path_tokens(&parts[fixed..].join("/")),
        })
    }

    fn matches(&self, text: &str, root: &Spelled, canonical: bool) -> bool {
        let side = |s: &Spelled| if canonical { s.canonical.clone() } else { s.lexical.clone() };
        match self {
            PathPattern::Name(toks) => glob_match(toks, text.rsplit('/').next().unwrap_or("")),
            PathPattern::Under { base, rest } => match under(text, &side(base)) {
                Some("") => rest.is_empty() || rest == &[Tok::Any],
                Some(tail) => !rest.is_empty() && glob_match_or_bare(rest, '/', tail),
                None => false,
            },
            PathPattern::Outside => under(text, &side(root)).is_none(),
        }
    }
}

// ---------------------------------------------------------------- commands

const RESERVED: &[&str] = &[
    "!", "if", "then", "else", "elif", "fi", "do", "done", "case", "esac", "while", "until", "for",
    "in", "select", "function", "time", "coproc", "[[", "]]", "{", "}",
];

/// `NAME=...`, `NAME+=...` or `NAME[...]=...` at the start of a word.
fn is_assignment(word: &str) -> bool {
    let name = word
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(word.len());
    let starts_ok = word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
    let rest = &word[name..];
    starts_ok && (rest.starts_with('=') || rest.starts_with("+=") || (rest.starts_with('[') && rest.contains("]=")))
}

/// The strict reading, for `allow`: the command's segments, or `None` when
/// the text holds anything that could make it run something the segments do
/// not show.
fn strict_segments(command: &str) -> Option<Vec<&str>> {
    if command.len() > ALLOW_MAX_COMMAND_BYTES {
        return None;
    }
    let b = command.as_bytes();
    let ends_word = |i: usize| matches!(b.get(i), None | Some(b' ' | b'\t' | b'\n' | b';' | b'&' | b'|'));
    let mut out: Vec<&str> = Vec::new();
    // Every index used to slice is at an ASCII byte, so on a char boundary.
    let (mut seg, mut word, mut i) = (0usize, 0usize, 0usize);
    while i < b.len() {
        match b[i] {
            b'\'' => i += 1 + b[i + 1..].iter().position(|&c| c == b'\'')?,
            b'"' => {
                let len = b[i + 1..].iter().position(|&c| c == b'"')?;
                if b[i + 1..i + 1 + len].iter().any(|c| matches!(c, b'$' | b'`' | b'\\')) {
                    return None;
                }
                i += 1 + len;
            }
            b'$' | b'`' | b'\\' | b'(' | b')' | b'{' | b'}' | b'<' => return None,
            b'#' if i == word => return None,
            b'>' => {
                let before = &b[word..i];
                let digits = !before.is_empty() && before.iter().all(u8::is_ascii_digit);
                let to = if b[i..].starts_with(b">/dev/null") && (!digits || before == b"2") {
                    i + b">/dev/null".len()
                } else if b[i..].starts_with(b">&1") && before == b"2" {
                    i + b">&1".len()
                } else {
                    return None;
                };
                if !ends_word(to) {
                    return None;
                }
                i = to;
                continue;
            }
            b'&' if b.get(i + 1) == Some(&b'>') => return None,
            b';' | b'&' | b'|' | b'\n' => {
                out.push(&command[seg..i]);
                seg = i + 1;
                word = i + 1;
            }
            b' ' | b'\t' => word = i + 1,
            _ => {}
        }
        i += 1;
    }
    out.push(&command[seg..]);
    let out: Vec<&str> = out.into_iter().map(str::trim).filter(|s| !s.is_empty()).collect();
    let plain = |s: &&str| {
        let first = s.split([' ', '\t']).next().unwrap_or("");
        !(is_assignment(first) || RESERVED.contains(&first) || first.contains(['*', '?', '[', '\'', '"']))
    };
    (!out.is_empty() && out.iter().all(plain)).then_some(out)
}

/// The loose reading, for `deny` and `ask`: split inside quotes too, and at
/// grouping and substitution characters. A split inside a quoted value cuts
/// `X='a;b' rm x` so that `b` reads as the command, so a command with a quote
/// or a backslash is also split outside them only.
fn loose_segments(command: &str) -> Vec<String> {
    let text = command.replace("\\\n", "");
    let mut out = split_loosely(&text, false);
    if text.contains(['\'', '"', '\\']) {
        out.extend(split_loosely(&text, true));
    }
    out
}

/// With `quoting`, quoted and escaped characters do not split, and neither
/// do braces, which are words of their own when they group.
fn split_loosely(text: &str, quoting: bool) -> Vec<String> {
    let mut out = vec![String::new()];
    let (mut prev, mut prev2) = (' ', ' ');
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in text.chars() {
        let literal = quoting && (escaped || quote.is_some());
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = quote != Some('\'');
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
        }
        // The `&` of `2>&1` and the `|` of `>|` belong to a redirection.
        let redirect = matches!(prev, '>' | '<') && prev2 != '\\';
        let split = match c {
            _ if literal => false,
            '{' | '}' => !quoting,
            ';' | '\n' | '(' | ')' | '`' => true,
            '&' | '|' => !redirect,
            _ => false,
        };
        if split {
            out.push(String::new());
        } else if let Some(last) = out.last_mut() {
            last.push(c);
        }
        (prev2, prev) = (prev, c);
    }
    out.retain(|s| !s.trim().is_empty());
    out
}

/// Words with quotes and backslashes removed. Blanks inside quotes stay in
/// their word; `None` when a quote does not close.
fn unquoted_words(segment: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut cur: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = segment.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', None | Some('"')) => cur.get_or_insert_with(String::new).extend(chars.next()),
            (_, Some(q)) if c == q => quote = None,
            (_, Some(_)) => cur.get_or_insert_with(String::new).push(c),
            ('\'' | '"', None) => {
                quote = Some(c);
                cur.get_or_insert_with(String::new);
            }
            (' ' | '\t', None) => words.extend(cur.take()),
            _ => cur.get_or_insert_with(String::new).push(c),
        }
    }
    words.extend(cur);
    quote.is_none().then_some(words)
}

/// The words of a loose segment, cut at blanks when a quote does not close.
fn loose_words(segment: &str) -> Vec<String> {
    unquoted_words(segment).unwrap_or_else(|| {
        segment
            .split([' ', '\t'])
            .map(|w| w.replace(['\'', '"', '\\'], ""))
            .collect()
    })
}

/// How deep quotes and substitutions may nest before [`Whole`] gives up on
/// the outermost one.
const MAX_NESTING: u32 = 32;

/// The third reading, for `deny` and `ask`: from every place where a command
/// could start, up to where it would end, with quoted text and `$(...)`,
/// `${...}` and backtick substitutions kept whole. The loose reading cuts
/// those up, so in `X=$(pwd)/a rm x` it takes `/a` for the command. It starts
/// over at each separator, newlines included, so a stray apostrophe on one
/// line seldom hides the next. It is no parser: USAGE lists known misses.
struct Whole {
    text: Vec<char>,
    /// Characters it may still look at. When they run out, nothing is kept
    /// whole any more, so the cost stays in proportion to the text.
    left: usize,
}

impl Whole {
    /// Each command as typed, and as words without their quotes.
    fn commands(command: &str) -> Vec<(String, Vec<String>)> {
        let text: Vec<char> = command.replace("\\\n", "").chars().collect();
        let mut w = Whole { left: text.len().saturating_mul(32), text };
        let mut out = vec![w.command(0, false)];
        for i in 0..w.text.len() {
            if w.text[i] == '`' || w.separates(i) {
                out.push(w.command(i + 1, w.text[i] == '`'));
            }
        }
        out.retain(|(typed, _)| !typed.trim().is_empty());
        out
    }

    fn command(&mut self, start: usize, in_backticks: bool) -> (String, Vec<String>) {
        let (mut words, mut word) = (Vec::new(), String::new());
        let mut i = start;
        while let Some(&c) = self.text.get(i) {
            match c {
                _ if self.separates(i) => break,
                '`' if in_backticks => break,
                '#' if self.starts_word(i) => break,
                ' ' | '\t' => {
                    words.push(std::mem::take(&mut word));
                    i += 1;
                }
                _ => match self.unit(i, ' ', false, 0) {
                    Some(end) => {
                        self.unquote(i, end, &mut word);
                        i = end;
                    }
                    // Never closed: an ordinary character, a quote dropped.
                    None => {
                        if !matches!(c, '\'' | '"') {
                            word.push(c);
                        }
                        i += 1;
                    }
                },
            }
        }
        words.push(word);
        (self.text[start.min(i)..i].iter().collect(), words)
    }

    /// Outside quotes, the character at `i` ends a command. The `&` of
    /// `2>&1` and the `|` of `>|` belong to a redirection.
    fn separates(&self, i: usize) -> bool {
        let back = |n: usize| i.checked_sub(n).map(|at| self.text[at]);
        match self.text[i] {
            ';' | '\n' | '(' | ')' => true,
            '&' | '|' => !matches!(back(1), Some('>' | '<')) || back(2) == Some('\\'),
            _ => false,
        }
    }

    fn starts_word(&self, i: usize) -> bool {
        i == 0 || matches!(self.text[i - 1], ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')')
    }

    /// Where the unit at `i` ends: one character, or all of a quoted text or
    /// a substitution. `inside` is the closing character of what it is in.
    /// `None` when it does not close.
    fn unit(&mut self, i: usize, inside: char, in_double: bool, depth: u32) -> Option<usize> {
        self.left = self.left.checked_sub(1)?;
        if depth > MAX_NESTING {
            return None;
        }
        match (self.text[i], self.text.get(i + 1)) {
            ('\\', next) => Some(i + 1 + usize::from(next.is_some())),
            ('\'', _) if !in_double => self.plain(i + 1, '\'', false),
            ('$', Some('\'')) if !in_double => self.plain(i + 2, '\'', true),
            ('`', _) => self.plain(i + 1, '`', true),
            ('"', _) => self.nested(i + 1, '"', true, depth),
            ('$' | '<' | '>', Some('(')) => self.nested(i + 2, ')', false, depth),
            ('$', Some('{')) => self.nested(i + 2, '}', in_double, depth),
            ('(', _) if inside == ')' => self.nested(i + 1, ')', false, depth),
            _ => Some(i + 1),
        }
    }

    /// Past the next `close`, with nothing else special but a backslash.
    fn plain(&mut self, mut i: usize, close: char, escapes: bool) -> Option<usize> {
        loop {
            self.left = self.left.checked_sub(1)?;
            match *self.text.get(i)? {
                c if c == close => return Some(i + 1),
                '\\' if escapes => i += 2,
                _ => i += 1,
            }
        }
    }

    /// Past the `close` that ends what started before `i`.
    fn nested(&mut self, mut i: usize, close: char, in_double: bool, depth: u32) -> Option<usize> {
        loop {
            match *self.text.get(i)? {
                c if c == close => return Some(i + 1),
                '#' if close == ')' && self.starts_word(i) => i = self.plain(i, '\n', false)?,
                _ => i = self.unit(i, close, in_double, depth + 1)?,
            }
        }
    }

    /// Add the unit `from..to` to `word`, without its quotes. A substitution
    /// is added as typed.
    fn unquote(&self, from: usize, to: usize, word: &mut String) {
        let unit = &self.text[from..to];
        match unit {
            ['\\', rest @ ..] => word.extend(rest),
            ['\'', inner @ .., '\''] | ['$', '\'', inner @ .., '\''] => word.extend(inner),
            ['"', inner @ .., '"'] => {
                let mut chars = inner.iter();
                while let Some(&c) = chars.next() {
                    word.extend(if c == '\\' { chars.next().copied() } else { Some(c) });
                }
            }
            _ => word.extend(unit),
        }
    }
}

/// The texts a loose segment is tried as: as typed, and with whatever hides
/// the command's name taken off.
fn loose_forms(segment: &str, mut words: Vec<String>) -> Vec<String> {
    let mut forms = vec![segment.trim().to_string()];
    words.retain(|w| !w.is_empty());
    let text = |words: &[String]| {
        let joined = words.join(" ");
        joined.split([' ', '\t']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
    };
    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        let op = w.trim_start_matches(|c: char| c.is_ascii_digit());
        if is_assignment(w) || RESERVED.contains(&w) {
            i += 1;
        } else if op.starts_with(['<', '>']) {
            // A bare operator's target is the next word.
            i += if op.trim_start_matches(['<', '>', '&', '|']).is_empty() { 2 } else { 1 };
        } else if w.starts_with('/') && !w.ends_with('/') {
            words[i] = w.rsplit('/').next().unwrap_or("").to_string();
        } else if matches!(w, "env" | "command" | "exec") {
            // A rule may name the wrapper itself. A few are enough: each
            // form costs the length of the segment.
            if forms.len() < 8 {
                forms.push(text(&words[i..]));
            }
            i += 1;
        } else {
            break;
        }
    }
    if i < words.len() {
        forms.push(text(&words[i..]));
    }
    forms
}

// ----------------------------------------------------------------- the set

#[derive(Debug, Clone)]
struct Compiled {
    rule: Rule,
    command: Vec<Tok>,
    path: PathPattern,
}

/// The rules of one session, compiled at startup. The default holds none,
/// built-in ones included, and answers [`Verdict::NoMatch`] for every call.
#[derive(Debug, Clone, Default)]
pub struct PermissionSet {
    rules: Vec<Compiled>,
    root: Option<Spelled>,
}

impl PermissionSet {
    /// The built-in rules, then `user`. The project root is the repository
    /// holding `cwd`, else `cwd`.
    pub fn new(user: Vec<Rule>, cwd: &Path, home: Option<&Path>) -> Result<Self, String> {
        let root = crate::project::repo_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
        let builtin = builtin_rules();
        let before = builtin.len();
        let mut rules = Vec::with_capacity(before + user.len());
        for (i, rule) in builtin.into_iter().chain(user).enumerate() {
            let path = PathPattern::new(&rule.pattern, &root, home)
                .map_err(|e| format!("permission rule {}: {e}", (i + 1).saturating_sub(before)))?;
            rules.push(Compiled { command: command_tokens(&rule.pattern), path, rule });
        }
        Ok(PermissionSet { rules, root: Some(Spelled::new(&root)) })
    }

    pub fn rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().map(|c| &c.rule)
    }

    pub fn rule(&self, i: usize) -> Option<&Rule> {
        self.rules.get(i).map(|c| &c.rule)
    }

    /// Whether any rule asks, so a session needs somebody to ask.
    pub fn any_ask(&self) -> bool {
        self.rules().any(|r| r.action == Action::Ask)
    }

    /// The `/status` lines: a count of the user's own rules, then every rule
    /// in order. Empty for a set with no rules at all.
    pub fn status_lines(&self) -> Vec<String> {
        if self.rules.is_empty() {
            return Vec::new();
        }
        let n = |a: Action| self.rules().filter(|r| !r.builtin && r.action == a).count();
        let (allow, ask, deny) = (n(Action::Allow), n(Action::Ask), n(Action::Deny));
        let first = match allow + ask + deny {
            0 => "permission rules: none in config.json".to_string(),
            total => format!("permission rules: {total} ({allow} allow, {ask} ask, {deny} deny)"),
        };
        let each = self.rules().map(|r| {
            let mark = if r.builtin { " (built-in)" } else { "" };
            format!("  {} {}{mark}", r.action.word(), r.label())
        });
        std::iter::once(first).chain(each).collect()
    }

    /// The verdict for one call, from its raw arguments. An argument that
    /// is missing or not a string matches nothing: the tool reports it.
    pub fn judge(&self, tool: &str, input: &Value, cwd: &Path) -> Verdict {
        if !self.concerns(tool) {
            return Verdict::NoMatch;
        }
        let field = |name: &str| input.get(name).filter(|v| !v.is_null());
        let path = match tool {
            "bash" => {
                return field("command")
                    .and_then(Value::as_str)
                    .map_or(Verdict::NoMatch, |c| self.judge_command(c))
            }
            "glob" | "grep" => match field("path") {
                None => Some(cwd.to_path_buf()),
                Some(v) => v.as_str().map(|p| cwd.join(p)),
            },
            _ => field("filePath").and_then(Value::as_str).map(|p| cwd.join(p)),
        };
        path.map_or(Verdict::NoMatch, |p| self.judge_path(tool, &p))
    }

    /// The verdict for `tool` using the absolute path `path`.
    pub fn judge_path(&self, tool: &str, path: &Path) -> Verdict {
        if !self.concerns(tool) {
            return Verdict::NoMatch;
        }
        self.judge_spelled(tool, &Spelled::new(path))
    }

    /// The verdict for `tool` using `real`, a path with its links already
    /// followed: the canonical half of [`PermissionSet::judge_path`]. The
    /// path as the call wrote it was judged before; judging `real` as if it
    /// had been written would refuse a project reached through a link.
    pub(crate) fn judge_resolved(&self, tool: &str, real: &Path) -> Verdict {
        let Some(root) = self.root.as_ref().filter(|_| self.concerns(tool)) else {
            return Verdict::NoMatch;
        };
        let text = fold(real);
        self.last_match(tool, |c| c.path.matches(&text, root, true))
    }

    /// Whether any rule could apply to `tool`. grep obeys `read` rules too,
    /// since it prints what `read` would.
    fn concerns(&self, tool: &str) -> bool {
        TOOLS.contains(&tool)
            && self
                .rules()
                .any(|r| r.covers(tool) || (tool == "grep" && r.covers("read")))
    }

    fn judge_spelled(&self, tool: &str, path: &Spelled) -> Verdict {
        let own = self.judge_list(tool, path);
        if tool == "grep" {
            own.stricter(self.judge_list("read", path))
        } else {
            own
        }
    }

    /// One tool's list over both spellings, the stricter answer winning, so
    /// a symlink cannot turn a deny into an allow.
    fn judge_list(&self, tool: &str, path: &Spelled) -> Verdict {
        let Some(root) = &self.root else {
            return Verdict::NoMatch;
        };
        let lexical = self.last_match(tool, |c| c.path.matches(&path.lexical, root, false));
        let canonical = self.last_match(tool, |c| c.path.matches(&path.canonical, root, true));
        let verdict = lexical.stricter(canonical);
        if path.unresolved && verdict == Verdict::Allow {
            return Verdict::NoMatch;
        }
        verdict
    }

    fn last_match(&self, tool: &str, hit: impl Fn(&Compiled) -> bool) -> Verdict {
        match self.rules.iter().enumerate().rev().find(|(_, c)| c.rule.covers(tool) && hit(c)) {
            None => Verdict::NoMatch,
            Some((i, c)) => match c.rule.action {
                Action::Allow => Verdict::Allow,
                Action::Ask => Verdict::Ask(vec![i]),
                Action::Deny => Verdict::Deny(i),
            },
        }
    }

    /// Any segment denied, in any loose reading, denies the command; else any
    /// that asks asks; else every segment allowed, read strictly, allows it.
    pub fn judge_command(&self, command: &str) -> Verdict {
        let one = |text: &str| self.last_match("bash", |c| glob_match_or_bare(&c.command, ' ', text));
        let cut = loose_segments(command).into_iter().map(|s| {
            let words = loose_words(&s);
            (s, words)
        });
        let loose = cut
            .chain(Whole::commands(command))
            .flat_map(|(s, words)| loose_forms(&s, words))
            .map(|f| one(&f))
            .filter(|v| matches!(v, Verdict::Ask(_) | Verdict::Deny(_)))
            .reduce(Verdict::stricter);
        if let Some(v) = loose {
            return v;
        }
        match strict_segments(command) {
            Some(segments) if segments.iter().all(|s| one(s) == Verdict::Allow) => Verdict::Allow,
            _ => Verdict::NoMatch,
        }
    }

    /// The per-file check of a glob or grep walk below `root`, or `None`
    /// when no rule can apply to `tool`.
    pub fn walk(&self, tool: &'static str, root: &Path) -> Option<Walk<'_>> {
        self.concerns(tool).then(|| Walk { set: self, tool, root: Spelled::new(root) })
    }
}

/// See [`PermissionSet::walk`]. The walk follows no symlink below its root,
/// so a file's canonical spelling is the root's plus the relative path, and
/// checking a file costs no system call.
pub struct Walk<'a> {
    set: &'a PermissionSet,
    tool: &'static str,
    root: Spelled,
}

impl Walk<'_> {
    /// The verdict for the file at `rel`, relative to the walk's root.
    pub fn judge(&self, rel: &Path) -> Verdict {
        let tail = fold(rel);
        self.set.judge_spelled(
            self.tool,
            &Spelled {
                lexical: format!("{}{tail}", self.root.lexical),
                canonical: format!("{}{tail}", self.root.canonical),
                unresolved: self.root.unresolved,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(tool: &str, pattern: &str, action: Action) -> Rule {
        Rule { tool: tool.into(), pattern: pattern.into(), action, builtin: false }
    }

    fn set(root: &Path, rules: &[(&str, &str, Action)]) -> PermissionSet {
        let rules = rules.iter().map(|(t, p, a)| rule(t, p, *a)).collect();
        PermissionSet::new(rules, root, Some(Path::new("/home/u"))).unwrap()
    }

    /// Whether `pattern`, as a deny on `read`, matches `path` with the
    /// project at /work/proj (which does not exist, so both spellings are
    /// the same text).
    fn hits(pattern: &str, path: &str) -> bool {
        let s = set(Path::new("/work/proj"), &[("read", pattern, Action::Deny)]);
        matches!(s.judge_path("read", Path::new(path)), Verdict::Deny(_))
    }

    fn bash(rules: &[(&str, Action)], command: &str) -> Verdict {
        let rules: Vec<_> = rules.iter().map(|(p, a)| ("bash", *p, *a)).collect();
        set(Path::new("/work/proj"), &rules).judge_command(command)
    }

    fn word(v: &Verdict) -> &'static str {
        match v {
            Verdict::NoMatch => "no match",
            Verdict::Allow => "allow",
            Verdict::Ask(_) => "ask",
            Verdict::Deny(_) => "deny",
        }
    }

    #[test]
    fn path_glob_table() {
        for (pattern, path, want) in [
            // * stops at a slash, ** does not, ? is one character.
            ("/a/*.rs", "/a/x.rs", true),
            ("/a/*.rs", "/a/b/x.rs", false),
            ("/a/**.rs", "/a/b/x.rs", true),
            ("/a/**/x.rs", "/a/b/c/x.rs", true),
            ("/a/**/x.rs", "/a/x.rs", false),
            ("/a/?.rs", "/a/x.rs", true),
            ("/a/?.rs", "/a/xy.rs", false),
            ("/a?b/c", "/a/b/c", false),
            // dir/** is dir itself and everything under it.
            ("/a/b/**", "/a/b", true),
            ("/a/b/**", "/a/b/c/d", true),
            ("/a/b/**", "/a/bc", false),
            ("/a/*/c/**", "/a/b/c", true),
            ("/**", "/", true),
            ("/**", "/etc/passwd", true),
            // No slash: the file name at any depth.
            ("*.pem", "/x/y/key.pem", true),
            ("*.pem", "/x/key.pem/other", false),
            (".env", "/work/proj/sub/.env", true),
            (".env", "/work/proj/.envrc", false),
            // Absolute, home, and relative to the project root.
            ("/etc/passwd", "/etc/passwd", true),
            ("/etc", "/etc/passwd", false),
            ("~/.ssh/**", "/home/u/.ssh/id", true),
            ("~/.ssh/**", "/root/.ssh/id", false),
            ("src/**", "/work/proj/src/a/b.rs", true),
            ("src/**", "/elsewhere/src/b.rs", false),
            ("./notes.txt", "/work/proj/notes.txt", true),
            ("./notes.txt", "/work/proj/sub/notes.txt", false),
            // Brackets and braces are ordinary text.
            ("[ab].txt", "/x/a.txt", false),
            ("[ab].txt", "/x/[ab].txt", true),
            ("{a,b}", "/x/a", false),
            // Outside the project root.
            ("@outside", "/work/proj/a", false),
            ("@outside", "/work/proj", false),
            ("@outside", "/work/proj2/a", true),
            ("@outside", "/work/proj/../x", true),
            ("./@outside", "/work/proj/@outside", true),
            ("./@outside", "/elsewhere", false),
        ] {
            assert_eq!(hits(pattern, path), want, "{pattern} against {path}");
        }
    }

    #[test]
    fn home_pattern_without_home_is_an_error_naming_the_rule() {
        let rules = vec![rule("read", "a", Action::Deny), rule("read", "~/x", Action::Deny)];
        let err = PermissionSet::new(rules, Path::new("/w"), None).unwrap_err();
        assert!(err.starts_with("permission rule 2: "), "{err}");
    }

    #[test]
    fn a_wildcard_in_the_project_path_is_literal() {
        let s = set(Path::new("/w*rk/p"), &[("read", "src/**", Action::Deny)]);
        assert!(matches!(s.judge_path("read", Path::new("/w*rk/p/src/a")), Verdict::Deny(_)));
        assert_eq!(s.judge_path("read", Path::new("/wxrk/p/src/a")), Verdict::NoMatch);
    }

    #[test]
    fn command_glob_table() {
        for (pattern, command, want) in [
            ("git *", "git", true),
            ("git *", "git log", true),
            ("git *", "git log -- a/b c", true),
            ("git *", "github", false),
            ("git *", "agit log", false),
            ("git", "git log", false),
            ("*rm*", "ls /farm", true),
            ("rm ?", "rm x", true),
            ("rm ?", "rm xy", false),
            ("rm **", "rm a/b", true),
            ("@outside", "ls /etc", false),
        ] {
            let v = bash(&[(pattern, Action::Deny)], command);
            assert_eq!(matches!(v, Verdict::Deny(_)), want, "{pattern} against {command}: {v:?}");
        }
    }

    /// The matcher against the plain recursive definition, over every short
    /// pattern and text of a small alphabet.
    #[test]
    fn the_matcher_agrees_with_the_definition() {
        fn slow(p: &[Tok], t: &[char]) -> bool {
            match (p.split_first(), t.split_first()) {
                (None, None) => true,
                (None, _) => false,
                (Some((Tok::Star, r)), _) => slow(r, t) || t.first().is_some_and(|c| *c != '/' && slow(p, &t[1..])),
                (Some((Tok::Any, r)), _) => slow(r, t) || (!t.is_empty() && slow(p, &t[1..])),
                (_, None) => false,
                (Some((Tok::One, r)), Some((c, u))) => *c != '/' && slow(r, u),
                (Some((Tok::OneAny, r)), Some((_, u))) => slow(r, u),
                (Some((Tok::Lit(l), r)), Some((c, u))) => l == c && slow(r, u),
            }
        }
        fn words(alphabet: &[char], max: usize) -> Vec<String> {
            let mut all = vec![String::new()];
            let mut from = 0;
            for _ in 0..max {
                let to = all.len();
                for i in from..to {
                    for c in alphabet {
                        all.push(format!("{}{c}", all[i]));
                    }
                }
                from = to;
            }
            all
        }
        let texts = words(&['a', 'b', '/'], 4);
        for p in words(&['a', '/', '*', '?'], 4) {
            for toks in [path_tokens(&p), command_tokens(&p)] {
                for t in &texts {
                    let chars: Vec<char> = t.chars().collect();
                    assert_eq!(glob_match(&toks, t), slow(&toks, &chars), "{p:?} against {t:?}");
                }
            }
        }
    }

    #[test]
    fn a_pathological_pattern_finishes_quickly() {
        let pattern = "*a".repeat(MAX_PATTERN_CHARS / 2);
        let text = format!("{}b", "a".repeat(20_000));
        let start = std::time::Instant::now();
        assert!(!glob_match(&command_tokens(&pattern), &text));
        assert!(!glob_match(&path_tokens(&pattern), &text));
        // Many wrappers and assignments in one command stay cheap too.
        let long = "env a=1 ".repeat(20_000);
        assert_eq!(bash(&[("rm *", Action::Deny)], &long), Verdict::NoMatch);
        assert!(start.elapsed().as_secs() < 20, "took {:?}", start.elapsed());
    }

    #[test]
    fn the_last_match_wins_and_user_rules_beat_built_in_ones() {
        let root = Path::new("/work/proj");
        let env = Path::new("/work/proj/.env");
        let none = set(root, &[]);
        assert_eq!(word(&none.judge_path("read", env)), "ask");
        assert_eq!(word(&none.judge_path("read", Path::new("/work/proj/.env.local"))), "ask");
        for open in [".env.example", ".env.sample", ".env.template", "env", ".envrc"] {
            let v = none.judge_path("read", &root.join(open));
            assert!(v.permits(&[]), "{open}: {v:?}");
        }
        // Only read, and grep through read's list, are covered.
        assert_eq!(word(&none.judge_path("grep", env)), "ask");
        for tool in ["write", "edit", "spreadsheet", "glob"] {
            assert_eq!(none.judge_path(tool, env), Verdict::NoMatch, "{tool}");
        }

        let off = set(root, &[("read", ".env", Action::Allow), ("read", ".env.*", Action::Allow)]);
        assert_eq!(off.judge_path("read", env), Verdict::Allow);
        assert!(off.judge_path("grep", env).permits(&[]));
        // An allow on grep alone leaves read's list asking.
        let grep_only = set(root, &[("grep", ".env", Action::Allow)]);
        assert_eq!(word(&grep_only.judge_path("grep", env)), "ask");

        let s = set(root, &[("*", "*.txt", Action::Deny), ("read", "ok.txt", Action::Allow)]);
        assert_eq!(s.judge_path("read", &root.join("ok.txt")), Verdict::Allow);
        assert_eq!(word(&s.judge_path("write", &root.join("ok.txt"))), "deny");
        let s = set(root, &[("read", "ok.txt", Action::Allow), ("*", "*.txt", Action::Deny)]);
        assert_eq!(word(&s.judge_path("read", &root.join("ok.txt"))), "deny");
        // Tools no rule can name match nothing, `*` included.
        assert_eq!(s.judge("skill", &json!({"name": "ok.txt"}), root), Verdict::NoMatch);
    }

    #[test]
    fn allow_does_not_apply_to_text_it_cannot_split_safely() {
        for command in [
            "ls 'a", "ls \"a", "ls $HOME", "ls \"$HOME\"", "ls `x`", "ls \"`x`\"", "ls > f", "ls >f",
            "ls >> f", "ls < f", "ls 2> f", "ls 1>/dev/null", "ls >/dev/nullx", "ls 2>&12",
            "ls &>/dev/null", "ls &>/dev/null rm x", "ls <(x)", "ls >(x)", "(ls)", "{ ls; }", "ls \\a",
            "ls \"\\a\"", "ls \\\" ; rm x ; \\\"", "ls # x", "# x", "PATH=x ls", "ls; A+=1 ls", "if ls",
            "! ls", "time ls", "l* a", "l? a", "[ a ]", "'ls' a", "l\"s\" a", "", " ; ",
        ] {
            assert_eq!(strict_segments(command), None, "{command}");
            assert_eq!(bash(&[("*", Action::Allow)], command), Verdict::NoMatch, "{command}");
        }
        let long = format!("ls {}", "a".repeat(ALLOW_MAX_COMMAND_BYTES));
        assert_eq!(bash(&[("*", Action::Allow)], &long), Verdict::NoMatch);

        for command in [
            "ls", "ls '$HOME > f; x'", "ls \"a; b\"", "ls 2>&1", "ls >/dev/null 2>&1", "ls 2>/dev/null",
            "ls *.rs", "ls a#b", "ls && ls | ls || ls; ls &", "ls\nls a", "ls \u{e9}",
        ] {
            assert_eq!(bash(&[("ls *", Action::Allow)], command), Verdict::Allow, "{command}");
        }
        assert_eq!(bash(&[("git status *", Action::Allow)], "/usr/bin/git status"), Verdict::NoMatch);
    }

    #[test]
    fn command_table() {
        use Action::*;
        let git_wc: &[(&str, Action)] = &[("git status *", Allow), ("wc *", Allow)];
        let git: &[(&str, Action)] = &[("git status *", Allow)];
        let rm: &[(&str, Action)] = &[("rm *", Deny)];
        for (command, rules, want) in [
            ("git status && wc -l a", git_wc, "allow"),
            ("git status && make", git, "no match"),
            ("ls; rm -r x", rm, "deny"),
            ("X=1 /bin/rm x", rm, "deny"),
            ("echo $(rm x)", rm, "deny"),
            ("env rm x", rm, "deny"),
            ("\\rm x", rm, "deny"),
            ("ls &>/dev/null rm x", rm, "deny"),
            // Documented misses.
            ("env -i rm x", rm, "no match"),
            ("sh -c 'rm x'", rm, "no match"),
            ("find . -delete", rm, "no match"),
            ("python3 -c 'x'", rm, "no match"),
            // The loose reading errs towards refusing.
            ("echo \"a; rm x\"", rm, "deny"),
            ("ls \\\" ; rm x ; \\\"", rm, "deny"),
            // More spellings of the same command.
            ("rm", rm, "deny"),
            ("r'm' x", rm, "deny"),
            ("rm\t  x", rm, "deny"),
            ("X='a b' rm x", rm, "deny"),
            // A separator inside a quoted or escaped value.
            ("X='a;b' rm x", rm, "deny"),
            ("X=\"a|b\" Y='(c) d' /bin/rm x", rm, "deny"),
            ("X=\"a\\\"; b\" rm x", rm, "deny"),
            ("X=a\\;b rm x", rm, "deny"),
            ("X=${Y}' a' rm x", rm, "deny"),
            ("ls; (X='a;b' rm x)", rm, "deny"),
            ("X='a;b' ls", rm, "no match"),
            ("/usr/bin/env X=1 rm x", rm, "deny"),
            ("command exec rm x", rm, "deny"),
            ("if true; then rm x; fi", rm, "deny"),
            ("! rm x", rm, "deny"),
            (">f rm x", rm, "deny"),
            ("2> f rm x", rm, "deny"),
            ("{ rm x; }", rm, "deny"),
            ("`rm x`", rm, "deny"),
            ("r\\\nm x", rm, "deny"),
            ("echo \\>& rm x", rm, "deny"),
            ("rmdir x", rm, "no match"),
            ("echo rm x", rm, "no match"),
        ] {
            let v = bash(rules, command);
            assert_eq!(word(&v), want, "{command}");
        }
        assert_eq!(word(&bash(&[("env *", Deny)], "/usr/bin/env -i rm x")), "deny");
        // 2>&1 does not split, in either reading.
        assert_eq!(strict_segments("ls 2>&1").unwrap(), ["ls 2>&1"]);
        assert_eq!(loose_segments("ls 2>&1"), ["ls 2>&1"]);
        assert_eq!(word(&bash(&[("1", Deny)], "ls 2>&1")), "no match");
    }

    /// The forms of the F1 and F2 findings, and some documented misses. Other
    /// forms still hide a command: see "Bash patterns" in docs/USAGE.md.
    #[test]
    fn a_substitution_or_a_stray_quote_does_not_hide_the_command() {
        use Action::*;
        let rules: &[(&str, Action)] = &[("rm *", Deny), ("git push *", Ask), ("git push *--force*", Deny)];
        let mut wrong = Vec::new();
        for (command, want) in [
            ("X=$(pwd)/a rm x", "deny"),
            ("X=`pwd`/a rm x", "deny"),
            ("X=${Y}/a rm x", "deny"),
            ("X=${HOME}/bin:$PATH rm x", "deny"),
            ("X=$(date +%s)-x rm x", "deny"),
            ("X=$((1+2))0 rm x", "deny"),
            ("X=$(pwd)/out git push origin main", "ask"),
            ("git push origin ${B} --force", "deny"),
            ("git push origin $(git branch) --force", "deny"),
            // Caught before too.
            ("X=$Y/a rm x", "deny"),
            ("X=\"$(pwd)/a\" rm x", "deny"),
            ("git push origin \"${B}\" --force", "deny"),
            // With quotes in or beside the substitution.
            ("X=$(date)\" x\" rm x", "deny"),
            ("X=\"$(date \"+%F %T\") x\" rm x", "deny"),
            ("X=`date`' x' rm x", "deny"),
            ("X=$'a\\'; b' rm x", "deny"),
            // Nested, and inside a group or another substitution.
            ("X=$(echo $(pwd) ')')/a rm x", "deny"),
            ("X=${Y:-$(pwd) b}/a rm x", "deny"),
            ("echo \"$(X=$(pwd)/a rm x)\"", "deny"),
            ("echo `X=${Y}/a rm x`", "deny"),
            ("(X=$(pwd)/a rm x)", "deny"),
            ("ls && X=$(pwd)/a rm x | cat", "deny"),
            ("X=<(date)/a rm x", "deny"),
            (">$(pwd)/zz rm x", "deny"),
            (">${HOME}/zz rm x", "deny"),
            // A stray apostrophe on an earlier line, or in a comment.
            ("echo hi # it's\nX='a;b' rm x", "deny"),
            ("cat <<E\nit's\nE\nX='a;b' rm x", "deny"),
            ("cat <<E\nit's\nE\nX='a;\nb' rm x", "deny"),
            ("X=$(pwd # it's\n)/a rm x", "deny"),
            // An unclosed substitution or quote hides nothing after it.
            ("X=$(pwd; rm x", "deny"),
            ("X='a; rm x", "deny"),
            // Documented misses.
            ("nohup rm x", "no match"),
            ("timeout 5 rm x", "no match"),
            ("eval rm x", "no match"),
            ("ls | xargs rm", "no match"),
            ("sudo rm x", "no match"),
            ("$(echo rm) x", "no match"),
            ("X=$(case a in a) ls;; esac)/b rm x", "no match"),
            // Nothing here runs either program.
            ("X=$(pwd)/a ls", "no match"),
            ("echo $(pwd)/a rm x", "no match"),
        ] {
            let got = word(&bash(rules, command));
            if got != want {
                wrong.push(format!("{command:?}: {got}, not {want}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_long_hostile_command_is_read_quickly() {
        let start = std::time::Instant::now();
        for piece in ["$(", "${", "`", "\"$(", ";'", "$(a;", "(", "X=$(a)/b ", "\"\n", "'\n;", "$('\n", "${`(\""] {
            let command = piece.repeat(50_000 / piece.len());
            bash(&[("rm *", Action::Deny)], &command);
            bash(&[("rm *", Action::Deny)], &format!("{command}\nrm x"));
        }
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn deny_beats_ask_beats_allow_over_a_whole_command() {
        use Action::*;
        let rules: &[(&str, Action)] = &[("ls *", Allow), ("git push *", Ask), ("rm *", Deny)];
        assert_eq!(word(&bash(rules, "ls && git push && rm x")), "deny");
        assert_eq!(word(&bash(rules, "ls && git push")), "ask");
        assert_eq!(word(&bash(rules, "ls")), "allow");
        // An exception to a general ask must match the loose form too.
        assert_eq!(word(&bash(&[("*", Ask), ("/opt/x *", Allow)], "/opt/x y")), "ask");
        // A deny carved out of a broad allow is weak, as USAGE warns.
        assert_eq!(word(&bash(&[("git *", Allow), ("git push *", Deny)], "git -C . push")), "allow");
    }

    #[test]
    fn the_stricter_spelling_wins() {
        use Action::*;
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().canonicalize().unwrap();
        let proj = real.join("data/proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("x"), "").unwrap();
        std::fs::write(proj.join("plain"), "").unwrap();
        let link = real.join("link");
        std::os::unix::fs::symlink(&proj, &link).unwrap();
        std::os::unix::fs::symlink(proj.join("x"), proj.join("alias")).unwrap();
        let under = |p: &Path| format!("{}/**", p.display());

        // A symlinked pattern covers the real path, and the reverse.
        let s = set(&proj, &[("read", &under(&link), Deny)]);
        assert_eq!(word(&s.judge_path("read", &proj.join("x"))), "deny");
        let s = set(&proj, &[("read", &under(&proj), Deny)]);
        assert_eq!(word(&s.judge_path("read", &link.join("x"))), "deny");
        // A symlinked file cannot turn a deny into an allow.
        let s = set(&proj, &[("read", "x", Deny), ("read", "alias", Allow)]);
        assert_eq!(word(&s.judge_path("read", &proj.join("alias"))), "deny");
        // A symlinked project root is one root in both spellings.
        let s = set(&link, &[("read", "sub/**", Deny), ("read", "@outside", Ask), ("read", "./plain", Allow)]);
        assert_eq!(word(&s.judge_path("read", &link.join("sub/a"))), "deny");
        assert_eq!(s.judge_path("read", &link.join("plain")), Verdict::Allow);
        // Lexically outside, though the same file: the stricter answer.
        assert_eq!(word(&s.judge_path("read", &proj.join("x"))), "ask");
        // `..` through a symlink is where the link leads, not the text.
        let s = set(&proj, &[("read", &format!("{}/data/other", real.display()), Deny)]);
        assert_eq!(word(&s.judge_path("read", &link.join("../other"))), "deny");
        // `..` past a missing directory: allow does not apply, deny does.
        let odd = real.join("gone/../y");
        let s = set(&proj, &[("read", "y", Allow)]);
        assert_eq!(s.judge_path("read", &odd), Verdict::NoMatch);
        let s = set(&proj, &[("read", "y", Deny)]);
        assert_eq!(word(&s.judge_path("read", &odd)), "deny");
    }

    #[test]
    fn an_approval_covers_only_the_rules_it_was_given_for() {
        let a = Verdict::Ask(vec![1]);
        assert!(a.permits(&[1]) && a.permits(&[0, 1]) && !a.permits(&[]) && !a.permits(&[0]));
        let both = a.stricter(Verdict::Ask(vec![2]));
        assert!(!both.permits(&[1]) && both.permits(&[2, 1]));
        assert!(!Verdict::Deny(1).permits(&[1]));
    }

    #[test]
    fn a_bad_argument_matches_nothing() {
        let root = Path::new("/work/proj");
        let s = set(root, &[("*", "*", Action::Deny)]);
        for (tool, input) in [
            ("read", json!({})),
            ("read", json!({"filePath": 3})),
            ("bash", json!({"command": ["rm"]})),
            ("grep", json!({"pattern": "x", "path": 3})),
        ] {
            assert_eq!(s.judge(tool, &input, root), Verdict::NoMatch, "{tool} {input}");
        }
        // glob and grep with no path search the cwd, which has a verdict.
        assert_eq!(word(&s.judge("glob", &json!({"pattern": "x"}), root)), "deny");
        assert_eq!(word(&s.judge("grep", &json!({"pattern": "x", "path": null}), root)), "deny");
    }

    #[test]
    fn labels_cut_a_long_pattern() {
        assert_eq!(rule("bash", "rm *", Action::Deny).label(), "bash \"rm *\"");
        let label = rule("bash", &"x".repeat(200), Action::Deny).label();
        assert_eq!(label, format!("bash \"{}...\"", "x".repeat(80)));
    }

    #[test]
    fn broad_bash_allows_are_recognised() {
        for p in ["*", "* x", "git *", "git", "git -c *", "make *", "sudo *", "/usr/bin/env *", "python3 *"] {
            assert!(rule("bash", p, Action::Allow).allows_any_command(), "{p}");
            assert!(rule("*", p, Action::Allow).allows_any_command(), "{p}");
            assert!(!rule("bash", p, Action::Deny).allows_any_command(), "{p}");
            assert!(!rule("read", p, Action::Allow).allows_any_command(), "{p}");
        }
        for p in ["git status *", "ls *", "wc *", "makeinfo *"] {
            assert!(!rule("bash", p, Action::Allow).allows_any_command(), "{p}");
        }
    }
}
