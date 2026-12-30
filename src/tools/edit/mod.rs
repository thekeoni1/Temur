//! Edit semantics: EXACT match first — a unique exact match (or
//! `replaceAll`) behaves byte-identically to v1. Only when an exact search
//! finds NOTHING (and `replaceAll` is off) are the fuzzy fallbacks in
//! [`matchers`] consulted: line-trimmed, then block-anchor, each erroring
//! on ambiguity rather than guessing. Fuzzy successes are marked in the
//! output so they are never mistaken for exact edits; the tool prompt
//! still demands exactness — the fallback is a net, not an invitation.

pub mod matchers;
mod xlsx;

use super::safe_write::{self, Target, WriteError};
use super::{changed_text, parse_input, resolve_path, ShownState, Tool, ToolCtx, ToolError, ToolOutput};
use serde::Deserialize;
use serde_json::{json, Value};

/// v050: the largest text file edit changes. Edit holds the file and the
/// edited copy, and the fuzzy matcher adds 16 bytes a line on i686 (a span
/// and a trimmed slice), so the worst case at this bound is a file of empty
/// lines: 4 MiB + 64 MiB = 68 MiB, beside the 64 MiB in-place workbook
/// bound. The edited length is held to the same bound before it is built.
const EDIT_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct Params {
    #[serde(rename = "filePath")]
    file_path: String,
    #[serde(rename = "oldString")]
    old_string: String,
    #[serde(rename = "newString")]
    new_string: String,
    #[serde(rename = "replaceAll", default, deserialize_with = "super::coerce::lenient_bool")]
    replace_all: bool,
}

pub struct EditTool;

impl Tool for EditTool {
    /// T46: The registry asks before dispatch: this tool has one
    /// question and no second one to compose with.
    fn approval_site(&self) -> crate::tools::ApprovalSite {
        crate::tools::ApprovalSite::Registry
    }

