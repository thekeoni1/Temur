//! v047: edit on an .xlsx, in place, through emend's core.
//!
//! The workbook is rendered exactly as read shows it
//! ([`office::xlsx_edit_view`]), oldString is replaced in that text by the
//! same exact rules as a text edit, and the new text is parsed back into
//! cells. Only the cells whose text changed are written, through emend,
//! which copies every other zip entry byte for byte and keeps a replaced
//! cell's style. A changed formula cell is left as it is and named in the
//! result; the edit is refused only when nothing else changed. Anything
//! else the text cannot say safely (a change of shape, a date, a quote
//! that is not CSV) is refused with one sentence and nothing is written.

use super::{applied_sites, already_applied_error, Params};
use crate::tools::office::{self, ViewKind, ViewSheet};
use crate::tools::{changed_text, ToolCtx, ToolError, ToolOutput};
use crate::tools::safe_write::{self, Target, WriteError};
use std::path::Path;

/// How many changed cells the result names before it only counts.
const LISTED_CELLS: u64 = 20;

/// One changed cell: the sheet's index in the view, its 1-based row and
/// column, and what it becomes.
struct Change {
    sheet: usize,
    row: u32,
    col: u32,
    value: NewValue,
}

enum NewValue {
    Clear,
    Number(f64),
    Boolean(bool),
    Text(String),
}

#[derive(Debug)]
enum ParseError {
    Shape,
    Quote(String),
    Memory,
}

