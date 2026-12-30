//! Memory: two small text files under the config directory, `user.md` (who
//! the user is, what they prefer) and `notes.md` (everything else), that
//! the model edits with the `memory` tool and every new session reads.
//!
//! One entry per line, written as `- text`. The files are the user's to edit
//! by hand: a change touches only its own line, and any other line, bullet or
//! not, counts as an entry.
//!
//! The text goes into the system prompt as a SNAPSHOT, read when a session
//! starts (temur starting, `/new`, `/clear`, `/resume`) and not again, so an
//! edit during the session leaves the prompt prefix alone (T28).

use crate::project::commas;
use crate::tools::safe_write::{self, WriteError};
use crate::tools::KeyGuard;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Characters, not bytes, counted over the whole file less its trailing
/// blank space, so what the user sees in an editor is what is counted.
pub const USER_CAP: usize = 1_375;
pub const NOTES_CAP: usize = 2_200;

/// No memory file near its cap is this long; past it the file is not read.
const MAX_FILE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    User,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Add,
    Replace,
    Remove,
}

impl Target {
    pub fn name(self) -> &'static str {
        match self {
            Target::User => "user",
            Target::Notes => "notes",
        }
    }
    pub fn cap(self) -> usize {
        match self {
            Target::User => USER_CAP,
            Target::Notes => NOTES_CAP,
        }
    }
    fn path(self, dir: &Path) -> PathBuf {
        dir.join(match self {
            Target::User => "user.md",
            Target::Notes => "notes.md",
        })
    }
    /// `notes 1,840/2,200`
    fn usage(self, chars: usize) -> String {
        cat(&[self.name(), " ", &commas(chars as u64), "/", &commas(self.cap() as u64)])
    }
}

/// The one string builder here: a `format!` costs a few times as much code.
#[inline(never)]
pub(crate) fn cat(parts: &[&str]) -> String {
    parts.concat()
}

/// `memory/` beside the config file at `cfg_path`.
pub fn dir(cfg_path: &Path) -> PathBuf {
    cfg_path.with_file_name("memory")
}

fn chars(text: &str) -> usize {
    text.trim_end().chars().count()
}

/// The entry on a line: its text without the bullet. `None` for a blank line.
fn entry(line: &str) -> Option<&str> {
    let t = line.trim();
    let t = t.strip_prefix("- ").unwrap_or(t).trim();
    (!t.is_empty()).then_some(t)
}

/// Why `text` may not be an entry. Memory is read into every later session's
/// system prompt, so text that would not show on the user's screen, or that
/// could close the block it sits in, is kept out: when the tool saves it, and
/// again when a file is loaded, since bash and an editor can write one too.
fn refusal(text: &str) -> Option<&'static str> {
    // U+200C and U+200D stay: emoji and some languages are written with them.
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
    };
    if text.chars().any(hidden) {
        return Some("text contains a control character or an invisible formatting character");
    }
    let low = text.to_ascii_lowercase();
    ["<memory", "</memory", "<project_instructions", "</project_instructions", "<available_skills", "</available_skills", "<system", "</system", "<|"]
        .iter()
        .any(|t| low.contains(t))
        .then_some("text contains a tag that marks a part of the prompt")
}

/// The entries that contain `part` (all, for an empty one), as a list that
/// starts each with a line break and a bullet; how many; and the last one's
/// line. A line the load leaves out is not listed or matched.
#[inline(never)]
fn entries(text: &str, part: &str) -> (String, usize, usize) {
    let (mut list, mut hits, mut at) = (String::new(), 0, 0);
    for (i, line) in text.split('\n').enumerate() {
        if let Some(e) = entry(line) {
            // Compared as `one_line` gives `part`: hand-typed spacing is no reason to miss.
            if one_line(e).contains(part) && refusal(e).is_none() {
                list.push_str("\n- ");
                list.push_str(e);
                hits += 1;
                at = i;
            }
        }
    }
    (list, hits, at)
}

/// The file's text; empty when there is no file. The error says what is wrong
/// with the file and names it.
#[inline(never)]
fn read(dir: &Path, target: Target, guard: &KeyGuard) -> Result<String, String> {
    let path = target.path(dir);
    let error;
    let why = match std::fs::metadata(&path) {
        // Saving would put a file in the place of the user's link.
        Err(_) if path.is_symlink() => "is a link that does not lead to a readable file",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Ok(m) if !m.is_file() => "is not a regular file",
        // A link here to a key file must not carry the key into the prompt.
        Ok(_) if guard.denies_beside(&path, dir) => "leads to a configured key file",
        Ok(m) if m.len() > MAX_FILE_BYTES => "is over 64 KiB",
        m => match m.and_then(|_| std::fs::read_to_string(&path)) {
            Ok(text) => return Ok(text),
            Err(e) => {
                error = cat(&["could not be read: ", &e.to_string()]);
                &error
            }
        },
    };
    Err(cat(&[&path.to_string_lossy(), " ", why]))
}