    fn name(&self) -> &'static str {
        "edit"
    }
    fn description(&self) -> &'static str {
        include_str!("../prompts/edit.txt")
    }
    fn description_compact(&self) -> &'static str {
        include_str!("../prompts/compact/edit.txt")
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "filePath": {"type": "string", "description": "The absolute path to the file to modify"},
                "oldString": {"type": "string", "description": "The text to replace"},
                "newString": {"type": "string", "description": "The text to replace it with (must be different from oldString)"},
                "replaceAll": {"type": "boolean", "description": "Replace all occurrences of oldString (default false)"}
            },
            "required": ["filePath", "oldString", "newString"]
        })
    }

    fn execute(&self, input: Value, ctx: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        let p: Params = parse_input(input)?;
        if p.old_string.is_empty() {
            return Err(ToolError::InvalidInput("oldString must not be empty".into()));
        }
        if p.old_string == p.new_string {
            return Err(ToolError::InvalidInput(
                "newString equals oldString: there is nothing to change. If the file already reads the way you want, do not edit it again; continue with the task.".into(),
            ));
        }
        let path = resolve_path(ctx, &p.file_path)?;
        // T18: before the read (an edit both reads and rewrites the file).
        ctx.guard.check(&path)?;
        #[cfg(test)]
        super::swap_tests::reach("checked");
        // T64 P0a (F9): say why the file cannot be edited. "File not found"
        // is only for a missing path; it used to cover a binary file too,
        // and the model went looking for a file that was right there.
        std::fs::metadata(&path).map_err(|e| read_error(&path, e))?;
        // v047: an .xlsx is edited in place, cell by cell (edit/xlsx.rs); an
        // .xlsm is refused before anything opens it.
        match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("xlsx") => return xlsx::edit(ctx, &p, &path),
            Some("xlsm") => return Err(xlsx::macro_refusal(&p.file_path)),
            _ => {}
        }
        let is_document = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(crate::tools::office::writes_as_document);
        if is_document {
            return Err(ToolError::failed(format!(
                "{}: temur cannot edit documents in place; read shows their text; write builds a new document from your content and saves it beside this one, which stays unchanged",
                path.display()
            )));
        }
        // text-swap-p1: from here on the edit is about this one file: the
        // text is read from it, and only it is changed.
        let mut target = ctx.hold(&path, "edit")?;
        let meta = target.metadata().map_err(|e| read_error(&path, e))?;
        // v050: refused before it is read (meta.len() is u64 on every target).
        if meta.len() > EDIT_MAX_FILE_BYTES {
            return Err(ToolError::failed(format!(
                "{} is {} bytes, over the {} MiB limit for files edit changes; nothing was changed. Change it with bash, or ask the user.",
                path.display(),
                meta.len(),
                EDIT_MAX_FILE_BYTES / (1024 * 1024)
            )));
        }
        let file = target.open(libc::O_RDONLY).map_err(|e| read_error(&path, e))?;
        let file = file.ok_or_else(|| changed_text(&path, "edit"))?;
        let content = std::io::read_to_string(file).map_err(|e| read_error(&path, e))?;
        #[cfg(test)]
        super::swap_tests::reach("read");
        // F28: the same two expressions read uses, so equal files compare
        // equal against what a read recorded.
        let key_len = meta.len();
        let key_mtime = meta.modified().ok();
        let matches = content.matches(&p.old_string).count();
        if matches == 0 {
            return self.execute_fuzzy(ctx, &p, &path, &mut target, &content, key_len, key_mtime);
        }
        if matches > 1 && !p.replace_all {
            return Err(ToolError::failed(format!(
                "oldString appears {matches} times in the file. Provide more surrounding context to make it unique, or set replaceAll to true."
            )));
        }
        // T63 P2a, the EDIT IDEMPOTENCY GUARD: a resent edit whose newString
        // extends oldString in place would apply a second time, because
        // oldString still matches inside the edited text. The fuzzy path is
        // not reached here and is unchanged.
        let applied = applied_sites(&content, &p.old_string, &p.new_string);
        if applied > 0 {
            return Err(already_applied_error(applied as u64, matches as u64, p.replace_all));
        }
        // v050: the edited length, in u64, before the copy is built.
        let uses = if p.replace_all { matches as u64 } else { 1 };
        check_edited_len(
            &path,
            xlsx::edited_len(content.len() as u64, uses, p.old_string.len() as u64, p.new_string.len() as u64),
        )?;
        let (new_content, count) = if p.replace_all {
            (content.replace(&p.old_string, &p.new_string), matches)
        } else {
            (content.replacen(&p.old_string, &p.new_string, 1), 1)
        };
        write_edited(&path, &mut target, new_content.as_bytes())?;
        // T19: an edit arms write's read-first check, as a read does. Since
        // F27 only an edit that applied counts: a refused edit (not found,
        // ambiguous, block-anchor on an unread file) says nothing about what
        // the model has seen, and recording it let the refused block-anchor
        // edit apply on its resend (bypass probe, 2026-10-01).
        ctx.record_held(&target.real, target.id(), None);
        Ok(ToolOutput {
            title: p.file_path,
            output: format!("Edited {} ({count} replacement(s))", path.display()),
        })
    }
}

/// T63 P2a: the refusal for an edit that looks already applied. Moved out
/// of `execute` unchanged in v047 so the workbook edit gives the same text.
fn already_applied_error(applied: u64, matches: u64, replace_all: bool) -> ToolError {
    let mut msg = "this edit looks already applied: newString is already present at the match site. Read the file before editing it again."
        .to_string();
    // A mixed replaceAll (some sites done, some not) is refused
    // outright, never partially applied, and says how many are done
    // so the model reads the file instead of guessing.
    if replace_all {
        msg.push_str(&format!(
            " With replaceAll, {applied} of {matches} match sites already carry newString, so nothing was changed."
        ));
        // T65 P3 (review finding 3): a mixed replaceAll is a rename
        // half done, and the count alone left the model to invent a
        // way out. The way out is a wider oldString, which the
        // review measured: "parse(" to "parse_all(" finishes the
        // rename the bare "parse" could not. Only the message
        // changes; the guard still refuses and still applies
        // nothing.
        if applied < matches {
            msg.push_str(&format!(
                " To change the other {}, widen oldString with the text around it (for example the character that follows it) so it no longer occurs inside newString.",
                matches - applied
            ));
        }
    }
    ToolError::failed(msg)
}

