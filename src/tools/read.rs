//! Behavioral port of OpenCode's read tool: 1-indexed offset/limit (default
//! 2000 lines), per-line truncation at 2000 chars, 28 KB rendered-output cap,
//! binary detection, directory-listing mode, numbered output.
//!
//! The byte cap counts the *rendered* line (number prefix included) and sits
//! below the registry's cap in force so this tool's own
//! pagination footer ("Use offset=N to continue") always survives intact —
//! otherwise the model loses the continuation hint and re-reads blindly.
//! F29: on a small context window that cap is under 28 KB, and the read
//! stops at it rather than being elided in the middle.
//!
//! F30: a line the model does not receive whole is withheld from the lines
//! a read records as shown: one cut at 2000 chars, and one carrying the
//! session key, which the registry redacts after the read returns.

use super::{parse_input, resolve_path, Tool, ToolCtx, ToolError, ToolOutput};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, Read};

const DEFAULT_READ_LIMIT: u64 = 2000;
const MAX_LINE_LENGTH: usize = 2000;
const MAX_BYTES: u64 = 28 * 1024;
/// v046 K: the most of one line a read holds in memory. A character is at
/// most 4 bytes and a lossy-decoded invalid byte becomes one character, so
/// this many bytes always hold more than [`MAX_LINE_LENGTH`] characters.
/// A line longer than this is always shown cut at 2000 chars with the same
/// marker, and only the memory is bounded. Its trailing `\r` is not trimmed
/// (the kept bytes do not end the line): the one difference from reading
/// it whole is a line whose bytes past the first 2000 chars are all `\r`,
/// which now shows the marker where it showed none. Before K a single line
/// over 1 GiB panicked on i686 (Phase R).
const MAX_LINE_BYTES: usize = 4 * (MAX_LINE_LENGTH + 1);
/// F29: what a file read adds around its numbered lines, other than the
/// path, which is measured per read: the tags, the longest footer with
/// 20-digit line numbers and offsets, and the T63 P2b marker line. Measured
/// at 292 bytes (the `read_overhead_covers_the_longest_footer` test builds
/// each footer and asserts it); 512 leaves room for a longer footer.
const READ_OVERHEAD: u64 = 512;

#[derive(Deserialize)]
struct Params {
    #[serde(rename = "filePath")]
    file_path: String,
    // `default` is required alongside `deserialize_with`: naming a
    // deserializer turns off serde's implicit "missing Option is None"
    // (T33), and an absent offset/limit must keep meaning absent.
    #[serde(default, deserialize_with = "super::coerce::lenient_opt_u64")]
    offset: Option<u64>,
    #[serde(default, deserialize_with = "super::coerce::lenient_opt_u64")]
    limit: Option<u64>,
}

pub struct ReadTool;