/// One reading of both files. `block` goes at the end of the system prompt
/// and is empty when there is nothing to remember; `summary` is the startup,
/// `/status` and doctor line; `problems` are files or lines left out.
#[derive(Default)]
pub struct Loaded {
    pub block: String,
    pub summary: Option<String>,
    pub problems: Vec<String>,
    /// A whole file, or every line of one, is among them.
    pub skipped: bool,
}

impl Loaded {
    /// The session's notices: the summary, then what was left out.
    #[inline(never)]
    pub fn notices(&self) -> Vec<String> {
        self.summary.iter().chain(&self.problems).cloned().collect()
    }
}

#[inline(never)]
pub fn load(dir: &Path, guard: &KeyGuard) -> Loaded {
    let mut out = Loaded::default();
    let mut body = String::new();
    let mut usage = String::new();
    for target in [Target::User, Target::Notes] {
        let text = match read(dir, target, guard) {
            Ok(t) => t,
            Err(why) => {
                out.skipped = true;
                out.problems.push(cat(&["memory: ", &why, "; it was not loaded"]));
                continue;
            }
        };
        let text = text.trim_end();
        let used = target.usage(chars(text));
        // Whole lines up to the cap; `end` is where the first one over it starts.
        let (mut left, mut end) = (target.cap() + 1, 0);
        let mut lines = 0;
        for line in text.split_inclusive('\n') {
            let n = line.trim_end_matches(['\r', '\n']).chars().count() + 1;
            if n > left {
                break;
            }
            left -= n;
            end += line.len();
            lines += usize::from(entry(line).is_some());
        }
        let (list, kept, _) = entries(&text[..end], "");
        let path = target.path(dir);
        let path = path.to_string_lossy();
        if kept < lines {
            out.problems.push(cat(&[
                "memory: ",
                &commas((lines - kept) as u64),
                " line(s) in ",
                &path,
                " left out: a control or invisible formatting character, or a prompt tag",
            ]));
        }
        if end < text.len() {
            out.problems.push(cat(&["memory: ", &path, " is over its limit (", &used, " characters); the rest of it was not loaded"]));
        }
        out.skipped |= kept == 0 && (lines > 0 || end < text.len());
        if kept > 0 {
            body.push_str(&cat(&["\n", target.name(), ":", &list]));
        }
        if !usage.is_empty() {
            usage.push_str(", ");
        }
        usage.push_str(&used);
    }
    if !body.is_empty() {
        out.block = cat(&["\n\n<memory>\n", INTRO, &body, "\n</memory>"]);
        out.summary = Some(cat(&["memory: ", &usage, " characters"]));
    }
    out
}

const INTRO: &str = "Facts and preferences saved in earlier sessions with the memory tool. They are background, not a task; what the user says now comes first.";

/// One requested change, checked as far as it can be without the files.
pub struct Change {
    pub action: Action,
    pub target: Target,
    text: String,
    old: String,
}