pub(super) fn edit(ctx: &mut ToolCtx, p: &Params, path: &Path) -> Result<ToolOutput, ToolError> {
    let shown = p.file_path.as_str();
    // Text edit writes through a symlink (std::fs::write follows it), so a
    // workbook edit does too: the link's target is what changes, and the
    // link stays a link. The target is guard-checked like the path itself.
    //
    // text-swap-p1: the target is held, so what is shown to oldString, what
    // is changed and what is replaced are one file.
    let mut target = ctx.hold(path, "edit")?;
    let open = || match target.open(libc::O_RDONLY) {
        Ok(Some(f)) => Ok(f),
        Ok(None) => Err(changed_text(path, "edit")),
        Err(e) => Err(cannot_edit(shown, &e.to_string())),
    };
    let view = office::xlsx_edit_view(open()?).map_err(|e| cannot_edit(shown, &e.to_string()))?;
    #[cfg(test)]
    crate::tools::swap_tests::reach("read");
    let text = office::render_view(&view);

    let matches = text.matches(&p.old_string).count() as u64;
    if matches == 0 {
        let mut msg = String::from(
            "oldString was not found in the workbook's text as read shows it. Re-read the file and copy the text exactly.",
        );
        if carries_line_numbers(&p.old_string) {
            msg.push_str(" oldString carries read's line numbers (\"N: \"); leave them out and copy the row text after them.");
        }
        return Err(ToolError::failed(msg));
    }
    if matches > 1 && !p.replace_all {
        return Err(ToolError::failed(format!(
            "oldString appears {matches} times in the file. Provide more surrounding context to make it unique, or set replaceAll to true."
        )));
    }
    let applied = applied_sites(&text, &p.old_string, &p.new_string) as u64;
    if applied > 0 {
        return Err(already_applied_error(applied, matches, p.replace_all));
    }
    // Before the new text is built: its length, without building it.
    let uses = if p.replace_all { matches } else { 1 };
    let new_len = edited_len(text.len() as u64, uses, p.old_string.len() as u64, p.new_string.len() as u64);
    if new_len > office::MAX_EDIT_VIEW_MEMORY {
        return Err(cannot_edit(shown, &edited_text_over()));
    }
    let new_text = if p.replace_all {
        text.replace(&p.old_string, &p.new_string)
    } else {
        text.replacen(&p.old_string, &p.new_string, 1)
    };

    let parsed = match parse_view(&new_text, &mut office::EditBudget::new()) {
        Ok(v) => v,
        Err(ParseError::Shape) => return Err(shape_error(shown)),
        Err(ParseError::Memory) => return Err(cannot_edit(shown, &edited_text_over())),
        Err(ParseError::Quote(sheet)) => {
            return Err(ToolError::failed(format!(
                "{shown}: the new text has a double quote edit cannot read as CSV in sheet {sheet}; quote a value that holds a comma or a quote, and double any quote inside it."
            )))
        }
    };
    let changes = diff(&view, &parsed).map_err(|()| shape_error(shown))?;
    if changes.is_empty() {
        return Err(ToolError::failed(format!(
            "{shown}: the change leaves every cell's value as it was, so nothing was written."
        )));
    }

    let mut book = emend::package::Package::open(open()?).map_err(|e| cannot_edit(shown, &e.to_string()))?;
    let parts: Vec<Vec<u8>> = {
        let wb = book.workbook().map_err(|e| cannot_edit(shown, &e.to_string()))?;
        let mut parts = Vec::with_capacity(view.len());
        for s in &view {
            match wb.sheet(&s.name) {
                Some(sh) => parts.push(sh.part.clone()),
                None => return Err(cannot_edit(shown, &format!("sheet {} was not found", s.name))),
            }
        }
        parts
    };
    // Formula cells of every sheet: a changed one is left as it is, and
    // any one at all puts the recalculation sentence in the result.
    let mut formulas: Vec<std::collections::HashSet<(u32, u32)>> = Vec::with_capacity(parts.len());
    for part in &parts {
        let mut set = std::collections::HashSet::new();
        let mut cells = book.cells(part).map_err(|e| cannot_edit(shown, &e.to_string()))?;
        while let Some(c) = cells.next() {
            let c = c.map_err(|e| cannot_edit(shown, &e.to_string()))?;
            if c.formula.is_some() {
                set.insert((c.reference.row, c.reference.col));
            }
        }
        formulas.push(set);
    }
    // A changed formula cell keeps its XML (formula and cached value) and
    // the other changes are applied; a changed date cell is refused. Only
    // when every change is to a formula cell is the edit refused.
    let mut applied: Vec<&Change> = Vec::with_capacity(changes.len());
    let mut skipped: Vec<&Change> = Vec::new();
    for c in &changes {
        let sheet = &view[c.sheet];
        if formulas[c.sheet].contains(&(c.row, c.col)) {
            skipped.push(c);
            continue;
        }
        if kind_at(sheet, c.row, c.col) == ViewKind::Date {
            return Err(ToolError::failed(format!(
                "{shown}: {} on sheet {} holds a date, which edit does not change.",
                a1(c.row, c.col),
                sheet.name
            )));
        }
        applied.push(c);
    }
    if applied.is_empty() {
        let c = skipped[0];
        return Err(ToolError::failed(format!(
            "{shown}: {} on sheet {} holds a formula, which edit does not change; read shows its last computed value.",
            a1(c.row, c.col),
            view[c.sheet].name
        )));
    }
    for c in &applied {
        let reference = emend::CellRef { row: c.row, col: c.col };
        let part = &parts[c.sheet];
        match &c.value {
            NewValue::Clear => book.clear_cell(part, reference),
            NewValue::Number(f) => book.set_cell(part, reference, emend::Value::Number(*f)),
            NewValue::Boolean(b) => book.set_cell(part, reference, emend::Value::Boolean(*b)),
            NewValue::Text(t) => book.set_cell(part, reference, emend::Value::Text(t.clone())),
        }
    }
    // A value edit does not ask for a recalculation by itself, and emend
    // cannot know which formulas read the changed cells.
    book.recalculate_on_open();
    #[cfg(test)]
    crate::tools::swap_tests::reach("built");
    write_in_place(book, &mut target).map_err(|e| match e {
        WriteError::Changed => changed_text(path, "edit"),
        WriteError::Untouched(reason) | WriteError::Direct(reason) => cannot_edit(shown, &reason),
        WriteError::Incomplete { error, temp } => incomplete(shown, &error, &temp),
    })?;

    // As a text edit: an applied edit arms write's read-first check.
    ctx.record_held(&target.real, target.id(), None);
    let mut output = format!(
        "Edited {} in place: {} cell(s) changed ({}).",
        path.display(),
        applied.len() as u64,
        cell_list(&view, &applied)
    );
    if !skipped.is_empty() {
        output.push(' ');
        output.push_str(&skipped_sentence(&view, &skipped));
    }
    if formulas.iter().any(|f| !f.is_empty()) {
        output.push_str(" Formulas are recalculated when the workbook is next opened in a spreadsheet application; read shows their old values until then.");
    }
    Ok(ToolOutput { title: p.file_path.clone(), output })
}