impl Tool for ReadTool {
    fn name(&self) -> &'static str {
        "read"
    }
    fn description(&self) -> &'static str {
        include_str!("prompts/read.txt")
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "filePath": {"type": "string", "description": "The absolute path to the file or directory to read"},
                "offset": {"type": "number", "description": "The line number to start reading from (1-indexed)"},
                "limit": {"type": "number", "description": "The maximum number of lines to read (defaults to 2000; 0 means the default)"}
            },
            "required": ["filePath"]
        })
    }

    fn execute(&self, input: Value, ctx: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        let p: Params = parse_input(input)?;
        let offset = p.offset.unwrap_or(1);
        if offset < 1 {
            return Err(ToolError::InvalidInput(
                "offset must be greater than or equal to 1".into(),
            ));
        }
        // U2 (v043, F phase 2026-11-28): a limit of 0 means "not given".
        // Llama-3.1-8B sent "limit": 0 in four runs, got no lines back and
        // no error, and wrote rows it had never seen. Negatives never get
        // here: the u64 parse rejects them loudly.
        let limit = p.limit.filter(|&n| n > 0).unwrap_or(DEFAULT_READ_LIMIT);
        let path = resolve_path(ctx, &p.file_path)?;
        let title = p.file_path.clone();

        // T18: before ANY open (is_binary opens the file too, and even
        // metadata leaks existence under a secrets dir).
        ctx.guard.check(&path)?;

        let meta = std::fs::metadata(&path).map_err(|_| not_found(ctx, &path))?;

        if meta.is_dir() {
            return read_dir(&path, offset, limit, title);
        }
        // T63 P2b: the metadata half of this read's identity, for the repeat
        // marker below. Taken from the metadata already in hand, before the
        // file is opened, exactly as it always was. Since T65 P3 the key also
        // carries a hash of the rendered body, which does not exist yet, so
        // the key itself is assembled at the marker site below.
        let key_len = meta.len();
        let key_mtime = meta.modified().ok();
        // T54 (D20): a PDF or office document becomes text HERE, before the
        // binary refusal that used to be the whole answer. The guard has
        // already run above, so this opens nothing the guard denies.
        let mut source_complete = true;
        let document = match path.extension().and_then(|e| e.to_str()) {
            Some(ext) if super::office::is_document(ext) => {
                // Only the caller's own window is worth extracting, and both
                // ends of it are worth passing: T62's workbook path drops the
                // rows ahead of the window instead of holding them, which is
                // what keeps a late page reachable.
                let skip_lines = offset.saturating_sub(1);
                let want_lines = skip_lines.saturating_add(limit);
                let (text, complete) = super::office::extract(&path, skip_lines, want_lines)?;
                source_complete = complete;
                Some(text)
            }
            _ => None,
        };

        if document.is_none() && is_binary(&path)? {
            return Err(ToolError::failed(format!(
                "Cannot read binary file: {}. {}",
                path.display(),
                binary_hint(&path)
            )));
        }

        // F29: never render more than the registry will deliver. Since T28
        // the registry tells a tool its cap before it runs, and skill.rs sizes
        // its index to it; read follows that precedent. The header carries the
        // path, so it is measured rather than budgeted. Rendered chars never
        // exceed rendered bytes, so a body under `max_bytes` keeps the whole
        // output under the cap and the registry does not cut it (the one
        // exception, a first line over the bound, is in the loop below).
        let header = format!("<path>{}</path>\n<type>file</type>\n<content>\n", path.display());
        let body_cap = (ctx.output_cap as u64)
            .saturating_sub(header.len() as u64 + READ_OVERHEAD)
            .max(1);
        let max_bytes = MAX_BYTES.min(body_cap);

        let file = std::fs::File::open(&path).map_err(|e| ToolError::failed(e.to_string()))?;
        let id = super::safe_write::FileId::of(&file);
        let reader = std::io::BufReader::new(file);
        let mut raw: Vec<String> = Vec::new();
        let mut bytes: u64 = 0;
        let mut lines: u64 = 0;
        let mut truncated_by_bytes = false;
        let mut has_more = false;
        // F29: lines cut at MAX_LINE_LENGTH; the model never saw their tail.
        let mut truncated_lines: Vec<u64> = Vec::new();
        // One pipeline, two sources: a document's extracted text is paged
        // exactly the way a long log file is, so offset/limit, per-line
        // truncation and the byte cap all behave identically.
        let doc_lines: Vec<Vec<u8>> = match &document {
            Some(text) => text.split('\n').map(|l| l.as_bytes().to_vec()).collect(),
            None => Vec::new(),
        };
        let source: Box<dyn Iterator<Item = std::io::Result<(Vec<u8>, bool)>>> = match &document {
            Some(_) => Box::new(doc_lines.into_iter().map(|l| Ok((l, false)))),
            None => Box::new(BoundedLines { reader, keep: MAX_LINE_BYTES }),
        };
        for line in source {
            let (line, line_was_cut) = line.map_err(|e| ToolError::failed(e.to_string()))?;
            lines += 1;
            if lines < offset {
                continue;
            }
            if raw.len() as u64 >= limit {
                has_more = true;
                continue;
            }
            let text = String::from_utf8_lossy(&line);
            // A line cut at MAX_LINE_BYTES does not end in its kept bytes,
            // so a `\r` there is not its line ending: no trim, and it is
            // always shown truncated (it holds over MAX_LINE_LENGTH chars).
            let text = if line_was_cut { &text[..] } else { text.trim_end_matches('\r') };
            let lineno = offset + raw.len() as u64;
            let cut_here = line_was_cut || text.chars().count() > MAX_LINE_LENGTH;
            let line_out = if cut_here {
                let cut: String = text.chars().take(MAX_LINE_LENGTH).collect();
                format!("{cut}... (line truncated to {MAX_LINE_LENGTH} chars)")
            } else {
                text.to_string()
            };
            // Count the line as rendered: "N: " prefix + text + newline, so
            // `max_bytes` bounds the actual output body (see module docs).
            // The first line is always taken, so a read moves forward even
            // when one line of multibyte text is over a small window's bound;
            // that output may then exceed the cap, and records nothing below.
            let size = lineno.to_string().len() as u64 + 2 + line_out.len() as u64 + 1;
            if bytes + size > max_bytes && !raw.is_empty() {
                truncated_by_bytes = true;
                has_more = true;
                break;
            }
            bytes += size;
            if cut_here {
                truncated_lines.push(lineno);
            }
            raw.push(line_out);
        }

        if lines < offset && !(lines == 0 && offset == 1) {
            return Err(ToolError::failed(format!(
                "Offset {offset} is out of range for this file ({lines} lines)"
            )));
        }

        let mut output = header;
        // F30: the registry redacts the session key from this output after
        // the read returns, so a rendered line that carries it reaches the
        // model as "[redacted]", not as the file has it. The check is on the
        // rendered line, the exact string the registry will see.
        let mut redacted_lines: Vec<u64> = Vec::new();
        for (i, line) in raw.iter().enumerate() {
            let lineno = i as u64 + offset;
            let rendered = format!("{lineno}: {line}\n");
            if ctx.redact_key.as_deref().is_some_and(|k| rendered.contains(k)) {
                redacted_lines.push(lineno);
            }
            output.push_str(&rendered);
        }
        let last = offset + raw.len() as u64 - 1;
        if truncated_by_bytes {
            // F30 (review findings 7 and 8): one footer. The window wording
            // only when a context window lowered the registry's cap, not
            // whenever a long path pushed the bound under MAX_BYTES.
            let window = max_bytes < MAX_BYTES && ctx.output_cap < super::MAX_OUTPUT_CHARS;
            output.push_str(&capped_footer(max_bytes, window, offset, last));
        } else if has_more && !source_complete {
            // Extraction stopped at the caller's window, so `lines` is a
            // floor, not a total: quoting it as one would be a lie the
            // model would plan around.
            output.push_str(&format!(
                "\n(Showing lines {offset}-{last}. More of this document was not extracted; use offset={} to continue.)\n",
                last + 1
            ));
        } else if has_more {
            output.push_str(&format!(
                "\n(Showing lines {offset}-{last} of {lines}. Use offset={} to continue.)\n",
                last + 1
            ));
        } else {
            output.push_str(&format!("\n(End of file - total {lines} lines)\n"));
        }
        output.push_str("</content>");
        // T63 P2b: an identical read of an unchanged file says so on its first
        // line, and still returns the content in full.
        //
        // T65 P3 (review finding 6): the key is completed HERE, where `output`
        // is the finished body and before the marker is inserted into it, so
        // the hash describes what the model is about to be shown. The window
        // and the metadata are the ones taken before the file was opened.
        let read_key = super::ReadKey {
            offset,
            limit,
            len: key_len,
            mtime: key_mtime,
            hash: {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                output.hash(&mut h);
                h.finish()
            },
        };
        if ctx.note_read(&path, read_key) {
            output.insert_str(0, "[unchanged: identical to your previous read of this file]\n");
        }
        // T19: a successful file read arms write's read-first check.
        ctx.record_read(&path, id);
        // redirect-wipe-p1: a document the model has now seen is watched by
        // later bash calls, which say if a command empties, changes or
        // removes it. Only documents: a .txt or .py overwritten by bash is
        // an ordinary edit.
        if document.is_some() {
            // safety-copy-p1: and keep a copy of it as it is now, silently.
            ctx.keep_read_copy(&path);
            ctx.watch_read_document(&path);
        }
        // F28: the lines this read showed, keyed to the file as it was before
        // opening; an approximate edit may splice only inside them. F29: only
        // lines the model receives whole. A line cut at MAX_LINE_LENGTH is
        // left out, and an output the registry would still cut (a path or a
        // first line over a small window's bound) records nothing. F30: a
        // line the registry redacts is left out the same way, and both kinds
        // are recorded as withheld so an edit over one says what it is.
        if document.is_none() && !raw.is_empty() && output.chars().count() <= ctx.output_cap {
            let mut withheld = truncated_lines;
            withheld.extend(redacted_lines);
            withheld.sort_unstable();
            withheld.dedup();
            for (first, last) in shown_pieces(offset, last, &withheld) {
                ctx.record_shown(&path, first, last, key_len, key_mtime);
            }
            for &line in &withheld {
                ctx.record_withheld(&path, line, key_len, key_mtime);
            }
        }
        Ok(ToolOutput { title, output })
    }
}