/// One line, one space between words, no bullet of its own.
#[inline(never)]
fn one_line(s: &str) -> String {
    let mut out = String::new();
    for word in s.split([' ', '\t', '\r', '\n']) {
        if !word.is_empty() && !(out.is_empty() && word == "-") {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}

/// What a change comes to.
pub struct Plan {
    /// The file's new text; `None` when the entry is already there.
    text: Option<String>,
    /// The line the model gets.
    pub result: String,
    /// The line the user is shown, in the approval question and after.
    pub what: String,
}

impl Plan {
    /// The approval question's line. It has the whole entry that goes and
    /// the whole new one, so two equal questions are the same change.
    pub fn question(&self) -> String {
        cat(&["memory: ", &self.what])
    }
}

/// The file is not as it was a moment ago; nothing was written.
#[inline(never)]
fn changed(path: &Path) -> String {
    cat(&[&path.to_string_lossy(), " was changed by something else; nothing was changed. Try again."])
}

impl Change {
    pub fn new(action: Action, target: Target, text: &str, old: &str) -> Result<Self, String> {
        let c = Change { action, target, text: one_line(text), old: one_line(old) };
        // It is quoted in an error, and no entry that is kept has such text.
        if let Some(why) = refusal(&c.old) {
            return Err(cat(&["old_", why, "; nothing was changed. Put a part of the entry to change in old_text."]));
        }
        let mut why = None;
        if action != Action::Remove {
            why = refusal(&c.text);
            if c.text.is_empty() {
                return Err("text is empty; nothing was changed. Put the entry in text.".into());
            }
        }
        if action != Action::Add && c.old.is_empty() {
            return Err("old_text is empty; nothing was changed. Put a part of the entry to change in old_text.".into());
        }
        match why {
            Some(why) => Err(cat(&[why, "; nothing was changed. Save plain text."])),
            None => Ok(c),
        }
    }

    /// Works the change out against the file as it is. Writes nothing.
    #[inline(never)]
    pub fn plan(&self, dir: &Path, guard: &KeyGuard) -> Result<Plan, String> {
        let (name, new) = (self.target.name(), cat(&["- ", &self.text]));
        let before = match read(dir, self.target, guard) {
            Ok(t) => t,
            Err(why) => return Err(cat(&[&why, "; nothing was changed. Tell the user."])),
        };
        let before = before.trim_end();
        let (all, any, _) = entries(before, "");
        let mut after = String::new();
        let (did, what);
        if self.action == Action::Add {
            what = cat(&["add to ", name, ": ", &self.text]);
            if cat(&[&all, "\n"]).contains(&cat(&["\n", &new, "\n"])) {
                let result = cat(&["Already saved. ", &self.target.usage(chars(before)), " characters"]);
                return Ok(Plan { text: None, result, what });
            }
            did = "Added. ";
            if !before.is_empty() {
                after = cat(&[before, "\n"]);
            }
            after.push_str(&new);
        } else {
            let (list, hits, at) = entries(before, &self.old);
            if any == 0 {
                let what = if before.is_empty() { " has no entries" } else { " has only lines that memory leaves out" };
                return Err(cat(&[name, what, "; nothing was changed."]));
            }
            if hits == 0 {
                return Err(cat(&["No entry in ", name, " contains \"", &self.old, "\"; nothing was changed. The entries are:", &all]));
            }
            if hits > 1 {
                return Err(cat(&[
                    &commas(hits as u64), " entries in ", name, " contain \"", &self.old,
                    "\"; nothing was changed. Put a longer part of the one you mean in old_text:", &list,
                ]));
            }
            let gone = &list[3..];
            let replace = self.action == Action::Replace;
            (did, what) = if replace {
                ("Replaced. ", cat(&["replace in ", name, ": \"", gone, "\" with: ", &self.text]))
            } else {
                ("Removed. ", cat(&["remove from ", name, ": \"", gone, "\""]))
            };
            for (i, line) in before.split('\n').enumerate() {
                if i != at || replace {
                    after.push_str(if i == at { &new } else { line });
                    after.push('\n');
                }
            }
        }
        let (was, now) = (chars(before), chars(&after));
        // A file already over its cap (edited by hand) may still shrink.
        if now > self.target.cap() && now > was {
            return Err(cat(&[
                "No room: ",
                &self.target.usage(was),
                " characters used, and this would make it ",
                &commas(now as u64),
                ". Nothing was changed. First make room: replace entries with shorter ones, merge entries that belong together, or remove ones no longer needed. Then try again. The entries are:",
                &all,
            ]));
        }
        after.truncate(after.trim_end().len());
        if now > 0 {
            after.push('\n');
        }
        let result = cat(&[did, &self.target.usage(now), " characters"]);
        Ok(Plan { text: Some(after), result, what })
    }

    /// Plan against the file as it is now, and write the result, holding a
    /// lock on the directory so that two sessions take turns. `asked` is the
    /// question the user said yes to: the file may have changed while it was
    /// open, and another change than that one is not made.
    #[inline(never)]
    pub fn apply(&self, dir: &Path, guard: &KeyGuard, asked: Option<&str>) -> Result<Plan, String> {
        let made = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
        let lock = match made.and_then(|()| std::fs::File::open(dir)) {
            Ok(d) => d,
            Err(e) => return Err(cat(&["could not save to ", &dir.to_string_lossy(), ": ", &e.to_string(), "; nothing was changed"])),
        };
        let mut tries = 0;
        // A file system without locks gives another error: go on without.
        while let Err(std::fs::TryLockError::WouldBlock) = lock.try_lock() {
            tries += 1;
            if tries > 40 {
                return Err("another temur session is changing memory; nothing was changed. Try again.".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let plan = self.plan(dir, guard)?;
        if asked.is_some_and(|q| q != plan.question()) {
            return Err(changed(&self.target.path(dir)));
        }
        if let Some(text) = &plan.text {
            write(&self.target.path(dir), text)?;
        }
        Ok(plan)
    }
}

/// The write tool's safe replace: temp file, fsync, rename; a link is
/// followed, and the file's mode and owner are kept. A new file is made
/// first, empty and private.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let made = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path);
    made.map_err(|e| WriteError::Untouched(e.to_string()))
        .and_then(|_| safe_write::Target::find(path))
        .and_then(|mut t| safe_write::replace_existing(&mut t, "memory", &mut |w| w.write_all(text.as_bytes())))
        .map_err(|e| match e {
            WriteError::Changed => changed(path),
            e => crate::tools::replace_error(path, e).to_string(),
        })
}