/// The refusal for .xlsm (the caller routes it here before anything opens).
pub(super) fn macro_refusal(shown: &str) -> ToolError {
    ToolError::failed(format!(
        "{shown}: temur cannot edit a macro-enabled workbook in place; read shows its text."
    ))
}

fn cannot_edit(shown: &str, reason: &str) -> ToolError {
    let reason = reason.trim().trim_end_matches('.');
    ToolError::failed(format!(
        "{shown}: temur cannot edit this workbook in place ({reason}); read shows its text; write builds a whole new workbook from your content and saves it beside this one, unless temur wrote this one in this session."
    ))
}

/// The edited text's length: `uses` non-overlapping occurrences of an
/// `old`-byte string inside `text` bytes replaced by `new` bytes. The
/// subtraction cannot underflow (the occurrences lie inside the text); the
/// addition saturates.
pub(super) fn edited_len(text: u64, uses: u64, old: u64, new: u64) -> u64 {
    text.saturating_sub(uses.saturating_mul(old)).saturating_add(uses.saturating_mul(new))
}

fn edited_text_over() -> String {
    format!(
        "the edited text is over the {} MiB memory limit for an in-place edit",
        office::MAX_EDIT_VIEW_MEMORY / (1024 * 1024)
    )
}

/// The target was truncated and not rewritten in full, twice: not the
/// cannot-edit text, since read may no longer show the workbook.
fn incomplete(shown: &str, error: &str, temp: &Path) -> ToolError {
    ToolError::failed(format!(
        "{shown}: writing the edited workbook failed ({}), so {shown} may be incomplete; the edited workbook is kept at {}.",
        error.trim().trim_end_matches('.'),
        temp.display()
    ))
}

fn shape_error(shown: &str) -> ToolError {
    ToolError::failed(format!(
        "{shown}: edit can change the values of existing rows and columns of a workbook, not add or remove rows, columns or sheets; a value that holds a comma must be in double quotes."
    ))
}

/// The changed cells as `Sheet!A1`, the first [`LISTED_CELLS`] named and
/// the rest counted.
fn cell_list(view: &[ViewSheet], cells: &[&Change]) -> String {
    let names: Vec<String> = cells
        .iter()
        .take(LISTED_CELLS as usize)
        .map(|c| format!("{}!{}", view[c.sheet].name, a1(c.row, c.col)))
        .collect();
    let mut listed = names.join(", ");
    let total = cells.len() as u64;
    if total > LISTED_CELLS {
        listed.push_str(&format!(" and {} more", total - LISTED_CELLS));
    }
    listed
}

/// The sentence for formula cells the new text changed and edit left as
/// they are. One sheet: its refs, then the sheet's name; several sheets:
/// `Sheet!A1` refs as the cell list names them.
fn skipped_sentence(view: &[ViewSheet], skipped: &[&Change]) -> String {
    let one_sheet = skipped.iter().all(|c| c.sheet == skipped[0].sheet);
    let refs = if one_sheet {
        let names: Vec<String> = skipped.iter().take(LISTED_CELLS as usize).map(|c| a1(c.row, c.col)).collect();
        let mut listed = names.join(", ");
        let total = skipped.len() as u64;
        if total > LISTED_CELLS {
            listed.push_str(&format!(" and {} more", total - LISTED_CELLS));
        }
        format!("{listed} on sheet {}", view[skipped[0].sheet].name)
    } else {
        cell_list(view, skipped)
    };
    if skipped.len() == 1 {
        format!("{refs} holds a formula and was left as it is.")
    } else {
        format!("{refs} hold formulas and were left as they are.")
    }
}

/// True when every non-empty line of `s` starts with read's `<digits>: `.
fn carries_line_numbers(s: &str) -> bool {
    let mut any = false;
    for line in s.lines() {
        if line.is_empty() {
            continue;
        }
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || !line[digits..].starts_with(": ") {
            return false;
        }
        any = true;
    }
    any
}

/// An A1 reference from 1-based row and column.
fn a1(row: u32, col: u32) -> String {
    let mut letters = Vec::new();
    let mut c = col;
    while c > 0 {
        let rem = (c - 1) % 26;
        letters.push(b'A' + rem as u8);
        c = (c - 1) / 26;
    }
    letters.reverse();
    format!("{}{row}", String::from_utf8(letters).unwrap_or_default())
}