/// v046 K: `BufRead::split(b'\n')` with each line's bytes capped at `keep`.
/// The rest of a longer line is read and dropped up to its newline, so a
/// one-line file of any size is never held whole. Same items as `split`:
/// no item for an empty final segment. Each item also says whether the
/// line was longer than `keep` (cut).
struct BoundedLines<R> {
    reader: R,
    keep: usize,
}

impl<R: BufRead> Iterator for BoundedLines<R> {
    type Item = std::io::Result<(Vec<u8>, bool)>;
    fn next(&mut self) -> Option<Self::Item> {
        let mut line = Vec::new();
        let mut consumed: u64 = 0;
        // The line's length without its newline, u64 (a line can pass 4 GiB).
        let mut length: u64 = 0;
        loop {
            let buf = match self.reader.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Some(Err(e)),
            };
            if buf.is_empty() {
                return (consumed > 0).then(|| Ok((line, length > self.keep as u64)));
            }
            let (piece, used, done) = match buf.iter().position(|&b| b == b'\n') {
                Some(i) => (&buf[..i], i + 1, true),
                None => (buf, buf.len(), false),
            };
            let room = self.keep.saturating_sub(line.len());
            line.extend_from_slice(&piece[..piece.len().min(room)]);
            consumed += used as u64;
            length += piece.len() as u64;
            self.reader.consume(used);
            if done {
                return Some(Ok((line, length > self.keep as u64)));
            }
        }
    }
}