/// T63 P2a: how many matches of `old` sit where replacing `old` with `new`
/// has already happened. For each offset k at which `old` sits inside `new`,
/// a match of `old` at byte i is already applied when the text starting at
/// i - k is exactly `new`. Any such match refuses the edit, with or without
/// `replaceAll` (Ruling on P2a: replacing all would apply that site a second
/// time). A `new` that contains `old` but is not yet in the file (a wrap
/// edit) has no such match, so it goes through. A `new` that contains `old`
/// more than once counts each of its matches.
///
/// Since T65 P3 the `replaceAll` refusal this drives also tells the model how
/// to finish a half-done rename, rather than only how far along it is.
fn applied_sites(content: &str, old: &str, new: &str) -> usize {
    let offsets: Vec<usize> = new.match_indices(old).map(|(k, _)| k).collect();
    if offsets.is_empty() {
        return 0;
    }
    content
        .match_indices(old)
        .filter(|(i, _)| {
            offsets
                .iter()
                .any(|&k| *i >= k && content.get(*i - k..).is_some_and(|rest| rest.starts_with(new)))
        })
        .count()
}

impl EditTool {
    /// The exact search found nothing — consult the fuzzy pipeline (T6).
    /// `replaceAll` never edits fuzzily (a fuzzy replace-all is incoherent);
    /// it only borrows the pipeline to word its error precisely.
    /// A block-anchor match splices only inside lines a read showed of
    /// this version of the file (`key_len` and `key_mtime`, taken before
    /// `content` was read), as [`ToolCtx::shown_state`] answers (F28).
    fn execute_fuzzy(
        &self,
        ctx: &mut ToolCtx,
        p: &Params,
        path: &std::path::Path,
        target: &mut Target,
        content: &str,
        key_len: u64,
        key_mtime: Option<std::time::SystemTime>,
    ) -> Result<ToolOutput, ToolError> {
        let result = matchers::fuzzy_match(content, &p.old_string);
        if p.replace_all {
            return Err(match result {
                matchers::FuzzyResult::NoMatch => not_found(content, &p.old_string),
                _ => ToolError::failed(
                    "replaceAll requires an exact match. Re-read the file and copy the text exactly, or make individual edits without replaceAll.",
                ),
            });
        }
        match result {
            matchers::FuzzyResult::NoMatch => Err(not_found(content, &p.old_string)),
            matchers::FuzzyResult::Ambiguous { count, matcher } => {
                // F28 (review finding 6): widening oldString on a file with no
                // trusted read would only be refused next; a read resolves both.
                if matcher == matchers::Matcher::BlockAnchor
                    && !ctx.has_trusted_shown(&target.real, key_len, key_mtime)
                {
                    // Only NeverShown or Changed can come back here, so any line
                    // does (F30: a current read, even one that withheld every
                    // line, makes has_trusted_shown true).
                    let state = ctx.shown_state(&target.real, 1, 1, key_len, key_mtime);
                    return Err(shown_refusal(path, state, ctx.shown_pending(path)));
                }
                Err(ToolError::failed(format!(
                    "oldString matched {count} locations approximately (whitespace-tolerant). Provide more surrounding lines to make the match unique."
                )))
            }
            matchers::FuzzyResult::Unique { range, matcher } => {
                // F28: block-anchor splices a middle the model never copied
                // from the file, so every line it replaces must have been
                // shown by a read of this version of the file.
                if matcher == matchers::Matcher::BlockAnchor {
                    let (first, last) = line_range(content, &range);
                    match ctx.shown_state(&target.real, first, last, key_len, key_mtime) {
                        ShownState::Trusted => {}
                        state => return Err(shown_refusal(path, state, ctx.shown_pending(path))),
                    }
                }
                // Line-trimmed path (F3): re-apply the uniform
                // leading-whitespace delta between oldString and the matched
                // lines to newString, so the FILE's indentation style
                // survives the splice (indentation-significant languages
                // corrupt otherwise). An inconsistent delta rejects the
                // candidate — not-found beats a guessed splice. Block-anchor
                // splices verbatim: its middle differs by definition, so no
                // per-line pairing exists.
                let adjusted = match matcher {
                    matchers::Matcher::LineTrimmed => {
                        matchers::reindent_replacement(content, &range, &p.old_string, &p.new_string)
                            .ok_or_else(|| ToolError::failed(NOT_FOUND_MSG))?
                    }
                    matchers::Matcher::BlockAnchor => p.new_string.clone(),
                };
                // Splice over the ORIGINAL byte range; on a CRLF file the
                // (typically LF-shaped) replacement is converted so the
                // untouched regions and the new block agree.
                let replacement = if matchers::is_crlf(content) {
                    matchers::to_crlf(&adjusted)
                } else {
                    adjusted
                };
                check_edited_len(
                    path,
                    (content.len() as u64 - range.len() as u64).saturating_add(replacement.len() as u64),
                )?;
                let mut new_content =
                    String::with_capacity(content.len() + replacement.len());
                new_content.push_str(&content[..range.start]);
                new_content.push_str(&replacement);
                new_content.push_str(&content[range.end..]);
                write_edited(path, target, new_content.as_bytes())?;
                ctx.record_held(&target.real, target.id(), None); // T19/F27: see execute
                let note = match matcher {
                    matchers::Matcher::LineTrimmed => "whitespace-tolerant match",
                    matchers::Matcher::BlockAnchor => {
                        "block-anchor match — oldString differed from the file; re-read before further edits"
                    }
                };
                Ok(ToolOutput {
                    title: p.file_path.clone(),
                    output: format!("Edited {} (1 replacement(s), {note})", path.display()),
                })
            }
        }
    }
}