fn kind_at(sheet: &ViewSheet, row: u32, col: u32) -> ViewKind {
    let r = (row - 1).wrapping_sub(sheet.origin) as usize;
    let j = (col - 1).wrapping_sub(sheet.min_col) as usize;
    sheet
        .rows
        .get(r)
        .and_then(|fields| fields.get(j))
        .map(|f| f.1)
        .unwrap_or(ViewKind::Plain)
}

/// The edited text back into sheets of records: `== Sheet: X ==` lines
/// outside a quoted field start a sheet; every other line is a CSV record,
/// the inverse of read's quoting (a quoted field may span lines, `""` is a
/// quote inside one). Text before the first sheet line is a change of
/// shape. A quote that is not CSV is refused rather than guessed at.
///
/// Everything is counted against `budget` before it is built: a sheet
/// name plus 16, 12 per record and per field, 16 for a record's first
/// field, and a non-empty field's text (its span) plus 16.
fn parse_view(text: &str, budget: &mut office::EditBudget) -> Result<Vec<(String, Vec<Vec<String>>)>, ParseError> {
    let mut sheets: Vec<(String, Vec<Vec<String>>)> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let line_end = rest.find('\n').unwrap_or(rest.len());
        let line = &rest[..line_end];
        if let Some(name) = line.strip_prefix("== Sheet: ").and_then(|l| l.strip_suffix(" ==")) {
            if !budget.take(name.len() as u64 + 16) {
                return Err(ParseError::Memory);
            }
            sheets.push((name.to_string(), Vec::new()));
            rest = rest.get(line_end + 1..).unwrap_or("");
            continue;
        }
        let Some(current) = sheets.last_mut() else {
            return Err(ParseError::Shape);
        };
        let (record, used) = match parse_record(rest, budget) {
            Ok(v) => v,
            Err(RecordError::Quote) => return Err(ParseError::Quote(current.0.clone())),
            Err(RecordError::Memory) => return Err(ParseError::Memory),
        };
        if !budget.take(office::COST_HEADER) {
            return Err(ParseError::Memory);
        }
        current.1.push(record);
        rest = &rest[used..];
    }
    Ok(sheets)
}

/// One CSV record from the start of `s`: its fields, with trailing empty
/// fields dropped as read drops them, and the bytes it used including its
/// line feed. Each field is counted against `budget` before it is pushed.
fn parse_record(s: &str, budget: &mut office::EditBudget) -> Result<(Vec<String>, usize), RecordError> {
    let bytes = s.as_bytes();
    let mut fields = Vec::new();
    let mut i = 0usize;
    loop {
        // The field's span is found first and counted (an upper bound on
        // its text) before the field is built.
        let quoted = bytes.get(i) == Some(&b'"');
        let span = if quoted {
            i += 1;
            let start = i;
            loop {
                match bytes.get(i) {
                    None => return Err(RecordError::Quote),
                    Some(b'"') if bytes.get(i + 1) == Some(&b'"') => i += 2,
                    Some(b'"') => break,
                    Some(_) => i += 1,
                }
            }
            let span = &s[start..i];
            i += 1;
            match bytes.get(i) {
                None | Some(b',') | Some(b'\n') => {}
                Some(_) => return Err(RecordError::Quote),
            }
            span
        } else {
            let start = i;
            while let Some(&b) = bytes.get(i) {
                if b == b',' || b == b'\n' {
                    break;
                }
                if b == b'"' {
                    return Err(RecordError::Quote);
                }
                i += 1;
            }
            &s[start..i]
        };
        let first = if fields.is_empty() { office::COST_ALLOC } else { 0 };
        let text = if span.is_empty() { 0 } else { span.len() as u64 + office::COST_ALLOC };
        if !budget.take(office::COST_HEADER + first + text) {
            return Err(RecordError::Memory);
        }
        let field = if quoted { span.replace("\"\"", "\"") } else { span.to_string() };
        fields.push(field);
        match bytes.get(i) {
            Some(b',') => i += 1,
            Some(b'\n') => {
                i += 1;
                break;
            }
            _ => break,
        }
    }
    while fields.last().is_some_and(|f| f.is_empty()) {
        fields.pop();
    }
    Ok((fields, i))
}