/// The footer of a read stopped by its byte bound: the bound in KB when it
/// is a whole number of KB (the 28 KB default), in bytes otherwise, and the
/// context-window clause when `window` says a window set the bound.
fn capped_footer(max_bytes: u64, window: bool, offset: u64, last: u64) -> String {
    let size = if max_bytes.is_multiple_of(1024) {
        format!("{} KB", max_bytes / 1024)
    } else {
        format!("{max_bytes} bytes")
    };
    let why = if window { " for this model's context window" } else { "" };
    format!(
        "\n(Output capped at {size}{why}. Showing lines {offset}-{last}. Use offset={} to continue.)\n",
        last + 1
    )
}

/// F29: the pieces of `offset..=last` left after removing the lines in
/// `cut` (ascending, each inside the range), as inclusive ranges.
fn shown_pieces(offset: u64, last: u64, cut: &[u64]) -> Vec<(u64, u64)> {
    let mut pieces = Vec::new();
    let mut start = offset;
    for &n in cut {
        if n > start {
            pieces.push((start, n - 1));
        }
        start = n + 1;
    }
    if start <= last {
        pieces.push((start, last));
    }
    pieces
}

fn read_dir(path: &std::path::Path, offset: u64, limit: u64, title: String) -> Result<ToolOutput, ToolError> {
    let mut entries: Vec<String> = std::fs::read_dir(path)
        .map_err(|e| ToolError::failed(e.to_string()))?
        .filter_map(|e| e.ok())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                format!("{name}/")
            } else {
                name
            }
        })
        .collect();
    entries.sort();
    let total = entries.len();
    let start = (offset - 1) as usize;
    let sliced: Vec<String> = entries.into_iter().skip(start).take(limit as usize).collect();
    let shown = sliced.len();
    let note = if start + shown < total {
        format!(
            "\n(Showing {shown} of {total} entries. Use 'offset' parameter to read beyond entry {})",
            offset + shown as u64
        )
    } else {
        format!("\n({total} entries)")
    };
    Ok(ToolOutput {
        title,
        output: format!(
            "<path>{}</path>\n<type>directory</type>\n<entries>\n{}\n{note}\n</entries>",
            path.display(),
            sliced.join("\n")
        ),
    })
}