/// F28: the 1-based lines `first..=last` that `range` of `content` covers.
/// A terminating newline the range swallowed does not start another line.
fn line_range(content: &str, range: &std::ops::Range<usize>) -> (u64, u64) {
    let first = 1 + content[..range.start].matches('\n').count() as u64;
    let inside = &content[range.clone()];
    let newlines = inside.matches('\n').count() - usize::from(inside.ends_with('\n'));
    (first, first + newlines as u64)
}

/// F28: why a block-anchor edit was not trusted. The never-read text is
/// F27's, unchanged; the other two leave out its "has not been read" so a
/// reader can tell which case fired. F30: a withheld line gets a text that
/// does not ask for a read no read can satisfy, and a never-read file whose
/// read is in this same response (`read_pending`) is told to resend.
fn shown_refusal(path: &std::path::Path, state: ShownState, read_pending: bool) -> ToolError {
    let path = path.display();
    ToolError::failed(match state {
        ShownState::Withheld { line } => format!(
            "line {line} of {path} is one read cannot show whole (over 2000 characters, or it carries the session key), so edit cannot change it. Change that line another way, or leave it."
        ),
        ShownState::NotCovered { first, last } => format!(
            "lines {first}-{last} of {path} were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly."
        ),
        ShownState::Changed => format!(
            "{path} has changed since this session last read it, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file again and copy oldString exactly."
        ),
        ShownState::NeverShown if read_pending => format!(
            "{path} was read in this same response, so its lines count as shown only from the next response, and oldString was not found exactly. The read's result is in this message: send the edit again with oldString copied from it."
        ),
        ShownState::NeverShown | ShownState::Trusted => format!(
            "{path} has not been read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file and copy oldString exactly."
        ),
    })
}

const NOT_FOUND_MSG: &str = "oldString was not found in the file, even with whitespace-tolerant matching. Re-read the file and copy the text exactly.";