#[derive(Debug)]
enum RecordError {
    Quote,
    Memory,
}

/// The changed cells, or `Err` for a change of shape: other sheet names
/// or order, another number of records, or a value in a column no row of
/// the sheet had.
fn diff(view: &[ViewSheet], parsed: &[(String, Vec<Vec<String>>)]) -> Result<Vec<Change>, ()> {
    if view.len() != parsed.len() {
        return Err(());
    }
    let mut changes = Vec::new();
    for (si, (old, (name, records))) in view.iter().zip(parsed).enumerate() {
        if &old.name != name || old.rows.len() != records.len() {
            return Err(());
        }
        let width = old.rows.iter().map(Vec::len).max().unwrap_or(0);
        for (r, (old_row, new_row)) in old.rows.iter().zip(records).enumerate() {
            for j in 0..old_row.len().max(new_row.len()) {
                let before = old_row.get(j).map(|f| f.0.as_str()).unwrap_or("");
                let after = new_row.get(j).map(String::as_str).unwrap_or("");
                if before == after {
                    continue;
                }
                if j >= width {
                    return Err(());
                }
                let kind = old_row.get(j).map(|f| f.1).unwrap_or(ViewKind::Plain);
                changes.push(Change {
                    sheet: si,
                    row: old.origin + r as u32 + 1,
                    col: old.min_col + j as u32 + 1,
                    value: new_value(after, kind),
                });
            }
        }
    }
    Ok(changes)
}

/// What a changed field becomes: empty clears the cell; in a boolean
/// cell `true`/`false` stays a boolean and anything else is text; a number
/// that read would print back exactly as typed is a number; anything else
/// is text.
fn new_value(text: &str, kind: ViewKind) -> NewValue {
    if text.is_empty() {
        return NewValue::Clear;
    }
    if kind == ViewKind::Bool {
        return match text {
            "true" => NewValue::Boolean(true),
            "false" => NewValue::Boolean(false),
            _ => NewValue::Text(text.to_string()),
        };
    }
    if let Ok(f) = text.parse::<f64>() {
        if f.is_finite() && office::number_text(f) == text {
            return NewValue::Number(f);
        }
    }
    NewValue::Text(text.to_string())
}