/// What to do INSTEAD, by file type. T31 (D3, operator dogfood
/// 2026-08-14): the binary refusal worked live (qwen3-4b stopped trying to
/// read a PDF as text), but the generic hint sent it toward `unzip -l` on a
/// PDF. A remedy the model can act on is worth a table this small. Unknown
/// types keep the generic sentence, byte-identical to the pre-T31 message.
/// The read tool's not-found answer. v046 B5: reads outside the project
/// stay allowed, but every outside read in 805 stored suite sessions was a
/// project file named with a wrong prefix (`/app.log` for `app.log`), so
/// when `cwd/<basename>` is an existing file other than the path asked
/// for, one sentence names it. Any other not-found text is unchanged. The
/// named file passes the key guard and the permission rules first, so the
/// hint never confirms a path this read would be refused.
fn not_found(ctx: &ToolCtx, path: &std::path::Path) -> ToolError {
    let plain = format!("File not found: {}", path.display());
    let candidate = path.file_name().map(|n| ctx.cwd.join(n));
    match candidate {
        Some(c) if c != path && c.is_file() && ctx.guard.check(&c).is_ok() && ctx.rules_permit(&c) => ToolError::failed(format!(
            "{plain}. The project directory has {}: read that path.",
            c.display()
        )),
        _ => ToolError::failed(plain),
    }
}

fn binary_hint(path: &std::path::Path) -> &'static str {
    const GENERIC: &str = "Inspect it with bash instead (e.g. file, unzip -l, strings).";
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return GENERIC;
    };
    match ext.to_ascii_lowercase().as_str() {
        "zip" | "jar" | "war" => "List its contents with bash (e.g. unzip -l).",
        "gz" => "Decompress it with bash (e.g. zcat, or gunzip -c for a copy).",
        "tar" => "List its contents with bash (e.g. tar -tf).",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => {
            "It is image content and temur cannot see images, so ask the user to describe it."
        }
        _ => GENERIC,
    }
}