/// v046 B2: the not-found answer, plus one sentence when oldString differs
/// from exactly one place in the file only in its quote characters (' for
/// " or the other way round; the v042 T0 table: 16 quote-only misses of 93
/// assessable (v042 T0, as corrected), all a print(...) line). Both texts are compared with every ' and " read
/// as one character; both are ASCII, so offsets stay aligned. The edit is
/// never applied from this match. No such match, or two or more: the text
/// is NOT_FOUND_MSG, byte for byte.
fn not_found(content: &str, old: &str) -> ToolError {
    match quote_only_match(content, old) {
        Some(range) => {
            let (first, last) = line_range(content, &range);
            let at = if first == last { format!("line {first}") } else { format!("lines {first}-{last}") };
            ToolError::failed(format!(
                "{NOT_FOUND_MSG} A match that differs only in quotes (' and \") exists at {at}; copy it exactly, with the file's quotes."
            ))
        }
        None => ToolError::failed(NOT_FOUND_MSG),
    }
}

/// The byte range of the single place `old` matches once ' and " are read
/// as the same character, or None (no quote in `old`, no match, or more
/// than one). Overlapping places count: after the first hit the search
/// steps one character, not past the match, so `''` in `'''` is two.
fn quote_only_match(content: &str, old: &str) -> Option<std::ops::Range<usize>> {
    if old.is_empty() || !old.contains(['\'', '"']) {
        return None;
    }
    let fold = |s: &str| s.replace('\'', "\"");
    let (c, o) = (fold(content), fold(old));
    let start = c.find(o.as_str())?;
    // One character on (not one byte), so a multi-byte first character
    // never leaves the slice off a char boundary.
    let step = c[start..].chars().next().map_or(1, char::len_utf8);
    if c[start + step..].contains(o.as_str()) {
        return None;
    }
    Some(start..start + o.len())
}

/// v050: the edited text over [`EDIT_MAX_FILE_BYTES`] is refused before it
/// is built.
fn check_edited_len(path: &std::path::Path, len: u64) -> Result<(), ToolError> {
    if len > EDIT_MAX_FILE_BYTES {
        return Err(ToolError::failed(format!(
            "{}: the edited file would be {len} bytes, over the {} MiB limit for files edit changes; nothing was changed.",
            path.display(),
            EDIT_MAX_FILE_BYTES / (1024 * 1024)
        )));
    }
    Ok(())
}

/// v050: the edited text written through the shared safe write, never by a
/// truncating `std::fs::write`, over the held file its text was read from.
fn write_edited(path: &std::path::Path, target: &mut Target, bytes: &[u8]) -> Result<(), ToolError> {
    let mut fill = |w: &mut dyn std::io::Write| w.write_all(bytes);
    safe_write::replace_existing(target, "edit", &mut fill).map_err(|e| {
        let shown = path.display();
        ToolError::failed(match e {
            WriteError::Changed => return changed_text(path, "edit"),
            WriteError::Untouched(r) => format!("{shown}: writing the edited file failed ({r}); the file is unchanged."),
            WriteError::Incomplete { error, temp } => format!(
                "{shown}: writing the edited file failed ({error}), so {shown} may be incomplete; the edited file is kept at {}.",
                temp.display()
            ),
            WriteError::Direct(r) => r,
        })
    })
}

/// The edit tool's answer when it cannot read `path` as text.
fn read_error(path: &std::path::Path, e: std::io::Error) -> ToolError {
    match e.kind() {
        std::io::ErrorKind::NotFound => ToolError::failed(format!("File not found: {}", path.display())),
        std::io::ErrorKind::InvalidData => ToolError::failed(format!(
            "{} is not UTF-8 text, so edit cannot change it",
            path.display()
        )),
        _ => ToolError::failed(format!("Cannot read {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::line_range;

    #[test]
    fn line_range_counts_lines_not_a_swallowed_terminator() {
        let c = "a\nb\nc\nd\n";
        assert_eq!(line_range(c, &(2..6)), (2, 3)); // "b\nc\n"
        assert_eq!(line_range(c, &(2..5)), (2, 3)); // "b\nc"
        assert_eq!(line_range(c, &(0..c.len())), (1, 4));
        assert_eq!(line_range(c, &(0..1)), (1, 1)); // "a"
    }
}
