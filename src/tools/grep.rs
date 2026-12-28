use super::{
    parse_input, resolve_path, Tool, ToolCtx, ToolError, ToolOutput, WalkBudget, WalkLimits,
    WalkStop,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

const MAX_MATCHES: usize = 100;
const MAX_LINE_CHARS: usize = 250;

/// T64 P4 (Ruling T64-26): what a grep that walked the whole tree and
/// matched nothing answers. It is the ANSWER of a finished search, not
/// information fetched again, so the futile-result guard in the agent
/// excludes it by this constant the way it excludes an empty output. Kept
/// here, next to its only producer, so the two cannot drift apart.
pub const GREP_NO_MATCHES: &str = "No matches found";

/// Whether an extracted document line ends a sentence, or a clause that
/// stands on its own (T63 P4 (c)): `.`, `!`, `?`, `:` or `;` once trailing
/// whitespace is dropped.
fn ends_a_sentence(line: &str) -> bool {
    line.trim_end().ends_with(['.', '!', '?', ':', ';'])
}

/// F24 (laptop dogfood 2026-09-28): the glob an `include` compiles to. In
/// globset a comma is a literal character and alternation is `{a,b}`, so
/// the model's "README.md,*.py" matched no file name at all and the walk
/// searched nothing. A comma list with no brace is wrapped into the
/// alternation it was meant as; an include that already has a brace is
/// passed through untouched. Spaces around the commas are dropped, since a
/// space inside the braces is a literal too and "*.ts, *.tsx" would match
/// no .tsx file.
fn include_glob(g: &str) -> String {
    if g.contains(',') && !g.contains('{') {
        let pieces: Vec<&str> = g.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
        if !pieces.is_empty() {
            return format!("{{{}}}", pieces.join(","));
        }
    }
    g.to_string()
}
/// T62 P1(a): how much of a document grep turns into text before searching
/// it. A bound is needed because grep reads EVERY file it walks, so without
/// one a directory of long reports would each be extracted whole. 20,000
/// lines is far past the 414 a default read shows and past every fixture
/// here, so in practice it bounds the pathological case only. The walk
/// deadline below bounds the aggregate cost separately.
const GREP_DOC_LINES: u64 = 20_000;
/// T53/D21: bounds on the WALK, not on the match caps above. Same values
/// and the same measurements as glob.rs, and they matter more here: grep
/// READS every file it visits, so the 248,916 files under the operator's
/// drvfs mount are 248,916 reads, not just stats. Either limit returns
/// what was found plus a closing line.
const WALK_MAX_ENTRIES: u64 = 200_000;
const WALK_DEADLINE: Duration = Duration::from_secs(10);
/// v050: grep reads a walked text file whole and copies it once into a
/// String, so a file at this bound costs 64 MiB, one file at a time. It is
/// the 32 MiB documents already have (office::MAX_INPUT_BYTES), which grep
/// meets through `office::extract`. A file over it is skipped unread and
/// counted in a closing line.
const GREP_MAX_FILE_BYTES: u64 = super::office::MAX_INPUT_BYTES;

#[derive(Deserialize)]
struct Params {
    pattern: String,
    path: Option<String>,
    include: Option<String>,
}

pub struct GrepTool;

impl Tool for GrepTool {
    fn name(&self) -> &'static str {
        "grep"
    }
    fn description(&self) -> &'static str {
        include_str!("prompts/grep.txt")
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string", "description": "The regex pattern to search for in file contents"},
                "path": {"type": "string", "description": "The directory to search in. Defaults to the current working directory."},
                "include": {"type": "string", "description": "File pattern to include in the search (e.g. \"*.js\", \"*.{ts,tsx}\", or a comma list \"*.ts,*.tsx\")"}
            },
            "required": ["pattern"]
        })
    }

    fn execute(&self, input: Value, ctx: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        let p: Params = parse_input(input)?;
        let re = regex::Regex::new(&p.pattern)
            .map_err(|e| ToolError::InvalidInput(format!("invalid regex: {e}")))?;
        let root = match &p.path {
            Some(path) => resolve_path(ctx, path)?,
            None => ctx.cwd.clone(),
        };
        let include = match &p.include {
            Some(g) => Some(
                globset::GlobBuilder::new(&include_glob(g))
                    .build()
                    .map_err(|e| ToolError::InvalidInput(format!("invalid include glob: {e}")))?
                    .compile_matcher(),
            ),
            None => None,
        };

        // T18: one guard snapshot per execution; protected identities are
        // stat'ed here once, then every walked file is checked against it.
        // A grep reads EVERY file it walks, so an unguarded walk would
        // exfiltrate a key wholesale.
        let guard = ctx.guard.snapshot();
        // Permission rules on grep and on read: a file nobody approved is
        // not read, and counted for the closing line.
        let rules = ctx.permissions.walk("grep", &root);
        let mut skipped: u64 = 0;

        // T53/D21: interruptible and bounded, exactly as glob. Limits come
        // from ToolCtx when a test injects them, else the constants above.
        let limits = ctx.walk_limits.unwrap_or(WalkLimits {
            max_entries: WALK_MAX_ENTRIES,
            deadline: WALK_DEADLINE,
        });
        let mut budget = WalkBudget::start(limits);
        let mut stop: Option<WalkStop> = None;
        let mut interrupted = false;

        let mut matches: Vec<String> = Vec::new();
        let mut total = 0usize;
        // T62 P1: the one skip a document still has once grep searches its
        // text. Extraction can fail on a corrupt or encrypted file, and a
        // silent skip there is the same false answer the raw-byte skip used to
        // give: "No matches found" for a document nobody searched.
        let mut docs_unreadable = 0usize;
        // v050: text files over GREP_MAX_FILE_BYTES, skipped without a read.
        let mut too_large: u64 = 0;
        // F24: what the include filter saw. A filter that passes no file
        // leaves `total` at 0 over a tree nobody searched, so the answer
        // needs to know how many files it turned away.
        let mut files_walked = 0usize;
        let mut files_searched = 0usize;
        'walk: for entry in ignore::WalkBuilder::new(&root).build().flatten() {
            // Before the read, and for every entry including directories.
            if ctx.cancel.is_set() {
                interrupted = true;
                break 'walk;
            }
            if let Err(s) = budget.tick() {
                stop = Some(s);
                break 'walk;
            }
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            if guard.denies(entry.path()) {
                continue; // key isolation: never read, never matched
            }
            files_walked += 1;
            if let Some(inc) = &include {
                let name_hit = entry
                    .path()
                    .file_name()
                    .map(|n| inc.is_match(n))
                    .unwrap_or(false);
                let rel = entry.path().strip_prefix(&root).unwrap_or(entry.path());
                if !name_hit && !inc.is_match(rel) {
                    continue;
                }
            }
            files_searched += 1;
            if let Some(rules) = &rules {
                let rel = entry.path().strip_prefix(&root).unwrap_or(entry.path());
                if !rules.judge(rel).permits(&ctx.call.approved) {
                    skipped += 1;
                    continue;
                }
            }
            // T62 P1(a): a document is searched as the TEXT read would show,
            // not as raw bytes. Raw bytes are the wrong thing twice over: a
            // compressed document matches nothing, and an uncompressed one
            // matches inside a content stream and reports a line number
            // read's offset rejects. Extraction failure is not a match and
            // not an error: the file is skipped, exactly as the byte path
            // skips a binary.
            let is_doc = entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .map(super::office::is_document)
                .unwrap_or(false);
            // T63 P4 (c): prose documents only. A spreadsheet row rarely ends
            // in punctuation, and gluing the next row onto a hit would imply a
            // relation between two rows that the sheet does not state.
            let is_prose = is_doc
                && entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "pdf" | "docx"));
            let owned: String;
            if is_doc {
                let Ok((doc, _)) = super::office::extract(entry.path(), 0, GREP_DOC_LINES) else {
                    docs_unreadable += 1;
                    continue;
                };
                owned = doc;
            } else {
                // A metadata error falls through to the read, as before.
                if entry.metadata().is_ok_and(|m| m.len() > GREP_MAX_FILE_BYTES) {
                    too_large += 1;
                    continue;
                }
                let Ok(bytes) = std::fs::read(entry.path()) else {
                    continue;
                };
                if bytes[..bytes.len().min(4096)].contains(&0) {
                    continue; // binary
                }
                owned = String::from_utf8_lossy(&bytes).into_owned();
            }
            let text = owned;
            let mut lines = text.lines().enumerate().peekable();
            while let Some((lineno, line)) = lines.next() {
                if re.is_match(line) {
                    total += 1;
                    if matches.len() < MAX_MATCHES {
                        // T63 P4 (c): extracted document text wraps a sentence
                        // across lines, and a hit showing only the first half
                        // left a model to finish the sentence itself. A prose
                        // document line that does not end a sentence carries
                        // the next extracted line, once. The line number stays
                        // the hit's own, so read's offset still agrees.
                        //
                        // T65 P3 (review finding 7): the carried line is also
                        // CONSUMED. It has already been shown, so leaving it in
                        // the iterator let a pattern occurring in both halves
                        // report the same sentence twice, once whole and once
                        // as its tail, and counted it twice in `total`. Taking
                        // it here means it is neither searched again nor shown
                        // again. Heading joins are left as they are (relay 23).
                        let joined;
                        let hit = match lines.peek() {
                            Some((_, next)) if is_prose && !ends_a_sentence(line) => {
                                joined = format!("{} {}", line.trim_end(), next.trim_start());
                                lines.next();
                                joined.as_str()
                            }
                            _ => line,
                        };
                        let shown: String = hit.chars().take(MAX_LINE_CHARS).collect();
                        matches.push(format!(
                            "{}:{}: {shown}",
                            entry.path().display(),
                            lineno + 1
                        ));
                    } else {
                        break 'walk;
                    }
                }
            }
        }

        // T53/D21: an interrupted walk returns in bash's shape (bash.rs):
        // what was found, the same marker, and an error result.
        if interrupted {
            let mut output = matches.join("\n");
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str("(interrupted by user)");
            return Err(ToolError::Failed(output));
        }

        // "No matches found" is a finished search's answer; a search cut
        // short says so through the closing line instead.
        let mut output = if matches.is_empty() {
            if stop.is_some() {
                String::new()
            } else {
                match &p.include {
                    // F24: an include that turned away every file it walked
                    // is not a finished search, and answering "No matches
                    // found" there is the same false answer as the T62 P1
                    // silent skip: a tree nobody searched. This line is
                    // deliberately NOT the constant, so the agent's futile
                    // guard does not excuse it, and a model repeating the
                    // same wrong include is stopped as for any repeated
                    // result.
                    Some(g) if files_walked > 0 && files_searched == 0 => format!(
                        "include \"{g}\" matched none of the {files_walked} {} under {}; nothing was searched",
                        if files_walked == 1 { "file" } else { "files" },
                        root.display()
                    ),
                    _ => GREP_NO_MATCHES.to_string(),
                }
            }
        } else {
            let mut out = format!("Found {total}{} matches\n", if total >= MAX_MATCHES { "+" } else { "" });
            out.push_str(&matches.join("\n"));
            if total >= MAX_MATCHES {
                out.push_str(&format!("\n(Showing first {MAX_MATCHES} matches)"));
            }
            out
        };
        // Before any walk-stop line, so "the search was cut short" stays the
        // last word when both apply.
        if docs_unreadable > 0 {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            let (noun, verb, obj) = if docs_unreadable == 1 {
                ("file", "was", "it")
            } else {
                ("files", "were", "one")
            };
            output.push_str(&format!(
                "{docs_unreadable} document {noun} could not be read as text and {verb} skipped; read {obj} to see the error."
            ));
        }
        if too_large > 0 {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            let (noun, verb, obj) = if too_large == 1 { ("file", "was", "it") } else { ("files", "were", "them") };
            output.push_str(&format!(
                "{too_large} {noun} over the {} MiB grep limit {verb} skipped; search {obj} with bash.",
                GREP_MAX_FILE_BYTES / (1024 * 1024)
            ));
        }
        super::push_skipped_by_rule(&mut output, skipped);
        if let Some(s) = stop {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&s.closing_line(&root, budget.visited()));
        }
        Ok(ToolOutput {
            title: p.pattern,
            output,
        })
    }
}