fn is_binary(path: &std::path::Path) -> Result<bool, ToolError> {
    // T54: docx, xls, xlsx and ods are gone from this list because the
    // read tool now turns them into text. doc (the pre-2007 binary format),
    // ppt/pptx, odt and odp stay: nothing here reads them.
    const BINARY_EXTS: &[&str] = &[
        "zip", "tar", "gz", "exe", "dll", "so", "class", "jar", "war", "7z", "doc",
        "ppt", "pptx", "odt", "odp", "bin", "dat", "obj", "o", "a",
        "lib", "wasm", "pyc", "pyo",
    ];
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if BINARY_EXTS.contains(&ext.to_ascii_lowercase().as_str()) {
            return Ok(true);
        }
    }
    let mut file = std::fs::File::open(path).map_err(|e| ToolError::failed(e.to_string()))?;
    let mut buf = [0u8; 4096];
    let n = file.read(&mut buf).map_err(|e| ToolError::failed(e.to_string()))?;
    if n == 0 {
        return Ok(false);
    }
    let mut non_printable = 0usize;
    for &b in &buf[..n] {
        if b == 0 {
            return Ok(true);
        }
        if b < 9 || (b > 13 && b < 32) {
            non_printable += 1;
        }
    }
    Ok(non_printable * 10 > n * 3) // >30% non-printable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_pieces_without_cuts_is_the_whole_range() {
        assert_eq!(shown_pieces(1, 10, &[]), vec![(1, 10)]);
        assert_eq!(shown_pieces(40, 40, &[]), vec![(40, 40)]);
    }

    #[test]
    fn shown_pieces_leaves_out_a_cut_first_last_or_middle_line() {
        assert_eq!(shown_pieces(1, 10, &[1]), vec![(2, 10)]);
        assert_eq!(shown_pieces(1, 10, &[10]), vec![(1, 9)]);
        assert_eq!(shown_pieces(1, 10, &[5]), vec![(1, 4), (6, 10)]);
        assert_eq!(shown_pieces(5, 5, &[5]), vec![]);
    }

    #[test]
    fn shown_pieces_adjacent_cuts_give_no_empty_piece() {
        assert_eq!(shown_pieces(1, 10, &[4, 5, 6]), vec![(1, 3), (7, 10)]);
        assert_eq!(shown_pieces(1, 3, &[1, 2, 3]), vec![]);
        assert_eq!(shown_pieces(1, 10, &[1, 2, 9, 10]), vec![(3, 8)]);
    }

    /// F30: the two shipped forms of the capped footer, byte for byte: the
    /// 28 KB default, and the P14 window form.
    #[test]
    fn capped_footer_keeps_both_shipped_forms() {
        assert_eq!(
            capped_footer(MAX_BYTES, false, 1, 300),
            "\n(Output capped at 28 KB. Showing lines 1-300. Use offset=301 to continue.)\n"
        );
        assert_eq!(
            capped_footer(7624, true, 1, 54),
            "\n(Output capped at 7624 bytes for this model's context window. Showing lines 1-54. Use offset=55 to continue.)\n"
        );
        assert_eq!(
            capped_footer(27_000, false, 1, 40),
            "\n(Output capped at 27000 bytes. Showing lines 1-40. Use offset=41 to continue.)\n"
        );
    }

    /// The footers and the marker, built with the largest numbers they can
    /// carry, fit in READ_OVERHEAD together with the tags around the body.
    #[test]
    fn read_overhead_covers_the_longest_footer() {
        let n = u64::MAX;
        let footers = [
            // n - 1 as `last` has as many digits as n and leaves room for +1.
            capped_footer(MAX_BYTES, false, n, n - 1),
            capped_footer(n, true, n, n - 1),
            format!("\n(Showing lines {n}-{n}. More of this document was not extracted; use offset={n} to continue.)\n"),
            format!("\n(Showing lines {n}-{n} of {n}. Use offset={n} to continue.)\n"),
            format!("\n(End of file - total {n} lines)\n"),
        ];
        let longest = footers.iter().map(|f| f.len()).max().unwrap();
        let marker = "[unchanged: identical to your previous read of this file]\n".len();
        let tags = "<path></path>\n<type>file</type>\n<content>\n".len() + "</content>".len();
        let measured = (longest + marker + tags) as u64;
        assert!(measured <= READ_OVERHEAD, "measured {measured}");
    }

    /// K: the bounded splitter yields what `split(b'\n')` yields, cut to
    /// `keep` bytes per line, for every small buffer size.
    #[test]
    fn bounded_lines_match_split_up_to_the_keep() {
        let inputs: [&[u8]; 8] = [
            b"",
            b"\n",
            b"a",
            b"a\n",
            b"a\nb",
            b"\n\nabc\r\nlonger line here\n",
            b"0123456789012345\nxy\n0123456789",
            b"\xf0\x9f\x98\x80\xf0\x9f\x98\x80\xf0\x9f\x98\x80\n\xff\xfe",
        ];
        for input in inputs {
            for cap in 1..8 {
                for keep in [0usize, 1, 3, 5, 100] {
                    let r = std::io::BufReader::with_capacity(cap, input);
                    let got: Vec<(Vec<u8>, bool)> =
                        BoundedLines { reader: r, keep }.map(Result::unwrap).collect();
                    let mut whole: Vec<&[u8]> = input.split(|&b| b == b'\n').collect();
                    // split() yields no item for an empty final segment.
                    if whole.last().is_some_and(|l| l.is_empty()) {
                        whole.pop();
                    }
                    let want: Vec<(Vec<u8>, bool)> = whole
                        .iter()
                        .map(|l| (l[..l.len().min(keep)].to_vec(), l.len() > keep))
                        .collect();
                    assert_eq!(got, want, "input {input:?} cap {cap} keep {keep}");
                }
            }
        }
    }

    /// K: a line longer than the keep renders exactly as the whole line
    /// does: the same first MAX_LINE_LENGTH chars and the same marker, for
    /// 1- to 4-byte text and invalid bytes.
    #[test]
    fn a_line_cut_at_the_keep_renders_as_the_whole_line() {
        let render = |b: &[u8]| {
            let t = String::from_utf8_lossy(b);
            let t = t.trim_end_matches('\r');
            assert!(t.chars().count() > MAX_LINE_LENGTH);
            t.chars().take(MAX_LINE_LENGTH).collect::<String>()
        };
        for unit in ["a", "\u{e9}", "\u{20ac}", "\u{1f600}", "\u{1f600}\u{ff}"] {
            for lead in 0..4 {
                let mut line = "b".repeat(lead).into_bytes();
                line.extend(unit.repeat(9_000).as_bytes());
                line.extend(b"\xf0\x9f");
                let cut = &line[..MAX_LINE_BYTES];
                assert_eq!(render(cut), render(&line), "unit {unit:?} lead {lead}");
            }
        }
        let bad = vec![0xffu8; 20_000];
        assert_eq!(render(&bad[..MAX_LINE_BYTES]), render(&bad));
    }
}