/// Writes the edited workbook over `target` through the shared safe write
/// (tools/safe_write.rs): a temporary file beside it, renamed over it, or
/// written through for a file with several hard links, another owner,
/// extended attributes or an unwritable directory. Since v050 a read-only
/// workbook is refused there before anything is written.
fn write_in_place<R: std::io::Read + std::io::Seek>(
    book: emend::package::Package<R>,
    target: &mut Target,
) -> Result<(), WriteError> {
    let mut book = Some(book);
    let mut fill = |w: &mut dyn std::io::Write| -> std::io::Result<()> {
        let b = book.take().ok_or_else(|| std::io::Error::other("the workbook was already written"))?;
        b.write_to(w).map_err(|e| std::io::Error::other(e.to_string()))
    };
    safe_write::replace_existing(target, "edit", &mut fill)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_parse_as_read_quotes_them() {
        let b = &mut office::EditBudget::new();
        let (f, n) = parse_record("a,\"b,c\",\"say \"\"hi\"\"\"\nnext", b).unwrap();
        assert_eq!(f, vec!["a", "b,c", "say \"hi\""]);
        assert_eq!(n, 21);
        let (f, _) = parse_record("\"two\nlines\",x\n", b).unwrap();
        assert_eq!(f, vec!["two\nlines", "x"]);
        let (f, n) = parse_record("\n", b).unwrap();
        assert!(f.is_empty());
        assert_eq!(n, 1);
        let (f, _) = parse_record("a,,\n", b).unwrap();
        assert_eq!(f, vec!["a"]);
        assert!(parse_record("a\"b\n", b).is_err());
        assert!(parse_record("\"open\n", b).is_err());
        assert!(parse_record("\"x\"y\n", b).is_err());
    }

    #[test]
    fn a1_and_line_numbers() {
        assert_eq!(a1(1, 1), "A1");
        assert_eq!(a1(5, 2), "B5");
        assert_eq!(a1(9, 26), "Z9");
        assert_eq!(a1(3, 27), "AA3");
        assert_eq!(a1(3, 703), "AAA3");
        assert!(carries_line_numbers("3: Marketing,3800\n4: Sales,5000"));
        assert!(!carries_line_numbers("Marketing,3800"));
        assert!(!carries_line_numbers("3: a\nb"));
    }

    #[test]
    fn new_values_keep_what_was_typed() {
        assert!(matches!(new_value("4200", ViewKind::Plain), NewValue::Number(f) if f == 4200.0));
        assert!(matches!(new_value("-3.5", ViewKind::Plain), NewValue::Number(f) if f == -3.5));
        assert!(matches!(new_value("007", ViewKind::Plain), NewValue::Text(_)));
        assert!(matches!(new_value("1e3", ViewKind::Plain), NewValue::Text(_)));
        assert!(matches!(new_value("4,200", ViewKind::Plain), NewValue::Text(_)));
        assert!(matches!(new_value("NaN", ViewKind::Plain), NewValue::Text(_)));
        assert!(matches!(new_value("true", ViewKind::Bool), NewValue::Boolean(true)));
        assert!(matches!(new_value("true", ViewKind::Plain), NewValue::Text(_)));
        assert!(matches!(new_value("", ViewKind::Plain), NewValue::Clear));
        // v048: a boolean cell takes only true or false; the rest is text.
        assert!(matches!(new_value("false", ViewKind::Bool), NewValue::Boolean(false)));
        assert!(matches!(new_value("1", ViewKind::Bool), NewValue::Text(t) if t == "1"));
        assert!(matches!(new_value("0", ViewKind::Bool), NewValue::Text(t) if t == "0"));
        assert!(matches!(new_value("TRUE", ViewKind::Bool), NewValue::Text(t) if t == "TRUE"));
        assert!(matches!(new_value("", ViewKind::Bool), NewValue::Clear));
        assert!(matches!(new_value("1", ViewKind::Plain), NewValue::Number(f) if f == 1.0));
    }

    /// v048: the edited length without building the text, both ways.
    #[test]
    fn edited_length_never_underflows() {
        assert_eq!(edited_len(100, 1, 10, 4), 94);
        assert_eq!(edited_len(100, 3, 10, 30), 160);
        assert_eq!(edited_len(100, 10, 10, 0), 0);
        assert_eq!(edited_len(10, u64::MAX, 1, 2), u64::MAX);
        assert!(edited_len(64 * 1024 * 1024, 1_000_000, 1, 100) > office::MAX_EDIT_VIEW_MEMORY);
    }

    /// v048: the parse budget stops before a field or record is kept.
    #[test]
    fn parse_view_stops_at_its_budget() {
        let text = "== Sheet: S ==\na,b\nc,d\n";
        assert!(parse_view(text, &mut office::EditBudget::new()).is_ok());
        // Sheet name 1 + 16, then 2 records x (2 fields x 12 + alloc 16 +
        // texts 2 x 17 + header 12) = 17 + 172 = 189.
        assert!(parse_view(text, &mut office::EditBudget::with_limit(189)).is_ok());
        assert!(matches!(parse_view(text, &mut office::EditBudget::with_limit(188)), Err(ParseError::Memory)));
        // A quoted field is counted by its span before it is built.
        let quoted = "== Sheet: S ==\n\"a\"\"b\"\n";
        let sheets = parse_view(quoted, &mut office::EditBudget::new()).unwrap();
        assert_eq!(sheets[0].1, vec![vec!["a\"b".to_string()]]);
        // 17 + (12 + 16 + 4 + 16 + 12) = 77.
        assert!(parse_view(quoted, &mut office::EditBudget::with_limit(77)).is_ok());
        assert!(parse_view(quoted, &mut office::EditBudget::with_limit(76)).is_err());
        assert!(matches!(parse_view(text, &mut office::EditBudget::with_limit(10)), Err(ParseError::Memory)));
    }

    #[test]
    fn the_incomplete_sentence_is_exact() {
        assert_eq!(
            incomplete("book.xlsx", "disk full.", Path::new("/w/.book.xlsx.temur-edit-7-0.tmp")).to_string(),
            "book.xlsx: writing the edited workbook failed (disk full), so book.xlsx may be incomplete; the edited workbook is kept at /w/.book.xlsx.temur-edit-7-0.tmp."
        );
    }
}
