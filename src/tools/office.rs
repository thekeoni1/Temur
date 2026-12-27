//! T54 (D20/D23): text out of PDFs and office documents, pure Rust.
//!
//! The dogfood shape both findings share is a model reaching for a system
//! tool the machine lacks: pdftotext for a resume, libreoffice for a
//! spreadsheet. temur is a zero-runtime-dependency static binary, so the
//! fitting answer is a compiled-in capability, never a shell-out.
//!
//! Everything here returns TEXT. The read tool then pages it through its
//! existing offset / limit / MAX_LINE_LENGTH / MAX_BYTES pipeline, so a
//! 300-page PDF is paged exactly the way a long log file is.
//!
//! 32-bit discipline: every size and offset is u64, and the caps below are
//! hard because the address space is not. Zip input is treated as hostile.
//!
//! T62: a workbook is read within a bound, and the bound is a SAFETY
//! property rather than a speed one. calamine lays a sheet out densely
//! between the extreme cells that are really in it, so one cell in the far
//! corner of a sheet asks for 1,048,576 x 16,384 x 32 bytes, and an
//! allocation that large does not fail politely: it aborts the process,
//! which `catch_unwind` cannot intercept. A 1,616-byte file was enough. So
//! the xlsx family is STREAMED (never laid out), and the ODS arm, whose
//! layout happens inside calamine's open where no later check can reach it,
//! is measured before calamine is handed the path.

use super::ToolError;
use crate::ui::tui::markdown::latex;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

mod xls_prescan;

/// Largest document accepted at all. A 32-bit address space is the reason
/// this is a hard refusal rather than a best effort.
pub const MAX_INPUT_BYTES: u64 = 32 * 1024 * 1024;

/// v050: the largest .xls read opens. calamine lays an .xls out whole, every
/// sheet at open; a file of N bytes holds at most about N/6 cells, so an
/// honest file costs about 10N (the stream, the cells, the range and its
/// clone), about 80 MiB here. This bounds only that honest case: the span
/// between the extreme cells and the DIMENSIONS reserve are set by the
/// file's contents, so a small .xls can still demand a large layout. That is
/// bounded by MAX_XLS_LAYOUT_CELLS, measured before the open (v0.45.4).
pub const XLS_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Ceiling on what a zip-based format (xlsx, ods, docx) may inflate to in
/// total. Only the entries actually needed are opened, so this bounds a
/// decompression bomb rather than an honest large workbook.
pub const MAX_UNZIPPED_BYTES: u64 = 64 * 1024 * 1024;

/// Ceiling on the cells temur will RETAIN from one sheet while rendering a
/// read's window, at 40 bytes a cell (`size_of::<calamine::Cell<Data>>()`,
/// measured): 40 MB. It is a backstop, not the working bound. The working
/// bound is the window itself, and read's 28 KB `MAX_BYTES` means no window
/// can render more than about 14,000 cells, so this can only bite on a
/// window more than about 500 columns wide. Cells ahead of the window are
/// never retained, so no page is made unreachable by it.
pub const MAX_SHEET_CELLS: u64 = 1_000_000;

/// Ceiling on the cells CALAMINE will lay out for one ODS sheet, which is a
/// different thing from the one above: it bounds an allocation inside a
/// dependency rather than a buffer of ours, so it is measured before the
/// dependency is handed the file. 2,000,000 cells at 32 bytes is 64 MB, the
/// same figure as the unzipped cap.
pub const MAX_ODS_SPAN_CELLS: u64 = 2_000_000;

/// v0.45.4: ceiling on the cells calamine lays out for an .xls, measured by
/// `xls_prescan` before calamine is handed the path. Two checks share it:
/// the value and formula ranges summed over every sheet (calamine lays out
/// every sheet at open and keeps them all), and, per sheet, the DIMENSIONS
/// reserve plus the cells pushed (a Vec calamine frees once the sheet is
/// laid out). The same figure as the ODS cap, by definition, so the two
/// cannot drift apart. Counted in cells, not bytes, so a file is read or
/// refused the same on every target: 32 MB of ranges at i686's 16-byte
/// cell, 64 MB at x86_64's 32.
pub const MAX_XLS_LAYOUT_CELLS: u64 = MAX_ODS_SPAN_CELLS;

/// v0.45.5: ceiling on the text and record structures calamine builds at
/// open for an .xls (formula text, shared strings and their per-cell copies,
/// names, sheet names), measured by `xls_prescan` at x86_64 sizes so every
/// target gives the same verdict. A separate budget from the cells above,
/// so a dense honest file whose cells come near their cap still has the
/// whole of this for its text. The same figure as the unzipped cap.
pub const MAX_XLS_TEXT_BYTES: u64 = MAX_UNZIPPED_BYTES;

/// Extensions this module can turn into text. The read tool consults this
/// before its binary refusal.
pub fn is_document(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "pdf" | "xlsx" | "xlsm" | "xls" | "ods" | "docx"
    )
}

/// The extensions the write tool turns into a real document rather than
/// plain bytes (T54 P2, T60): a subset of [`is_document`]. Edit refuses
/// them.
pub fn writes_as_document(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "xlsx" | "docx" | "pdf")
}

/// overwrite-p1 (option a): the `n`th name for a new copy beside the
/// document at `path`, keeping the extension's spelling:
/// `<stem>.edited.<ext>` for 1, `<stem>.edited-<n>.<ext>` after that. A
/// write over a document temur did not write itself goes there and leaves
/// the original alone ([`super::ToolCtx::document_write_target`]).
pub fn edited_copy_path(path: &Path, n: u32) -> std::path::PathBuf {
    let mut name = path.file_stem().unwrap_or_default().to_os_string();
    if n <= 1 {
        name.push(".edited.");
    } else {
        name.push(format!(".edited-{n}."));
    }
    name.push(path.extension().unwrap_or_default());
    path.with_file_name(name)
}

/// Text of a document, or ONE honest sentence the model can act on.
///
/// The window is the caller's own: `skip_lines` is how many lines it will
/// discard (offset - 1) and `want_lines` how many lines it can render at
/// all (offset - 1 + limit). Extraction stops one line past `want_lines`,
/// so showing page one of a 300-page report does not cost the whole report
/// and the caller can still tell "more follows" from "that was all". The
/// returned flag is false when extraction stopped early, which is how the
/// read tool knows not to quote a total line count.
///
/// `skip_lines` is what keeps a late page reachable: a workbook's cells
/// ahead of the window are counted for line numbering and then dropped, so
/// paging to row 400,000 costs no more memory than paging to row 1.
pub fn extract(
    path: &Path,
    skip_lines: u64,
    want_lines: u64,
) -> Result<(String, bool), ToolError> {
    let meta = std::fs::metadata(path).map_err(|e| ToolError::failed(e.to_string()))?;
    if meta.len() > MAX_INPUT_BYTES {
        return Err(ToolError::failed(format!(
            "This file is {} MiB, over the {} MiB limit for documents temur reads; \
             ask the user for an excerpt, or extract the part you need with bash.",
            meta.len() / (1024 * 1024),
            MAX_INPUT_BYTES / (1024 * 1024)
        )));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        // Pages come out in order from the first, so there is nothing this
        // path can cheaply skip; it takes the far end of the window only.
        "pdf" => pdf(path, want_lines),
        "xlsx" | "xlsm" | "xls" | "ods" => spreadsheet(path, skip_lines, want_lines),
        // A docx body is one XML part with no dense layout anywhere in it,
        // so it is parsed whole and the text is always complete.
        "docx" => docx(path).map(|t| (t, true)),
        other => Err(ToolError::failed(format!(
            "temur cannot read {other} files as text."
        ))),
    }
}

// --------------------------------------------------------------- PDF

thread_local! {
    /// cleanup-p1 A3: true on a thread while [`quietly`] runs its closure.
    static QUIET_PANICS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// cleanup-p1 A3: held while [`quietly`] has its hook installed, so two
/// calls on different threads cannot restore each other's hook.
static HOOK_SWAP: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `f` under `catch_unwind`, with a panic on THIS thread kept quiet: the
/// hook in force is not called for it, so its payload is never printed. A
/// panic on any other thread meanwhile goes to the hook in force, as it
/// would without this call (before cleanup-p1 the hook was swapped for a
/// silent one, which hushed every thread, the TUI render thread's restore
/// hook included). The hook in force before the call is the one in force
/// after it, a caught panic or not.
fn quietly<T>(f: impl FnOnce() -> T) -> std::thread::Result<T> {
    use std::sync::Arc;
    let _swap = HOOK_SWAP.lock().unwrap_or_else(|e| e.into_inner());
    let prev = Arc::new(std::panic::take_hook());
    let forward = Arc::clone(&prev);
    std::panic::set_hook(Box::new(move |info| {
        if !QUIET_PANICS.try_with(|q| q.get()).unwrap_or(false) {
            forward(info);
        }
    }));
    let was = QUIET_PANICS.with(|q| q.replace(true));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    QUIET_PANICS.with(|q| q.set(was));
    // Dropping the hook installed above drops its clone of `prev`, so the
    // original box can be put back as it was.
    drop(std::panic::take_hook());
    match Arc::try_unwrap(prev) {
        Ok(hook) => std::panic::set_hook(hook),
        // Only if something outside this function kept the hook installed
        // above: forward to the original all the same.
        Err(prev) => std::panic::set_hook(Box::new(move |info| prev(info))),
    }
    caught
}

/// PDF text, page at a time, under `catch_unwind`.
///
/// pdf-extract panics rather than erroring on malformed input: the T54 P0
/// spike hit 3 panics in 25 seeded corruptions, both sites its own
/// `.expect()` (`missing object reference`, `wrong type`). A tool that
/// aborts the process on a bad file is worse than one that says it cannot
/// read it, so extraction runs under `catch_unwind` and a caught panic
/// becomes the ordinary error sentence below. The payload is NEVER shown:
/// it is an internal crate message that tells the model nothing it can act
/// on, and printing it would invite the model to debug our dependency.
fn pdf(path: &Path, want_lines: u64) -> Result<(String, bool), ToolError> {
    let bytes = std::fs::read(path).map_err(|e| ToolError::failed(e.to_string()))?;
    let caught = quietly(|| pdf_pages(&bytes, want_lines));

    let (text, complete) = match caught {
        Ok(Ok(pair)) => pair,
        Ok(Err(e)) => return Err(e),
        Err(_) => {
            return Err(ToolError::failed(
                "temur could not read this PDF: it is malformed or uses a feature temur \
                 does not support. Ask the user for the text.",
            ))
        }
    };
    if text.trim().is_empty() {
        return Err(ToolError::failed(
            "This PDF has no text layer (it is probably a scan or images); \
             temur cannot see images. Ask the user for the text.",
        ));
    }
    Ok((text, complete))
}

/// Page-at-a-time extraction, stopping once `want_lines` lines exist.
fn pdf_pages(bytes: &[u8], want_lines: u64) -> Result<(String, bool), ToolError> {
    // lopdf through pdf-extract's own re-export, so the Document type is
    // definitionally the one output_doc_page expects and the two can never
    // drift to different lopdf versions.
    let mut doc =
        pdf_extract::Document::load_mem(bytes).map_err(|e| pdf_open_error(&e.to_string()))?;
    pdf_cid_width_ranges(&mut doc);
    let page_ids = doc.get_pages();
    let mut pages: Vec<u32> = page_ids.keys().copied().collect();
    pages.sort_unstable();
    let state = std::cell::RefCell::new(PdfText::default());
    let mut walker = PdfStyleWalk::new(&doc);
    let mut complete = true;
    for (i, page) in pages.iter().enumerate() {
        {
            // pdf-format-p1: each shown string's style, in the order the
            // crate shows them; the sink lines them up by begin_word.
            let shows = page_ids.get(page).map(|id| walker.page_shows(*id)).unwrap_or_default();
            let expected = shows.len();
            state.borrow_mut().begin_page();
            let mut sink = PdfSizeSink::new(&state, shows);
            pdf_extract::output_doc_page(&doc, &mut sink, *page)
                .map_err(|e| ToolError::failed(format!("temur could not read this PDF: {e}")))?;
            if sink.shown != expected {
                state.borrow_mut().unstyle_page();
            }
        }
        // The window the caller can actually render is the stopping rule:
        // extracting the rest would be work whose output is discarded.
        // One line beyond the window, so the caller can tell "more follows"
        // from "that was all". It counts the unmarked text: heading marks
        // prefix a line and never add one, so they cannot move this stop.
        if state.borrow().out.lines().count() as u64 > want_lines && i + 1 < pages.len() {
            complete = false;
            break;
        }
    }
    Ok((state.into_inner().marked(), complete))
}

// ------------------------------------------------------- PDF headings

/// pdf-headings-p1: a PDF has no heading style to read, only sizes, so a
/// heading is told by being drawn larger than the body text. The rule is
/// pdf-headings-p0's proposal (a), measured on 8 fixtures there:
///
/// - body = the most common effective size, weighted by non-space
///   character count, over every line this call extracted, leaving out
///   monospace lines; a tie goes to the smaller size;
/// - a line that is not monospace and whose non-space characters all share
///   one effective size s, with s > 1.05 x body, is a heading: "# " when
///   s/body >= 1.40, "## " when >= 1.20, "### " otherwise. temur's own
///   writer uses 16/14/12 pt over 11 pt body (ratios 1.455, 1.273, 1.091),
///   so its PDFs read back at the levels they were written with.
///
/// Tolerances: effective sizes are compared after rounding to 0.01 pt and
/// glyph widths after rounding to 0.001 em (1/1000 of the font size, the
/// unit a font's width table uses). A size that is not a finite positive
/// number (rotated or degenerate text) makes its line ineligible and is
/// not counted towards the body.
///
/// Known limits, by design biased to a miss over a wrong mark: bold at body
/// size is invisible here (the sink is not given the font), so a run-in or
/// bold-only heading is not marked; any larger line is marked, so a cover
/// subtitle or a big statistic is marked too.
const PDF_HEADING_MIN: f64 = 1.05;
const PDF_HEADING_H1: f64 = 1.40;
const PDF_HEADING_H2: f64 = 1.20;

/// Per output line: what the rule needs to know about its characters.
#[derive(Default)]
struct PdfLineSizes {
    /// Non-space characters on the line.
    chars: u64,
    /// (size in 0.01 pt, character count), one entry per distinct size.
    sizes: Vec<(i64, u64)>,
    /// A character whose effective size could not be measured.
    unmeasured: bool,
    /// The glyph width (0.001 em) shared so far, if every one matched.
    width: Option<i64>,
    widths_differ: bool,
}

impl PdfLineSizes {
    fn add(&mut self, glyph: (Option<i64>, Option<i64>)) {
        let (size, width) = glyph;
        match size {
            Some(s) => match self.sizes.iter_mut().find(|(k, _)| *k == s) {
                Some((_, n)) => *n += 1,
                None => self.sizes.push((s, 1)),
            },
            None => self.unmeasured = true,
        }
        match (self.chars, width) {
            (0, Some(w)) => self.width = Some(w),
            (_, Some(w)) if self.width == Some(w) => {}
            _ => self.widths_differ = true,
        }
        self.chars += 1;
    }

    /// Code: at least two non-space characters, all one glyph width.
    fn monospace(&self) -> bool {
        self.chars >= 2 && !self.widths_differ && self.width.is_some()
    }
}

/// The extracted text and, per line of it, the sizes drawn on that line.
/// Lines are the text split on '\n', the same lines `str::lines` and the
/// read tool's numbering see.
struct PdfText {
    out: String,
    lines: Vec<PdfLineSizes>,
    /// Size and width of the character being written now.
    glyph: (Option<i64>, Option<i64>),
    /// pdf-format-p1: FMT_BOLD / FMT_ITALIC bits of the character being
    /// written now.
    fmt: u8,
    /// Every change of style along `out`: (character index, bits). A
    /// character takes the bits of the last change at or before it.
    fmt_changes: Vec<(u64, u8)>,
    /// Characters written to `out` so far.
    chars: u64,
    /// `chars` and `fmt_changes.len()` when the current page began.
    page_start: (u64, usize),
}

impl Default for PdfText {
    fn default() -> Self {
        PdfText {
            out: String::new(),
            lines: vec![PdfLineSizes::default()],
            glyph: (None, None),
            fmt: 0,
            fmt_changes: Vec::new(),
            chars: 0,
            page_start: (0, 0),
        }
    }
}

impl PdfText {
    fn begin_page(&mut self) {
        self.fmt = 0;
        self.page_start = (self.chars, self.fmt_changes.len());
    }

    /// The page's shows could not be lined up with the crate's, so no
    /// style on it can be trusted: the whole page reads unmarked.
    fn unstyle_page(&mut self) {
        let (at, n) = self.page_start;
        self.fmt_changes.truncate(n);
        if self.fmt_changes.last().is_some_and(|&(_, f)| f != 0) {
            self.fmt_changes.push((at, 0));
        }
    }

    /// The bits of the last recorded change, 0 before any.
    fn last_fmt(&self) -> u8 {
        self.fmt_changes.last().map_or(0, |&(_, f)| f)
    }

    /// The text with heading marks and bold/italic marks applied; every
    /// other byte unchanged.
    fn marked(self) -> String {
        let levels = pdf_heading_levels(&self.lines);
        let styled = self.fmt_changes.iter().any(|&(_, f)| f != 0);
        if levels.iter().all(|&l| l == 0) && !styled {
            return self.out;
        }
        let mut marked = String::with_capacity(self.out.len() + 64);
        let mut changes = self.fmt_changes.iter().peekable();
        let mut fmt = 0u8;
        let mut at = 0u64;
        let mut chars: Vec<(char, u8)> = Vec::new();
        for (i, (line, level)) in self.out.split('\n').zip(levels.iter()).enumerate() {
            if i > 0 {
                marked.push('\n');
                at += 1;
            }
            chars.clear();
            for c in line.chars() {
                while let Some(&&(k, f)) = changes.peek() {
                    if k > at {
                        break;
                    }
                    fmt = f;
                    changes.next();
                }
                chars.push((c, fmt));
                at += 1;
            }
            for _ in 0..*level {
                marked.push('#');
            }
            if *level > 0 {
                // pdf-format-p1 ruling 3: a size heading carries no bold or
                // italic marks, as a docx heading paragraph carries none.
                marked.push(' ');
                marked.push_str(line);
                continue;
            }
            match pdf_mark_line(&chars) {
                Some(m) => marked.push_str(&m),
                None => marked.push_str(line),
            }
        }
        marked
    }
}

/// The rule above: 0 for a line that is not a heading, else 1-3.
fn pdf_heading_levels(lines: &[PdfLineSizes]) -> Vec<u8> {
    let mut weight: Vec<(i64, u64)> = Vec::new();
    for l in lines.iter().filter(|l| !l.monospace()) {
        for &(s, n) in &l.sizes {
            match weight.iter_mut().find(|(k, _)| *k == s) {
                Some((_, w)) => *w += n,
                None => weight.push((s, n)),
            }
        }
    }
    // Most characters wins; on a tie the smaller size.
    let Some(&(body, _)) = weight.iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))) else {
        return vec![0; lines.len()];
    };
    let body = body as f64;
    lines
        .iter()
        .map(|l| {
            if l.unmeasured || l.monospace() || l.sizes.len() != 1 {
                return 0;
            }
            let s = l.sizes[0].0 as f64;
            if s <= PDF_HEADING_MIN * body {
                0
            } else if s / body >= PDF_HEADING_H1 {
                1
            } else if s / body >= PDF_HEADING_H2 {
                2
            } else {
                3
            }
        })
        .collect()
}

/// The fmt::Write end pdf-extract's PlainTextOutput writes into. Every
/// non-space character is booked to the current line with the glyph the
/// sink set just before; '\n' opens the next line.
struct PdfTextWriter<'a>(&'a std::cell::RefCell<PdfText>);

impl std::fmt::Write for PdfTextWriter<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let mut st = self.0.borrow_mut();
        let glyph = st.glyph;
        let fmt = st.fmt;
        if fmt != st.last_fmt() {
            let at = st.chars;
            st.fmt_changes.push((at, fmt));
        }
        for c in s.chars() {
            if c == '\n' {
                st.lines.push(PdfLineSizes::default());
            } else if !c.is_whitespace() {
                st.lines.last_mut().expect("one line always open").add(glyph);
            }
            st.chars += 1;
        }
        st.out.push_str(s);
        Ok(())
    }
}

struct PdfTextRef<'a>(&'a std::cell::RefCell<PdfText>);

impl<'a> pdf_extract::ConvertToFmt for PdfTextRef<'a> {
    type Writer = PdfTextWriter<'a>;
    fn convert(self) -> PdfTextWriter<'a> {
        PdfTextWriter(self.0)
    }
}

/// The page sink: the crate's own PlainTextOutput still decides every
/// space and line break (so the text is byte for byte what it was), and
/// this wrapper only notes each character's effective size and glyph width
/// before handing it on. A new one per page, as before, so the line logic
/// resets per page exactly as PlainTextOutput::new did.
struct PdfSizeSink<'a> {
    state: &'a std::cell::RefCell<PdfText>,
    inner: pdf_extract::PlainTextOutput<PdfTextRef<'a>>,
    /// pdf-format-p1: the page's shows' styles from PdfStyleWalk, and how
    /// many shows the crate has begun (begin_word, once per Tj and per
    /// string of a TJ, pdf-extract lib.rs:1286).
    shows: Vec<u8>,
    shown: usize,
}

impl<'a> PdfSizeSink<'a> {
    fn new(state: &'a std::cell::RefCell<PdfText>, shows: Vec<u8>) -> Self {
        PdfSizeSink { state, inner: pdf_extract::PlainTextOutput::new(PdfTextRef(state)), shows, shown: 0 }
    }
}

impl pdf_extract::OutputDev for PdfSizeSink<'_> {
    fn begin_page(
        &mut self,
        page_num: u32,
        media_box: &pdf_extract::MediaBox,
        art_box: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), pdf_extract::OutputError> {
        self.inner.begin_page(page_num, media_box, art_box)
    }
    fn end_page(&mut self) -> Result<(), pdf_extract::OutputError> {
        self.inner.end_page()
    }
    fn output_character(
        &mut self,
        trm: &pdf_extract::Transform,
        width: f64,
        spacing: f64,
        font_size: f64,
        char: &str,
    ) -> Result<(), pdf_extract::OutputError> {
        // PlainTextOutput's own effective size (pdf-extract lib.rs:2163-2165):
        // the (font_size, font_size) vector through trm, then the side of
        // the square with the same area.
        let vx = font_size * trm.m11 + font_size * trm.m21;
        let vy = font_size * trm.m12 + font_size * trm.m22;
        let eff = (vx * vy).sqrt();
        let size = (eff.is_finite() && eff > 0.0).then(|| (eff * 100.0).round() as i64);
        let w = width.is_finite().then(|| (width * 1000.0).round() as i64);
        let shown = self.shown.checked_sub(1).and_then(|k| self.shows.get(k)).copied().unwrap_or(0);
        let fmt = if pdf_skewed(trm) { shown | FMT_ITALIC } else { shown };
        {
            let mut st = self.state.borrow_mut();
            st.glyph = (size, w);
            st.fmt = fmt;
        }
        self.inner.output_character(trm, width, spacing, font_size, char)
    }
    fn begin_word(&mut self) -> Result<(), pdf_extract::OutputError> {
        self.shown += 1;
        self.inner.begin_word()
    }
    fn end_word(&mut self) -> Result<(), pdf_extract::OutputError> {
        self.inner.end_word()
    }
    fn end_line(&mut self) -> Result<(), pdf_extract::OutputError> {
        self.inner.end_line()
    }
}

// ------------------------------------------------- PDF bold and italic

/// pdf-format-p1: bold and italic in a .pdf read, marked as the docx reader
/// marks them ("**bold**", "*italic*", "***both***"). The crate hands the
/// sink no font, so a second walk over each page's content gives every
/// shown string its style, and the sink lines the two up by counting
/// begin_word calls. The rules are planning's rulings 1 and 2, measured in
/// pdf-format-p0 on two real producers (Edge/Skia, Word/Adobe PDF
/// Services) and five synthetic shapes:
///
/// - bold (B6): the font's name (BaseFont without a subset prefix) says
///   bold, black, heavy, semibold or demi; OR its descriptor has the
///   ForceBold flag; OR the text is drawn with render mode 2 (fill then
///   stroke, a fake bold). FontWeight and StemV are NOT used: Edge writes
///   no FontWeight, and its StemV is not a weight (its Calibri-Bold is
///   below its Calibri-Italic).
/// - italic (I7): the name says italic or oblique; OR the descriptor has
///   the Italic flag (Word never sets it, so it is never the only signal);
///   OR a non-zero ItalicAngle; OR the text is drawn through a skewed
///   matrix (a synthetic oblique). No real producer measured so far skews
///   its text: the skew signal is covered by synthetic PDFs only.
///
/// Known limits: a font named bold at a regular weight reads bold; a weight
/// word not in the list (Medium, "W6"), a Type3 font, or a fake bold drawn
/// twice with an offset reads plain.
const PDF_FLAG_ITALIC: i64 = 1 << 6;
const PDF_FLAG_FORCE_BOLD: i64 = 1 << 18;

/// How far from square the text's axes may be before the text counts as
/// skewed: the cosine of the angle between them (0.01 is about 0.6 degrees;
/// a synthetic oblique is 10-15).
const PDF_SKEW_MIN: f64 = 0.01;

/// Forms nested deeper than this are not walked; the crate walks them,
/// so such a page's counts differ and the page reads unmarked.
const PDF_WALK_DEPTH: u32 = 32;

/// Text drawn through a sheared matrix. Ruling 2 names trm m21 != 0; this
/// is the same test for unrotated text (m12 = 0 makes it m11 * m21 != 0),
/// and it also holds when the page or the text is rotated, where m21 alone
/// would call every rotated character italic.
fn pdf_skewed(trm: &pdf_extract::Transform) -> bool {
    let (a, b, c, d) = (trm.m11, trm.m12, trm.m21, trm.m22);
    let x = (a * a + b * b).sqrt();
    let y = (c * c + d * d).sqrt();
    let cos = (a * c + b * d) / (x * y);
    cos.is_finite() && cos.abs() > PDF_SKEW_MIN
}

fn pdf_num(o: &pdf_extract::Object) -> Option<f64> {
    match o {
        pdf_extract::Object::Integer(i) => Some(*i as f64),
        pdf_extract::Object::Real(r) => Some(f64::from(*r)),
        _ => None,
    }
}

/// `k` from `d`, following one reference.
fn pdf_get<'a>(doc: &'a pdf_extract::Document, d: &'a lopdf::Dictionary, k: &[u8]) -> Option<&'a pdf_extract::Object> {
    let o = d.get(k).ok()?;
    Some(doc.dereference(o).map(|(_, o)| o).unwrap_or(o))
}

fn pdf_get_dict<'a>(doc: &'a pdf_extract::Document, d: &'a lopdf::Dictionary, k: &[u8]) -> Option<&'a lopdf::Dictionary> {
    pdf_get(doc, d, k).and_then(|o| o.as_dict().ok())
}

/// A font dictionary's FMT bits by the rules above. A Type0 font keeps its
/// descriptor on its descendant CIDFont.
fn pdf_font_fmt(doc: &pdf_extract::Document, font: &lopdf::Dictionary) -> u8 {
    let base = pdf_get(doc, font, b"BaseFont").and_then(|o| o.as_name().ok()).unwrap_or(b"");
    let base = String::from_utf8_lossy(base);
    // Without a subset prefix: six capitals and '+'.
    let name = match base.split_once('+') {
        Some((p, rest)) if p.len() == 6 && p.bytes().all(|b| b.is_ascii_uppercase()) => rest,
        _ => &base,
    }
    .to_ascii_lowercase();
    let holder = if pdf_get(doc, font, b"Subtype").and_then(|o| o.as_name().ok()) == Some(b"Type0") {
        pdf_get(doc, font, b"DescendantFonts")
            .and_then(|o| o.as_array().ok())
            .and_then(|a| a.first())
            .map(|o| doc.dereference(o).map(|(_, o)| o).unwrap_or(o))
            .and_then(|o| o.as_dict().ok())
            .unwrap_or(font)
    } else {
        font
    };
    let desc = pdf_get_dict(doc, holder, b"FontDescriptor");
    let num = |k: &[u8]| desc.and_then(|d| pdf_get(doc, d, k)).and_then(pdf_num);
    let flags = num(b"Flags").map_or(0, |f| f as i64);
    let bold = ["bold", "black", "heavy", "semibold", "demi"].iter().any(|t| name.contains(t))
        || flags & PDF_FLAG_FORCE_BOLD != 0;
    let italic = name.contains("italic")
        || name.contains("oblique")
        || flags & PDF_FLAG_ITALIC != 0
        || num(b"ItalicAngle").is_some_and(|a| a != 0.0);
    (if bold { FMT_BOLD } else { 0 }) | (if italic { FMT_ITALIC } else { 0 })
}

/// The content walk, with a font cache for the whole document: a font is
/// read once per object, not at every Tf.
struct PdfStyleWalk<'a> {
    doc: &'a pdf_extract::Document,
    fonts: HashMap<lopdf::ObjectId, u8>,
}

impl<'a> PdfStyleWalk<'a> {
    fn new(doc: &'a pdf_extract::Document) -> Self {
        PdfStyleWalk { doc, fonts: HashMap::new() }
    }

    /// One style per string the crate will show on the page, in its order.
    /// Resources are inherited from the page tree as the crate inherits
    /// them; content the crate cannot decode gives no shows.
    fn page_shows(&mut self, page: lopdf::ObjectId) -> Vec<u8> {
        let doc = self.doc;
        let empty = lopdf::Dictionary::new();
        let mut res: Option<&lopdf::Dictionary> = None;
        let mut id = page;
        for _ in 0..PDF_WALK_DEPTH {
            let Some(d) = doc.get_object(id).ok().and_then(|o| o.as_dict().ok()) else { break };
            if let Some(r) = pdf_get_dict(doc, d, b"Resources") {
                res = Some(r);
                break;
            }
            match d.get(b"Parent").ok().and_then(|o| o.as_reference().ok()) {
                Some(p) => id = p,
                None => break,
            }
        }
        let mut out = Vec::new();
        if let Ok(content) = doc.get_page_content(page) {
            self.walk(&content, res.unwrap_or(&empty), &mut out, 0);
        }
        out
    }

    /// Mirrors pdf-extract 0.12.0 process_stream: Tf sets the font, q and Q
    /// save and restore it (and the render mode, Tr, which the crate does
    /// not track), Tj shows one string and TJ one per string element, and
    /// Do runs a form with a fresh state, in its own resources or else the
    /// caller's. The ' and " operators show nothing in the crate, so they
    /// count nothing here.
    fn walk(&mut self, content: &[u8], res: &lopdf::Dictionary, out: &mut Vec<u8>, depth: u32) {
        let doc = self.doc;
        let Ok(c) = lopdf::content::Content::decode(content) else { return };
        let mut st: (u8, i64) = (0, 0);
        let mut stack: Vec<(u8, i64)> = Vec::new();
        for op in &c.operations {
            match op.operator.as_str() {
                "q" => stack.push(st),
                "Q" => {
                    if let Some(s) = stack.pop() {
                        st = s;
                    }
                }
                "Tf" => {
                    let name = op.operands.first().and_then(|n| n.as_name().ok());
                    st.0 = name.map_or(0, |n| self.font_fmt(res, n));
                }
                "Tr" => st.1 = op.operands.first().and_then(pdf_num).map_or(0, |m| m as i64),
                "Tj" => out.push(Self::show_fmt(st)),
                "TJ" => {
                    if let Some(Ok(a)) = op.operands.first().map(|o| o.as_array()) {
                        for e in a {
                            if matches!(e, pdf_extract::Object::String(..)) {
                                out.push(Self::show_fmt(st));
                            }
                        }
                    }
                }
                "Do" if depth < PDF_WALK_DEPTH => {
                    let Some(name) = op.operands.first().and_then(|n| n.as_name().ok()) else { continue };
                    let form = pdf_get_dict(doc, res, b"XObject").and_then(|x| pdf_get(doc, x, name));
                    if let Some(pdf_extract::Object::Stream(s)) = form {
                        let sub = pdf_get_dict(doc, &s.dict, b"Resources").unwrap_or(res);
                        // The crate's get_contents (lib.rs:1255-1261).
                        let bytes = if s.filters().is_ok() {
                            s.decompressed_content().unwrap_or_else(|_| s.content.clone())
                        } else {
                            s.content.clone()
                        };
                        self.walk(&bytes, sub, out, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    fn show_fmt(st: (u8, i64)) -> u8 {
        if st.1 == 2 {
            st.0 | FMT_BOLD
        } else {
            st.0
        }
    }

    /// The bits of font `name` in `res`, cached by object.
    fn font_fmt(&mut self, res: &lopdf::Dictionary, name: &[u8]) -> u8 {
        let doc = self.doc;
        let Some(fonts) = pdf_get_dict(doc, res, b"Font") else { return 0 };
        let Ok(entry) = fonts.get(name) else { return 0 };
        if let Ok(id) = entry.as_reference() {
            if let Some(&f) = self.fonts.get(&id) {
                return f;
            }
            let f = doc.get_object(id).ok().and_then(|o| o.as_dict().ok()).map_or(0, |d| pdf_font_fmt(doc, d));
            self.fonts.insert(id, f);
            return f;
        }
        entry.as_dict().ok().map_or(0, |d| pdf_font_fmt(doc, d))
    }
}

/// One line of a .pdf read with its characters' style bits, marked: maximal
/// runs of one style get the docx reader's marks (mark_segments), and
/// whitespace takes a style only between two characters that share it, so
/// a space between two bold words stays inside the run and a space at a
/// style change goes outside the markers. None when nothing on the line is
/// styled, or when the writer's own parse of the marked line would not give
/// back its text with exactly these spans; the line then reads unmarked,
/// as the docx reader treats a paragraph (ruling 4: a literal '*' is not
/// escaped).
fn pdf_mark_line(chars: &[(char, u8)]) -> Option<String> {
    if !chars.iter().any(|&(c, f)| f != 0 && !c.is_whitespace()) {
        return None;
    }
    let mut segs: Vec<(String, u8)> = Vec::new();
    let mut prev: Option<u8> = None;
    for (i, &(c, f)) in chars.iter().enumerate() {
        let f = if c.is_whitespace() {
            let next = chars[i + 1..].iter().find(|(c, _)| !c.is_whitespace()).map(|&(_, f)| f);
            match (prev, next) {
                (Some(p), Some(n)) if p == n => p,
                _ => 0,
            }
        } else {
            prev = Some(f);
            f
        };
        push_seg(&mut segs, c.encode_utf8(&mut [0u8; 4]), f);
    }
    let marked = mark_segments(&segs);
    pdf_marks_parse_back(marked.trim(), &segs).then_some(marked)
}

/// markers_parse_back for one .pdf line, which may also be a list item a
/// writer put on the page ("- " or "1. " and the item's text): the item's
/// marker must then be plain text, and the rest must give back exactly the
/// intended spans.
fn pdf_marks_parse_back(line: &str, segs: &[(String, u8)]) -> bool {
    let blocks = markdown_blocks(line);
    let runs = match blocks.as_slice() {
        [Block::Paragraph(runs)] => runs,
        [Block::Item(item)] => &item.runs,
        _ => return false,
    };
    let mut got: Vec<(String, u8)> = Vec::new();
    for r in runs {
        if r.code {
            return false;
        }
        let f = (if r.bold { FMT_BOLD } else { 0 }) | (if r.italic { FMT_ITALIC } else { 0 });
        push_seg(&mut got, &r.text, f);
    }
    let mut want = intended_spans(segs);
    let got_len: usize = got.iter().map(|(s, _)| s.chars().count()).sum();
    let want_len: usize = want.iter().map(|(s, _)| s.chars().count()).sum();
    // A list item's marker is the text before its runs.
    let Some(mut cut) = want_len.checked_sub(got_len) else { return false };
    if cut > 0 && !matches!(blocks.as_slice(), [Block::Item(_)]) {
        return false;
    }
    while cut > 0 {
        let Some((s, f)) = want.first_mut() else { return false };
        if *f != 0 {
            return false;
        }
        let n = s.chars().count();
        if n <= cut {
            cut -= n;
            want.remove(0);
        } else {
            let at = s.char_indices().nth(cut).map_or(s.len(), |(i, _)| i);
            s.drain(..at);
            cut = 0;
        }
    }
    got == want
}

/// pdf-split-p1: the most CID widths the range rewrite below may spell out
/// per document. A range costs one PDF number per CID it covers, so this
/// caps the added memory at a few MiB on a 32-bit build; a range past it
/// is left as a range, which is how every range read before the rewrite.
const PDF_CID_WIDTH_BUDGET: u64 = 65_536;

/// pdf-split-p1: rewrite each CIDFont's W ranges into the array form.
///
/// A CIDFont's W array gives widths two ways: `c [w1 w2 ...]` (one width
/// per CID from c) and `c_first c_last w` (one width for the whole range).
/// pdf-extract 0.12.0 reads the second form wrongly (lib.rs:1026-1031: it
/// takes both c_last and w from c_first's slot and stops short of c_last),
/// so no range CID gets a width and each falls back to DW. Measured on
/// Edge's print of a Calibri page: DW 0 with most letters in ranges, so
/// those glyphs were 0 wide and every next glyph looked like the start of
/// a new word: "plain" read as "p l ai n". Edge's Times print has DW 500,
/// near the true widths, and read clean. Spelling each range out as
/// `c_first [w w ... w]` gives pdf-extract the widths the font declares;
/// its space rule is untouched. The walk steps through W exactly as
/// pdf-extract does (an array after a number is the array form, else three
/// entries are a range), and anything it cannot read as numbers is left as it was.
/// Covers CIDFont dictionaries stored as their own objects, with W direct
/// or by reference, which is how producers write them.
fn pdf_cid_width_ranges(doc: &mut pdf_extract::Document) {
    use pdf_extract::Object;
    let mut direct = Vec::new();
    let mut by_ref = Vec::new();
    for (id, obj) in &doc.objects {
        let Object::Dictionary(d) = obj else { continue };
        let cid_font = matches!(d.get(b"Subtype"), Ok(Object::Name(n))
            if n.as_slice() == b"CIDFontType0" || n.as_slice() == b"CIDFontType2");
        match d.get(b"W") {
            Ok(Object::Array(_)) if cid_font => direct.push(*id),
            Ok(Object::Reference(r)) if cid_font => by_ref.push(*r),
            _ => {}
        }
    }
    let mut budget = PDF_CID_WIDTH_BUDGET;
    for id in direct {
        if let Some(Object::Dictionary(d)) = doc.objects.get_mut(&id) {
            if let Ok(Object::Array(w)) = d.get_mut(b"W") {
                pdf_spell_out_ranges(w, &mut budget);
            }
        }
    }
    for id in by_ref {
        if let Some(Object::Array(w)) = doc.objects.get_mut(&id) {
            pdf_spell_out_ranges(w, &mut budget);
        }
    }
}

/// One W array, rewritten in place; see pdf_cid_width_ranges.
fn pdf_spell_out_ranges(w: &mut Vec<pdf_extract::Object>, budget: &mut u64) {
    use pdf_extract::Object;
    let old = std::mem::take(w);
    let mut i = 0;
    while i < old.len() {
        if i + 1 < old.len() && matches!(old[i + 1], Object::Array(_)) {
            w.extend_from_slice(&old[i..i + 2]);
            i += 2;
            continue;
        }
        if i + 2 >= old.len() {
            w.extend_from_slice(&old[i..]);
            break;
        }
        let span = match (&old[i], &old[i + 1], &old[i + 2]) {
            (Object::Integer(a), Object::Integer(b), Object::Integer(_) | Object::Real(_)) if 0 <= *a && a <= b => {
                Some((*b as i128 - *a as i128 + 1) as u64)
            }
            _ => None,
        };
        match span {
            Some(n) if n <= *budget => {
                *budget -= n;
                w.push(old[i].clone());
                w.push(Object::Array(vec![old[i + 2].clone(); n as usize]));
            }
            _ => w.extend_from_slice(&old[i..i + 3]),
        }
        i += 3;
    }
}

/// Encryption is the one PDF failure worth naming precisely, because the
/// user can do something about it and no amount of retrying helps.
fn pdf_open_error(msg: &str) -> ToolError {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("encrypt") || lower.contains("password") {
        return ToolError::failed(
            "This PDF is encrypted; temur cannot open it. Ask the user for an \
             unencrypted copy or for the text.",
        );
    }
    ToolError::failed(
        "temur could not read this PDF: it is malformed or not a PDF. Ask the user \
         for the text.",
    )
}

// -------------------------------------------------------- spreadsheets

/// One block per sheet, rows as CSV lines.
///
/// CACHED VALUES ONLY, never formulas: calamine yields what the writing
/// application last computed, which is the number a person would see. temur
/// evaluates nothing, so a workbook whose cached values are stale shows the
/// stale value rather than a guess.
///
/// Both pre-checks below run BEFORE calamine is handed the path, because
/// both bound allocations calamine makes while opening a workbook or laying
/// a sheet out. An allocation failure aborts rather than unwinding, so there
/// is no catching it afterwards and no partial answer to give.
fn spreadsheet(
    path: &Path,
    skip_lines: u64,
    want_lines: u64,
) -> Result<(String, bool), ToolError> {
    use calamine::{open_workbook_auto, Sheets};
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "xlsx" | "xlsm" => workbook_parts_within_cap(path)?,
        "ods" => ods_span_within_cap(path)?,
        // xls is not a zip and has no streaming reader (see below): v050
        // refuses it by size before it is opened, and v0.45.4 measures its
        // layout before it is opened.
        "xls" => {
            let len = std::fs::metadata(path).map_err(|e| ToolError::failed(e.to_string()))?.len();
            if len > XLS_MAX_BYTES {
                return Err(ToolError::failed(format!(
                    "This .xls file is {len} bytes, over the {} MiB limit for .xls workbooks temur reads; ask the user to save it as .xlsx, or extract the part you need with bash.",
                    XLS_MAX_BYTES / (1024 * 1024)
                )));
            }
            xls_layout_within_cap(path)?;
        }
        _ => {}
    }
    if ext == "xls" {
        let (text, complete) = xls_sheets(path, want_lines)?;
        if text.is_empty() {
            return Err(ToolError::failed(
                "This workbook has no sheets temur can read.",
            ));
        }
        return Ok((text, complete));
    }
    let mut wb = open_workbook_auto(path).map_err(|e| spreadsheet_error(&e.to_string()))?;
    // `open_workbook_auto` picks the arm from the extension for every
    // extension `is_document` admits, and only sniffs when it recognises
    // none of them, which `is_document` makes unreachable. So the arm is
    // known from the file name. xlsb is deliberately absent from
    // `is_document` and therefore unreachable here; it has a cells reader
    // too, if it is ever admitted.
    let (text, complete) = if let Sheets::Xlsx(x) = &mut wb {
        stream_sheets(x, skip_lines, want_lines)?
    } else {
        // Xls and Ods have no streaming reader in calamine 0.36, so they are
        // still laid out whole and then rendered up to the window. Both are
        // bounded by a pre-scan above. An .xls span is set by its cell
        // positions, up to 65,536 x 65,536 a sheet, and its DIMENSIONS
        // reserve by a u32 row count, up to 2^32 - 1 rows; v0.45.4 measures
        // both before the open (xls_prescan), where v050 bounded only the
        // size.
        // An .xls reaches dense_sheets through xls_sheets, above.
        dense_sheets(&mut wb, want_lines)?
    };
    if text.is_empty() {
        return Err(ToolError::failed(
            "This workbook has no sheets temur can read.",
        ));
    }
    Ok((text, complete))
}

/// The xlsx family, streamed one cell at a time so no dense grid is ever
/// laid out. This is the whole of the abort fix: `worksheet_range` would ask
/// for the span between the extreme cells, and the stream asks for nothing
/// beyond the cells that exist inside the caller's window.
fn stream_sheets<RS: std::io::Read + std::io::Seek>(
    x: &mut calamine::Xlsx<RS>,
    skip_lines: u64,
    want_lines: u64,
) -> Result<(String, bool), ToolError> {
    // DataType is what carries is_empty on a streamed cell's value.
    use calamine::{Data, DataType, Reader};
    let mut out = String::new();
    let mut produced: u64 = 0;
    let mut complete = true;
    for name in x.sheet_names().to_vec() {
        if produced > want_lines {
            complete = false;
            break;
        }
        let mut reader = match x.worksheet_cells_reader(&name) {
            Ok(r) => r,
            Err(e) => return Err(spreadsheet_error(&e.to_string())),
        };
        out.push_str(&format!("== Sheet: {name} ==\n"));
        produced += 1;
        // This sheet's rows, relative to its first row holding anything:
        // rows below `lo` are counted for line numbering and dropped, and
        // the stream stops one row past `hi`.
        let lo = skip_lines.saturating_sub(produced);
        let hi = want_lines.saturating_sub(produced);
        let mut cells: Vec<(u32, u32, Data)> = Vec::new();
        let mut origin: Option<u32> = None;
        let mut min_col = u32::MAX;
        let mut last_rel: u64 = 0;
        let mut stopped = false;
        loop {
            let cell = match reader.next_cell() {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(e) => return Err(spreadsheet_error(&e.to_string())),
            };
            // The reader yields empty cells too; skip them exactly as
            // calamine's own `worksheet_range_ref` does.
            if cell.get_value().is_empty() {
                continue;
            }
            let (row, col) = cell.get_position();
            // The stream is row ordered, which every writer produces, so the
            // first cell fixes the origin. A file that broke that would
            // saturate here and render a truncated read, never an abort.
            let first = *origin.get_or_insert(row);
            let rel = u64::from(row.saturating_sub(first));
            if rel > hi {
                stopped = true;
                break;
            }
            if col < min_col {
                min_col = col;
            }
            if rel > last_rel {
                last_rel = rel;
            }
            if rel >= lo {
                if cells.len() as u64 >= MAX_SHEET_CELLS {
                    stopped = true;
                    break;
                }
                cells.push((row, col, Data::from(cell.get_value().clone())));
            }
        }
        if stopped {
            complete = false;
            // The dense path renders the empty rows between the last cell it
            // kept and the next one, so the window's worth of them is
            // rendered here too. Two reasons, and the second is the load
            // bearing one: it keeps row alignment with the path this
            // replaces, and it keeps the invariant read.rs is built on, that
            // a source which stopped early produced MORE lines than the
            // window can show. Without it a sheet holding three rows and one
            // stray cell a million rows down reports "End of file", which is
            // the one thing this must never say while text remains. Capped so
            // that synthesising lines cannot itself become the unbounded
            // thing: a window a million lines wide is not a real request, and
            // read's own 28 KB cap answers one long before this does.
            last_rel = last_rel.max(hi.min(MAX_SHEET_CELLS));
        }
        if let Some(first) = origin {
            cells.sort_unstable_by_key(|&(r, c, _)| (r, c));
            let mut i = 0usize;
            for rel in 0..=last_rel {
                let row = first + rel as u32;
                while i < cells.len() && cells[i].0 < row {
                    i += 1;
                }
                let mut fields: Vec<String> = Vec::new();
                while i < cells.len() && cells[i].0 == row {
                    let at = (cells[i].1 - min_col) as usize;
                    if fields.len() <= at {
                        fields.resize(at + 1, String::new());
                    }
                    fields[at] = cell_text(&cells[i].2);
                    i += 1;
                }
                // Trailing empties are formatting, not data.
                while fields.last().map(|c| c.is_empty()).unwrap_or(false) {
                    fields.pop();
                }
                out.push_str(&csv_row(&fields));
                out.push('\n');
            }
            produced += last_rel + 1;
        }
    }
    Ok((out, complete))
}

/// v047: what kind of value a cell of the edit view holds, as far as an
/// in-place edit cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewKind {
    Plain,
    Bool,
    Date,
}

/// v047: one sheet of an .xlsx as read renders it, with where each field
/// sits. `rows[r][j]` is the cell at 0-based row `origin + r`, column
/// `min_col + j`, as calamine numbers them; trailing empty fields are
/// dropped, exactly as [`stream_sheets`] drops them.
pub(crate) struct ViewSheet {
    pub name: String,
    pub origin: u32,
    pub min_col: u32,
    pub rows: Vec<Vec<(String, ViewKind)>>,
}

/// v048: the most memory an in-place edit's view may need, as counted by
/// [`EditBudget`] (u64). Replaces v047's count of rendered text, which it
/// covers: every item below is counted at no less than what it renders.
pub(crate) const MAX_EDIT_VIEW_MEMORY: u64 = 64 * 1024 * 1024;

/// v048: fixed costs, the i686 sizes (measured: a collected
/// `(u32, u32, calamine::Data)` is 24 bytes, a `Vec` or `String` header 12,
/// a `(String, ViewKind)` field 16), so a workbook is accepted or refused
/// the same on every target. x86_64 really uses up to twice as much, in a
/// 64-bit address space.
pub(crate) const COST_CELL: u64 = 24;
pub(crate) const COST_HEADER: u64 = 12;
pub(crate) const COST_SLOT: u64 = 16;
/// A heap allocation's overhead, a conservative stand-in for the
/// allocator's own.
pub(crate) const COST_ALLOC: u64 = 16;
/// The longest text [`cell_text`] prints for a cell that holds no string:
/// an f64 by Display is at most 326 bytes (the smallest subnormal), an i64
/// 20, a date, bool or error a few dozen.
const MAX_SCALAR_TEXT: u64 = 400;

/// v048: a running count of an in-place edit's memory against
/// [`MAX_EDIT_VIEW_MEMORY`]. Every `take` is called BEFORE the allocation
/// it pays for, so an over-limit workbook is refused before it allocates.
pub(crate) struct EditBudget {
    used: u64,
    limit: u64,
}

impl EditBudget {
    pub(crate) fn new() -> Self {
        Self::with_limit(MAX_EDIT_VIEW_MEMORY)
    }

    pub(crate) fn with_limit(limit: u64) -> Self {
        EditBudget { used: 0, limit }
    }

    /// True when `cost` more would still be within the limit; takes nothing.
    pub(crate) fn room(&self, cost: u64) -> bool {
        self.used.saturating_add(cost) <= self.limit
    }

    /// Adds `cost`; false once the total is over the limit.
    pub(crate) fn take(&mut self, cost: u64) -> bool {
        self.used = self.used.saturating_add(cost);
        self.used <= self.limit
    }
}

/// v048: the reason an over-limit view is refused with.
pub(crate) fn over_edit_memory() -> ToolError {
    ToolError::failed(format!(
        "it is over the {} MiB memory limit for an in-place edit",
        MAX_EDIT_VIEW_MEMORY / (1024 * 1024)
    ))
}

/// v048: the heap bytes a streamed cell's value holds as a string (0 for
/// the others), known before the value is cloned.
fn ref_heap_len(v: &calamine::DataRef<'_>) -> u64 {
    use calamine::DataRef;
    match v {
        DataRef::String(s) | DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => s.len() as u64,
        DataRef::SharedString(s) => s.len() as u64,
        _ => 0,
    }
}

/// v048: the same for a collected value, known before [`cell_text`] copies
/// it.
fn data_heap_len(v: &calamine::Data) -> u64 {
    use calamine::Data;
    match v {
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.len() as u64,
        _ => 0,
    }
}

/// v047: the whole of an .xlsx as read shows it, kept as cells so an edit
/// of that text can be mapped back to cell references.
///
/// The rules are [`stream_sheets`]' own, copied rather than shared so that
/// read's path is not touched: a sheet's origin is its first non-empty
/// cell's row, fields sit at `col - min_col`, empty rows between cells are
/// kept, trailing empty fields are dropped, and the text of a cell is
/// [`cell_text`]'s. [`render_view`] turns the result back into read's
/// text, and a test holds the two byte-equal. Unlike read there is no
/// window: the whole workbook is laid out, bounded by read's input and
/// part caps, [`MAX_SHEET_CELLS`] per sheet and the memory count of
/// [`EditBudget`]: each collected cell, each row, each field slot (the
/// empty ones between cells too) and each field's text, counted
/// cumulatively and before it is allocated.
pub(crate) fn xlsx_edit_view(path: &Path) -> Result<Vec<ViewSheet>, ToolError> {
    use calamine::{open_workbook_auto, Data, DataType, Reader, Sheets};
    let meta = std::fs::metadata(path).map_err(|e| ToolError::failed(e.to_string()))?;
    if meta.len() > MAX_INPUT_BYTES {
        return Err(ToolError::failed(format!(
            "it is over the {} MiB limit for documents temur reads",
            MAX_INPUT_BYTES / (1024 * 1024)
        )));
    }
    workbook_parts_within_cap(path)?;
    let mut wb = open_workbook_auto(path).map_err(|e| spreadsheet_error(&e.to_string()))?;
    let Sheets::Xlsx(x) = &mut wb else {
        return Err(ToolError::failed("it is not an .xlsx workbook"));
    };
    let mut sheets = Vec::new();
    let mut budget = EditBudget::new();
    for name in x.sheet_names().to_vec() {
        if !budget.take(name.len() as u64 + 16) {
            return Err(over_edit_memory());
        }
        let mut reader = x
            .worksheet_cells_reader(&name)
            .map_err(|e| spreadsheet_error(&e.to_string()))?;
        let mut cells: Vec<(u32, u32, Data)> = Vec::new();
        let mut origin: Option<u32> = None;
        let mut min_col = u32::MAX;
        let mut last_rel: u64 = 0;
        loop {
            let cell = match reader.next_cell() {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(e) => return Err(spreadsheet_error(&e.to_string())),
            };
            if cell.get_value().is_empty() {
                continue;
            }
            let (row, col) = cell.get_position();
            let first = *origin.get_or_insert(row);
            let rel = u64::from(row.saturating_sub(first));
            if cells.len() as u64 >= MAX_SHEET_CELLS {
                return Err(ToolError::failed(format!(
                    "sheet {name} has more than {MAX_SHEET_CELLS} cells"
                )));
            }
            // Before the clone: a shared string is copied out per cell.
            let heap = ref_heap_len(cell.get_value());
            let cost = COST_CELL + if heap > 0 { heap + COST_ALLOC } else { 0 };
            if !budget.take(cost) {
                return Err(over_edit_memory());
            }
            min_col = min_col.min(col);
            last_rel = last_rel.max(rel);
            cells.push((row, col, Data::from(cell.get_value().clone())));
        }
        drop(reader);
        let mut rows = Vec::new();
        if let Some(first) = origin {
            cells.sort_unstable_by_key(|&(r, c, _)| (r, c));
            let mut i = 0usize;
            for rel in 0..=last_rel {
                let row = first + rel as u32;
                while i < cells.len() && cells[i].0 < row {
                    i += 1;
                }
                // Before the row is pushed.
                if !budget.take(COST_HEADER) {
                    return Err(over_edit_memory());
                }
                let mut fields: Vec<(String, ViewKind)> = Vec::new();
                while i < cells.len() && cells[i].0 == row {
                    let at = u64::from(cells[i].1 - min_col);
                    let have = fields.len() as u64;
                    if have <= at {
                        // Before the resize: every slot it adds, gaps too.
                        let first = if have == 0 { COST_ALLOC } else { 0 };
                        if !budget.take((at + 1 - have) * COST_SLOT + first) {
                            return Err(over_edit_memory());
                        }
                        fields.resize(at as usize + 1, (String::new(), ViewKind::Plain));
                    }
                    let at = at as usize;
                    let kind = match &cells[i].2 {
                        Data::Bool(_) => ViewKind::Bool,
                        Data::DateTime(_) | Data::DateTimeIso(_) | Data::DurationIso(_) => {
                            ViewKind::Date
                        }
                        _ => ViewKind::Plain,
                    };
                    // Before cell_text: a string is counted at its length;
                    // any other value needs room for the longest text it
                    // can print, and is counted at its real length after.
                    let heap = data_heap_len(&cells[i].2);
                    if heap > 0 && !budget.take(heap + COST_ALLOC) {
                        return Err(over_edit_memory());
                    }
                    if heap == 0 && !budget.room(MAX_SCALAR_TEXT + COST_ALLOC) {
                        return Err(over_edit_memory());
                    }
                    let text = cell_text(&cells[i].2);
                    if heap == 0 && !text.is_empty() && !budget.take(text.len() as u64 + COST_ALLOC) {
                        return Err(over_edit_memory());
                    }
                    fields[at] = (text, kind);
                    i += 1;
                }
                while fields.last().map(|c| c.0.is_empty()).unwrap_or(false) {
                    fields.pop();
                }
                rows.push(fields);
            }
        }
        sheets.push(ViewSheet {
            name,
            origin: origin.unwrap_or(0),
            min_col: if min_col == u32::MAX { 0 } else { min_col },
            rows,
        });
    }
    if sheets.is_empty() {
        return Err(ToolError::failed("it has no sheets temur can read"));
    }
    Ok(sheets)
}

/// v047: the edit view as read's text, byte for byte.
pub(crate) fn render_view(sheets: &[ViewSheet]) -> String {
    let mut out = String::new();
    for s in sheets {
        out.push_str(&format!("== Sheet: {} ==\n", s.name));
        for row in &s.rows {
            let texts: Vec<String> = row.iter().map(|(t, _)| t.clone()).collect();
            out.push_str(&csv_row(&texts));
            out.push('\n');
        }
    }
    out
}

/// v047: how read prints a number cell, so an edit can tell "4200" (a
/// number that prints back as typed) from "007" or "1e3" (text).
pub(crate) fn number_text(f: f64) -> String {
    cell_text(&calamine::Data::Float(f))
}

/// The arms with no streaming reader: laid out by calamine, then rendered up
/// to the window so a million-row sheet does not build a megabyte of text
/// for a 28 KB answer.
fn dense_sheets<RS: std::io::Read + std::io::Seek>(
    wb: &mut calamine::Sheets<RS>,
    want_lines: u64,
) -> Result<(String, bool), ToolError> {
    use calamine::Reader;
    let mut out = String::new();
    let mut produced: u64 = 0;
    let mut complete = true;
    'sheets: for name in wb.sheet_names().to_vec() {
        if produced > want_lines {
            complete = false;
            break;
        }
        let range = match wb.worksheet_range(&name) {
            Ok(r) => r,
            Err(e) => return Err(spreadsheet_error(&e.to_string())),
        };
        out.push_str(&format!("== Sheet: {name} ==\n"));
        produced += 1;
        for row in range.rows() {
            if produced > want_lines {
                complete = false;
                break 'sheets;
            }
            let mut cells: Vec<String> = row.iter().map(cell_text).collect();
            // Trailing empties are formatting, not data.
            while cells.last().map(|c| c.is_empty()).unwrap_or(false) {
                cells.pop();
            }
            out.push_str(&csv_row(&cells));
            out.push('\n');
            produced += 1;
        }
    }
    Ok((out, complete))
}

/// v0.45.4: an .xls opened and rendered under `catch_unwind`, as the PDF
/// path is (see `pdf`). calamine panics, rather than erroring, on some short
/// records the pre-scan has no reason to walk (a CodePage record under two
/// bytes, a MergeCells record shorter than its count). A caught panic is the
/// malformed sentence, and its payload is never shown.
///
/// This does NOT catch an allocation failure: that aborts the process
/// rather than unwinding, which is why the layout is measured before the
/// open by `xls_layout_within_cap` and not left to this.
fn xls_sheets(path: &Path, want_lines: u64) -> Result<(String, bool), ToolError> {
    use calamine::open_workbook_auto;
    let caught = quietly(|| {
        let mut wb = open_workbook_auto(path).map_err(|e| spreadsheet_error(&e.to_string()))?;
        dense_sheets(&mut wb, want_lines)
    });
    match caught {
        Ok(result) => result,
        Err(_) => Err(spreadsheet_error("")),
    }
}

/// v0.45.4: the .xls layout against MAX_XLS_LAYOUT_CELLS, and v0.45.5 its
/// text against MAX_XLS_TEXT_BYTES, before calamine is
/// handed the path (see xls_prescan for what is measured and why). The
/// file's bytes are read into a Vec local to this function, so they are
/// dropped when it returns, before `open_workbook_auto` runs.
fn xls_layout_within_cap(path: &Path) -> Result<(), ToolError> {
    use xls_prescan::Scan;
    let bytes = std::fs::read(path).map_err(|e| ToolError::failed(e.to_string()))?;
    match xls_prescan::scan(&bytes, MAX_XLS_LAYOUT_CELLS, MAX_XLS_TEXT_BYTES) {
        // calamine refuses an encrypted workbook itself, before laying out
        // any sheet, with the password error spreadsheet_error names.
        Scan::Fits | Scan::Encrypted => Ok(()),
        Scan::TooLarge(n) => Err(ToolError::failed(format!(
            "This .xls workbook would lay out {n} cells, over the {MAX_XLS_LAYOUT_CELLS} cell limit for .xls workbooks temur reads; ask the user to save it as .xlsx, or extract the part you need with bash."
        ))),
        Scan::TooSlow => Err(ToolError::failed(
            "This .xls workbook is built in a way that would take too long to open; ask the user to save it as .xlsx, or extract the part you need with bash.",
        )),
        Scan::TooMuchText(n) => Err(ToolError::failed(format!(
            "This .xls workbook could take {n} bytes of memory to open, over the {MAX_XLS_TEXT_BYTES} byte limit for .xls workbooks temur reads; ask the user to save it as .xlsx, or extract the part you need with bash."
        ))),
        Scan::Malformed => Err(spreadsheet_error("")),
    }
}

/// v0.45.5: the pre-scan's text figure for .xls bytes, uncapped, so tests
/// can hold it against what calamine builds. Not part of the tool surface.
#[doc(hidden)]
pub fn xls_text_figure(bytes: &[u8]) -> Option<u64> {
    xls_prescan::text_figure(bytes, MAX_XLS_LAYOUT_CELLS)
}

/// v0.45.5: the pre-scan's work figures for .xls bytes, uncapped:
/// `[sst_moves, formula_moves]`. Not part of the tool surface.
#[doc(hidden)]
pub fn xls_work_figures(bytes: &[u8]) -> Option<[u64; 2]> {
    xls_prescan::work_figures(bytes, MAX_XLS_LAYOUT_CELLS)
}

/// The parts a workbook read will inflate, against the decompression cap.
///
/// `MAX_UNZIPPED_BYTES` has been enforced on the docx path since T54 and
/// never on this one. Only the parts a read touches are counted, for the
/// reason the docx path gives: a workbook may carry megabytes of media that
/// nothing here opens, and refusing it for that would be a false refusal.
fn workbook_parts_within_cap(path: &Path) -> Result<(), ToolError> {
    let file = std::fs::File::open(path).map_err(|e| ToolError::failed(e.to_string()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|_| spreadsheet_error("malformed or not a spreadsheet"))?;
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        // Raw: the declared size is read from the entry's header and nothing
        // is inflated to get it.
        let zf = archive
            .by_index_raw(i)
            .map_err(|_| spreadsheet_error("malformed or not a spreadsheet"))?;
        let name = zf.name();
        let needed = name == "xl/workbook.xml"
            || name == "xl/sharedStrings.xml"
            || name == "xl/styles.xml"
            || name.starts_with("xl/worksheets/");
        if needed {
            total = total.saturating_add(zf.size());
        }
    }
    if total > MAX_UNZIPPED_BYTES {
        return Err(ToolError::failed(format!(
            "This workbook expands to more than {} MiB; temur will not unpack it.",
            MAX_UNZIPPED_BYTES / (1024 * 1024)
        )));
    }
    Ok(())
}

/// `content.xml`, with the decompression cap applied, in the workbook voice.
///
/// The docx path's `zip_entry_to_string` does the same job and says "Word
/// document" in its refusals, which is the wrong noun here.
fn ods_content_xml(path: &Path) -> Result<String, ToolError> {
    let file = std::fs::File::open(path).map_err(|e| ToolError::failed(e.to_string()))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| spreadsheet_error("malformed"))?;
    let zf = archive
        .by_name("content.xml")
        .map_err(|_| spreadsheet_error("malformed"))?;
    if zf.size() > MAX_UNZIPPED_BYTES {
        return Err(ToolError::failed(format!(
            "This workbook expands to more than {} MiB; temur will not unpack it.",
            MAX_UNZIPPED_BYTES / (1024 * 1024)
        )));
    }
    let mut buf = Vec::new();
    zf.take(MAX_UNZIPPED_BYTES)
        .read_to_end(&mut buf)
        .map_err(|_| spreadsheet_error("malformed"))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// The cells calamine will lay out for one ODS sheet, measured BEFORE
/// calamine is handed the path.
///
/// This is the one arm where the check has to come first. An ODS is
/// materialised inside `open_workbook_auto`, so a check placed after the open
/// never runs: an 822-byte file was watched reaching a 2.39 GB allocation
/// during the open and aborting there.
///
/// What is measured is the CONTENT span, mirroring calamine's own `get_range`
/// (ods.rs 461-572): it trims to the smallest area holding non-empty cells,
/// dropping leading and trailing empty rows and outer empty columns, and
/// expands only the empty rows and columns BETWEEN non-empty cells. That
/// expansion is the allocation.
///
/// The DECLARED span would be the wrong measure and would refuse almost every
/// real file: LibreOffice ends every sheet with a trailing
/// `table:number-rows-repeated="1048575"` block, so summing declared repeats
/// reads a three-row spreadsheet as 1,048,576 by 16,384.
///
/// The residual this leaves: a sheet with two genuinely far-apart cells is
/// refused here, where the xlsx arm now reads it. Closing that needs an ODS
/// parser of our own, which is queued rather than built.
///
/// A second, smaller residual, on the column origin. This scan and calamine
/// agree on the SPAN: both measure a sheet as its first populated row to its
/// last by its leftmost populated column to its rightmost, and calamine pads
/// an empty row to that same width (`&empty_cells[col_min..]`, ods.rs 535), so
/// the figure checked here is the one calamine builds. What is NOT counted is
/// calamine's transient `empty_cells` buffer, which it allocates at
/// `col_max + 1` cells, measured from column ZERO rather than from the
/// leftmost populated column, so a sheet whose content sits far to the right
/// costs a little more during the open than its span implies. Bounded by
/// calamine's own MAX_COLUMNS of 16,384 at 32 bytes a cell, that is 512 KiB
/// per sheet, which is why it is named here and deliberately left out of the
/// cap rather than folded into it.
fn ods_span_within_cap(path: &Path) -> Result<(), ToolError> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    // calamine's own ODS ceilings (ods.rs 32, 35), mirrored so the two agree
    // on where an index stops growing.
    const MAX_ROWS: u64 = 1_048_576;
    const MAX_COLS: u64 = 16_384;
    // Names are matched with their prefixes, exactly as calamine matches
    // them: a file using different prefixes is one calamine cannot read
    // either, and agreeing with calamine is the whole point of this scan.
    const VALUE_ATTRS: [&[u8]; 7] = [
        b"office:value",
        b"office:string-value",
        b"office:date-value",
        b"office:time-value",
        b"office:boolean-value",
        b"office:value-type",
        b"table:formula",
    ];

    let xml = ods_content_xml(path)?;
    let mut reader = Reader::from_str(&xml);

    // Per sheet.
    let mut total_rows: u64 = 0;
    let mut first_row: Option<u64> = None;
    let mut last_row: u64 = 0;
    let mut min_col = u64::MAX;
    let mut max_col: u64 = 0;
    // Per row.
    let mut row_start: u64 = 0;
    let mut row_reps: u64 = 1;
    let mut width: u64 = 0;
    let mut pending_empty: u64 = 0;
    let mut row_first: Option<u64> = None;
    let mut row_last: u64 = 0;

    let check = |first_row: Option<u64>, last_row: u64, min_col: u64, max_col: u64| {
        let Some(first) = first_row else {
            return Ok(());
        };
        if min_col == u64::MAX {
            return Ok(());
        }
        let rows = last_row - first + 1;
        let cols = max_col - min_col + 1;
        if rows.saturating_mul(cols) > MAX_ODS_SPAN_CELLS {
            return Err(ToolError::failed(format!(
                "One sheet in this workbook spans {rows} rows by {cols} columns, more \
                 than temur will lay out; ask the user for the sheet or the range you need."
            )));
        }
        Ok(())
    };

    loop {
        let event = reader.read_event();
        let (start, e) = match &event {
            Err(_) => return Err(spreadsheet_error("malformed")),
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => (true, e),
            Ok(Event::Empty(e)) => (false, e),
            Ok(Event::End(e)) => {
                let name: &[u8] = e.name().into_inner();
                if name == b"table:table-row" {
                    if row_first.is_some() {
                        if first_row.is_none() {
                            first_row = Some(row_start);
                        }
                        last_row = row_start + row_reps.saturating_sub(1);
                        min_col = min_col.min(row_first.unwrap_or(0));
                        max_col = max_col.max(row_last);
                    }
                    row_first = None;
                } else if name == b"table:table" {
                    check(first_row, last_row, min_col, max_col)?;
                    total_rows = 0;
                    first_row = None;
                    last_row = 0;
                    min_col = u64::MAX;
                    max_col = 0;
                }
                continue;
            }
            Ok(_) => continue,
        };
        let name: &[u8] = e.name().into_inner();
        let attr = |key: &[u8]| -> Option<u64> {
            e.attributes()
                .flatten()
                .find(|a| a.key.into_inner() == key)
                .and_then(|a| String::from_utf8_lossy(&a.value).parse::<u64>().ok())
        };
        if name == b"table:table-row" {
            row_reps = attr(b"table:number-rows-repeated").unwrap_or(1).max(1);
            // Capped the way calamine caps it, so neither side counts rows
            // the other does not.
            row_reps = row_reps.min(MAX_ROWS.saturating_sub(total_rows));
            row_start = total_rows;
            total_rows += row_reps;
            width = 0;
            pending_empty = 0;
            row_first = None;
            row_last = 0;
            // A self-closing row holds nothing, so there is no End event to
            // wait for and nothing to record.
            let _ = start;
        } else if name == b"table:table-cell" || name == b"table:covered-table-cell" {
            let reps = attr(b"table:number-columns-repeated").unwrap_or(1).max(1);
            // Empty cells are deferred and only laid out when a later
            // non-empty cell in the same row forces them, which is why a
            // trailing run of them costs nothing (ods.rs, read_row).
            let flushed = pending_empty.min(MAX_COLS.saturating_sub(width));
            width += flushed;
            pending_empty = 0;
            let capped = reps.min(MAX_COLS.saturating_sub(width));
            let has_value = e
                .attributes()
                .flatten()
                .any(|a| VALUE_ATTRS.contains(&a.key.into_inner()));
            if capped == 0 {
                continue;
            }
            if has_value {
                if row_first.is_none() {
                    row_first = Some(width);
                }
                row_last = width + capped - 1;
                width += capped;
            } else {
                pending_empty = capped;
            }
        }
    }
    // A file whose last table is not closed still gets measured.
    check(first_row, last_row, min_col, max_col)?;
    Ok(())
}

fn cell_text(c: &calamine::Data) -> String {
    use calamine::Data;
    match c {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        // Whole numbers render as integers: a spreadsheet showing 42 should
        // not read back as 42.0 and invite the model to "fix" it.
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", *f as i64)
            } else {
                format!("{f}")
            }
        }
        Data::Int(i) => format!("{i}"),
        Data::Bool(b) => format!("{b}"),
        Data::Error(e) => format!("#ERR:{e:?}"),
        Data::DateTime(d) => format!("{d}"),
        Data::DateTimeIso(s) => s.clone(),
        Data::DurationIso(s) => s.clone(),
    }
}

/// RFC-4180-ish quoting, so a cell containing a comma survives the round
/// trip through P2's CSV writer.
fn csv_row(cells: &[String]) -> String {
    cells
        .iter()
        .map(|c| {
            if c.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", c.replace('"', "\"\""))
            } else {
                c.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn spreadsheet_error(msg: &str) -> ToolError {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("password") || lower.contains("encrypt") {
        return ToolError::failed(
            "This workbook is password protected; temur cannot open it. Ask the user \
             for an unprotected copy.",
        );
    }
    ToolError::failed(
        "temur could not read this workbook: it is malformed or not a spreadsheet.",
    )
}

// ---------------------------------------------------------------- docx

/// docx text by hand: paragraphs as lines, table rows as tab-separated
/// cells. No docx crate; word/document.xml is a small enough grammar that
/// one would be more dependency than parser.
fn docx(path: &Path) -> Result<String, ToolError> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let xml = zip_entry_to_string(path, "word/document.xml")?;
    // docx-headings-p1: styles.xml is optional to the read; without it the
    // built-in style ids still mark headings (heading_level).
    let styles_xml = zip_entry_to_string(path, "word/styles.xml").ok();
    let styles = styles_xml.as_deref().and_then(heading_styles);
    // docx-lists-p1: a paragraph style can carry the list numbering (Word's
    // "List Bullet" and "List Number" do), and numbering.xml says what kind
    // of marker each list level has. Both are optional: without them a
    // numbered paragraph still reads as a bullet item, and the read never
    // fails because of numbering.
    let style_nums = styles_xml.as_deref().and_then(style_numbering).unwrap_or_default();
    let numbering = zip_entry_to_string(path, "word/numbering.xml")
        .ok()
        .and_then(|s| parse_numbering(&s));
    let mut lists = ListState::default();
    // docx-format-p1: character styles that make a run bold or italic
    // (Word's "Strong" and "Emphasis"). Optional like the rest of styles.xml.
    let char_fmt = styles_xml.as_deref().map(char_formats).unwrap_or_default();
    let mut reader = Reader::from_str(&xml);
    let mut out = String::new();
    let mut cur = String::new();
    // docx-format-p1: the same text as `cur`, in pieces with each piece's
    // bold/italic bits (FMT_BOLD, FMT_ITALIC), for the paragraph's markers.
    // `cur` stays the plain text, so a paragraph without a formatted run
    // reads exactly as before.
    let mut segs: Vec<(String, u8)> = Vec::new();
    // The open run's own properties. Only a w:rPr directly in a w:r counts
    // (the paragraph mark's w:rPr in w:pPr does not), and nothing inside a
    // w:rPrChange, which holds the run's OLD formatting.
    let mut in_run = false;
    let mut in_rpr = false;
    let mut in_rprchange = false;
    let mut run = RunFmt::default();
    let mut cells: Vec<String> = Vec::new();
    let mut in_table = false;
    // T64 P0 (R4): the paragraph carries our writer's "Code" style, so its
    // leading whitespace is indentation, not layout noise.
    let mut code = false;
    // T64 P4 (Ruling T64-26, F-5): the reader runs with quick-xml's default
    // trim_text(false), so the whitespace BETWEEN elements arrives as a Text
    // event of its own. temur's writer emits document.xml on one line and
    // has none, but a pretty-printed document.xml contributes its own
    // indentation to every paragraph, and R4's trim_end() above then keeps
    // the leading part of it as if it were code indentation. A paragraph's
    // text is what its `w:t` runs hold and nothing else, so only that is
    // collected. This also leaves out `w:instrText` field codes and
    // `w:delText` tracked deletions, neither of which is document text.
    let mut in_t = false;
    // docx-headings-p1: the paragraph's heading level, 0 for none. Only a
    // body paragraph gets a "#" prefix; table cells stay as they were.
    let mut heading: u32 = 0;
    // The old pStyle a tracked change keeps inside w:pPrChange is not the
    // paragraph's style.
    let mut in_pprchange = false;
    // docx-lists-p1: the paragraph's own w:numPr (outside w:pPrChange) and
    // its style id, for the style's numPr when it has none of its own.
    let mut in_numpr = false;
    let mut num = NumPr::default();
    let mut style_id: Option<String> = None;

    loop {
        match reader.read_event() {
            Err(_) => {
                return Err(ToolError::failed(
                    "temur could not read this document: its XML is malformed.",
                ))
            }
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let ln = e.local_name();
                let n: &[u8] = ln.as_ref();
                match n {
                    b"r" => {
                        in_run = true;
                        in_rpr = false;
                        run = RunFmt::default();
                    }
                    b"rPr" if in_run && !in_rprchange => in_rpr = true,
                    b"rPrChange" => in_rprchange = true,
                    _ if in_rpr && !in_rprchange => run.set(n, &e),
                    _ => {}
                }
                if n == b"tbl" {
                    in_table = true;
                } else if n == b"tr" {
                    cells.clear();
                } else if n == b"tc" || (n == b"p" && !in_table) {
                    cur.clear();
                    segs.clear();
                    code = false;
                    heading = 0;
                    num = NumPr::default();
                    style_id = None;
                } else if n == b"pStyle" {
                    code = is_code_style(&e);
                    if !in_pprchange {
                        heading = heading_level(&e, styles.as_ref());
                        style_id = attr(&e, b"val");
                    }
                } else if n == b"pPrChange" {
                    in_pprchange = true;
                } else if n == b"numPr" {
                    in_numpr = !in_pprchange;
                    num.direct |= in_numpr;
                } else if in_numpr {
                    num.set(n, &e);
                } else if n == b"t" {
                    in_t = true;
                }
            }
            Ok(Event::Empty(e)) => {
                let ln = e.local_name();
                let n: &[u8] = ln.as_ref();
                if in_rpr && !in_rprchange {
                    run.set(n, &e);
                }
                if n == b"pStyle" {
                    code = is_code_style(&e);
                    if !in_pprchange {
                        heading = heading_level(&e, styles.as_ref());
                        style_id = attr(&e, b"val");
                    }
                } else if n == b"numPr" {
                    // An empty numPr names no list; it still counts as the
                    // paragraph's own, so the style's is not used.
                    if !in_pprchange {
                        num.direct = true;
                    }
                } else if in_numpr {
                    num.set(n, &e);
                }
            }
            Ok(Event::Text(t)) => {
                if in_t {
                    if let Ok(d) = t.decode() {
                        cur.push_str(&d);
                        let f = if in_run { run.fmt(&char_fmt) } else { 0 };
                        push_seg(&mut segs, &d, f);
                    }
                }
            }
            // Entity references arrive as their OWN event: ignoring them
            // silently drops "&" and friends from the text. Found in the
            // T54 P0 spike, where a sentence lost its ampersand.
            Ok(Event::GeneralRef(r)) if in_t => {
                if let Ok(d) = r.decode() {
                    let f = if in_run { run.fmt(&char_fmt) } else { 0 };
                    if let Some(res) = quick_xml::escape::resolve_predefined_entity(&d) {
                        cur.push_str(res);
                        push_seg(&mut segs, res, f);
                    } else if let Ok(Some(ch)) = r.resolve_char_ref() {
                        cur.push(ch);
                        push_seg(&mut segs, ch.encode_utf8(&mut [0u8; 4]), f);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let ln = e.local_name();
                let n: &[u8] = ln.as_ref();
                match n {
                    b"r" => {
                        in_run = false;
                        in_rpr = false;
                    }
                    // The w:rPr inside a w:rPrChange closes first; the run's
                    // own w:rPr is still open around it.
                    b"rPr" if !in_rprchange => in_rpr = false,
                    b"rPrChange" => in_rprchange = false,
                    _ => {}
                }
                if n == b"tbl" {
                    in_table = false;
                } else if n == b"tc" {
                    cells.push(cur.trim().to_string());
                } else if n == b"tr" {
                    let row = cells.join("\t");
                    lists.end_run(&mut out, &row);
                    out.push_str(&row);
                    out.push('\n');
                } else if n == b"p" && !in_table {
                    let text = if code { cur.trim_end() } else { cur.trim() };
                    // docx-format-p1: bold and italic as Markdown markers,
                    // only in a body paragraph that is neither a heading nor
                    // code, and only when a run with text other than
                    // whitespace is formatted. Every other paragraph is
                    // written from `cur` exactly as before.
                    // The markers are kept only when the writer's own parse
                    // of the line gives back this text with exactly these
                    // spans; otherwise the paragraph reads with none, as
                    // before (planning's step 2 ruling: a marker CommonMark
                    // does not close would pair with one on the next line).
                    let marked = if heading == 0
                        && !code
                        && segs.iter().any(|(s, f)| *f != 0 && !s.trim().is_empty())
                    {
                        Some(mark_segments(&segs)).filter(|m| markers_parse_back(m.trim(), &segs))
                    } else {
                        None
                    };
                    let shown = marked.as_deref().map_or(text, str::trim);
                    // Headings and code keep their own output even with a
                    // numPr; an empty paragraph has no item to mark.
                    let item = if heading == 0 && !code && !text.is_empty() {
                        let style = style_id.as_ref().and_then(|id| style_nums.get(id));
                        num.resolve(style)
                            .and_then(|(id, lvl)| lists.marker(&id, lvl, numbering.as_ref()))
                    } else {
                        None
                    };
                    match item {
                        Some((indent, marker, blank)) => {
                            lists.start_run(&mut out);
                            if blank {
                                out.push('\n');
                            }
                            for _ in 0..indent {
                                out.push(' ');
                            }
                            out.push_str(&marker);
                        }
                        None => {
                            lists.end_run(&mut out, text);
                            if heading > 0 && !code && !text.is_empty() {
                                for _ in 0..heading.min(6) {
                                    out.push('#');
                                }
                                out.push(' ');
                            }
                        }
                    }
                    out.push_str(shown);
                    out.push('\n');
                } else if n == b"numPr" {
                    in_numpr = false;
                } else if n == b"pPrChange" {
                    in_pprchange = false;
                } else if n == b"t" {
                    in_t = false;
                }
            }
            _ => {}
        }
    }
    if out.trim().is_empty() {
        return Err(ToolError::failed(
            "This document has no readable text (it may be empty or contain only images).",
        ));
    }
    Ok(out)
}

/// Is this `pStyle` element the "Code" style our own writer emits
/// (docx_document_xml)? Exact and case-sensitive, because it is our id.
fn is_code_style(e: &quick_xml::events::BytesStart) -> bool {
    e.attributes()
        .flatten()
        .any(|a| a.key.local_name().as_ref() == b"val" && a.value.as_ref() == b"Code")
}

/// docx-headings-p1: paragraph styleId -> heading level, from styles.xml.
/// A paragraph style is a heading when its w:name is "heading N" (N 1-9,
/// case-insensitive, whitespace collapsed) or "Title" (level 1); its id is
/// whatever the document chose ("berschrift1" in a German Word). None when
/// the XML is malformed, so the caller falls back to the built-in ids.
fn heading_styles(xml: &str) -> Option<HashMap<String, u32>> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    let mut map = HashMap::new();
    // The open paragraph w:style's id, if any.
    let mut id: Option<String> = None;
    let mut depth = 0u32;
    loop {
        match reader.read_event() {
            Err(_) => return None,
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                depth += 1;
                if e.local_name().as_ref() == b"style" {
                    id = None;
                    if attr(&e, b"type").as_deref() == Some("paragraph") {
                        id = attr(&e, b"styleId");
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == b"name" {
                    if let (Some(i), Some(name)) = (id.as_ref(), attr(&e, b"val")) {
                        if let Some(level) = heading_name_level(&name) {
                            map.insert(i.clone(), level);
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                depth = depth.saturating_sub(1);
                if e.local_name().as_ref() == b"style" {
                    id = None;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    Some(map)
}

/// "heading N" (N 1-9) -> N, "Title" -> 1, after case folding and
/// collapsing ASCII whitespace.
fn heading_name_level(name: &str) -> Option<u32> {
    let norm = name.split_ascii_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    if norm == "title" {
        return Some(1);
    }
    let n = norm.strip_prefix("heading ")?;
    match n.as_bytes() {
        [d @ b'1'..=b'9'] => Some(u32::from(d - b'0')),
        _ => None,
    }
}

/// The level of a `pStyle`, 0 when it is not a heading: the styles.xml map
/// first, then the built-in ids "Heading1".."Heading9" and "Title"
/// (case-insensitive) for a style styles.xml does not name.
fn heading_level(e: &quick_xml::events::BytesStart, styles: Option<&HashMap<String, u32>>) -> u32 {
    let Some(val) = attr(e, b"val") else { return 0 };
    if let Some(&level) = styles.and_then(|m| m.get(&val)) {
        return level;
    }
    let lower = val.to_ascii_lowercase();
    if lower == "title" {
        return 1;
    }
    match lower.strip_prefix("heading").map(str::as_bytes) {
        Some([d @ b'1'..=b'9']) => u32::from(d - b'0'),
        _ => 0,
    }
}

/// An attribute's value by local name, unescaped.
fn attr(e: &quick_xml::events::BytesStart, key: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == key)
        .map(|a| {
            let raw = String::from_utf8_lossy(&a.value);
            quick_xml::escape::unescape(&raw).map(|v| v.into_owned()).unwrap_or_else(|_| raw.into_owned())
        })
}

// ---------------------------------------------- docx bold and italic reading

/// docx-format-p1: a run's bold and italic bits.
const FMT_BOLD: u8 = 1;
const FMT_ITALIC: u8 = 2;

/// An ST_OnOff property such as `<w:b/>`: on when w:val is absent or
/// "1", "true" or "on"; "0", "false", "off" (or anything else) is off.
fn on_off(e: &quick_xml::events::BytesStart) -> bool {
    match attr(e, b"val") {
        None => true,
        Some(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on"),
    }
}

/// What one run's own w:rPr says. `None` is "not set here", so the
/// character style decides; a direct w:b w:val="0" turns a bold style off.
/// w:bCs / w:iCs (complex-script bold/italic) alone do not count.
#[derive(Default)]
struct RunFmt {
    bold: Option<bool>,
    italic: Option<bool>,
    style: Option<String>,
}

impl RunFmt {
    /// Record a child of the run's w:rPr.
    fn set(&mut self, name: &[u8], e: &quick_xml::events::BytesStart) {
        match name {
            b"b" => self.bold = Some(on_off(e)),
            b"i" => self.italic = Some(on_off(e)),
            b"rStyle" => self.style = attr(e, b"val"),
            _ => {}
        }
    }

    /// The run's FMT_* bits, direct properties over its character style's.
    fn fmt(&self, styles: &HashMap<String, u8>) -> u8 {
        let from_style = self.style.as_ref().and_then(|s| styles.get(s)).copied().unwrap_or(0);
        let bold = self.bold.unwrap_or(from_style & FMT_BOLD != 0);
        let italic = self.italic.unwrap_or(from_style & FMT_ITALIC != 0);
        (if bold { FMT_BOLD } else { 0 }) | (if italic { FMT_ITALIC } else { 0 })
    }
}

/// A character style's (bold, italic, basedOn) as the style itself sets them.
type StyleOwn = (Option<bool>, Option<bool>, Option<String>);

/// One element inside an open character style: its w:basedOn (a direct
/// child) or a w:b / w:i of its own w:rPr.
fn style_elem(e: &quick_xml::events::BytesStart, depth: u32, style_depth: u32, in_rpr: bool, entry: &mut StyleOwn) {
    let ln = e.local_name();
    let n: &[u8] = ln.as_ref();
    if n == b"basedOn" && depth == style_depth + 1 {
        entry.2 = attr(e, b"val");
    } else if in_rpr {
        match n {
            b"b" => entry.0 = Some(on_off(e)),
            b"i" => entry.1 = Some(on_off(e)),
            _ => {}
        }
    }
}

/// Character styleId -> FMT_* bits from styles.xml, each style's own w:rPr
/// over the styles it is w:basedOn. Paragraph styles are not read: a bold
/// heading style is the heading, not bold text. Empty when the XML is
/// malformed, so the read falls back to direct formatting only.
fn char_formats(xml: &str) -> HashMap<String, u8> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    // id -> (bold, italic, basedOn) as the style itself sets them.
    let mut own: HashMap<String, StyleOwn> = HashMap::new();
    let mut reader = Reader::from_str(xml);
    let mut id: Option<String> = None;
    let mut depth = 0u32;
    // Depth of the open character w:style, and whether its own w:rPr (a
    // direct child, not one inside a w:rPrChange) is open.
    let mut style_depth = 0u32;
    let mut in_rpr = false;
    let mut in_change = false;
    let mut entry: StyleOwn = (None, None, None);
    loop {
        match reader.read_event() {
            Err(_) => return HashMap::new(),
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                depth += 1;
                let ln = e.local_name();
                let n: &[u8] = ln.as_ref();
                if n == b"style" {
                    id = None;
                    if attr(&e, b"type").as_deref() == Some("character") {
                        id = attr(&e, b"styleId");
                        style_depth = depth;
                        entry = (None, None, None);
                    }
                } else if id.is_some() {
                    if n == b"rPr" && depth == style_depth + 1 {
                        in_rpr = true;
                    } else if n == b"rPrChange" {
                        in_change = true;
                    } else {
                        style_elem(&e, depth, style_depth, in_rpr && !in_change, &mut entry);
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if id.is_some() {
                    style_elem(&e, depth + 1, style_depth, in_rpr && !in_change, &mut entry);
                }
            }
            Ok(Event::End(e)) => {
                let ln = e.local_name();
                let n: &[u8] = ln.as_ref();
                if n == b"style" {
                    if let Some(i) = id.take() {
                        own.insert(i, std::mem::replace(&mut entry, (None, None, None)));
                    }
                    in_rpr = false;
                    in_change = false;
                } else if n == b"rPrChange" {
                    in_change = false;
                } else if n == b"rPr" && depth == style_depth + 1 {
                    in_rpr = false;
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    // Resolve basedOn chains; a loop or a missing parent ends the chain.
    let resolve = |start: &str, pick: fn(&StyleOwn) -> Option<bool>| -> bool {
        let mut cur = Some(start.to_string());
        let mut seen = 0usize;
        while let Some(s) = cur {
            let Some(o) = own.get(&s) else { return false };
            if let Some(v) = pick(o) {
                return v;
            }
            seen += 1;
            if seen > own.len() {
                return false;
            }
            cur = o.2.clone();
        }
        false
    };
    let mut map = HashMap::new();
    for k in own.keys() {
        let mut f = 0u8;
        if resolve(k, |o| o.0) {
            f |= FMT_BOLD;
        }
        if resolve(k, |o| o.1) {
            f |= FMT_ITALIC;
        }
        if f != 0 {
            map.insert(k.clone(), f);
        }
    }
    map
}

/// Append text to a paragraph's segments, joining it onto the last one when
/// the formatting is the same: a phrase Word split over several runs with
/// equal formatting is marked once.
fn push_seg(segs: &mut Vec<(String, u8)>, text: &str, fmt: u8) {
    match segs.last_mut() {
        Some((s, f)) if *f == fmt => s.push_str(text),
        _ => segs.push((text.to_string(), fmt)),
    }
}

/// A paragraph's segments as Markdown: "**bold**", "*italic*",
/// "***both***". Whitespace at either edge of a formatted segment goes
/// outside its markers, since CommonMark does not close "**word **"; a
/// segment of only whitespace gets none.
fn mark_segments(segs: &[(String, u8)]) -> String {
    let mut out = String::new();
    for (s, f) in segs {
        let core = s.trim();
        let mk = match *f {
            0 => "",
            FMT_BOLD => "**",
            FMT_ITALIC => "*",
            _ => "***",
        };
        if mk.is_empty() || core.is_empty() {
            out.push_str(s);
            continue;
        }
        let lead = &s[..s.len() - s.trim_start().len()];
        let trail = &s[s.trim_end().len()..];
        out.push_str(lead);
        out.push_str(mk);
        out.push_str(core);
        out.push_str(mk);
        out.push_str(trail);
    }
    out
}

/// The spans a paragraph's segments stand for once marked and trimmed:
/// whitespace at a formatted segment's edge, and a segment of only
/// whitespace, are plain; equal neighbours are joined; the paragraph's own
/// leading and trailing whitespace is gone, as the read trims it.
fn intended_spans(segs: &[(String, u8)]) -> Vec<(String, u8)> {
    let mut out: Vec<(String, u8)> = Vec::new();
    for (s, f) in segs {
        let core = s.trim();
        if *f == 0 || core.is_empty() {
            push_seg(&mut out, s, 0);
            continue;
        }
        push_seg(&mut out, &s[..s.len() - s.trim_start().len()], 0);
        push_seg(&mut out, core, *f);
        push_seg(&mut out, &s[s.trim_end().len()..], 0);
    }
    if let Some((s, _)) = out.first_mut() {
        *s = s.trim_start().to_string();
    }
    if let Some((s, _)) = out.last_mut() {
        *s = s.trim_end().to_string();
    }
    out.retain(|(s, _)| !s.is_empty());
    // Trimming can leave two equal neighbours only when an empty span
    // between them was dropped; join them again.
    let mut joined: Vec<(String, u8)> = Vec::new();
    for (s, f) in out {
        push_seg(&mut joined, &s, f);
    }
    joined
}

/// Does the writer's parser (markdown_blocks, the same pulldown-cmark
/// options) read this one marked line back as a single paragraph with the
/// paragraph's exact text and bold/italic on exactly the intended spans?
/// Any other shape (a heading, a list item, code, a literal "*" left from
/// a marker, a span that moved) is a no.
fn markers_parse_back(line: &str, segs: &[(String, u8)]) -> bool {
    let blocks = markdown_blocks(line);
    let [Block::Paragraph(runs)] = blocks.as_slice() else { return false };
    let mut got: Vec<(String, u8)> = Vec::new();
    for r in runs {
        if r.code {
            return false;
        }
        let f = (if r.bold { FMT_BOLD } else { 0 }) | (if r.italic { FMT_ITALIC } else { 0 });
        push_seg(&mut got, &r.text, f);
    }
    got == intended_spans(segs)
}

// ------------------------------------------------------ docx list reading

/// docx-lists-p1: what a paragraph's own `w:numPr` says. `direct` is set
/// by any numPr outside `w:pPrChange`, even one naming nothing.
#[derive(Default)]
struct NumPr {
    direct: bool,
    num_id: Option<String>,
    ilvl: Option<u32>,
}

impl NumPr {
    /// Record a `w:numId` or `w:ilvl` child of the open numPr.
    fn set(&mut self, name: &[u8], e: &quick_xml::events::BytesStart) {
        self.direct = true;
        if name == b"numId" {
            self.num_id = attr(e, b"val").map(|v| v.trim().to_string());
        } else if name == b"ilvl" {
            // Missing or unparseable is level 0; past 8 is clamped to 8.
            self.ilvl = Some(attr(e, b"val").and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0).min(8));
        }
    }

    /// The paragraph's (numId, level), its own numPr over its style's, or
    /// None when it is not a list item. A numId of "0" switches numbering
    /// off, including the style's.
    fn resolve(&self, style: Option<&(Option<String>, Option<u32>)>) -> Option<(String, u32)> {
        let (style_id, style_lvl) = match style {
            Some((i, l)) => (i.clone(), *l),
            None => (None, None),
        };
        let id = if self.direct { self.num_id.clone().or(style_id) } else { style_id }?;
        if id == "0" || id.is_empty() {
            return None;
        }
        let lvl = if self.direct { self.ilvl.or(style_lvl) } else { style_lvl };
        Some((id, lvl.unwrap_or(0).min(8)))
    }
}

/// Paragraph styleId -> the (numId, ilvl) of the style's own `w:numPr`.
/// None when styles.xml is malformed, which reads as no list styles.
fn style_numbering(xml: &str) -> Option<HashMap<String, (Option<String>, Option<u32>)>> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    let mut map = HashMap::new();
    let mut id: Option<String> = None;
    let mut num = NumPr::default();
    let mut in_numpr = false;
    let mut depth = 0u32;
    loop {
        match reader.read_event() {
            Err(_) => return None,
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                depth += 1;
                let ln = e.local_name();
                let n: &[u8] = ln.as_ref();
                if n == b"style" {
                    id = None;
                    num = NumPr::default();
                    if attr(&e, b"type").as_deref() == Some("paragraph") {
                        id = attr(&e, b"styleId");
                    }
                } else if n == b"numPr" {
                    in_numpr = true;
                } else if in_numpr {
                    num.set(n, &e);
                }
            }
            Ok(Event::Empty(e)) => {
                let ln = e.local_name();
                if in_numpr {
                    num.set(ln.as_ref(), &e);
                }
            }
            Ok(Event::End(e)) => {
                depth = depth.saturating_sub(1);
                let ln = e.local_name();
                let n: &[u8] = ln.as_ref();
                if n == b"numPr" {
                    in_numpr = false;
                } else if n == b"style" {
                    if let (Some(i), true) = (id.take(), num.direct) {
                        map.insert(i, (num.num_id.take(), num.ilvl));
                    }
                    num = NumPr::default();
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    Some(map)
}

/// What a list level's marker is, from its `w:numFmt`.
#[derive(Clone, Copy, PartialEq, Debug)]
enum ListKind {
    Bullet,
    /// numFmt "none": the paragraph reads as a plain paragraph.
    Unmarked,
    /// Any other format, with the level's first number.
    Numbered(u64),
}

/// numbering.xml, the parts the reader needs: each w:num's abstractNumId
/// and startOverride per level, each w:abstractNum's numFmt and start per
/// level.
#[derive(Default)]
struct Numbering {
    nums: HashMap<String, (String, HashMap<u32, u64>)>,
    abstracts: HashMap<String, HashMap<u32, (String, u64)>>,
}

impl Numbering {
    /// The kind of (numId, level); a bullet when anything does not resolve.
    fn kind(&self, num_id: &str, lvl: u32) -> ListKind {
        let Some((abs_id, overrides)) = self.nums.get(num_id) else { return ListKind::Bullet };
        let Some((fmt, start)) = self.abstracts.get(abs_id).and_then(|a| a.get(&lvl)) else {
            return ListKind::Bullet;
        };
        match fmt.as_str() {
            "bullet" => ListKind::Bullet,
            "none" => ListKind::Unmarked,
            _ => ListKind::Numbered(overrides.get(&lvl).copied().unwrap_or(*start)),
        }
    }
}

/// None when numbering.xml is malformed: every list item is then a bullet.
fn parse_numbering(xml: &str) -> Option<Numbering> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    let mut out = Numbering::default();
    // The open w:abstractNum / w:num id, and the open w:lvl / w:lvlOverride
    // level with what has been read of it.
    let mut abs: Option<String> = None;
    let mut num: Option<String> = None;
    let mut lvl: Option<u32> = None;
    let mut fmt = String::new();
    let mut start: u64 = 1;
    let mut abs_ref = String::new();
    let mut depth = 0u32;
    let level_of = |e: &quick_xml::events::BytesStart| {
        attr(e, b"ilvl").and_then(|v| v.trim().parse::<u32>().ok())
    };
    loop {
        let ev = match reader.read_event() {
            Err(_) => return None,
            Ok(Event::Eof) => break,
            Ok(ev) => ev,
        };
        let (e, is_start) = match &ev {
            Event::Start(e) => (e.clone(), true),
            Event::Empty(e) => (e.clone(), false),
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                let ln = e.local_name();
                match ln.as_ref() {
                    b"abstractNum" => abs = None,
                    b"num" => {
                        if let Some(id) = num.take() {
                            out.nums.entry(id).or_default().0 = std::mem::take(&mut abs_ref);
                        }
                    }
                    b"lvl" if abs.is_some() && num.is_none() => {
                        if let (Some(a), Some(l)) = (abs.as_ref(), lvl.take()) {
                            out.abstracts
                                .entry(a.clone())
                                .or_default()
                                .insert(l, (std::mem::take(&mut fmt), start));
                        }
                    }
                    b"lvlOverride" => lvl = None,
                    _ => {}
                }
                continue;
            }
            _ => continue,
        };
        if is_start {
            depth += 1;
        }
        let ln = e.local_name();
        match ln.as_ref() {
            b"abstractNum" => abs = attr(&e, b"abstractNumId").map(|v| v.trim().to_string()),
            b"num" => {
                num = attr(&e, b"numId").map(|v| v.trim().to_string());
                abs_ref.clear();
            }
            b"abstractNumId" if num.is_some() => {
                abs_ref = attr(&e, b"val").map(|v| v.trim().to_string()).unwrap_or_default();
            }
            // A w:lvl inside a w:lvlOverride is not read: only its
            // startOverride is.
            b"lvl" if abs.is_some() && num.is_none() => {
                lvl = level_of(&e);
                fmt = "decimal".to_string();
                start = 1;
            }
            b"numFmt" if abs.is_some() && lvl.is_some() => {
                fmt = attr(&e, b"val").unwrap_or_default();
            }
            b"start" if abs.is_some() && lvl.is_some() => {
                start = attr(&e, b"val").and_then(|v| v.trim().parse().ok()).unwrap_or(1);
            }
            b"lvlOverride" if num.is_some() => lvl = level_of(&e),
            b"startOverride" => {
                if let (Some(id), Some(l)) = (num.as_ref(), lvl) {
                    if let Some(v) = attr(&e, b"val").and_then(|v| v.trim().parse::<u64>().ok()) {
                        out.nums.entry(id.clone()).or_default().1.insert(l, v);
                    }
                }
            }
            _ => {}
        }
        // A self-closing w:abstractNum or w:num has no End event: close it
        // here, so it holds nothing and the next one starts clean.
        if !is_start {
            match ln.as_ref() {
                b"abstractNum" => abs = None,
                b"num" => num = None,
                _ => {}
            }
        }
    }
    if depth != 0 {
        return None;
    }
    Some(out)
}

/// The list state of one docx read: Word's counters, and the text column
/// of the last item at each level of the current run of list paragraphs.
#[derive(Default)]
struct ListState {
    /// (numId, level) -> the next number.
    counters: HashMap<(String, u32), u64>,
    /// cols[k]: where the text of the run's last level-k item starts.
    cols: Vec<usize>,
    in_run: bool,
}

impl ListState {
    /// The (indent, marker, blank line first) of a list paragraph, or None
    /// when its level's format is "none". Counts it either way, as Word does.
    fn marker(&mut self, num_id: &str, lvl: u32, numbering: Option<&Numbering>) -> Option<(usize, String, bool)> {
        let kind = numbering.map_or(ListKind::Bullet, |n| n.kind(num_id, lvl));
        // An item at level k restarts the deeper levels of its list.
        self.counters.retain(|(id, l), _| id != num_id || *l <= lvl);
        let marker = match kind {
            ListKind::Unmarked => return None,
            ListKind::Bullet => "- ".to_string(),
            ListKind::Numbered(first) => {
                let next = self.counters.entry((num_id.to_string(), lvl)).or_insert(first);
                let this = *next;
                *next = next.saturating_add(1);
                format!("{this}. ")
            }
        };
        // Nest under the run's last item one level up; with none there,
        // the item is taken as one level shallower, until one is found.
        let lvl = (lvl as usize).min(if self.in_run { self.cols.len() } else { 0 });
        let indent = if lvl == 0 { 0 } else { self.cols[lvl - 1] };
        // CommonMark lets a numbered list interrupt a paragraph only when it
        // starts at 1, so the first item of a nested list numbered from 2 or
        // more, right under its parent's text, would be read as more of that
        // text: a blank line first makes it a list of its own.
        let blank = lvl > 0 && self.cols.len() == lvl && !marker.starts_with("1. ") && marker != "- ";
        self.cols.truncate(lvl);
        self.cols.push(indent + marker.len());
        Some((indent, marker, blank))
    }

    /// A list line is about to be written: a run starts after a blank line,
    /// so the item is not read as part of the paragraph before it.
    fn start_run(&mut self, out: &mut String) {
        if !self.in_run && !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        self.in_run = true;
    }

    /// A line that is not a list item is about to be written: a run ends
    /// with a blank line, so that line is not read as part of the last item.
    fn end_run(&mut self, out: &mut String, next: &str) {
        if self.in_run && !next.is_empty() {
            out.push('\n');
        }
        self.in_run = false;
        self.cols.clear();
    }
}

/// One named entry out of a zip container, with the decompression cap
/// applied. Only the entry asked for is opened: a docx may carry megabytes
/// of media that nothing here needs to touch.
fn zip_entry_to_string(path: &Path, entry: &str) -> Result<String, ToolError> {
    let file = std::fs::File::open(path).map_err(|e| ToolError::failed(e.to_string()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| {
        ToolError::failed(
            "temur could not read this document: it is malformed or not a Word document.",
        )
    })?;
    let zf = archive.by_name(entry).map_err(|_| {
        ToolError::failed(
            "temur could not read this document: it is missing its main body part, so it \
             is probably not a Word document.",
        )
    })?;
    // Declared size first, so a bomb is refused before a byte is inflated.
    if zf.size() > MAX_UNZIPPED_BYTES {
        return Err(ToolError::failed(format!(
            "This document expands to more than {} MiB; temur will not unpack it.",
            MAX_UNZIPPED_BYTES / (1024 * 1024)
        )));
    }
    // ...and a bounded read anyway, because the declared size is the
    // archive's claim about itself and this input is treated as hostile.
    let mut buf = Vec::new();
    zf.take(MAX_UNZIPPED_BYTES)
        .read_to_end(&mut buf)
        .map_err(|_| {
            ToolError::failed("temur could not read this document: its contents are corrupt.")
        })?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

// ------------------------------------------------------- writing xlsx

/// A cell as it will be written: a number, or text.
///
/// The ONLY inference is numeric, and it is deliberately narrow. Anything
/// that is not a plain integer or float stays text, including dates,
/// currency and percentages, because guessing a format is how a
/// spreadsheet silently changes someone's data.
enum Cell {
    Number(f64),
    Text(String),
}

/// FORMULA INJECTION IS NOT POSSIBLE HERE, by construction: nothing in
/// this module calls a formula-writing API, so a cell whose text begins
/// with `=`, `+`, `-` or `@` is written as the literal text it is. That is
/// the same rule a careful CSV importer applies, and it matters more here
/// because the CSV is written by a model acting on someone else's input.
fn classify(field: &str) -> Cell {
    // A leading `-` is only ever a formula lead-in when what follows is
    // NOT a number, so "-5" stays the number it obviously is.
    if let Ok(i) = field.parse::<i64>() {
        return Cell::Number(i as f64);
    }
    if let Ok(f) = field.parse::<f64>() {
        if f.is_finite() {
            return Cell::Number(f);
        }
    }
    Cell::Text(field.to_string())
}

/// RFC-4180-ish CSV: quoted fields, doubled quotes inside them, embedded
/// commas and newlines. The first row is DATA, not a header: temur has no
/// way to know which it is and pretending otherwise loses a row.
fn parse_csv(content: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = content.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    } else if any && rows.is_empty() {
        rows.push(vec![String::new()]);
    }
    // A trailing newline ends the last row; it does not add an empty one.
    rows
}

/// Creates `path`, which the caller found absent, exclusively, and hands
/// the open file to `put`: a file that appeared meanwhile is refused, not
/// replaced, and a failed one is removed (path-guard-p1). The document
/// writers below take `new` to say which of the two cases theirs is.
fn put_new(path: &Path, put: &mut dyn FnMut(std::fs::File) -> Result<(), ToolError>) -> Result<(), ToolError> {
    super::safe_write::create_new_file(path, &mut |f| put(f.try_clone()?).map_err(std::io::Error::other))
        .map_err(|e| super::write::new_file_error(path, e))
}

/// Write CSV text as a one-sheet workbook. Used by the write tool when
/// filePath ends in .xlsx, so no new tool and no new parameter exist.
pub fn csv_to_xlsx(path: &Path, new: bool, content: &str) -> Result<(), ToolError> {
    let rows = parse_csv(content);
    let mut wb = rust_xlsxwriter::Workbook::new();
    let ws = wb.add_worksheet();
    for (r, row) in rows.iter().enumerate() {
        // u32 row / u16 col are rust_xlsxwriter's own types; the bounds
        // below are Excel's, and exceeding them is a refusal rather than a
        // silently short workbook.
        let r32 = u32::try_from(r).map_err(|_| too_big())?;
        if r32 >= 1_048_576 {
            return Err(too_big());
        }
        for (c, field) in row.iter().enumerate() {
            let c16 = u16::try_from(c).map_err(|_| too_big())?;
            if c16 >= 16_384 {
                return Err(too_big());
            }
            match classify(field) {
                Cell::Number(n) => ws.write_number(r32, c16, n),
                Cell::Text(t) => ws.write_string(r32, c16, &t),
            }
            .map_err(|e| ToolError::failed(format!("temur could not write this workbook: {e}")))?;
        }
    }
    save_workbook(&mut wb, path, new)
}

fn save_workbook(wb: &mut rust_xlsxwriter::Workbook, path: &Path, new: bool) -> Result<(), ToolError> {
    let failed = |e| ToolError::failed(format!("temur could not write this workbook: {e}"));
    if new {
        return put_new(path, &mut |f| wb.save_to_writer(f).map_err(failed));
    }
    wb.save(path).map_err(failed)
}

fn too_big() -> ToolError {
    ToolError::failed(
        "That is more rows or columns than a worksheet can hold (1,048,576 by 16,384); \
         write it as CSV instead.",
    )
}

// ------------------------------------------------- workbooks with charts

/// One cell of a `spreadsheet` call: values only, never a formula.
///
/// rust_xlsxwriter writes a formula WITHOUT a cached result, so a workbook
/// carrying one reads back as 0 until a spreadsheet application opens and
/// recalculates it (measured in the T54 P0 spike). A tool whose output
/// reads back as zeroes is worse than one that refuses formulas, so this
/// surface has no formula at all.
pub enum SheetCell {
    Number(f64),
    Text(String),
    Empty,
}

pub struct SheetSpec {
    pub name: String,
    pub rows: Vec<Vec<SheetCell>>,
}

pub struct SeriesSpec {
    pub name: Option<String>,
    /// (first_row, first_col, last_row, last_col), 0-indexed.
    pub values: (u32, u16, u32, u16),
}

pub struct ChartSpec {
    pub sheet: String,
    pub kind: String,
    pub title: Option<String>,
    pub categories: Option<(u32, u16, u32, u16)>,
    pub series: Vec<SeriesSpec>,
    /// (row, col) of the chart's top-left corner.
    pub anchor: (u32, u16),
}

/// Parse an A1 range ("A2:A12", or "B7" for a single cell) into 0-indexed
/// (first_row, first_col, last_row, last_col).
pub fn parse_a1_range(s: &str) -> Option<(u32, u16, u32, u16)> {
    let (a, b) = match s.split_once(':') {
        Some((a, b)) => (a, b),
        None => (s, s),
    };
    let (r1, c1) = parse_a1_cell(a)?;
    let (r2, c2) = parse_a1_cell(b)?;
    Some((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
}

/// Parse a single A1 cell reference into 0-indexed (row, col).
pub fn parse_a1_cell(s: &str) -> Option<(u32, u16)> {
    let s = s.trim().trim_start_matches('$');
    let split = s.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = s.split_at(split);
    let letters = letters.trim_end_matches('$');
    if letters.is_empty() || digits.is_empty() {
        return None;
    }
    let mut col: u32 = 0;
    for ch in letters.chars() {
        if !ch.is_ascii_alphabetic() {
            return None;
        }
        col = col
            .checked_mul(26)?
            .checked_add(ch.to_ascii_uppercase() as u32 - 'A' as u32 + 1)?;
    }
    let row: u32 = digits.parse().ok()?;
    if row == 0 || col == 0 {
        return None;
    }
    Some((row - 1, u16::try_from(col - 1).ok()?))
}

/// Write sheets and charts as one workbook.
///
/// Every range is validated against the sheet's real extent BEFORE
/// anything is written, and an out-of-range range is an error naming
/// itself. A chart pointed at cells that do not exist renders as an empty
/// frame, which looks like a temur bug to the user and tells the model
/// nothing; saying so is the whole point.
///
/// `new` says the caller found nothing at `path`: the file is then created
/// exclusively, so one that appeared meanwhile is refused, not replaced
/// (path-guard-p1).
pub fn write_workbook(
    path: &Path,
    new: bool,
    sheets: &[SheetSpec],
    charts: &[ChartSpec],
) -> Result<(), ToolError> {
    use rust_xlsxwriter::{Chart, ChartType, Workbook};

    if sheets.is_empty() {
        return Err(ToolError::failed(
            "A workbook needs at least one sheet; pass sheets: [{\"name\": ..., \"rows\": [...]}].",
        ));
    }
    let mut wb = Workbook::new();
    for spec in sheets {
        let ws = wb
            .add_worksheet()
            .set_name(&spec.name)
            .map_err(|e| ToolError::failed(format!("sheet \"{}\": {e}", spec.name)))?;
        for (r, row) in spec.rows.iter().enumerate() {
            let r32 = u32::try_from(r).map_err(|_| too_big())?;
            if r32 >= 1_048_576 {
                return Err(too_big());
            }
            for (c, cell) in row.iter().enumerate() {
                let c16 = u16::try_from(c).map_err(|_| too_big())?;
                if c16 >= 16_384 {
                    return Err(too_big());
                }
                match cell {
                    SheetCell::Number(n) => ws.write_number(r32, c16, *n).map(|_| ()),
                    SheetCell::Text(t) => ws.write_string(r32, c16, t).map(|_| ()),
                    SheetCell::Empty => Ok(()),
                }
                .map_err(|e| ToolError::failed(format!("sheet \"{}\": {e}", spec.name)))?;
            }
        }
    }

    for ch in charts {
        let target = sheets
            .iter()
            .find(|s| s.name == ch.sheet)
            .ok_or_else(|| {
                ToolError::failed(format!(
                    "chart names sheet \"{}\", which is not one of the sheets written.",
                    ch.sheet
                ))
            })?;
        let rows = target.rows.len() as u32;
        let cols = target.rows.iter().map(|r| r.len()).max().unwrap_or(0) as u32;
        let check = |what: &str, r: (u32, u16, u32, u16)| -> Result<(), ToolError> {
            if r.2 >= rows || u32::from(r.3) >= cols {
                return Err(ToolError::failed(format!(
                    "chart {what} {} is outside sheet \"{}\", which holds {} rows by {} columns.",
                    a1(r),
                    target.name,
                    rows,
                    cols
                )));
            }
            Ok(())
        };
        if let Some(cat) = ch.categories {
            check("categories", cat)?;
        }
        for s in &ch.series {
            check("series", s.values)?;
        }

        let kind = match ch.kind.to_ascii_lowercase().as_str() {
            "line" => ChartType::Line,
            "column" => ChartType::Column,
            "bar" => ChartType::Bar,
            "scatter" => ChartType::Scatter,
            "pie" => ChartType::Pie,
            other => {
                return Err(ToolError::failed(format!(
                    "chart type \"{other}\" is not one of: line, column, bar, scatter, pie."
                )))
            }
        };
        let mut chart = Chart::new(kind);
        if let Some(t) = &ch.title {
            chart.title().set_name(t);
        }
        for s in &ch.series {
            let ser = chart.add_series();
            ser.set_values((ch.sheet.as_str(), s.values.0, s.values.1, s.values.2, s.values.3));
            if let Some(cat) = ch.categories {
                ser.set_categories((ch.sheet.as_str(), cat.0, cat.1, cat.2, cat.3));
            }
            if let Some(n) = &s.name {
                ser.set_name(n);
            }
        }
        let ws = wb
            .worksheet_from_name(&ch.sheet)
            .map_err(|e| ToolError::failed(format!("chart sheet \"{}\": {e}", ch.sheet)))?;
        ws.insert_chart(ch.anchor.0, ch.anchor.1, &chart)
            .map_err(|e| ToolError::failed(format!("chart: {e}")))?;
    }

    save_workbook(&mut wb, path, new)
}

/// Render a 0-indexed range back as A1, so an error names the range the
/// caller actually wrote rather than internal coordinates.
fn a1(r: (u32, u16, u32, u16)) -> String {
    format!("{}{}:{}{}", col_letters(r.1), r.0 + 1, col_letters(r.3), r.2 + 1)
}

fn col_letters(mut c: u16) -> String {
    let mut out = String::new();
    loop {
        out.insert(0, (b'A' + (c % 26) as u8) as char);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    out
}

// ------------------------------------------------- documents from Markdown

/// One styled run of text inside a block.
struct Run {
    text: String,
    bold: bool,
    italic: bool,
    code: bool,
}

/// The block model both document writers render. It is the Markdown
/// subset the docs promise: headings 1 to 3, paragraphs, fenced code and
/// list items. A nested list becomes a run of items in source order, each
/// carrying its depth and the list it belongs to (ListItem), so the docx
/// writer can nest it again; tables, images and links have no block of
/// their own: their text flows into the enclosing paragraph.
enum Block {
    Heading(u8, Vec<Run>),
    Paragraph(Vec<Run>),
    Code(Vec<String>),
    Item(ListItem),
}

/// One list item. docx-lists-p1: the depth and the list it belongs to are
/// kept for the docx writer's Word numbering; the PDF writer uses only
/// `number` and `runs`, as before.
struct ListItem {
    /// `Some(n)` for the n-th item of a numbered list, `None` for a bullet.
    number: Option<u64>,
    /// 0 for a top-level list, 1 for a list inside one of its items, ...
    depth: u32,
    /// Which Markdown list, counted from 0 in the order the lists open; a
    /// nested list is a list of its own.
    list: u32,
    runs: Vec<Run>,
}

/// Markdown text into blocks, with pulldown-cmark, the parser the TUI
/// already renders assistant prose with. Default options only: no tables,
/// no strikethrough, so those constructs arrive as ordinary text.
fn markdown_blocks(content: &str) -> Vec<Block> {
    use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

    let mut blocks: Vec<Block> = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut bold = 0u32;
    let mut italic = 0u32;
    let mut heading: Option<u8> = None;
    let mut code: Option<String> = None;
    // One entry per open list: the next number for a numbered list (None
    // for a bullet list) and the list's id.
    let mut lists: Vec<(Option<u64>, u32)> = Vec::new();
    let mut next_list = 0u32;
    let mut in_item = 0u32;
    // cleanup-p1 A2: the text of the HTML block being read, held until its
    // end so a block that is one whole comment can be dropped.
    let mut html_block: Option<Vec<String>> = None;

    fn push_text(runs: &mut Vec<Run>, text: &str, bold: bool, italic: bool, code: bool) {
        if text.is_empty() {
            return;
        }
        if let Some(last) = runs.last_mut() {
            if last.bold == bold && last.italic == italic && last.code == code {
                last.text.push_str(text);
                return;
            }
        }
        runs.push(Run {
            text: text.to_string(),
            bold,
            italic,
            code,
        });
    }
    fn take_item(lists: &mut [(Option<u64>, u32)], runs: &mut Vec<Run>, blocks: &mut Vec<Block>) {
        if runs.is_empty() {
            return;
        }
        let depth = u32::try_from(lists.len().saturating_sub(1)).unwrap_or(u32::MAX);
        let (number, list) = match lists.last_mut() {
            Some((Some(n), id)) => {
                let this = *n;
                *n += 1;
                (Some(this), *id)
            }
            Some((None, id)) => (None, *id),
            None => (None, 0),
        };
        blocks.push(Block::Item(ListItem {
            number,
            depth,
            list,
            runs: std::mem::take(runs),
        }));
    }

    for ev in Parser::new(content) {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    heading = Some(match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        _ => 3,
                    });
                }
                Tag::CodeBlock(_) => code = Some(String::new()),
                Tag::List(start) => {
                    // A list opening inside an item ends that item's own
                    // text first, so the parent item comes before its
                    // nested items, in source order.
                    if in_item > 0 {
                        take_item(&mut lists, &mut runs, &mut blocks);
                    }
                    lists.push((start, next_list));
                    next_list = next_list.saturating_add(1);
                }
                Tag::Item => {
                    in_item += 1;
                    runs.clear();
                }
                Tag::Paragraph => {
                    // Inside a loose list item a second paragraph joins the
                    // first with a space rather than starting a new block.
                    if in_item > 0 && !runs.is_empty() {
                        push_text(&mut runs, " ", false, false, false);
                    }
                }
                Tag::Emphasis => italic += 1,
                Tag::Strong => bold += 1,
                Tag::HtmlBlock => html_block = Some(Vec::new()),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    let level = heading.take().unwrap_or(1);
                    blocks.push(Block::Heading(level, std::mem::take(&mut runs)));
                }
                TagEnd::Paragraph => {
                    if in_item == 0 && !runs.is_empty() {
                        blocks.push(Block::Paragraph(std::mem::take(&mut runs)));
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(text) = code.take() {
                        let text = text.strip_suffix('\n').unwrap_or(&text);
                        blocks.push(Block::Code(text.split('\n').map(str::to_string).collect()));
                    }
                }
                TagEnd::Item => {
                    take_item(&mut lists, &mut runs, &mut blocks);
                    in_item = in_item.saturating_sub(1);
                }
                TagEnd::List(_) => {
                    lists.pop();
                }
                TagEnd::Emphasis => italic = italic.saturating_sub(1),
                TagEnd::Strong => bold = bold.saturating_sub(1),
                // A block that is one HTML comment (`<!-- ... -->`, on one
                // line or several) is dropped: its text used to join the
                // next block, so a comment line before a heading became
                // part of the heading. Any other HTML block keeps its text
                // in the runs, as before.
                TagEnd::HtmlBlock => {
                    if let Some(parts) = html_block.take() {
                        if !is_comment_block(&parts.concat()) {
                            for t in &parts {
                                push_text(&mut runs, t, bold > 0, italic > 0, false);
                            }
                        }
                    }
                }
                _ => {}
            },
            // Text inside an HTML block (the indent pulldown-cmark gives back
            // as text) is held with the block's HTML, in order.
            Event::Text(t) => match (code.as_mut(), html_block.as_mut()) {
                (Some(buf), _) => buf.push_str(&t),
                (None, Some(parts)) => parts.push(t.to_string()),
                (None, None) => push_text(&mut runs, &t, bold > 0, italic > 0, false),
            },
            Event::Code(t) => push_text(&mut runs, &t, bold > 0, italic > 0, true),
            Event::Html(t) => match html_block.as_mut() {
                Some(parts) => parts.push(t.to_string()),
                None => push_text(&mut runs, &t, bold > 0, italic > 0, false),
            },
            Event::InlineHtml(t) => push_text(&mut runs, &t, bold > 0, italic > 0, false),
            // A line break inside an ordinary paragraph ends that paragraph:
            // read shows a document one paragraph per line with no blank
            // line between, so a model writing back what it read sends
            // single line breaks, and joining them with a space turned the
            // whole document into one paragraph. Inside a list item or a
            // heading the break stays a space; code blocks keep their lines
            // through Text and never see these events.
            Event::SoftBreak | Event::HardBreak => {
                if in_item == 0 && heading.is_none() {
                    if !runs.is_empty() {
                        blocks.push(Block::Paragraph(std::mem::take(&mut runs)));
                    }
                } else {
                    push_text(&mut runs, " ", bold > 0, italic > 0, false)
                }
            }
            _ => {}
        }
    }
    // Text left open at end of input (pulldown closes every tag, so this
    // is only a guard) becomes a final paragraph rather than vanishing.
    if !runs.is_empty() {
        blocks.push(Block::Paragraph(runs));
    }
    blocks
}

/// True when an HTML block's text is exactly one comment: it opens with
/// `<!--` and the first `-->` closes it at the end (surrounding whitespace
/// aside). `<!-- a --> text` is not one.
fn is_comment_block(text: &str) -> bool {
    let t = text.trim();
    match t.strip_prefix("<!--") {
        Some(rest) => rest.find("-->").map(|i| i + 3) == Some(rest.len()),
        None => false,
    }
}

/// The list prefix the PDF writer prints.
fn item_prefix(number: Option<u64>) -> String {
    match number {
        Some(n) => format!("{n}. "),
        None => "- ".to_string(),
    }
}

// ---------------------------------------------------------- docx writing

const DOCX_CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#;

/// docx-lists-p1: the same, with the numbering part, for a document that
/// has list items. A document without any keeps the parts above unchanged.
const DOCX_CONTENT_TYPES_LISTS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#;

const DOCX_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;

/// The document part's own relationships: without this part Word never
/// binds styles.xml to the document, and every heading renders as Normal.
const DOCX_DOCUMENT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;

/// The same, with the numbering part bound, for a document with lists.
const DOCX_DOCUMENT_RELS_LISTS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/></Relationships>"#;

/// The abstractNum ids of word/numbering.xml.
const ABSTRACT_BULLET: u32 = 0;
const ABSTRACT_DECIMAL: u32 = 1;

/// word/numbering.xml: two abstract lists, bullet and decimal, levels 0 to
/// 8 each, then one w:num per Markdown list (`nums`: numId, abstractNumId,
/// and for a numbered list its level and first number). A numbered list
/// always carries its first number as a startOverride: Word continues the
/// count of every w:num that shares an abstractNum unless the num restarts
/// it, so without one the second numbered list would carry on from the
/// first.
fn docx_numbering_xml(nums: &[(u32, u32, Option<(u32, u64)>)]) -> String {
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
    );
    for abs in [ABSTRACT_BULLET, ABSTRACT_DECIMAL] {
        out.push_str(&format!(r#"<w:abstractNum w:abstractNumId="{abs}"><w:multiLevelType w:val="hybridMultilevel"/>"#));
        for lvl in 0u32..9 {
            let (fmt, text) = if abs == ABSTRACT_BULLET {
                // U+2022 in the text font: every Word and LibreOffice font
                // has it, so no Symbol-font private-use glyph is needed.
                ("bullet", "\u{2022}".to_string())
            } else {
                ("decimal", format!("%{}.", lvl + 1))
            };
            let left = 720 * (lvl + 1);
            out.push_str(&format!(
                r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/><w:lvlText w:val="{text}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
            ));
        }
        out.push_str("</w:abstractNum>");
    }
    for (num, abs, start) in nums {
        out.push_str(&format!(r#"<w:num w:numId="{num}"><w:abstractNumId w:val="{abs}"/>"#));
        if let Some((lvl, first)) = start {
            out.push_str(&format!(r#"<w:lvlOverride w:ilvl="{lvl}"><w:startOverride w:val="{first}"/></w:lvlOverride>"#));
        }
        out.push_str("</w:num>");
    }
    out.push_str("</w:numbering>");
    out
}

/// Normal, three heading styles and a Code paragraph style on Courier
/// New. Sizes are half-points: 32 is 16 pt.
const DOCX_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:pPr><w:spacing w:after="120"/></w:pPr><w:rPr><w:sz w:val="22"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="200" w:after="100"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="28"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="160" w:after="80"/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:b/><w:sz w:val="24"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Code"><w:name w:val="Code"/><w:basedOn w:val="Normal"/><w:pPr><w:spacing w:after="0"/></w:pPr><w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#;

/// One run: bold and italic as run properties, inline code as the Courier
/// New font on the run (a paragraph style cannot apply to a run). Text is
/// escaped by quick-xml, never by hand, and xml:space keeps the spaces a
/// run starts or ends with.
fn docx_run(out: &mut String, run: &Run) {
    out.push_str("<w:r>");
    if run.bold || run.italic || run.code {
        out.push_str("<w:rPr>");
        if run.code {
            out.push_str(r#"<w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/>"#);
        }
        if run.bold {
            out.push_str("<w:b/>");
        }
        if run.italic {
            out.push_str("<w:i/>");
        }
        out.push_str("</w:rPr>");
    }
    out.push_str(r#"<w:t xml:space="preserve">"#);
    out.push_str(&quick_xml::escape::escape(run.text.as_str()));
    out.push_str("</w:t></w:r>");
}

fn docx_paragraph(out: &mut String, ppr: &str, runs: &[Run]) {
    out.push_str("<w:p>");
    if !ppr.is_empty() {
        out.push_str("<w:pPr>");
        out.push_str(ppr);
        out.push_str("</w:pPr>");
    }
    for run in runs {
        docx_run(out, run);
    }
    out.push_str("</w:p>");
}

fn plain_run(text: &str) -> Run {
    Run {
        text: text.to_string(),
        bold: false,
        italic: false,
        code: false,
    }
}

/// The document part, and the w:num entries its list items use (empty when
/// it has none) for docx_numbering_xml.
fn docx_document_xml(blocks: &[Block]) -> (String, Vec<(u32, u32, Option<(u32, u64)>)>) {
    // Markdown list id -> its numId, in the order the lists first appear.
    let mut num_ids: HashMap<u32, u32> = HashMap::new();
    let mut nums: Vec<(u32, u32, Option<(u32, u64)>)> = Vec::new();
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    );
    for block in blocks {
        match block {
            Block::Heading(level, runs) => {
                docx_paragraph(&mut out, &format!(r#"<w:pStyle w:val="Heading{level}"/>"#), runs)
            }
            Block::Paragraph(runs) => docx_paragraph(&mut out, "", runs),
            Block::Code(lines) => {
                for line in lines {
                    docx_paragraph(
                        &mut out,
                        r#"<w:pStyle w:val="Code"/>"#,
                        &[plain_run(line)],
                    );
                }
            }
            Block::Item(item) => {
                // docx-lists-p1: a real Word list paragraph. The marker and
                // the indent come from the numbering level, so the runs are
                // the item's text and nothing else.
                let ilvl = item.depth.min(8);
                let next = u32::try_from(nums.len()).unwrap_or(u32::MAX).saturating_add(1);
                let num_id = *num_ids.entry(item.list).or_insert_with(|| {
                    let (abs, start) = match item.number {
                        Some(first) => (ABSTRACT_DECIMAL, Some((ilvl, first))),
                        None => (ABSTRACT_BULLET, None),
                    };
                    nums.push((next, abs, start));
                    next
                });
                docx_paragraph(
                    &mut out,
                    &format!(r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num_id}"/></w:numPr>"#),
                    &item.runs,
                );
            }
        }
    }
    out.push_str("</w:body></w:document>");
    (out, nums)
}

/// Write Markdown as a Word document. Used by the write tool when
/// filePath ends in .docx, so no new tool and no new parameter exist.
pub fn markdown_to_docx(path: &Path, new: bool, content: &str) -> Result<(), ToolError> {
    use std::io::Write;
    // T65 P2: math reads the way the screen reads it. A .docx carries
    // Unicode, so the pass substitutes everything the transcript does, plus
    // the plain forms for fractions and roots.
    let content = latex::substitute_for_document(content, latex::Mode::DocumentUnicode);
    let blocks = markdown_blocks(&content);
    let (document, nums) = docx_document_xml(&blocks);
    // docx-lists-p1: the numbering part, its relationship and its content
    // type only when there is a list; otherwise the five parts as before.
    let numbering = (!nums.is_empty()).then(|| docx_numbering_xml(&nums));
    let (content_types, document_rels) = match numbering {
        Some(_) => (DOCX_CONTENT_TYPES_LISTS, DOCX_DOCUMENT_RELS_LISTS),
        None => (DOCX_CONTENT_TYPES, DOCX_DOCUMENT_RELS),
    };
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let failed = |e: zip::result::ZipError| ToolError::failed(format!("temur could not write this document: {e}"));
    let io_failed = |e: std::io::Error| ToolError::failed(format!("temur could not write this document: {e}"));
    let mut parts = vec![
        ("[Content_Types].xml", content_types),
        ("_rels/.rels", DOCX_RELS),
        ("word/_rels/document.xml.rels", document_rels),
        ("word/document.xml", document.as_str()),
        ("word/styles.xml", DOCX_STYLES),
    ];
    if let Some(n) = numbering.as_deref() {
        parts.push(("word/numbering.xml", n));
    }
    let mut put = |file: std::fs::File| -> Result<(), ToolError> {
        let mut zip = zip::ZipWriter::new(file);
        for (name, body) in &parts {
            zip.start_file(*name, options).map_err(failed)?;
            zip.write_all(body.as_bytes()).map_err(io_failed)?;
        }
        zip.finish().map_err(failed)?;
        Ok(())
    };
    if new {
        return put_new(path, &mut put);
    }
    put(std::fs::File::create(path).map_err(|e| ToolError::failed(e.to_string()))?)
}

// ----------------------------------------------------------- pdf writing

/// A character as one WinAnsi byte, or None when the encoding has no
/// slot for it. 0x20 to 0x7E and 0xA0 to 0xFF are Latin-1; 0x80 to 0x9F
/// are the Windows-1252 extras (curly quotes, dashes, the euro sign),
/// which is what makes WinAnsi the right choice for text a model writes.
///
/// `pub(crate)` since T65 P2: the LaTeX pass asks this table, and only this
/// table, whether a substitution fits the page before it makes it. A second
/// copy of the encoding could drift from the encoder.
pub(crate) fn winansi_byte(c: char) -> Option<u8> {
    match c {
        '\u{20}'..='\u{7e}' | '\u{a0}'..='\u{ff}' => Some(c as u8),
        '\u{20ac}' => Some(0x80),
        '\u{201a}' => Some(0x82),
        '\u{0192}' => Some(0x83),
        '\u{201e}' => Some(0x84),
        '\u{2026}' => Some(0x85),
        '\u{2020}' => Some(0x86),
        '\u{2021}' => Some(0x87),
        '\u{02c6}' => Some(0x88),
        '\u{2030}' => Some(0x89),
        '\u{0160}' => Some(0x8a),
        '\u{2039}' => Some(0x8b),
        '\u{0152}' => Some(0x8c),
        '\u{017d}' => Some(0x8e),
        '\u{2018}' => Some(0x91),
        '\u{2019}' => Some(0x92),
        '\u{201c}' => Some(0x93),
        '\u{201d}' => Some(0x94),
        '\u{2022}' => Some(0x95),
        '\u{2013}' => Some(0x96),
        '\u{2014}' => Some(0x97),
        '\u{02dc}' => Some(0x98),
        '\u{2122}' => Some(0x99),
        '\u{0161}' => Some(0x9a),
        '\u{203a}' => Some(0x9b),
        '\u{0153}' => Some(0x9c),
        '\u{017e}' => Some(0x9e),
        '\u{0178}' => Some(0x9f),
        _ => None,
    }
}

/// Text into WinAnsi bytes, counting the characters that had to become
/// `?`. A tab is four spaces so code keeps its shape; any other control
/// character is dropped rather than counted, since nothing was lost that
/// a reader could have seen.
fn winansi_encode(text: &str, replaced: &mut u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => out.extend_from_slice(b"    "),
            c if c.is_control() => {}
            c => match winansi_byte(c) {
                Some(b) => out.push(b),
                None => {
                    out.push(b'?');
                    *replaced += 1;
                }
            },
        }
    }
    out
}

/// Word-wrap at a character count. A word longer than the width is cut
/// at the width rather than left to run off the page.
fn wrap_chars(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut line_len = 0usize;
    for word in text.split_whitespace() {
        let mut word_chars: Vec<char> = word.chars().collect();
        while !word_chars.is_empty() {
            let wlen = word_chars.len();
            if line_len == 0 {
                let take = wlen.min(width);
                line.extend(word_chars.drain(..take));
                line_len = take;
            } else if line_len + 1 + wlen <= width {
                line.push(' ');
                line.extend(word_chars.drain(..));
                line_len += 1 + wlen;
            } else {
                lines.push(std::mem::take(&mut line));
                line_len = 0;
            }
        }
    }
    if line_len > 0 || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// pdf-format-p1: wrap_chars over styled characters. The breaks, the
/// joining spaces and the cuts are exactly wrap_chars's on the same text,
/// so the character budget and every unstyled line are unchanged; a
/// joining space takes the style of the characters on both sides when they
/// share one, else none.
fn wrap_styled(text: &[(char, u8)], width: usize) -> Vec<Vec<(char, u8)>> {
    let mut lines = Vec::new();
    let mut line: Vec<(char, u8)> = Vec::new();
    let mut line_len = 0usize;
    let mut i = 0;
    while i < text.len() {
        if text[i].0.is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        while i < text.len() && !text[i].0.is_whitespace() {
            i += 1;
        }
        let mut word: Vec<(char, u8)> = text[start..i].to_vec();
        while !word.is_empty() {
            let wlen = word.len();
            if line_len == 0 {
                let take = wlen.min(width);
                line.extend(word.drain(..take));
                line_len = take;
            } else if line_len + 1 + wlen <= width {
                let before = line.last().map_or(0, |&(_, f)| f);
                line.push((' ', if before == word[0].1 { before } else { 0 }));
                line.extend(word.drain(..));
                line_len += 1 + wlen;
            } else {
                lines.push(std::mem::take(&mut line));
                line_len = 0;
            }
        }
    }
    if line_len > 0 || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// The base-14 face a run is written in: F1 Helvetica, F2 Helvetica-Bold,
/// F4 Helvetica-Oblique, F5 Helvetica-BoldOblique (F3 is Courier, code).
fn pdf_run_font(fmt: u8) -> &'static str {
    match fmt {
        0 => "F1",
        FMT_BOLD => "F2",
        FMT_ITALIC => "F4",
        _ => "F5",
    }
}

/// A block's runs as styled characters. Inline code is written plain, as
/// before, unless it sits inside bold or italic.
fn runs_chars(runs: &[Run]) -> Vec<(char, u8)> {
    let mut out = Vec::new();
    for r in runs {
        let f = (if r.bold { FMT_BOLD } else { 0 }) | (if r.italic { FMT_ITALIC } else { 0 });
        out.extend(r.text.chars().map(|c| (c, f)));
    }
    out
}

/// One wrapped line as (font, bytes) parts, one per change of face.
fn styled_parts(line: &[(char, u8)], replaced: &mut u64) -> Vec<(&'static str, Vec<u8>)> {
    let mut parts: Vec<(&'static str, String)> = Vec::new();
    for &(c, f) in line {
        let font = pdf_run_font(f);
        match parts.last_mut() {
            Some((pf, s)) if *pf == font => s.push(c),
            _ => parts.push((font, c.to_string())),
        }
    }
    parts.into_iter().map(|(f, s)| (f, winansi_encode(&s, replaced))).collect()
}

/// Hard-cut at a character count: code keeps its own spacing.
fn cut_chars(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars.chunks(width).map(|c| c.iter().collect()).collect()
}

/// One typeset line: at what size, with what leading (the distance to the
/// next baseline), and its text as (base-14 font, bytes) parts. A line in
/// one face has one part, as every line had before pdf-format-p1.
struct PdfLine {
    size: u32,
    leading: u32,
    parts: Vec<(&'static str, Vec<u8>)>,
}

impl PdfLine {
    fn one(font: &'static str, size: u32, leading: u32, bytes: Vec<u8>) -> Self {
        PdfLine { size, leading, parts: vec![(font, bytes)] }
    }
}

const PDF_BODY_WIDTH: usize = 90;
const PDF_CODE_WIDTH: usize = 78;

fn runs_text(runs: &[Run]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

/// Blocks into lines. pdf-format-p1: in paragraphs and list items, bold,
/// italic and bold-italic runs are written in Helvetica-Bold, -Oblique and
/// -BoldOblique, switching face inside a line, and wrapped at the same
/// character budget as before. Headings and code are written as before,
/// in one face; inline code is written plain. A blank line (leading only)
/// separates blocks.
fn pdf_lines(blocks: &[Block], replaced: &mut u64) -> Vec<PdfLine> {
    let mut lines: Vec<PdfLine> = Vec::new();
    let mut last_was_item = false;
    let gap = |lines: &mut Vec<PdfLine>, leading: u32| {
        if !lines.is_empty() {
            lines.push(PdfLine::one("F1", 11, leading, Vec::new()));
        }
    };
    for block in blocks {
        let is_item = matches!(block, Block::Item(..));
        match block {
            Block::Heading(level, runs) => {
                let (size, leading) = match level {
                    1 => (16, 20),
                    2 => (14, 18),
                    _ => (12, 15),
                };
                gap(&mut lines, leading);
                for l in wrap_chars(&runs_text(runs), PDF_BODY_WIDTH) {
                    lines.push(PdfLine::one("F2", size, leading, winansi_encode(&l, replaced)));
                }
            }
            Block::Paragraph(runs) => {
                gap(&mut lines, 14);
                for l in wrap_styled(&runs_chars(runs), PDF_BODY_WIDTH) {
                    lines.push(PdfLine { size: 11, leading: 14, parts: styled_parts(&l, replaced) });
                }
            }
            Block::Item(item) => {
                // Items of one list sit on consecutive lines; the gap
                // comes only before the first item after another block.
                if !last_was_item {
                    gap(&mut lines, 14);
                }
                let mut text: Vec<(char, u8)> = item_prefix(item.number).chars().map(|c| (c, 0)).collect();
                text.extend(runs_chars(&item.runs));
                let mut first = true;
                for mut l in wrap_styled(&text, PDF_BODY_WIDTH - 2) {
                    if !first {
                        l.splice(0..0, [(' ', 0), (' ', 0)]);
                    }
                    first = false;
                    lines.push(PdfLine { size: 11, leading: 14, parts: styled_parts(&l, replaced) });
                }
            }
            Block::Code(code_lines) => {
                gap(&mut lines, 13);
                for src in code_lines {
                    for l in cut_chars(src, PDF_CODE_WIDTH) {
                        lines.push(PdfLine::one("F3", 10, 13, winansi_encode(&l, replaced)));
                    }
                }
            }
        }
        last_was_item = is_item;
    }
    lines
}

const PAGE_WIDTH: i64 = 612;
const PAGE_HEIGHT: i64 = 792;
const MARGIN: i64 = 72;

/// Write Markdown as a PDF: base-14 fonts only, US Letter, one inch
/// margins, one content stream per page, WinAnsiEncoding. Returns how
/// many characters had no WinAnsi slot and were written as `?`.
pub fn markdown_to_pdf(path: &Path, new: bool, content: &str) -> Result<u64, ToolError> {
    use lopdf::content::{Content, Operation};
    use lopdf::{dictionary, Document, Object, Stream, StringFormat};

    let failed = |e: lopdf::Error| ToolError::failed(format!("temur could not write this PDF: {e}"));
    let mut replaced = 0u64;
    // T65 P2: math reads the way the screen reads it, within what the page
    // can carry. WinAnsi mode substitutes only where the result fits the
    // encoding below, so nothing this pass produces is ever counted in
    // `replaced`; that count stays the model's own Unicode.
    let content = latex::substitute_for_document(content, latex::Mode::DocumentWinAnsi);
    let blocks = markdown_blocks(&content);
    let lines = pdf_lines(&blocks, &mut replaced);

    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let mut fonts = lopdf::Dictionary::new();
    // pdf-format-p1: the oblique faces join only a document that uses them,
    // so an unstyled document is written byte for byte as before.
    let uses = |f: &str| lines.iter().any(|l| l.parts.iter().any(|(pf, b)| *pf == f && !b.is_empty()));
    let mut faces = vec![("F1", "Helvetica"), ("F2", "Helvetica-Bold"), ("F3", "Courier")];
    for (name, base) in [("F4", "Helvetica-Oblique"), ("F5", "Helvetica-BoldOblique")] {
        if uses(name) {
            faces.push((name, base));
        }
    }
    for (name, base) in faces {
        let id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => base,
            "Encoding" => "WinAnsiEncoding",
        });
        fonts.set(name, id);
    }
    let resources_id = doc.add_object(dictionary! { "Font" => fonts });

    // Pages are cut where the next baseline would fall below the bottom
    // margin. An empty document still gets one (empty) page.
    let mut page_ops: Vec<Vec<Operation>> = vec![Vec::new()];
    let mut y = PAGE_HEIGHT - MARGIN;
    let mut first_on_page = true;
    for line in &lines {
        if !first_on_page && y - i64::from(line.leading) < MARGIN {
            page_ops.push(Vec::new());
            y = PAGE_HEIGHT - MARGIN;
        }
        // The baseline sits one leading below the top of the line box.
        y -= i64::from(line.leading);
        first_on_page = false;
        let parts: Vec<&(&str, Vec<u8>)> = line.parts.iter().filter(|(_, b)| !b.is_empty()).collect();
        let Some((first, rest)) = parts.split_first() else { continue };
        let ops = page_ops.last_mut().expect("one page always open");
        ops.push(Operation::new("BT", vec![]));
        ops.push(Operation::new("Tf", vec![first.0.into(), line.size.into()]));
        ops.push(Operation::new("Td", vec![MARGIN.into(), y.into()]));
        ops.push(Operation::new("Tj", vec![Object::String(first.1.clone(), StringFormat::Literal)]));
        // A change of face inside the line: Tf, then the next run where the
        // last one ended.
        for (font, bytes) in rest {
            ops.push(Operation::new("Tf", vec![(*font).into(), line.size.into()]));
            ops.push(Operation::new("Tj", vec![Object::String(bytes.clone(), StringFormat::Literal)]));
        }
        ops.push(Operation::new("ET", vec![]));
    }

    let mut kids: Vec<Object> = Vec::new();
    for operations in page_ops {
        let content = Content { operations };
        let encoded = content.encode().map_err(failed)?;
        let content_id = doc.add_object(Stream::new(dictionary! {}, encoded));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
        });
        kids.push(page_id.into());
    }
    let count = i64::try_from(kids.len()).unwrap_or(i64::MAX);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), PAGE_WIDTH.into(), PAGE_HEIGHT.into()],
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    if new {
        put_new(path, &mut |file| {
            let failed = |e: std::io::Error| ToolError::failed(format!("temur could not write this PDF: {e}"));
            let mut out = std::io::BufWriter::new(file);
            doc.save_to(&mut out).map_err(failed)?;
            std::io::Write::flush(&mut out).map_err(failed)
        })?;
        return Ok(replaced);
    }
    doc.save(path)
        .map_err(|e| ToolError::failed(format!("temur could not write this PDF: {e}")))?;
    Ok(replaced)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The document writers over a path that may exist, as most tests here
    /// use them.
    fn write_markdown_as_docx(path: &Path, content: &str) -> Result<(), ToolError> {
        markdown_to_docx(path, false, content)
    }
    fn write_markdown_as_pdf(path: &Path, content: &str) -> Result<u64, ToolError> {
        markdown_to_pdf(path, false, content)
    }

    /// path-guard-p1: a document the caller believes is new does not replace
    /// a file that appeared meanwhile, in any format, and gives write's text
    /// for that. A path that is free gets the same bytes either way.
    fn new_document_replaces_nothing(ext: &str, write: &dyn Fn(&Path, bool) -> Result<(), ToolError>) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(format!("b.{ext}"));
        std::fs::write(&p, "placeholder").unwrap();
        assert_eq!(
            write(&p, true).unwrap_err().to_string(),
            format!("{} was created by something else while this write ran; read it, then write again.", p.display())
        );
        assert_eq!(std::fs::read(&p).unwrap(), b"placeholder");
        write(&p, false).unwrap();
        let replaced = extract(&p, 0, 10).unwrap().0;
        assert!(replaced.contains('7'), "{replaced}");
        std::fs::remove_file(&p).unwrap();
        write(&p, true).unwrap();
        assert_eq!(extract(&p, 0, 10).unwrap().0, replaced);
    }

    #[test]
    fn a_new_spreadsheet_workbook_replaces_nothing() {
        let sheets = [SheetSpec { name: "S".into(), rows: vec![vec![SheetCell::Number(7.0)]] }];
        new_document_replaces_nothing("xlsx", &|p, new| write_workbook(p, new, &sheets, &[]));
    }

    #[test]
    fn a_new_xlsx_from_csv_replaces_nothing() {
        new_document_replaces_nothing("xlsx", &|p, new| csv_to_xlsx(p, new, "a,7\n"));
    }

    #[test]
    fn a_new_docx_replaces_nothing() {
        new_document_replaces_nothing("docx", &|p, new| markdown_to_docx(p, new, "seven 7\n"));
    }

    #[test]
    fn a_new_pdf_replaces_nothing() {
        new_document_replaces_nothing("pdf", &|p, new| markdown_to_pdf(p, new, "seven 7\n").map(drop));
    }

    /// v048: the edit view renders read's text byte for byte, for every
    /// .xlsx under tests/fixtures/office (listed, so a new fixture is
    /// covered without editing this test). A workbook read refuses, the
    /// edit view refuses too.
    #[test]
    fn edit_view_equals_read_for_every_fixture_workbook() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/office");
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".xlsx"))
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["declared-huge.xlsx", "far-corner.xlsx", "oversized-part.xlsx", "sample-timesheet.xlsx"]
        );
        for name in &names {
            let p = dir.join(name);
            match (spreadsheet(&p, 0, u64::MAX), xlsx_edit_view(&p)) {
                (Ok((text, complete)), Ok(view)) => {
                    assert!(complete, "{name}");
                    assert_eq!(render_view(&view), text, "{name}");
                }
                (Err(_), Err(_)) => assert_eq!(name, "oversized-part.xlsx"),
                (r, v) => panic!("{name}: read ok {}, view ok {}", r.is_ok(), v.is_ok()),
            }
        }
    }

    #[test]
    fn edit_budget_refuses_past_its_limit() {
        let mut b = EditBudget::with_limit(100);
        assert!(b.room(100) && !b.room(101));
        assert!(b.take(60));
        assert!(b.room(40) && !b.room(41));
        assert!(b.take(40));
        assert!(!b.take(1));
        assert!(!EditBudget::new().take(MAX_EDIT_VIEW_MEMORY + 1));
        assert_eq!(
            over_edit_memory().to_string(),
            "it is over the 64 MiB memory limit for an in-place edit"
        );
    }

    /// v048: the fixed costs are no smaller than the real sizes on a 32-bit
    /// target, the one they stand for.
    #[test]
    fn scalar_text_is_within_its_bound() {
        use calamine::Data;
        for d in [Data::Float(5e-324), Data::Float(-f64::MAX), Data::Float(-1.234_567_890_123_456_7e-300), Data::Int(i64::MIN)] {
            assert!(cell_text(&d).len() as u64 <= MAX_SCALAR_TEXT, "{d:?}");
        }
    }

    /// Writes `md` through the document writer for `ext` and reads it back
    /// through the same `extract` the read tool uses.
    fn round_trip(ext: &str, md: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(format!("t.{ext}"));
        match ext {
            "docx" => write_markdown_as_docx(&p, md).unwrap(),
            "pdf" => {
                write_markdown_as_pdf(&p, md).unwrap();
            }
            _ => unreachable!(),
        }
        extract(&p, 0, u64::MAX).unwrap().0
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect()
    }

    /// docx-paragraphs-p1: one paragraph per line, as read shows them.
    #[test]
    fn docx_line_breaks_become_paragraphs() {
        assert_eq!(lines(&round_trip("docx", "A\nB\nC\n")), ["A", "B", "C"]);
        assert_eq!(round_trip("docx", "A\nB\nC\n"), round_trip("docx", "A\n\nB\n\nC\n"));
    }

    #[test]
    fn docx_blank_line_paragraphs_are_unchanged() {
        assert_eq!(lines(&round_trip("docx", "A\n\nB\n\nC\n")), ["A", "B", "C"]);
    }

    /// The content copy-continue-p2 run 8 wrote back: it must read back as
    /// itself, one line per paragraph.
    #[test]
    fn docx_written_back_read_text_round_trips() {
        let md = "Team notes\nThe planning meeting is on Thursday at 10:00.\nExpense reports are due on the last working day of each month.\nThe shared drive moves to the new server in March.\nVisitors sign in at the front desk and wear a badge.\nThe kitchen is cleaned every Friday afternoon.\n";
        assert_eq!(round_trip("docx", md), md);
    }

    #[test]
    fn docx_list_item_lazy_continuation_stays_one_item() {
        assert_eq!(lines(&round_trip("docx", "- first\nstill first\n- second\n")), ["- first still first", "- second"]);
    }

    #[test]
    fn docx_code_block_keeps_its_lines() {
        let out = round_trip("docx", "```\nlet a = 1;\nlet b = 2;\n```\n");
        assert_eq!(lines(&out), ["let a = 1;", "let b = 2;"]);
    }

    // ------------------------------------------------ docx-headings-p1

    const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

    /// A minimal .docx from a document.xml body and an optional styles.xml.
    fn hand_docx(dir: &Path, body: &str, styles: Option<&str>) -> std::path::PathBuf {
        use std::io::Write;
        let p = dir.join("hand.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        let doc = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W_NS}"><w:body>{body}</w:body></w:document>"#);
        zip.start_file("word/document.xml", o).unwrap();
        zip.write_all(doc.as_bytes()).unwrap();
        if let Some(st) = styles {
            zip.start_file("word/styles.xml", o).unwrap();
            zip.write_all(format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{W_NS}">{st}</w:styles>"#).as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        p
    }

    fn para(style: Option<&str>, text: &str) -> String {
        let ppr = style.map(|s| format!(r#"<w:pPr><w:pStyle w:val="{s}"/></w:pPr>"#)).unwrap_or_default();
        format!(r#"<w:p>{ppr}<w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
    }

    /// (pStyle, text) for each body paragraph of a docx's document.xml.
    fn doc_paragraph_styles(p: &Path) -> Vec<(String, String)> {
        use quick_xml::events::Event;
        let xml = zip_entry_to_string(p, "word/document.xml").unwrap();
        let mut r = quick_xml::Reader::from_str(&xml);
        let (mut out, mut style, mut text, mut in_t) = (Vec::new(), String::new(), String::new(), false);
        loop {
            match r.read_event().unwrap() {
                Event::Eof => break,
                Event::Start(e) if e.local_name().as_ref() == b"p" => {
                    style.clear();
                    text.clear();
                }
                Event::Start(e) if e.local_name().as_ref() == b"t" => in_t = true,
                Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"pStyle" => {
                    style = attr(&e, b"val").unwrap_or_default();
                }
                Event::Text(t) if in_t => text.push_str(&t.decode().unwrap()),
                Event::End(e) if e.local_name().as_ref() == b"t" => in_t = false,
                Event::End(e) if e.local_name().as_ref() == b"p" => out.push((style.clone(), text.clone())),
                _ => {}
            }
        }
        out
    }

    /// (i) temur's own headings read back as Markdown headings.
    #[test]
    fn docx_headings_read_back_with_hashes() {
        assert_eq!(lines(&round_trip("docx", "# A\n\ntext\n\n## B\n\n### C")), ["# A", "text", "## B", "### C"]);
    }

    /// (ii) read -> write keeps Heading1/2/3 on the same paragraphs.
    #[test]
    fn docx_headings_survive_read_then_write() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.docx");
        write_markdown_as_docx(&a, "# A\n\ntext\n\n## B\n\n### C").unwrap();
        let text = extract(&a, 0, u64::MAX).unwrap().0;
        let b = dir.path().join("b.docx");
        write_markdown_as_docx(&b, &text).unwrap();
        let want: Vec<(String, String)> = [("Heading1", "A"), ("", "text"), ("Heading2", "B"), ("Heading3", "C")]
            .iter()
            .map(|(s, t)| (s.to_string(), t.to_string()))
            .collect();
        assert_eq!(doc_paragraph_styles(&a), want);
        assert_eq!(doc_paragraph_styles(&b), want);
    }

    /// (iii) a localized style id is a heading by its styles.xml name.
    #[test]
    fn docx_heading_by_styles_xml_name() {
        let dir = tempfile::tempdir().unwrap();
        let styles = r#"<w:style w:type="paragraph" w:styleId="berschrift1"><w:name w:val="heading 1"/></w:style><w:style w:type="paragraph" w:styleId="Titel"><w:name w:val="Title"/></w:style><w:style w:type="paragraph" w:styleId="X4"><w:name w:val="  Heading   4 "/></w:style>"#;
        let body = [para(Some("berschrift1"), "Inhalt"), para(None, "Text"), para(Some("Titel"), "Bericht"), para(Some("X4"), "Vier")].concat();
        let p = hand_docx(dir.path(), &body, Some(styles));
        assert_eq!(extract(&p, 0, u64::MAX).unwrap().0, "# Inhalt\nText\n# Bericht\n#### Vier\n");
    }

    /// (iv) no styles.xml: the built-in ids still mark headings.
    #[test]
    fn docx_heading_without_styles_xml() {
        let dir = tempfile::tempdir().unwrap();
        let body = [para(Some("Heading2"), "Two"), para(Some("heading9"), "Nine"), para(Some("Title"), "T"), para(None, "x")].concat();
        let p = hand_docx(dir.path(), &body, None);
        assert_eq!(extract(&p, 0, u64::MAX).unwrap().0, "## Two\n###### Nine\n# T\nx\n");
        // A malformed styles.xml falls back the same way.
        let p = hand_docx(dir.path(), &body, Some("<w:style><w:name"));
        assert_eq!(extract(&p, 0, u64::MAX).unwrap().0, "## Two\n###### Nine\n# T\nx\n");
    }

    /// (v) unknown styles, table cells and empty headings get no prefix.
    #[test]
    fn docx_no_prefix_for_unknown_style_table_or_empty_heading() {
        let dir = tempfile::tempdir().unwrap();
        let styles = r#"<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style><w:style w:type="paragraph" w:styleId="Fancy"><w:name w:val="Fancy heading"/></w:style>"#;
        let cell = |t: &str| format!("<w:tc>{}</w:tc>", para(Some("Heading1"), t));
        let body = [
            para(Some("Fancy"), "plain"),
            para(Some("Heading10"), "ten"),
            format!("<w:tbl><w:tr>{}{}</w:tr></w:tbl>", cell("a"), cell("b")),
            para(Some("Heading1"), ""),
            para(Some("Heading1"), "end"),
        ]
        .concat();
        let p = hand_docx(dir.path(), &body, Some(styles));
        assert_eq!(extract(&p, 0, u64::MAX).unwrap().0, "plain\nten\na\tb\n\n# end\n");
    }

    /// (vi) a docx with no headings reads exactly as 5f0dcda's reader did.
    #[test]
    fn docx_without_headings_reads_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let styles = r#"<w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#;
        let body = [
            para(Some("Normal"), " Intro "),
            para(None, "Second &amp; third"),
            "<w:p/><w:p></w:p>".to_string(),
            format!("<w:tbl><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>", para(None, "a"), para(None, "b")),
            para(Some("Code"), "  x = 1  "),
        ]
        .concat();
        let p = hand_docx(dir.path(), &body, Some(styles));
        assert_eq!(extract(&p, 0, u64::MAX).unwrap().0, "Intro\nSecond & third\n\na\tb\n  x = 1\n");
    }

    // --------------------------------------------------- docx-lists-p1

    /// A minimal .docx from a document.xml body and optional styles.xml and
    /// numbering.xml bodies (inside their root elements).
    fn list_docx(dir: &Path, body: &str, styles: Option<&str>, numbering: Option<&str>) -> std::path::PathBuf {
        use std::io::Write;
        let p = dir.join("list.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        let head = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
        let mut parts = vec![("word/document.xml", format!(r#"{head}<w:document xmlns:w="{W_NS}"><w:body>{body}</w:body></w:document>"#))];
        if let Some(st) = styles {
            parts.push(("word/styles.xml", format!(r#"{head}<w:styles xmlns:w="{W_NS}">{st}</w:styles>"#)));
        }
        if let Some(n) = numbering {
            parts.push(("word/numbering.xml", format!(r#"{head}<w:numbering xmlns:w="{W_NS}">{n}</w:numbering>"#)));
        }
        for (name, text) in parts {
            zip.start_file(name, o).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        p
    }

    /// A paragraph with a direct numPr; `ilvl` None leaves w:ilvl out.
    fn item(num_id: &str, ilvl: Option<u32>, text: &str) -> String {
        let lvl = ilvl.map(|l| format!(r#"<w:ilvl w:val="{l}"/>"#)).unwrap_or_default();
        format!(r#"<w:p><w:pPr><w:numPr>{lvl}<w:numId w:val="{num_id}"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
    }

    /// An abstractNum of one numFmt for levels 0-2, `start` on level 0.
    fn abstract_num(id: u32, fmt: &str, start: u32) -> String {
        let lvls: String = (0..3)
            .map(|l| {
                let s = if l == 0 { start } else { 1 };
                format!(r#"<w:lvl w:ilvl="{l}"><w:start w:val="{s}"/><w:numFmt w:val="{fmt}"/><w:lvlText w:val="x"/></w:lvl>"#)
            })
            .collect();
        format!(r#"<w:abstractNum w:abstractNumId="{id}"><w:multiLevelType w:val="hybridMultilevel"/>{lvls}</w:abstractNum>"#)
    }

    /// abstractNum 10 bullet, 20 decimal, 30 lowerRoman starting at 5, 40
    /// "none"; num 1 -> 10, 2 -> 20, 3 -> 30, 4 -> 20 with a startOverride
    /// of 7 on level 0, 5 -> 40, 6 -> 20.
    fn numbering_xml() -> String {
        [
            abstract_num(10, "bullet", 1),
            abstract_num(20, "decimal", 1),
            abstract_num(30, "lowerRoman", 5),
            abstract_num(40, "none", 1),
            r#"<w:num w:numId="1"><w:abstractNumId w:val="10"/></w:num>"#.to_string(),
            r#"<w:num w:numId="2"><w:abstractNumId w:val="20"/></w:num>"#.to_string(),
            r#"<w:num w:numId="3"><w:abstractNumId w:val="30"/></w:num>"#.to_string(),
            r#"<w:num w:numId="4"><w:abstractNumId w:val="20"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="7"/></w:lvlOverride></w:num>"#.to_string(),
            r#"<w:num w:numId="5"><w:abstractNumId w:val="40"/></w:num>"#.to_string(),
            r#"<w:num w:numId="6"><w:abstractNumId w:val="20"/></w:num>"#.to_string(),
        ]
        .concat()
    }

    fn read_text(p: &Path) -> String {
        extract(p, 0, u64::MAX).unwrap().0
    }

    /// (i) bullets with a sub-item, a decimal list, and a paragraph between
    /// two items of the same decimal list, which keeps counting.
    #[test]
    fn docx_list_paragraphs_read_as_markdown_items() {
        let dir = tempfile::tempdir().unwrap();
        let body = [
            para(None, "Intro"),
            item("1", Some(0), "a"),
            item("1", Some(1), "a1"),
            item("1", None, "b"),
            item("2", Some(0), "one"),
            item("2", Some(0), "two"),
            para(None, "middle"),
            item("2", Some(0), "three"),
            para(None, "end"),
        ]
        .concat();
        let p = list_docx(dir.path(), &body, None, Some(&numbering_xml()));
        assert_eq!(read_text(&p), "Intro\n\n- a\n  - a1\n- b\n1. one\n2. two\n\nmiddle\n\n3. three\n\nend\n");
    }

    /// (ii) numbering through the paragraph style; a direct numId "0" on a
    /// paragraph of that style switches it off.
    #[test]
    fn docx_list_from_paragraph_style() {
        let dir = tempfile::tempdir().unwrap();
        let styles = r#"<w:style w:type="paragraph" w:styleId="ListBullet"><w:name w:val="List Bullet"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style><w:style w:type="paragraph" w:styleId="ListNumber2"><w:name w:val="List Number 2"/><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr></w:style>"#;
        let off = r#"<w:p><w:pPr><w:pStyle w:val="ListBullet"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="0"/></w:numPr></w:pPr><w:r><w:t>not an item</w:t></w:r></w:p>"#;
        let body = [para(Some("ListBullet"), "x"), para(Some("ListNumber2"), "x1"), para(Some("ListBullet"), "y"), off.to_string()].concat();
        let p = list_docx(dir.path(), &body, Some(styles), Some(&numbering_xml()));
        assert_eq!(read_text(&p), "- x\n  1. x1\n- y\n\nnot an item\n");
    }

    /// (iii) no numbering.xml, or a malformed one: every item is a bullet.
    #[test]
    fn docx_list_without_numbering_xml_is_bullets() {
        let dir = tempfile::tempdir().unwrap();
        let body = [item("2", Some(0), "one"), item("2", Some(1), "sub"), item("9", Some(0), "two")].concat();
        let p = list_docx(dir.path(), &body, None, None);
        assert_eq!(read_text(&p), "- one\n  - sub\n- two\n");
        let p = list_docx(dir.path(), &body, None, Some("<w:num><w:abstractNumId"));
        assert_eq!(read_text(&p), "- one\n  - sub\n- two\n");
        // A numId or level numbering.xml does not have is a bullet too.
        let p = list_docx(dir.path(), &[item("2", Some(0), "one"), item("2", Some(5), "deep"), item("77", Some(0), "x")].concat(), None, Some(&numbering_xml()));
        assert_eq!(read_text(&p), "1. one\n   - deep\n- x\n");
    }

    /// (iv) w:start and w:startOverride give the first number; any format
    /// that is not a bullet is written in decimal; "none" reads as text.
    #[test]
    fn docx_list_start_and_start_override() {
        let dir = tempfile::tempdir().unwrap();
        let body = [
            item("3", Some(0), "v"),
            item("3", Some(0), "vi"),
            para(None, "p"),
            item("4", Some(0), "seven"),
            item("4", Some(0), "eight"),
            para(None, "q"),
            item("5", Some(0), "no marker"),
        ]
        .concat();
        let p = list_docx(dir.path(), &body, None, Some(&numbering_xml()));
        assert_eq!(read_text(&p), "5. v\n6. vi\n\np\n\n7. seven\n8. eight\n\nq\nno marker\n");
    }

    /// An item restarts the deeper levels of its own list; nesting skips
    /// no level, and a wide number nests its children at its text column.
    #[test]
    fn docx_list_levels_restart_and_nest() {
        let dir = tempfile::tempdir().unwrap();
        let mut body = vec![
            item("6", Some(0), "a"),
            item("6", Some(1), "a.1"),
            item("6", Some(1), "a.2"),
            item("6", Some(0), "b"),
            item("6", Some(1), "b.1"),
            item("1", Some(2), "skips a level"),
            para(None, "p"),
            item("1", Some(1), "no parent"),
        ];
        for i in 1..=10 {
            body.push(item("2", Some(0), &format!("n{i}")));
        }
        body.push(item("1", Some(1), "under ten"));
        let p = list_docx(dir.path(), &body.concat(), None, Some(&numbering_xml()));
        assert_eq!(
            read_text(&p),
            "1. a\n   1. a.1\n   2. a.2\n2. b\n   1. b.1\n      - skips a level\n\np\n\n- no parent\n\
             1. n1\n2. n2\n3. n3\n4. n4\n5. n5\n6. n6\n7. n7\n8. n8\n9. n9\n10. n10\n    - under ten\n"
        );
    }

    /// (v) a numPr only inside w:pPrChange, a table cell with a numPr and a
    /// heading with a numPr read as they did before lists were read.
    #[test]
    fn docx_list_ignored_in_pprchange_table_and_heading() {
        let dir = tempfile::tempdir().unwrap();
        let changed = r#"<w:p><w:pPr><w:pPrChange w:id="1" w:author="x"><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr></w:pPrChange></w:pPr><w:r><w:t>was a list</w:t></w:r></w:p>"#;
        let heading = r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Numbered heading</w:t></w:r></w:p>"#;
        let body = [
            changed.to_string(),
            format!("<w:tbl><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>", item("1", Some(0), "cell"), item("2", Some(0), "c2")),
            heading.to_string(),
            para(None, "end"),
        ]
        .concat();
        let p = list_docx(dir.path(), &body, None, Some(&numbering_xml()));
        assert_eq!(read_text(&p), "was a list\ncell\tc2\n# Numbered heading\nend\n");
    }

    /// (vii) a docx temur wrote before lists had numbering (the 2020529
    /// writer: a literal marker run and an indent, no numPr) reads as before.
    #[test]
    fn docx_old_temur_list_reads_as_typed_markers() {
        let dir = tempfile::tempdir().unwrap();
        let old = |m: &str, t: &str| format!(r#"<w:p><w:pPr><w:ind w:left="720"/></w:pPr><w:r><w:t xml:space="preserve">{m}</w:t></w:r><w:r><w:t xml:space="preserve">{t}</w:t></w:r></w:p>"#);
        let body = [para(None, "Intro"), old("- ", "item"), old("- ", "other"), old("3. ", "three")].concat();
        let p = list_docx(dir.path(), &body, Some(&DOCX_STYLES[DOCX_STYLES.find("<w:style ").unwrap()..DOCX_STYLES.rfind("</w:styles>").unwrap()]), None);
        assert_eq!(read_text(&p), "Intro\n- item\n- other\n3. three\n");
    }

    /// FNV-1a 64 of a file's bytes, for pinning a whole file against what
    /// 2020529 wrote (measured there: release-logs/docx-lists-p1).
    fn fnv(b: &[u8]) -> u64 {
        b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| (h ^ u64::from(x)).wrapping_mul(0x0100_0000_01b3))
    }

    /// (ilvl, numId, text) for each body paragraph of a written docx;
    /// ("", "", text) for one without a numPr. Read from the XML here, not
    /// through the reader under test.
    fn doc_list_paragraphs(p: &Path) -> Vec<(String, String, String)> {
        use quick_xml::events::Event;
        let xml = zip_entry_to_string(p, "word/document.xml").unwrap();
        let mut r = quick_xml::Reader::from_str(&xml);
        let (mut out, mut lvl, mut id, mut text, mut in_t) = (Vec::new(), String::new(), String::new(), String::new(), false);
        loop {
            match r.read_event().unwrap() {
                Event::Eof => break,
                Event::Start(e) if e.local_name().as_ref() == b"p" => {
                    lvl.clear();
                    id.clear();
                    text.clear();
                }
                Event::Start(e) if e.local_name().as_ref() == b"t" => in_t = true,
                Event::Empty(e) if e.local_name().as_ref() == b"ilvl" => lvl = attr(&e, b"val").unwrap(),
                Event::Empty(e) if e.local_name().as_ref() == b"numId" => id = attr(&e, b"val").unwrap(),
                Event::Text(t) if in_t => text.push_str(&t.decode().unwrap()),
                Event::End(e) if e.local_name().as_ref() == b"t" => in_t = false,
                Event::End(e) if e.local_name().as_ref() == b"p" => out.push((lvl.clone(), id.clone(), text.clone())),
                _ => {}
            }
        }
        out
    }

    /// numId -> (numFmt of the level asked, startOverride of that level),
    /// from a written docx's numbering.xml, by plain string search.
    fn num_format(p: &Path, num_id: &str, lvl: &str) -> (String, Option<String>) {
        let xml = zip_entry_to_string(p, "word/numbering.xml").unwrap();
        let after = |hay: &str, pat: &str| hay[hay.find(pat).unwrap_or_else(|| panic!("{pat}")) + pat.len()..].to_string();
        let num = after(&xml, &format!(r#"<w:num w:numId="{num_id}">"#));
        let num = &num[..num.find("</w:num>").unwrap()];
        let abs = after(num, r#"<w:abstractNumId w:val=""#);
        let abs = &abs[..abs.find('"').unwrap()];
        let a = after(&xml, &format!(r#"<w:abstractNum w:abstractNumId="{abs}">"#));
        let l = after(&a, &format!(r#"<w:lvl w:ilvl="{lvl}">"#));
        let f = after(&l, r#"<w:numFmt w:val=""#);
        let over = num
            .find(&format!(r#"<w:lvlOverride w:ilvl="{lvl}"><w:startOverride w:val=""#))
            .map(|_| {
                let o = after(num, r#"<w:startOverride w:val=""#);
                o[..o.find('"').unwrap()].to_string()
            });
        (f[..f.find('"').unwrap()].to_string(), over)
    }

    fn zip_names(p: &Path) -> Vec<String> {
        let a = zip::ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();
        a.file_names().map(str::to_string).collect()
    }

    /// (vi) Markdown with a nested bullet list and a numbered list from 3:
    /// real Word list paragraphs, the right numbering per numId, and the
    /// same list text back on read.
    #[test]
    fn docx_list_write_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("l.docx");
        let md = "Intro\n\n- a\n  - a1\n- b\n\n3. three\n4. four\n\nEnd\n";
        write_markdown_as_docx(&p, md).unwrap();
        let s = |v: &str| v.to_string();
        assert_eq!(
            doc_list_paragraphs(&p),
            [
                (s(""), s(""), s("Intro")),
                (s("0"), s("1"), s("a")),
                (s("1"), s("2"), s("a1")),
                (s("0"), s("1"), s("b")),
                (s("0"), s("3"), s("three")),
                (s("0"), s("3"), s("four")),
                (s(""), s(""), s("End")),
            ]
        );
        // No marker run and no w:ind on a list paragraph.
        let xml = zip_entry_to_string(&p, "word/document.xml").unwrap();
        assert!(!xml.contains("<w:ind") && !xml.contains(">- <") && !xml.contains(">3. <"), "{xml}");
        assert_eq!(num_format(&p, "1", "0"), (s("bullet"), None));
        assert_eq!(num_format(&p, "2", "1"), (s("bullet"), None));
        assert_eq!(num_format(&p, "3", "0"), (s("decimal"), Some(s("3"))));
        assert_eq!(read_text(&p), "Intro\n\n- a\n  - a1\n- b\n3. three\n4. four\n\nEnd\n");
        // ... and the read text writes back to the same list paragraphs.
        let q = dir.path().join("q.docx");
        write_markdown_as_docx(&q, &read_text(&p)).unwrap();
        assert_eq!(doc_list_paragraphs(&q), doc_list_paragraphs(&p));
    }

    /// The numbering part, its relationship and its content type, only with
    /// a list; every numbered list restarts with its own startOverride.
    #[test]
    fn docx_list_write_numbering_part() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("l.docx");
        write_markdown_as_docx(&p, "1. a\n2. b\n\npara\n\n1. c\n   1. c1\n").unwrap();
        assert_eq!(zip_names(&p), ["[Content_Types].xml", "_rels/.rels", "word/_rels/document.xml.rels", "word/document.xml", "word/styles.xml", "word/numbering.xml"]);
        assert!(zip_entry_to_string(&p, "[Content_Types].xml").unwrap().contains(r#"<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>"#));
        assert!(zip_entry_to_string(&p, "word/_rels/document.xml.rels").unwrap().contains(r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml""#));
        let s = |v: &str| v.to_string();
        assert_eq!(num_format(&p, "1", "0"), (s("decimal"), Some(s("1"))));
        assert_eq!(num_format(&p, "2", "0"), (s("decimal"), Some(s("1"))));
        assert_eq!(num_format(&p, "3", "1"), (s("decimal"), Some(s("1"))));
        let xml = zip_entry_to_string(&p, "word/numbering.xml").unwrap();
        for lvl in 0..9 {
            let left = 720 * (lvl + 1);
            assert_eq!(xml.matches(&format!(r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/>"#)).count(), 2);
            assert_eq!(xml.matches(&format!(r#"<w:ind w:left="{left}" w:hanging="360"/>"#)).count(), 2);
        }
        assert_eq!(read_text(&p), "1. a\n2. b\n\npara\n\n1. c\n   1. c1\n");
        // Deeper than nine levels stays on level 8.
        let deep: String = (0..11).map(|d| format!("{}- d{d}\n", "  ".repeat(d))).collect();
        write_markdown_as_docx(&p, &deep).unwrap();
        let lv: Vec<String> = doc_list_paragraphs(&p).into_iter().map(|(l, _, _)| l).collect();
        assert_eq!(lv, ["0", "1", "2", "3", "4", "5", "6", "7", "8", "8", "8"]);
    }

    /// A nested list numbered from 3 reads back after a blank line, so the
    /// write keeps it a list rather than more of its parent's text.
    #[test]
    fn docx_list_nested_numbered_from_three_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("l.docx");
        write_markdown_as_docx(&p, "- a\n\n  3. x\n  4. y\n- b\n").unwrap();
        let text = read_text(&p);
        assert_eq!(text, "- a\n\n  3. x\n  4. y\n- b\n");
        let q = dir.path().join("q.docx");
        write_markdown_as_docx(&q, &text).unwrap();
        assert_eq!(doc_list_paragraphs(&q), doc_list_paragraphs(&p));
    }

    /// Reads `p`, writes the read text to a fresh docx beside it, and returns
    /// (the read text, the copy's paragraphs, the copy's read text).
    fn read_write_read(p: &Path) -> (String, Vec<(String, String, String)>, String) {
        let text = read_text(p);
        let q = p.with_file_name("copy.docx");
        write_markdown_as_docx(&q, &text).unwrap();
        (text, doc_list_paragraphs(&q), read_text(&q))
    }

    /// Ruling 2e (a), D1: a Word list followed by a plain paragraph goes
    /// read -> write -> read with the paragraph still its own paragraph (no
    /// numPr in the copy) and the item's text unchanged.
    #[test]
    fn docx_list_then_paragraph_stays_apart_on_write_back() {
        let dir = tempfile::tempdir().unwrap();
        let body = [item("1", Some(0), "Read the safety handbook."), para(None, "On the first day, follow these steps.")].concat();
        let p = list_docx(dir.path(), &body, None, Some(&numbering_xml()));
        let (text, copy, again) = read_write_read(&p);
        let s = |v: &str| v.to_string();
        assert_eq!(copy, [(s("0"), s("1"), s("Read the safety handbook.")), (s(""), s(""), s("On the first day, follow these steps."))]);
        assert_eq!(again, text);
    }

    /// Ruling 2e (b), D1: a numbered list that resumes at 3 after a
    /// paragraph stays a list on write-back.
    #[test]
    fn docx_numbered_list_resuming_at_three_stays_a_list() {
        let dir = tempfile::tempdir().unwrap();
        let body = [item("2", Some(0), "one"), item("2", Some(0), "two"), para(None, "between"), item("2", Some(0), "three")].concat();
        let p = list_docx(dir.path(), &body, None, Some(&numbering_xml()));
        let (text, copy, again) = read_write_read(&p);
        assert_eq!(text, "1. one\n2. two\n\nbetween\n\n3. three\n");
        let (lvl, id, t) = &copy[3];
        assert_eq!((lvl.as_str(), t.as_str()), ("0", "three"));
        assert!(!id.is_empty());
        assert_eq!(num_format(&p.with_file_name("copy.docx"), id, "0").1.as_deref(), Some("3"));
        assert_eq!(again, text);
    }

    /// Ruling 2e (c), D1b: a nested numbered list that starts at 2 or more
    /// stays nested on write-back.
    #[test]
    fn docx_nested_numbered_list_from_two_stays_nested() {
        let dir = tempfile::tempdir().unwrap();
        let numbering = numbering_xml() + r#"<w:num w:numId="7"><w:abstractNumId w:val="20"/><w:lvlOverride w:ilvl="1"><w:startOverride w:val="2"/></w:lvlOverride></w:num>"#;
        let body = [item("1", Some(0), "a"), item("7", Some(1), "x"), item("7", Some(1), "y"), item("1", Some(0), "b")].concat();
        let p = list_docx(dir.path(), &body, None, Some(&numbering));
        let (text, copy, again) = read_write_read(&p);
        assert_eq!(text, "- a\n\n  2. x\n  3. y\n- b\n");
        let levels: Vec<(&str, &str)> = copy.iter().map(|(l, _, t)| (l.as_str(), t.as_str())).collect();
        assert_eq!(levels, [("0", "a"), ("1", "x"), ("1", "y"), ("0", "b")]);
        assert_eq!(again, text);
    }

    /// Ruling 2e (d): a table cell with a numPr gets no marker and no blank
    /// line.
    #[test]
    fn docx_table_cell_with_numpr_gets_no_marker_or_blank_line() {
        let dir = tempfile::tempdir().unwrap();
        let body = [
            para(None, "before"),
            format!("<w:tbl><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>", item("1", Some(0), "cell"), item("2", Some(1), "c2")),
            para(None, "after"),
        ]
        .concat();
        let p = list_docx(dir.path(), &body, None, Some(&numbering_xml()));
        assert_eq!(read_text(&p), "before\ncell\tc2\nafter\n");
    }

    /// 2a: depth and list id per item; a nested list is a list of its own.
    #[test]
    fn markdown_blocks_keep_list_depth_and_id() {
        let got: Vec<(Option<u64>, u32, u32, String)> = markdown_blocks("- a\n  - a1\n    1. x\n- b\n\npara\n\n5. five\n")
            .iter()
            .filter_map(|b| match b {
                Block::Item(i) => Some((i.number, i.depth, i.list, runs_text(&i.runs))),
                _ => None,
            })
            .collect();
        let s = |v: &str| v.to_string();
        assert_eq!(got, [(None, 0, 0, s("a")), (None, 1, 1, s("a1")), (Some(1), 2, 2, s("x")), (None, 0, 0, s("b")), (Some(5), 0, 3, s("five"))]);
    }

    /// Each block as (kind, text), for the comment-line tests.
    fn block_summary(md: &str) -> Vec<(String, String)> {
        markdown_blocks(md)
            .iter()
            .map(|b| match b {
                Block::Heading(l, r) => (format!("h{l}"), runs_text(r)),
                Block::Paragraph(r) => ("p".to_string(), runs_text(r)),
                Block::Code(c) => ("code".to_string(), c.join("\n")),
                Block::Item(i) => ("item".to_string(), runs_text(&i.runs)),
            })
            .collect()
    }

    /// cleanup-p1 A2: an HTML comment line before a heading is dropped and
    /// the heading stays a heading (it joined the heading's text before).
    /// Control: fails on c7c08c6.
    #[test]
    fn markdown_blocks_drop_a_comment_line_before_a_heading() {
        let s = |k: &str, t: &str| (k.to_string(), t.to_string());
        assert_eq!(block_summary("<!-- note -->\n# Title\n\ntext\n"), [s("h1", "Title"), s("p", "text")]);
        assert_eq!(block_summary("intro\n\n<!-- a\nb -->\n## Two\n"), [s("p", "intro"), s("h2", "Two")]);
    }

    /// cleanup-p1 A2: a comment line and a heading, for the writer tests.
    /// The body line is the longer one: a PDF read takes the body size from
    /// the line with the most text.
    const A2_MD: &str = "<!-- note -->\n# Title\n\nThe body text of the page.\n";

    /// cleanup-p1 A2: the PDF writer, read back. Control: fails on c7c08c6.
    #[test]
    fn pdf_writer_drops_a_comment_line_before_a_heading() {
        assert_eq!(lines(&round_trip("pdf", A2_MD)), ["# Title", "The body text of the page."]);
    }

    /// cleanup-p1 A2: the docx writer, read back and by paragraph style.
    /// Control: fails on c7c08c6.
    #[test]
    fn docx_writer_drops_a_comment_line_before_a_heading() {
        let md = A2_MD;
        assert_eq!(lines(&round_trip("docx", md)), ["# Title", "The body text of the page."]);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.docx");
        write_markdown_as_docx(&p, md).unwrap();
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(doc_paragraph_styles(&p), [s("Heading1", "Title"), s("", "The body text of the page.")]);
    }

    /// cleanup-p1 A2 follow-up (independent check): a comment line indented
    /// 1-3 spaces is dropped whole; its indent no longer reaches the
    /// heading. Control: fails on 6ca38d2 ("  Title") and on c7c08c6.
    #[test]
    fn markdown_blocks_drop_an_indented_comment_line() {
        let s = |k: &str, t: &str| (k.to_string(), t.to_string());
        assert_eq!(
            block_summary("  <!-- note -->\n# Title\n\nThe body text of the page.\n"),
            [s("h1", "Title"), s("p", "The body text of the page.")]
        );
        assert_eq!(block_summary("   <!-- note -->\n# Title\n"), [s("h1", "Title")]);
    }

    /// cleanup-p1 A2 follow-up (independent check): a non-comment HTML block
    /// in a container, whose later line is indented by a tab, keeps
    /// c7c08c6's text order. Control: fails on 6ca38d2, passes on c7c08c6.
    #[test]
    fn markdown_blocks_html_in_a_container_keeps_its_order() {
        let s = |k: &str, t: &str| (k.to_string(), t.to_string());
        assert_eq!(block_summary("> <div>\n>\tx</div>\n\n# T\n"), [s("h1", "<div>\n  x</div>\nT")]);
        assert_eq!(block_summary("-\t<div>\n \tx</div>\n\n# T\n"), [s("item", "<div>\nx</div>\n"), s("h1", "T")]);
    }

    /// cleanup-p1 A2: HTML that is not a whole comment line keeps the
    /// blocks c7c08c6 gave it. Passes before and after the fix.
    #[test]
    fn markdown_blocks_other_html_unchanged() {
        let got: Vec<Vec<(String, String)>> = [
            "<div>x</div>\n# T\n",
            "<!-- c --> tail\n# T\n",
            "a <!-- c --> b\n\n# T\n",
            "# T\n\n<br>\n\ntext\n",
        ]
        .iter()
        .map(|md| block_summary(md))
        .collect();
        assert_eq!(
            format!("{got:?}"),
            "[[(\"p\", \"<div>x</div>\\n# T\\n\")], [(\"h1\", \"<!-- c --> tail\\nT\")], [(\"p\", \"a <!-- c --> b\"), (\"h1\", \"T\")], [(\"h1\", \"T\"), (\"p\", \"<br>\\ntext\")]]"
        );
    }

    /// (viii) a document with no list items writes byte for byte what
    /// 2020529 wrote: the five parts, the same bytes.
    #[test]
    fn docx_without_lists_writes_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("n.docx");
        write_markdown_as_docx(&p, "# Notes\n\nPlain *em* and **bold** with `code` & <tags>.\n\n## Two\n\n```\nlet x = 1;\n```\n\nLast line.\n").unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!((b.len(), fnv(&b)), (1905, 0xc449_a6b4_fa53_e923));
        assert_eq!(zip_names(&p), ["[Content_Types].xml", "_rels/.rels", "word/_rels/document.xml.rels", "word/document.xml", "word/styles.xml"]);
    }

    /// 2a: the PDF writer's output for a nested list is byte for byte what
    /// 2020529 wrote.
    #[test]
    fn pdf_nested_list_writes_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("n.pdf");
        write_markdown_as_pdf(&p, "# Title\n\nText.\n\n- a\n  - a1\n    - a1x\n- b\n\n3. three\n4. four\n   1. sub\n\nAfter.\n").unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!((b.len(), fnv(&b)), (1130, 0x9ce5_401e_42cd_a361));
    }

    #[test]
    fn pdf_line_breaks_become_paragraphs() {
        assert_eq!(lines(&round_trip("pdf", "A\nB\nC\n")), ["A", "B", "C"]);
    }

    // ------------------------------------------------- docx-format-p1

    /// Character styles for the bold/italic tests: Word's Strong and
    /// Emphasis, a style based on Strong, one that turns Strong's bold off,
    /// a basedOn loop, and a bold PARAGRAPH style.
    const FMT_STYLES: &str = concat!(
        r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#,
        r#"<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:rPr><w:b/></w:rPr></w:style>"#,
        r#"<w:style w:type="paragraph" w:styleId="BoldPara"><w:name w:val="Bold Para"/><w:rPr><w:b/></w:rPr></w:style>"#,
        r#"<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/></w:style>"#,
        r#"<w:style w:type="character" w:styleId="Strong"><w:name w:val="Strong"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:b/><w:bCs/></w:rPr></w:style>"#,
        r#"<w:style w:type="character" w:styleId="Emphasis"><w:name w:val="Emphasis"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:i/><w:iCs/></w:rPr></w:style>"#,
        r#"<w:style w:type="character" w:styleId="MyStrong"><w:name w:val="My Strong"/><w:basedOn w:val="Strong"/></w:style>"#,
        r#"<w:style w:type="character" w:styleId="NotBold"><w:name w:val="Not Bold"/><w:basedOn w:val="Strong"/><w:rPr><w:b w:val="0"/></w:rPr></w:style>"#,
        r#"<w:style w:type="character" w:styleId="LoopA"><w:name w:val="Loop A"/><w:basedOn w:val="LoopB"/></w:style>"#,
        r#"<w:style w:type="character" w:styleId="LoopB"><w:name w:val="Loop B"/><w:basedOn w:val="LoopA"/></w:style>"#,
        r#"<w:style w:type="character" w:styleId="CsOnly"><w:name w:val="Cs Only"/><w:rPr><w:bCs/><w:iCs/></w:rPr></w:style>"#,
    );

    /// One run; `rpr` is the inside of its w:rPr, "" for none.
    fn frun(rpr: &str, text: &str) -> String {
        let rpr = if rpr.is_empty() { String::new() } else { format!("<w:rPr>{rpr}</w:rPr>") };
        format!(r#"<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>"#)
    }

    /// A paragraph of runs; `ppr` is the inside of its w:pPr, "" for none.
    fn fpara(ppr: &str, runs: &[String]) -> String {
        let ppr = if ppr.is_empty() { String::new() } else { format!("<w:pPr>{ppr}</w:pPr>") };
        format!("<w:p>{ppr}{}</w:p>", runs.concat())
    }

    /// The step-1a probe (release-logs/docx-format-p1/probe/gen_probe.py),
    /// the same document.xml body.
    fn probe_body() -> String {
        let (b, i) = ("<w:b/>", "<w:i/>");
        [
            fpara(r#"<w:pStyle w:val="Heading1"/>"#, &[frun("", "Probe heading with "), frun(b, "bold"), frun("", " inside")]),
            fpara("", &[frun("", "01 bold phrase: the "), frun(b, "quick brown"), frun("", " fox.")]),
            fpara("", &[frun("", "02 italic phrase: the "), frun(i, "lazy dog"), frun("", " sleeps.")]),
            fpara("", &[frun("", "03 bold-italic word: a "), frun("<w:b/><w:i/>", "very"), frun("", " big cat.")]),
            fpara("", &[frun("", "04 split bold: go to the "), frun(b, "loading "), frun(b, "bay"), frun("", " now.")]),
            fpara("", &[frun("", "05 trailing space: "), frun(b, "word "), frun("", "then plain.")]),
            fpara("", &[frun("", "06 val 0: "), frun(r#"<w:b w:val="0"/>"#, "not bold zero"), frun("", " end.")]),
            fpara("", &[frun("", "07 val false: "), frun(r#"<w:b w:val="false"/>"#, "not bold false"), frun("", " end.")]),
            fpara("", &[frun("", "08 Strong style: "), frun(r#"<w:rStyle w:val="Strong"/>"#, "strong text"), frun("", " end.")]),
            fpara("", &[frun("", "09 Emphasis style: "), frun(r#"<w:rStyle w:val="Emphasis"/>"#, "emphasis text"), frun("", " end.")]),
            fpara(r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#, &[frun("", "10 list item with "), frun(b, "bold"), frun("", " inside.")]),
            format!(
                "<w:tbl><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>",
                fpara("", &[frun("", "11 cell with "), frun(b, "bold"), frun("", " inside")]),
                fpara("", &[frun("", "plain cell")])
            ),
            fpara("", &[frun("", "12 literal: 5 * 3 and a_b")]),
        ]
        .concat()
    }

    const PROBE_READ: &str = "# Probe heading with bold inside\n\
        01 bold phrase: the **quick brown** fox.\n\
        02 italic phrase: the *lazy dog* sleeps.\n\
        03 bold-italic word: a ***very*** big cat.\n\
        04 split bold: go to the **loading bay** now.\n\
        05 trailing space: **word** then plain.\n\
        06 val 0: not bold zero end.\n\
        07 val false: not bold false end.\n\
        08 Strong style: **strong text** end.\n\
        09 Emphasis style: *emphasis text* end.\n\
        \n\
        - 10 list item with **bold** inside.\n\
        \n\
        11 cell with bold inside\tplain cell\n\
        12 literal: 5 * 3 and a_b\n";

    fn fmt_docx(dir: &Path, body: &str) -> std::path::PathBuf {
        list_docx(dir, body, Some(FMT_STYLES), Some(&numbering_xml()))
    }

    /// 2d: every step-1a case reads as the rulings say: markers on body and
    /// list text, merged over split runs, whitespace outside them; none for
    /// val 0/false, in the heading or in the table cell; the literal "*"
    /// and "_" left as they are (ruling (q)).
    #[test]
    fn docx_format_probe_reads_bold_and_italic_as_markdown() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_text(&fmt_docx(dir.path(), &probe_body())), PROBE_READ);
    }

    /// 2a: w:val "0", "false" and "off" are not bold or italic; w:bCs and
    /// w:iCs alone (direct or through a style) do not count; neither does the
    /// paragraph mark's w:rPr nor a bold paragraph style.
    #[test]
    fn docx_format_off_values_and_complex_script_only_stay_plain() {
        let dir = tempfile::tempdir().unwrap();
        let body = [
            fpara("", &[frun(r#"<w:b w:val="0"/><w:i w:val="0"/>"#, "zero "), frun(r#"<w:b w:val="false"/><w:i w:val="false"/>"#, "false "), frun(r#"<w:b w:val="off"/><w:i w:val="off"/>"#, "off")]),
            fpara("", &[frun("<w:bCs/>", "cs bold "), frun("<w:iCs/>", "cs italic "), frun(r#"<w:rStyle w:val="CsOnly"/>"#, "cs style")]),
            fpara("<w:rPr><w:b/><w:i/></w:rPr>", &[frun("", "mark only")]),
            fpara(r#"<w:pStyle w:val="BoldPara"/>"#, &[frun("", "bold paragraph style")]),
        ]
        .concat();
        assert_eq!(
            read_text(&fmt_docx(dir.path(), &body)),
            "zero false off\ncs bold cs italic cs style\nmark only\nbold paragraph style\n"
        );
    }

    /// 2a: "1", "true" and "on" are on; a style's bold comes through its
    /// basedOn chain; a direct w:b w:val="0" turns a bold style off; a
    /// basedOn loop ends without bold.
    #[test]
    fn docx_format_on_values_and_character_style_chain() {
        let dir = tempfile::tempdir().unwrap();
        let body = [
            fpara("", &[frun(r#"<w:b w:val="1"/>"#, "one"), frun("", " "), frun(r#"<w:b w:val="true"/>"#, "true"), frun("", " "), frun(r#"<w:i w:val="on"/>"#, "on")]),
            fpara("", &[frun(r#"<w:rStyle w:val="MyStrong"/>"#, "based"), frun("", " "), frun(r#"<w:rStyle w:val="NotBold"/>"#, "unbolded"), frun("", " "), frun(r#"<w:rStyle w:val="LoopA"/>"#, "loop")]),
            fpara("", &[frun(r#"<w:rStyle w:val="Strong"/><w:b w:val="0"/>"#, "direct off"), frun("", " "), frun(r#"<w:rStyle w:val="Emphasis"/><w:b/>"#, "both"), frun("", " "), frun(r#"<w:rStyle w:val="Missing"/>"#, "unknown")]),
        ]
        .concat();
        assert_eq!(
            read_text(&fmt_docx(dir.path(), &body)),
            "**one** **true** *on*\n**based** unbolded loop\ndirect off ***both*** unknown\n"
        );
    }

    /// 2a: the w:rPr inside a w:rPrChange is the run's OLD formatting.
    #[test]
    fn docx_format_ignores_rprchange() {
        let dir = tempfile::tempdir().unwrap();
        let chg = |inner: &str| format!(r#"<w:rPrChange w:id="1" w:author="a"><w:rPr>{inner}</w:rPr></w:rPrChange>"#);
        let body = [
            fpara("", &[frun("", "was "), frun(&chg("<w:b/>"), "bold"), frun("", " once")]),
            fpara("", &[frun("", "now "), frun(&format!("<w:b/>{}", chg("<w:i/>")), "bold"), frun("", " only")]),
        ]
        .concat();
        assert_eq!(read_text(&fmt_docx(dir.path(), &body)), "was bold once\nnow **bold** only\n");
    }

    /// 2b: whitespace at either edge goes outside the markers, a run of only
    /// whitespace gets none, adjacent runs of equal formatting are one span,
    /// and different formats side by side keep their own markers.
    #[test]
    fn docx_format_whitespace_and_adjacent_runs() {
        let dir = tempfile::tempdir().unwrap();
        let b = "<w:b/>";
        let body = [
            fpara("", &[frun("", "Go "), frun(b, " now "), frun("", "please")]),
            fpara("", &[frun(b, "  start"), frun("", " x")]),
            fpara("", &[frun("", "a"), frun(b, " "), frun("", "b")]),
            fpara("", &[frun(b, "lo"), frun(r#"<w:rStyle w:val="Strong"/>"#, "ad"), frun(b, "ing")]),
            fpara("", &[frun(b, "a"), frun("<w:i/>", "b"), frun(b, "c"), frun("<w:b/><w:i/>", "d")]),
            fpara("", &[frun("", "tail "), frun(b, "end  ")]),
        ]
        .concat();
        assert_eq!(
            read_text(&fmt_docx(dir.path(), &body)),
            "Go  **now** please\n**start** x\na b\n**loading**\n**a***b***c*****d***\ntail **end**\n"
        );
    }

    /// 2c: no markers in headings, code paragraphs or table cells; list
    /// items get them.
    #[test]
    fn docx_format_no_markers_in_heading_code_or_table() {
        let dir = tempfile::tempdir().unwrap();
        let b = "<w:b/>";
        let body = [
            fpara(r#"<w:pStyle w:val="Heading1"/>"#, &[frun(b, "Bold heading")]),
            fpara(r#"<w:pStyle w:val="Code"/>"#, &[frun(b, "    let x = 1;")]),
            format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", fpara("", &[frun(b, "cell")])),
            fpara(r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr>"#, &[frun(b, "step")]),
        ]
        .concat();
        assert_eq!(read_text(&fmt_docx(dir.path(), &body)), "# Bold heading\n    let x = 1;\ncell\n\n1. **step**\n");
    }

    /// (text, FMT bits) spans of each body paragraph of a written docx, equal
    /// neighbours joined, read from the XML here (direct w:b / w:i only, as
    /// temur's writer emits), not through the reader under test.
    fn doc_format_spans(p: &Path) -> Vec<Vec<(String, u8)>> {
        use quick_xml::events::Event;
        let xml = zip_entry_to_string(p, "word/document.xml").unwrap();
        let mut r = quick_xml::Reader::from_str(&xml);
        let (mut out, mut cur, mut f, mut in_t) = (Vec::new(), Vec::new(), 0u8, false);
        loop {
            match r.read_event().unwrap() {
                Event::Eof => break,
                Event::Start(e) if e.local_name().as_ref() == b"p" => cur = Vec::new(),
                Event::Start(e) if e.local_name().as_ref() == b"r" => f = 0,
                Event::Empty(e) if e.local_name().as_ref() == b"b" && on_off(&e) => f |= FMT_BOLD,
                Event::Empty(e) if e.local_name().as_ref() == b"i" && on_off(&e) => f |= FMT_ITALIC,
                Event::Start(e) if e.local_name().as_ref() == b"t" => in_t = true,
                Event::Text(t) if in_t => push_seg(&mut cur, &t.decode().unwrap(), f),
                Event::End(e) if e.local_name().as_ref() == b"t" => in_t = false,
                Event::End(e) if e.local_name().as_ref() == b"p" => out.push(std::mem::take(&mut cur)),
                _ => {}
            }
        }
        out
    }

    /// Only the formatted spans of each paragraph.
    fn formatted(spans: &[Vec<(String, u8)>]) -> Vec<Vec<(String, u8)>> {
        spans.iter().map(|p| p.iter().filter(|(_, f)| *f != 0).cloned().collect()).collect()
    }

    /// 2d: read -> write (the unchanged v0.46.7 writer) puts w:b / w:i on
    /// exactly the intended text, and no "*" reaches the copy's text except
    /// the literal one; read again gives the same text.
    #[test]
    fn docx_format_round_trip_keeps_bold_and_italic_on_the_right_text() {
        let dir = tempfile::tempdir().unwrap();
        let p = fmt_docx(dir.path(), &probe_body());
        let text = read_text(&p);
        let q = p.with_file_name("copy.docx");
        write_markdown_as_docx(&q, &text).unwrap();
        let spans = doc_format_spans(&q);
        let s = |t: &str, f: u8| (t.to_string(), f);
        let (b, i) = (FMT_BOLD, FMT_ITALIC);
        assert_eq!(
            formatted(&spans),
            [
                vec![],
                vec![s("quick brown", b)],
                vec![s("lazy dog", i)],
                vec![s("very", b | i)],
                vec![s("loading bay", b)],
                vec![s("word", b)],
                vec![],
                vec![],
                vec![s("strong text", b)],
                vec![s("emphasis text", i)],
                vec![s("bold", b)],
                vec![],
                vec![],
            ]
        );
        let all: String = spans.iter().flatten().map(|(t, _)| t.as_str()).collect();
        assert_eq!(all.matches('*').count(), 1, "{all}");
        assert_eq!(read_text(&q), text);
    }

    /// 2d: the 2b cases side by side, through the writer.
    #[test]
    fn docx_format_round_trip_of_adjacent_and_edge_runs() {
        let dir = tempfile::tempdir().unwrap();
        let b = "<w:b/>";
        let body = [
            fpara("", &[frun(b, "a"), frun("<w:i/>", "b"), frun(b, "c"), frun("<w:b/><w:i/>", "d")]),
            fpara("", &[frun("", "Go "), frun(b, " now "), frun("", "please")]),
        ]
        .concat();
        let p = fmt_docx(dir.path(), &body);
        let q = p.with_file_name("copy.docx");
        write_markdown_as_docx(&q, &read_text(&p)).unwrap();
        let s = |t: &str, f: u8| (t.to_string(), f);
        assert_eq!(
            doc_format_spans(&q),
            [
                vec![s("a", FMT_BOLD), s("b", FMT_ITALIC), s("c", FMT_BOLD), s("d", FMT_BOLD | FMT_ITALIC)],
                vec![s("Go  ", 0), s("now", FMT_BOLD), s(" please", 0)],
            ]
        );
    }

    /// 2c/2d byte identity: a document without a formatted body run reads
    /// exactly as 0ec9509 (v0.46.7) read it. Formatting only in a heading,
    /// a code paragraph, a table cell, a paragraph mark or a whitespace run,
    /// off values, w:bCs and a w:rPrChange give no markers; literal "*" and
    /// "_" stay as they are. Run against 0ec9509 as the control: it passes
    /// there with the same expected text.
    #[test]
    fn docx_format_unformatted_document_reads_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let b = "<w:b/>";
        let body = [
            fpara(r#"<w:pStyle w:val="Heading1"/>"#, &[frun(b, "Title &amp; "), frun("<w:i/>", "more")]),
            fpara("", &[frun("", "Plain 5 * 3 and a_b, *stars* and __under__ &lt;tag&gt;.")]),
            fpara("", &[frun(r#"<w:b w:val="0"/>"#, "zero "), frun("<w:bCs/>", "cs "), frun(r#"<w:rPrChange w:id="1" w:author="a"><w:rPr><w:b/></w:rPr></w:rPrChange>"#, "changed")]),
            fpara("<w:rPr><w:b/></w:rPr>", &[frun("", "mark"), frun(b, "  "), frun("", "space")]),
            fpara(r#"<w:pStyle w:val="Code"/>"#, &[frun(b, "  code();  ")]),
            format!("<w:tbl><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>", fpara("", &[frun(b, "cell")]), fpara("", &[frun("<w:i/>", "two")])),
            fpara(r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#, &[frun("", "item"), frun(r#"<w:rStyle w:val="Strong"/>"#, " ")]),
            fpara("", &[]),
            fpara("", &[frun("", "  last  ")]),
        ]
        .concat();
        assert_eq!(
            read_text(&fmt_docx(dir.path(), &body)),
            "# Title & more\nPlain 5 * 3 and a_b, *stars* and __under__ <tag>.\nzero cs changed\nmark  space\n  code();\ncell\ttwo\n\n- item\n\nlast\n"
        );
    }

    /// Read one paragraph's runs, write the read text back, and return the
    /// read text and the copy's spans.
    fn read_write_spans(dir: &Path, body: &str) -> (String, Vec<Vec<(String, u8)>>) {
        let p = fmt_docx(dir, body);
        let text = read_text(&p);
        let q = p.with_file_name("copy.docx");
        write_markdown_as_docx(&q, &text).unwrap();
        (text, doc_format_spans(&q))
    }

    /// Step 2 ruling, test 1 (crossline): bold "x." before a letter and
    /// bold ".x" after one cannot be written as Markdown that parses back,
    /// so both paragraphs read with no markers, exactly as before; the
    /// write-back has no bold run and no "*" in its text, and nothing
    /// spreads to the neighbouring paragraph.
    #[test]
    fn docx_format_unparseable_markers_fall_back_to_plain() {
        let dir = tempfile::tempdir().unwrap();
        let b = "<w:b/>";
        let body = [fpara("", &[frun(b, "x."), frun("", "y end")]), fpara("", &[frun("", "a"), frun(b, ".x"), frun("", " end")])].concat();
        let (text, spans) = read_write_spans(dir.path(), &body);
        assert_eq!(text, "x.y end\na.x end\n");
        let s = |t: &str| vec![(t.to_string(), 0u8)];
        assert_eq!(spans, [s("x.y end"), s("a.x end")]);
        // Each alone, too.
        let (text, _) = read_write_spans(dir.path(), &fpara("", &[frun(b, "x."), frun("", "y end")]));
        assert_eq!(text, "x.y end\n");
        // A paragraph falls back whole: its other, parseable span loses its
        // markers too (never part of a paragraph's markers).
        let (text, spans) = read_write_spans(dir.path(), &fpara("", &[frun(b, "ok"), frun("", " and "), frun(b, "x."), frun("", "y")]));
        assert_eq!((text.as_str(), spans), ("ok and x.y\n", vec![s("ok and x.y")]));
    }

    /// Step 2 ruling, tests 2 and 3: every ordered pair of bold, italic and
    /// both with no space between, and every such triple. The two triples
    /// the writer cannot parse (both between bold and italic, either order)
    /// read plain; the other ten and all six pairs keep their markers and
    /// the write-back has the formatting on exactly the intended letters.
    #[test]
    fn docx_format_pairs_and_triples_keep_markers_unless_unparseable() {
        let dir = tempfile::tempdir().unwrap();
        let rpr = |f: u8| match f {
            FMT_BOLD => "<w:b/>",
            FMT_ITALIC => "<w:i/>",
            _ => "<w:b/><w:i/>",
        };
        let all = [FMT_BOLD, FMT_ITALIC, FMT_BOLD | FMT_ITALIC];
        let mut seqs: Vec<Vec<u8>> = Vec::new();
        for &x in &all {
            for &y in &all {
                if x != y {
                    seqs.push(vec![x, y]);
                    for &z in &all {
                        if y != z {
                            seqs.push(vec![x, y, z]);
                        }
                    }
                }
            }
        }
        assert_eq!(seqs.len(), 18);
        let both = FMT_BOLD | FMT_ITALIC;
        let mut plain = 0;
        for seq in &seqs {
            let letters = ["a", "b", "c"];
            let mut runs = vec![frun("", "go ")];
            runs.extend(seq.iter().zip(letters).map(|(f, l)| frun(rpr(*f), l)));
            runs.push(frun("", " end"));
            let (text, spans) = read_write_spans(dir.path(), &fpara("", &runs));
            let word: String = letters[..seq.len()].concat();
            let unparseable = seq.as_slice() == [FMT_BOLD, both, FMT_ITALIC] || seq.as_slice() == [FMT_ITALIC, both, FMT_BOLD];
            if unparseable {
                plain += 1;
                assert_eq!(text, format!("go {word} end\n"), "{seq:?}");
                assert_eq!(spans, [vec![(format!("go {word} end"), 0u8)]], "{seq:?}");
            } else {
                assert!(text.contains('*'), "{seq:?}: {text}");
                let mut want = vec![("go ".to_string(), 0u8)];
                want.extend(seq.iter().zip(letters).map(|(f, l)| (l.to_string(), *f)));
                want.push((" end".to_string(), 0));
                assert_eq!(spans, [want], "{seq:?}: {text}");
            }
        }
        assert_eq!(plain, 2);
    }

    /// The check is the writer's own parse: a marked line that would become
    /// a heading, a list item or code on write falls back too.
    #[test]
    fn docx_format_line_that_parses_as_another_block_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let b = "<w:b/>";
        for lead in ["# not a heading ", "- not an item ", "1. not a step ", "`tick` "] {
            let (text, _) = read_write_spans(dir.path(), &fpara("", &[frun("", lead), frun(b, "bold")]));
            assert_eq!(text, format!("{lead}bold\n"), "{lead}");
        }
        // A literal "*" elsewhere in the text does not stop the markers when
        // the parse still matches.
        let (text, _) = read_write_spans(dir.path(), &fpara("", &[frun("", "5 * 3 is "), frun(b, "fifteen")]));
        assert_eq!(text, "5 * 3 is **fifteen**\n");
    }

    /// Known limit (ruling (q)), pinned as it is and as v0.46.7 already did:
    /// a literal "*word*" in a document's text is not escaped on read, so
    /// the writer turns it italic.
    #[test]
    fn docx_format_known_limit_literal_stars_turn_italic_on_write() {
        let dir = tempfile::tempdir().unwrap();
        let p = fmt_docx(dir.path(), &fpara("", &[frun("", "a literal *word* here")]));
        let text = read_text(&p);
        assert_eq!(text, "a literal *word* here\n");
        let q = p.with_file_name("copy.docx");
        write_markdown_as_docx(&q, &text).unwrap();
        let s = |t: &str, f: u8| (t.to_string(), f);
        assert_eq!(doc_format_spans(&q), [vec![s("a literal ", 0), s("word", FMT_ITALIC), s(" here", 0)]]);
    }

    // ------------------------------------------------- pdf-headings-p1

    /// The .pdf read as 5786857 (v0.46.9) did it: the crate's own
    /// PlainTextOutput, a new one per page, the same stop. Unmarked output
    /// must equal this byte for byte.
    fn pdf_text_before_marks(path: &Path, want_lines: u64) -> (String, bool) {
        let doc = pdf_extract::Document::load_mem(&std::fs::read(path).unwrap()).unwrap();
        let mut pages: Vec<u32> = doc.get_pages().keys().copied().collect();
        pages.sort_unstable();
        let mut out = String::new();
        let mut complete = true;
        for (i, page) in pages.iter().enumerate() {
            {
                let mut sink = pdf_extract::PlainTextOutput::new(&mut out);
                pdf_extract::output_doc_page(&doc, &mut sink, *page).unwrap();
            }
            if out.lines().count() as u64 > want_lines && i + 1 < pages.len() {
                complete = false;
                break;
            }
        }
        (out, complete)
    }

    /// The read text with "# ", "## " and "### " taken off line starts.
    fn unmarked(text: &str) -> String {
        text.split('\n')
            .map(|l| {
                ["# ", "## ", "### "].iter().find_map(|m| l.strip_prefix(m)).unwrap_or(l)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The lines of a read that carry a heading mark, trimmed.
    fn marked_lines(text: &str) -> Vec<String> {
        text.lines().filter(|l| l.starts_with('#')).map(|l| l.trim_end().to_string()).collect()
    }

    fn read_pdf(p: &Path) -> String {
        extract(p, 0, u64::MAX).unwrap().0
    }

    /// A one-page-per-entry PDF from raw content streams, with temur's three
    /// base-14 fonts as F1 (Helvetica), F2 (Helvetica-Bold), F3 (Courier).
    fn hand_pdf(dir: &Path, name: &str, pages: &[String]) -> std::path::PathBuf {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.4");
        let pages_id = doc.new_object_id();
        let mut fonts = lopdf::Dictionary::new();
        for (n, base) in [("F1", "Helvetica"), ("F2", "Helvetica-Bold"), ("F3", "Courier")] {
            let id = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => base, "Encoding" => "WinAnsiEncoding",
            });
            fonts.set(n, id);
        }
        let res = doc.add_object(dictionary! { "Font" => fonts });
        let mut kids: Vec<Object> = Vec::new();
        for c in pages {
            let cid = doc.add_object(Stream::new(dictionary! {}, c.as_bytes().to_vec()));
            kids.push(doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => cid }).into());
        }
        let count = kids.len() as i64;
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => kids, "Count" => count, "Resources" => res,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            }),
        );
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", cat);
        let p = dir.join(name);
        doc.save(&p).unwrap();
        p
    }

    /// One text line at baseline y. `scaled`: the size is set by the text
    /// matrix over `/<font> 1 Tf` (effective size != font_size); otherwise
    /// by Tf with an identity text matrix (the two are equal).
    fn pdf_line(font: &str, size: u32, y: u32, text: &str, scaled: bool) -> String {
        if scaled {
            format!("BT /{font} 1 Tf {size} 0 0 {size} 72 {y} Tm ({text}) Tj ET\n")
        } else {
            format!("BT /{font} {size} Tf 1 0 0 1 72 {y} Tm ({text}) Tj ET\n")
        }
    }

    /// Lines top-down, 24 pt apart from y = 720.
    fn pdf_page(lines: &[(&str, u32, &str)], scaled: bool) -> String {
        lines.iter().enumerate().map(|(i, (f, s, t))| pdf_line(f, *s, 720 - 24 * i as u32, t, scaled)).collect()
    }

    const PDF_F1_MD: &str = "# Harbour Office Handbook\n\nThis handbook covers the daily routine of the harbour office.\n\n## Opening the Office\n\nThe first clerk checks the overnight log.\n\nConfirm the crew list against the rota.\n\n### Tide Board\n\nThe tide board is checked against the printed table.\n\n- unlock the front door\n- start the kettle\n- read the overnight log\n\n1. count the passengers\n2. note the weather\n3. sign the ledger\n\n## Closing the Office\n\nAt the end of the day the last clerk copies the totals.\n\n```\nledger --close --date today\n```\n\nThe night watch takes over at 22:00.\n";

    const PDF_F1_MARKS: [&str; 4] =
        ["# Harbour Office Handbook", "## Opening the Office", "### Tide Board", "## Closing the Office"];

    /// 1b (i): a temur-written PDF (H1, H2, H3, body, lists, code) marks all
    /// three levels and nothing else, and is otherwise the old text.
    /// Control: fails on 5786857, which marks nothing.
    #[test]
    fn pdf_headings_temur_written_mark_three_levels_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f1.pdf");
        write_markdown_as_pdf(&p, PDF_F1_MD).unwrap();
        let text = read_pdf(&p);
        assert_eq!(marked_lines(&text), PDF_F1_MARKS, "{text}");
        assert_eq!(unmarked(&text), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// 1b (ii): sizes set by the text matrix over `/F1 1 Tf` (16/14/12/11 pt
    /// effective, font_size 1) mark exactly as the temur-written case does,
    /// and so does the same page with sizes set by Tf and an identity text
    /// matrix (font_size 11 for the body). Both size paths are pinned.
    /// Control: fails on 5786857.
    #[test]
    fn pdf_headings_effective_size_and_tf_size_paths_mark_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [
            ("F1", 16, "Harbour Office Handbook"),
            ("F1", 11, "This handbook covers the daily routine of the harbour office."),
            ("F1", 14, "Opening the Office"),
            ("F1", 11, "The first clerk checks the overnight log."),
            ("F1", 12, "Tide Board"),
            ("F1", 11, "The tide board is checked against the printed table."),
            ("F1", 11, "- unlock the front door"),
            ("F1", 14, "Closing the Office"),
            ("F1", 11, "At the end of the day the last clerk copies the totals."),
        ];
        for (scaled, name) in [(true, "tm.pdf"), (false, "tf.pdf")] {
            let p = hand_pdf(dir.path(), name, &[pdf_page(&rows, scaled)]);
            let text = read_pdf(&p);
            assert_eq!(marked_lines(&text), PDF_F1_MARKS, "{name}: {text}");
            assert_eq!(unmarked(&text), pdf_text_before_marks(&p, u64::MAX).0, "{name}");
        }
        assert!(pdf_line("F1", 16, 700, "x", true).contains("/F1 1 Tf 16 0 0 16 72 700 Tm"));
    }

    /// 1b (iii): a page with more code characters than body characters still
    /// takes its body from the prose (code is monospace and left out), so
    /// the headings are marked and no code or body line is.
    /// Control: fails on 5786857.
    #[test]
    fn pdf_headings_code_heavy_page_marks_headings_and_no_code() {
        let dir = tempfile::tempdir().unwrap();
        let mut md = String::from("# Build Notes\n\nThe build runs on the harbour server.\n\n## Commands\n\nRun these in order.\n\n```\n");
        for i in 0..30 {
            md.push_str(&format!("cargo build --release --target i686-unknown-linux-musl --step {i}\n"));
        }
        md.push_str("```\n\n### After\n\nCheck the log.\n");
        let p = dir.path().join("code.pdf");
        write_markdown_as_pdf(&p, &md).unwrap();
        let text = read_pdf(&p);
        let code: usize = text.lines().filter(|l| l.starts_with("cargo")).map(|l| l.len()).sum();
        let prose: usize = ["The build runs on the harbour server.", "Run these in order.", "Check the log."].iter().map(|l| l.len()).sum();
        assert!(code > prose, "{code} {prose}");
        assert_eq!(marked_lines(&text), ["# Build Notes", "## Commands", "### After"], "{text}");
        assert_eq!(unmarked(&text), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// 1b (iv) KNOWN LIMIT, pinned as a miss: a bold heading at body size is
    /// not marked as a heading. pdf-format-p1 ruling 3 (option (a)): it is
    /// read as bold text instead, "**Results**", and never promoted, so the
    /// "no # " assertion stands and only the expected text gains "**".
    /// Control: the text half fails on f60ab93, which marks no bold.
    #[test]
    fn pdf_headings_known_limit_bold_at_body_size_is_not_marked() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [
            ("F2", 11, "Results"),
            ("F1", 11, "The harbour office handled more passengers this year."),
            ("F1", 11, "The ferry ran on time on most days."),
        ];
        let p = hand_pdf(dir.path(), "bold.pdf", &[pdf_page(&rows, false)]);
        let text = read_pdf(&p);
        assert!(marked_lines(&text).is_empty(), "{text}");
        let old = pdf_text_before_marks(&p, u64::MAX).0;
        assert_eq!(old.matches("Results").count(), 1);
        assert_eq!(text, old.replace("Results", "**Results**"));
    }

    /// 1b (iv) KNOWN LIMIT, pinned as a WRONG MARK: a cover subtitle drawn
    /// larger than the body is marked as a heading, because any larger line
    /// is. The title is right; the subtitle mark is the known limit.
    /// Control: fails on 5786857, which marks neither.
    #[test]
    fn pdf_headings_known_limit_large_subtitle_is_marked() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [
            ("F2", 24, "Annual Report"),
            ("F1", 18, "Prepared for the harbour board"),
            ("F1", 11, "The harbour office handled more passengers this year."),
            ("F1", 11, "The ferry ran on time on most days."),
        ];
        let p = hand_pdf(dir.path(), "cover.pdf", &[pdf_page(&rows, false)]);
        let text = read_pdf(&p);
        // 24/11 = 2.18 and 18/11 = 1.64: both "#". The second is wrong.
        assert_eq!(marked_lines(&text), ["# Annual Report", "# Prepared for the harbour board"], "{text}");
    }

    /// 1b (v): a PDF with no size larger than its body reads byte for byte
    /// as 5786857 read it: smaller footnotes and monospace code included,
    /// temur-written and hand-built. No control: equal by design on both.
    #[test]
    fn pdf_headings_no_larger_size_reads_byte_identical() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [
            ("F1", 11, "The harbour office keeps the daily routine below."),
            ("F3", 10, "ledger --close --date today"),
            ("F1", 11, "The first clerk checks the overnight log."),
            ("F1", 8, "1. Footnote: times are local."),
        ];
        let hand = hand_pdf(dir.path(), "flat.pdf", &[pdf_page(&rows, false), pdf_page(&rows, true)]);
        let written = dir.path().join("flat-w.pdf");
        write_markdown_as_pdf(&written, "Plain text.\n\n- one\n- two\n\n```\ncode line\n```\n\nThe end.\n").unwrap();
        for p in [&hand, &written] {
            let text = read_pdf(p);
            assert!(!text.contains('#'), "{text}");
            assert_eq!(text, pdf_text_before_marks(p, u64::MAX).0);
            assert_eq!(extract(p, 0, 1).unwrap(), pdf_text_before_marks(p, 1));
        }
    }

    /// 1b (vi): the window. For a multi-page temur PDF, every want_lines
    /// gives the same line count, the same pages (prefix of the text) and
    /// the same "more follows" stop as 5786857, apart from the added marks,
    /// and every heading in the window is marked at the same level whatever
    /// the window holds. Control: fails on 5786857 (no marks).
    #[test]
    fn pdf_headings_window_and_stop_unchanged_apart_from_marks() {
        let dir = tempfile::tempdir().unwrap();
        let mut md = String::from("# Long Document\n\n");
        for i in 1..=120 {
            if i % 15 == 1 {
                md.push_str(&format!("## Section {i}\n\n"));
            }
            md.push_str(&format!("Paragraph {i} of the long document about the harbour.\n\n"));
        }
        let p = dir.path().join("long.pdf");
        write_markdown_as_pdf(&p, &md).unwrap();
        let pages = lopdf::Document::load(&p).unwrap().get_pages().len();
        assert!(pages >= 3, "{pages}");
        let mut stops = 0;
        for want in [0, 1, 5, 40, 60, 100, 150, 250, u64::MAX] {
            let (text, complete) = extract(&p, 0, want).unwrap();
            let (old, old_complete) = pdf_text_before_marks(&p, want);
            assert_eq!(complete, old_complete, "want {want}");
            assert_eq!(text.lines().count(), old.lines().count(), "want {want}");
            assert_eq!(unmarked(&text), old, "want {want}");
            stops += usize::from(!complete);
            let marks = marked_lines(&text);
            assert!(!marks.is_empty(), "want {want}");
            for m in &marks {
                assert!(m == "# Long Document" || (m.starts_with("## Section ") && !m.contains("Paragraph")), "{m}");
            }
            let sections = old.lines().filter(|l| l.starts_with("Section ")).count();
            assert_eq!(marks.len(), sections + usize::from(old.contains("Long Document")), "want {want}");
        }
        assert!(stops >= 2, "the stop fired {stops} times");
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn edit_costs_cover_the_i686_sizes() {
        use std::mem::size_of;
        assert!(size_of::<(u32, u32, calamine::Data)>() as u64 <= COST_CELL);
        assert!(size_of::<Vec<(String, ViewKind)>>() as u64 <= COST_HEADER);
        assert!(size_of::<String>() as u64 <= COST_HEADER);
        assert!(size_of::<(String, ViewKind)>() as u64 <= COST_SLOT);
    }

    // ------------------------------------------- cleanup-p1 A3: the hook

    /// Payloads of panics this module's A3 tests care about: those that
    /// start with "a3-" or carry pdf-extract's encoding message.
    static A3_SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    fn a3_payload(info: &std::panic::PanicHookInfo<'_>) -> String {
        let p = info.payload();
        p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default()
    }

    fn a3_seen(needle: &str) -> usize {
        A3_SEEN.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|s| s.contains(needle)).count()
    }

    /// The data address of the hook in force, put back unchanged. Taken
    /// under HOOK_SWAP so no `quietly` call is mid-swap.
    fn a3_hook_addr() -> usize {
        let _swap = HOOK_SWAP.lock().unwrap_or_else(|e| e.into_inner());
        let hook = std::panic::take_hook();
        let addr = &*hook as *const _ as *const () as usize;
        std::panic::set_hook(hook);
        addr
    }

    /// Runs `body` with a recording hook in force, which forwards every
    /// panic to the hook it replaced. `body` gets the recording hook's
    /// address. The replaced hook is put back afterwards.
    fn with_a3_hook(body: impl FnOnce(usize)) {
        use std::sync::Arc;
        // One A3 test at a time: two recording hooks stacked would see each
        // panic twice and could put each other's hook back.
        static A3_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = A3_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (addr, prev) = {
            let _swap = HOOK_SWAP.lock().unwrap_or_else(|e| e.into_inner());
            let prev = Arc::new(std::panic::take_hook());
            let forward = Arc::clone(&prev);
            let hook: Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send> = Box::new(move |info| {
                let s = a3_payload(info);
                if s.starts_with("a3-") || s.contains("unexpected encoding") {
                    A3_SEEN.lock().unwrap_or_else(|e| e.into_inner()).push(s);
                }
                forward(info);
            });
            let addr = &*hook as *const _ as *const () as usize;
            std::panic::set_hook(hook);
            (addr, prev)
        };
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(addr)));
        {
            let _swap = HOOK_SWAP.lock().unwrap_or_else(|e| e.into_inner());
            drop(std::panic::take_hook());
            match Arc::try_unwrap(prev) {
                Ok(h) => std::panic::set_hook(h),
                Err(p) => std::panic::set_hook(Box::new(move |i| p(i))),
            }
        }
        if let Err(e) = out {
            std::panic::resume_unwind(e);
        }
    }

    /// A one-page PDF whose font names an encoding pdf-extract does not
    /// know, so extraction panics ("unexpected encoding").
    fn a3_panicking_pdf(dir: &Path) -> std::path::PathBuf {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.4");
        let pages_id = doc.new_object_id();
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "A3BogusEncoding",
        });
        let res = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
        let cid = doc.add_object(Stream::new(dictionary! {}, b"BT /F1 11 Tf 72 720 Td (Hello) Tj ET\n".to_vec()));
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => cid });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1, "Resources" => res,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            }),
        );
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", cat);
        let p = dir.join("a3.pdf");
        doc.save(&p).unwrap();
        p
    }

    /// cleanup-p1 A3: a panic inside PDF extraction is the ordinary error
    /// sentence; the hook in force is not called for it, so the payload is
    /// never shown; and the same hook is in force after the call, which
    /// still sees a later panic. Control: on c7c08c6 the sentence and the
    /// silence hold, and the hook is the same box after (this pins them).
    #[test]
    fn a3_pdf_panic_is_the_sentence_and_the_hook_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = a3_panicking_pdf(dir.path());
        with_a3_hook(|addr| {
            let before = a3_seen("unexpected encoding");
            let e = pdf(&p, u64::MAX).unwrap_err().to_string();
            assert_eq!(
                e,
                "temur could not read this PDF: it is malformed or uses a feature temur \
                 does not support. Ask the user for the text."
            );
            assert!(!e.contains("encoding"), "{e}");
            assert_eq!(a3_seen("unexpected encoding"), before, "the hook was called for the extraction panic");
            assert_eq!(a3_hook_addr(), addr, "a different hook is in force after the call");
            let _ = std::panic::catch_unwind(|| panic!("a3-after-pdf"));
            assert_eq!(a3_seen("a3-after-pdf"), 1);
        });
    }

    /// cleanup-p1 A3: while `quietly` runs, a panic on ANOTHER thread goes
    /// to the hook in force; the panic on the calling thread does not.
    /// Control: fails on c7c08c6's swap (the other thread was hushed too);
    /// shown by the overnight A3 before-run against a copy of the old swap.
    #[test]
    fn a3_quietly_hushes_only_its_own_thread() {
        with_a3_hook(|addr| {
            let caught = quietly(|| {
                let other = std::thread::spawn(|| panic!("a3-other-thread")).join();
                assert!(other.is_err());
                panic!("a3-own-thread")
            });
            assert!(caught.is_err());
            assert_eq!(a3_seen("a3-other-thread"), 1, "the other thread's panic was hushed");
            assert_eq!(a3_seen("a3-own-thread"), 0, "the calling thread's panic reached the hook");
            assert_eq!(a3_hook_addr(), addr);
        });
    }

    /// cleanup-p1 A3: calls on several threads at once, each with a caught
    /// panic, leave the hook that was in force before them.
    #[test]
    fn a3_concurrent_quietly_calls_keep_the_hook() {
        with_a3_hook(|addr| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    std::thread::spawn(|| {
                        for _ in 0..50 {
                            assert!(quietly(|| panic!("a3-concurrent")).is_err());
                        }
                    })
                })
                .collect();
            for t in threads {
                t.join().unwrap();
            }
            assert_eq!(a3_seen("a3-concurrent"), 0);
            assert_eq!(a3_hook_addr(), addr);
            let _ = std::panic::catch_unwind(|| panic!("a3-after-concurrent"));
            assert_eq!(a3_seen("a3-after-concurrent"), 1);
        });
    }

    // ---------------------------------------------------- pdf-split-p1

    /// A one-page PDF in one Type0 font (Identity-H, CIDFontType2, DW 0)
    /// with a ToUnicode map. CIDs 1-4 are w o r d, 5 is a space glyph,
    /// 6-7 are a y. `w` is the CIDFont's W array, given as PDF source text;
    /// `content` is the page's content stream. Synthetic: no font program.
    fn split_cid_pdf(dir: &Path, name: &str, w: &str, content: &str) -> std::path::PathBuf {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.4");
        let pages_id = doc.new_object_id();
        let w = lopdf::content::Content::decode(format!("{w} W").as_bytes()).unwrap().operations[0]
            .operands[0]
            .clone();
        let desc = doc.add_object(dictionary! {
            "Type" => "FontDescriptor", "FontName" => "SplitTest", "Flags" => 32,
            "FontBBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
            "ItalicAngle" => 0, "Ascent" => 800, "Descent" => -200, "CapHeight" => 700, "StemV" => 80,
        });
        let cidfont = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "SplitTest",
            "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"),
                "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
            "FontDescriptor" => desc, "DW" => 0, "W" => w,
        });
        let cmap = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
            /CMapName /SplitTest-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\n\
            endcodespacerange\n7 beginbfchar\n<0001> <0077>\n<0002> <006F>\n<0003> <0072>\n\
            <0004> <0064>\n<0005> <0020>\n<0006> <0061>\n<0007> <0079>\nendbfchar\nendcmap\n\
            CMapName currentdict /CMap defineresource pop\nend\nend\n";
        let tu = doc.add_object(Stream::new(dictionary! {}, cmap.as_bytes().to_vec()));
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "SplitTest",
            "Encoding" => "Identity-H", "DescendantFonts" => vec![cidfont.into()], "ToUnicode" => tu,
        });
        let res = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
        let cid = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => cid });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1, "Resources" => res,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            }),
        );
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", cat);
        let p = dir.join(name);
        doc.save(&p).unwrap();
        p
    }

    /// One glyph per Tj, each placed by Td at its true advance, as Edge's
    /// Calibri and Times prints write text. `glyphs` is (CID, advance in
    /// text space units) pairs at 10 pt.
    fn split_skia_line(glyphs: &[(u16, f64)]) -> String {
        let mut s = String::from("BT /F1 10 Tf 72 720 Td\n");
        for (cid, adv) in glyphs {
            s += &format!("<{cid:04X}> Tj {adv} 0 Td\n");
        }
        s + "ET\n"
    }

    /// pdf-split-p1: CIDs whose width is given only in W's range form
    /// (c_first c_last w) read as one word. pdf-extract 0.12.0 drops every
    /// range entry (lib.rs:1026-1031), so with DW 0 each such glyph is 0
    /// wide and the next glyph starts a "gap": "wo r d" before the fix.
    /// Control: fails on dd1b99f.
    #[test]
    fn pdf_split_cid_range_widths_read_as_one_word() {
        let dir = tempfile::tempdir().unwrap();
        // w has an array-form width, o r d share one range-form width.
        let line = split_skia_line(&[(1, 5.0), (2, 5.0), (3, 5.0), (4, 5.0)]);
        let p = split_cid_pdf(dir.path(), "range.pdf", "[1 [500] 2 4 500]", &line);
        assert_eq!(read_pdf(&p).trim(), "word");
    }

    /// pdf-split-p1: next to the same range-form widths, a real gap stays
    /// a space: once as a drawn space glyph (as Skia writes it), once as a
    /// bare 3 pt move with no glyph. Neither may be merged.
    #[test]
    fn pdf_split_cid_range_widths_keep_real_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let word = [(1u16, 5.0), (2, 5.0), (3, 5.0), (4, 5.0)];
        let mut glyphs = word.to_vec();
        glyphs.push((5, 2.5));
        glyphs.extend_from_slice(&[(6, 5.0), (7, 8.0)]);
        glyphs.extend_from_slice(&word);
        let p = split_cid_pdf(dir.path(), "gaps.pdf", "[1 [500] 2 4 500 5 [250] 6 7 500]", &split_skia_line(&glyphs));
        assert_eq!(read_pdf(&p).trim(), "word ay word");
    }

    /// pdf-split-p1: the W rewrite itself. A range becomes the array form
    /// pdf-extract reads, inclusive of c_last; the array form and anything
    /// malformed stay as they were; a range over the work budget stays a
    /// range (the pre-fix reading), so a hostile W cannot cost more than
    /// the budget.
    #[test]
    fn pdf_split_cid_width_rewrite_and_budget() {
        use lopdf::{dictionary, Document, Object};
        let w = |src: &str| -> Object {
            lopdf::content::Content::decode(format!("{src} W").as_bytes()).unwrap().operations[0].operands[0].clone()
        };
        let font = |sub: &str, w: Object| Object::Dictionary(dictionary! { "Subtype" => sub, "W" => w });
        let mut doc = Document::with_version("1.4");
        let ok = doc.add_object(font("CIDFontType2", w("[1 [9] 3 5 7 /X 8 9 10 [1] 11 12]")));
        let warr = doc.add_object(w("[2 3 6.5]"));
        let by_ref = doc.add_object(font("CIDFontType0", warr.into()));
        let huge = doc.add_object(font("CIDFontType2", w("[0 4000000 1]")));
        let not_cid = doc.add_object(font("TrueType", w("[3 5 7]")));
        pdf_cid_width_ranges(&mut doc);
        let got = |id| format!("{:?}", doc.get_object(id).unwrap());
        let want = |o: Object| format!("{o:?}");
        assert_eq!(got(ok), want(font("CIDFontType2", w("[1 [9] 3 [7 7 7] /X 8 9 10 [1] 11 12]"))));
        assert_eq!(got(warr), want(w("[2 [6.5 6.5]]")));
        assert_eq!(got(by_ref), want(font("CIDFontType0", warr.into())));
        assert_eq!(got(huge), want(font("CIDFontType2", w("[0 4000000 1]"))));
        assert_eq!(got(not_cid), want(font("TrueType", w("[3 5 7]"))));
    }

    // --------------------------------------------------- pdf-format-p1

    const FMT_FLAG_ITALIC: i64 = 1 << 6;
    const FMT_FLAG_FORCE_BOLD: i64 = 1 << 18;
    /// The characters a synthetic CID font below can show, in CID order
    /// from 1.
    const FMT_CID_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz0123456789 ";

    /// A synthetic PDF built font by font (pdf-format-p1 ruling 6: no real
    /// producer's file or font is committed). Font dictionaries, their
    /// descriptors and CIDFonts are each stored as their own object, as
    /// producers write them; no font program is embedded.
    struct FmtPdf {
        doc: lopdf::Document,
        pages_id: lopdf::ObjectId,
        fonts: lopdf::Dictionary,
        xobjects: lopdf::Dictionary,
        cid: Vec<String>,
    }

    impl FmtPdf {
        fn new() -> Self {
            let mut doc = lopdf::Document::with_version("1.4");
            let pages_id = doc.new_object_id();
            FmtPdf { doc, pages_id, fonts: lopdf::Dictionary::new(), xobjects: lopdf::Dictionary::new(), cid: Vec::new() }
        }

        fn base14(&mut self, res: &str, base: &str) -> lopdf::ObjectId {
            use lopdf::dictionary;
            let id = self.doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => base, "Encoding" => "WinAnsiEncoding",
            });
            self.fonts.set(res, id);
            id
        }

        fn descriptor(&mut self, name: &str, flags: i64, angle: f64, stem_v: i64, weight: Option<i64>) -> lopdf::ObjectId {
            use lopdf::{dictionary, Object};
            let mut d = dictionary! {
                "Type" => "FontDescriptor", "FontName" => name, "Flags" => flags,
                "FontBBox" => vec![(-600).into(), (-300).into(), 1500.into(), 1000.into()],
                "ItalicAngle" => Object::Real(angle as f32), "Ascent" => 905, "Descent" => (-212),
                "CapHeight" => 716, "StemV" => stem_v,
            };
            if let Some(w) = weight {
                d.set("FontWeight", w);
            }
            self.doc.add_object(d)
        }

        /// A simple TrueType font with a descriptor and a flat width table
        /// (Word's shape when `weight` is given).
        fn truetype(&mut self, res: &str, base: &str, flags: i64, angle: f64, stem_v: i64, weight: Option<i64>) {
            use lopdf::{dictionary, Object};
            let desc = self.descriptor(base, flags, angle, stem_v, weight);
            let id = self.doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => base, "Encoding" => "WinAnsiEncoding",
                "FirstChar" => 32, "LastChar" => 126,
                "Widths" => (32..=126).map(|_| Object::Integer(556)).collect::<Vec<_>>(),
                "FontDescriptor" => desc,
            });
            self.fonts.set(res, id);
        }

        /// A Type0 font over a CIDFontType2 (Edge's shape): Identity-H, a
        /// ToUnicode map for FMT_CID_ALPHABET, no FontWeight. Text in it is
        /// written with `show`, which hex-encodes the CIDs.
        fn cid(&mut self, res: &str, base: &str, flags: i64, angle: f64) {
            use lopdf::{dictionary, Object, Stream};
            let desc = self.descriptor(base, flags, angle, 80, None);
            let n = FMT_CID_ALPHABET.chars().count();
            let cidfont = self.doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => base,
                "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"),
                    "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
                "FontDescriptor" => desc, "DW" => 500,
                "W" => vec![Object::Integer(1), Object::Array((0..n).map(|_| Object::Integer(500)).collect())],
            });
            let mut cmap = String::from(
                "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapName /FmtTest-UCS def\n\
                 /CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
            );
            cmap += &format!("{n} beginbfchar\n");
            for (i, c) in FMT_CID_ALPHABET.chars().enumerate() {
                cmap += &format!("<{:04X}> <{:04X}>\n", i + 1, c as u32);
            }
            cmap += "endbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
            let tu = self.doc.add_object(Stream::new(dictionary! {}, cmap.into_bytes()));
            let id = self.doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type0", "BaseFont" => base, "Encoding" => "Identity-H",
                "DescendantFonts" => vec![cidfont.into()], "ToUnicode" => tu,
            });
            self.fonts.set(res, id);
            self.cid.push(res.to_string());
        }

        /// A form XObject named `res`, with its own font resources when given.
        fn form(&mut self, res: &str, content: &str, own_fonts: Option<lopdf::Dictionary>) -> lopdf::ObjectId {
            use lopdf::{dictionary, Stream};
            let mut d = dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            };
            if let Some(f) = own_fonts {
                d.set("Resources", dictionary! { "Font" => f });
            }
            let id = self.doc.add_object(Stream::new(d, content.as_bytes().to_vec()));
            self.xobjects.set(res, id);
            id
        }

        /// One string shown in font `res`: a literal, or hex CIDs for a CID font.
        fn show(&self, res: &str, text: &str) -> String {
            if self.cid.iter().any(|c| c == res) {
                let hex: String = text
                    .chars()
                    .map(|c| format!("{:04X}", FMT_CID_ALPHABET.chars().position(|a| a == c).expect("alphabet") + 1))
                    .collect();
                format!("/{res} 11 Tf <{hex}> Tj ")
            } else {
                format!("/{res} 11 Tf ({text}) Tj ")
            }
        }

        /// One line at baseline y, one show per part.
        fn line(&self, y: u32, parts: &[(&str, &str)]) -> String {
            let mut s = format!("BT 1 0 0 1 72 {y} Tm ");
            for (f, t) in parts {
                s += &self.show(f, t);
            }
            s + "ET\n"
        }

        /// The five style lines of pdf-format-p0's builders over four
        /// fonts (regular, bold, italic, bold italic), then two plain
        /// lines so the regular font is the body.
        fn standard(&self, r: &str, b: &str, i: &str, bi: &str) -> String {
            [
                self.line(720, &[(r, "plain01 plain02 "), (b, "bold01"), (r, " plain03 "), (i, "ital01"), (r, " plain04 "), (bi, "both01"), (r, " plain05")]),
                self.line(700, &[(b, "bold02 bold03 bold04")]),
                self.line(680, &[(i, "ital02 ital03 ital04")]),
                self.line(660, &[(bi, "both02 both03 both04")]),
                self.line(640, &[(r, "plain06 plain07 plain08 plain09 plain10 plain11 plain12")]),
                self.line(620, &[(r, "plain13 plain14 plain15 plain16 plain17 plain18 plain19")]),
            ]
            .concat()
        }

        fn save(mut self, dir: &Path, name: &str, pages: &[String]) -> std::path::PathBuf {
            use lopdf::{dictionary, Object, Stream};
            let mut res = dictionary! { "Font" => self.fonts };
            if !self.xobjects.is_empty() {
                res.set("XObject", self.xobjects);
            }
            let res = self.doc.add_object(res);
            let mut kids: Vec<Object> = Vec::new();
            for c in pages {
                let cid = self.doc.add_object(Stream::new(dictionary! {}, c.as_bytes().to_vec()));
                kids.push(self.doc.add_object(dictionary! { "Type" => "Page", "Parent" => self.pages_id, "Contents" => cid }).into());
            }
            let count = kids.len() as i64;
            self.doc.objects.insert(
                self.pages_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Pages", "Kids" => kids, "Count" => count, "Resources" => res,
                    "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                }),
            );
            let cat = self.doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => self.pages_id });
            self.doc.trailer.set("Root", cat);
            let p = dir.join(name);
            self.doc.save(&p).unwrap();
            p
        }
    }

    /// The read's non-empty lines, trimmed, inner whitespace collapsed:
    /// the shape the rules decide, apart from the crate's own spacing.
    fn marked_view(text: &str) -> Vec<String> {
        text.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect()
    }

    /// The read with every bold and italic marker removed. For a source
    /// with no literal '*', this must be the unmarked read byte for byte.
    fn without_marks(text: &str) -> String {
        text.replace('*', "")
    }

    const FMT_STANDARD_VIEW: [&str; 6] = [
        "plain01 plain02 **bold01** plain03 *ital01* plain04 ***both01*** plain05",
        "**bold02 bold03 bold04**",
        "*ital02 ital03 ital04*",
        "***both02 both03 both04***",
        "plain06 plain07 plain08 plain09 plain10 plain11 plain12",
        "plain13 plain14 plain15 plain16 plain17 plain18 plain19",
    ];

    /// Rulings 1 and 2 on pdf-format-p0's P1 (Base-14, no descriptors):
    /// the name token decides, mid-line and whole-line, Courier's
    /// BoldOblique included. Marks are the only change to the text.
    /// Control: fails on f60ab93, which marks nothing.
    #[test]
    fn pdf_format_p1_base14_names_mark_bold_and_italic() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        b.base14("F3", "Times-Italic");
        b.base14("F4", "Courier-BoldOblique");
        b.base14("F5", "Times-Roman");
        let c = b.standard("F1", "F2", "F3", "F4") + &b.line(600, &[("F5", "plain20 plain21 plain22")]);
        let p = b.save(dir.path(), "p1.pdf", &[c]);
        let text = read_pdf(&p);
        let mut want: Vec<&str> = FMT_STANDARD_VIEW.to_vec();
        want.push("plain20 plain21 plain22");
        assert_eq!(marked_view(&text), want, "{text}");
        assert_eq!(without_marks(&text), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// Rulings 1 and 2 on P2a (complete descriptors) and P2b (sparse
    /// descriptors: Flags 32, flat StemV, no FontWeight): both read the
    /// same marks. Control: fails on f60ab93.
    #[test]
    fn pdf_format_p2_subset_truetype_marks_with_full_and_sparse_descriptors() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = FmtPdf::new();
        a.truetype("F1", "ABCDEF+ArialMT", 32, 0.0, 80, Some(400));
        a.truetype("F2", "ABCDEF+Arial-BoldMT", 32 | FMT_FLAG_FORCE_BOLD, 0.0, 136, Some(700));
        a.truetype("F3", "ABCDEF+Arial-ItalicMT", 32 | FMT_FLAG_ITALIC, -12.0, 80, Some(400));
        a.truetype("F4", "ABCDEF+Arial-BoldItalicMT", 32 | FMT_FLAG_ITALIC | FMT_FLAG_FORCE_BOLD, -12.0, 136, Some(700));
        let ca = a.standard("F1", "F2", "F3", "F4");
        let pa = a.save(dir.path(), "p2a.pdf", &[ca]);
        let mut s = FmtPdf::new();
        s.truetype("F1", "BCDEEE+Calibri", 32, 0.0, 80, None);
        s.truetype("F2", "BCDEFF+Calibri-Bold", 32, 0.0, 80, None);
        s.truetype("F3", "BCDEGG+Calibri-Italic", 32, -11.0, 80, None);
        s.truetype("F4", "BCDEHH+Calibri-BoldItalic", 32, -11.0, 80, None);
        let cs = s.standard("F1", "F2", "F3", "F4");
        let ps = s.save(dir.path(), "p2b.pdf", &[cs]);
        for p in [&pa, &ps] {
            let text = read_pdf(p);
            assert_eq!(marked_view(&text), FMT_STANDARD_VIEW, "{}: {text}", p.display());
            assert_eq!(without_marks(&text), pdf_text_before_marks(p, u64::MAX).0);
        }
    }

    /// Ruling 1 on P3: render mode 2 (fill then stroke) is bold, mid-line,
    /// whole-line and inside q/Q; modes 1 and 3 are not, and q/Q restores
    /// the mode. Control: fails on f60ab93.
    #[test]
    fn pdf_format_p3_render_mode_2_is_bold() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        let c = "BT 1 0 0 1 72 720 Tm /F1 11 Tf (plain01 plain02 ) Tj 2 Tr 0.3 w (bold01) Tj 0 Tr ( plain03 plain04) Tj ET\n\
                 BT 1 0 0 1 72 700 Tm /F1 11 Tf 2 Tr (bold02 bold03 bold04) Tj 0 Tr ET\n\
                 BT 1 0 0 1 72 680 Tm /F1 11 Tf 1 Tr (plain05 plain06) Tj 0 Tr ET\n\
                 BT 1 0 0 1 72 660 Tm /F1 11 Tf 3 Tr (plain07 plain08) Tj 0 Tr ET\n\
                 q BT 1 0 0 1 72 640 Tm /F1 11 Tf 2 Tr (bold05) Tj ET Q BT 1 0 0 1 130 640 Tm /F1 11 Tf (plain09 plain10) Tj ET\n\
                 BT 1 0 0 1 72 620 Tm /F1 11 Tf (plain11 plain12 plain13 plain14 plain15 plain16 plain17 plain18) Tj ET\n";
        let p = b.save(dir.path(), "p3.pdf", &[c.to_string()]);
        let text = read_pdf(&p);
        assert_eq!(
            marked_view(&text),
            [
                "plain01 plain02 **bold01** plain03 plain04",
                "**bold02 bold03 bold04**",
                "plain05 plain06",
                "plain07 plain08",
                "**bold05** plain09 plain10",
                "plain11 plain12 plain13 plain14 plain15 plain16 plain17 plain18",
            ],
            "{text}"
        );
        assert_eq!(without_marks(&text), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// KNOWN LIMIT (ruling 1), pinned as a WRONG MARK: P4, a font NAMED
    /// bold whose descriptor says a regular weight (FontWeight 400, StemV
    /// 80, no ForceBold), reads bold, because the name token wins and
    /// FontWeight is not used (B7 was wrong on Edge). Control: fails on
    /// f60ab93, which marks nothing.
    #[test]
    fn pdf_format_p4_known_limit_bold_name_at_regular_weight_reads_bold() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.truetype("F1", "ABCDEF+Garamond", 32, 0.0, 80, Some(400));
        b.truetype("F2", "ABCDEF+Garamond-Bold", 32, 0.0, 80, Some(400));
        let c = [
            b.line(720, &[("F1", "plain01 plain02 plain03 plain04")]),
            b.line(700, &[("F2", "plain05 plain06 plain07")]),
            b.line(680, &[("F1", "plain08 plain09 plain10 plain11 plain12")]),
        ]
        .concat();
        let p = b.save(dir.path(), "p4.pdf", &[c]);
        let text = read_pdf(&p);
        assert_eq!(
            marked_view(&text),
            ["plain01 plain02 plain03 plain04", "**plain05 plain06 plain07**", "plain08 plain09 plain10 plain11 plain12"],
            "{text}"
        );
    }

    /// Ruling 2 on P5: a mid-line word set through a skewed text matrix (a
    /// synthetic oblique; nothing in the font says italic) reads italic,
    /// "*ital01*". KNOWN LIMIT, pinned: a WHOLE line set through the skew
    /// reads as a "### " heading, as it did on f60ab93, because the size
    /// rule takes the crate's effective size, which the skew enlarges (11
    /// pt at 0.21 is 12.1 pt, over 1.05 x the body); ruling 3 then gives
    /// that heading no marks. So "### ital02 ital03 ital04" loses its
    /// italic mark, and the skewed bold line "### both01 both02" loses both
    /// its bold and italic marks. Control: fails on f60ab93.
    #[test]
    fn pdf_format_p5_skewed_text_matrix_is_italic() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        let c = "BT 1 0 0 1 72 720 Tm /F1 11 Tf (plain01 plain02 ) Tj ET BT 1 0 0.21 1 140 720 Tm /F1 11 Tf (ital01) Tj ET BT 1 0 0 1 180 720 Tm /F1 11 Tf (plain03) Tj ET\n\
                 BT 1 0 0.21 1 72 700 Tm /F1 11 Tf (ital02 ital03 ital04) Tj ET\n\
                 BT 1 0 0.21 1 72 680 Tm /F2 11 Tf (both01 both02) Tj ET\n\
                 BT 1 0 0 1 72 660 Tm /F2 11 Tf (bold01 bold02) Tj ET\n\
                 BT 1 0 0 1 72 640 Tm /F1 11 Tf (plain04 plain05 plain06 plain07 plain08 plain09) Tj ET\n";
        let p = b.save(dir.path(), "p5.pdf", &[c.to_string()]);
        let text = read_pdf(&p);
        assert_eq!(
            marked_view(&text),
            ["plain01 plain02 *ital01* plain03", "### ital02 ital03 ital04", "### both01 both02", "**bold01 bold02**", "plain04 plain05 plain06 plain07 plain08 plain09"],
            "{text}"
        );
        assert_eq!(unmarked(&without_marks(&text)), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// A page turned a quarter by the CTM is rotated, not skewed: its text
    /// is not italic. The skew test is on the angle between the text's
    /// axes, which for unrotated text is the same as trm m21 != 0.
    /// No control: f60ab93 marks nothing either. The page's lines join
    /// oddly once rotated (the crate's own line logic), so only the italic
    /// verdict and the unmarked text are pinned.
    #[test]
    fn pdf_format_rotated_page_is_not_italic() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        let c = "q 0 1 -1 0 612 0 cm BT 1 0 0 1 72 500 Tm /F1 11 Tf (plain01 plain02 ) Tj /F2 11 Tf (bold01) Tj ET\n\
                 BT 1 0 0 1 72 480 Tm /F1 11 Tf (plain03 plain04 plain05 plain06) Tj ET Q\n";
        let p = b.save(dir.path(), "rot.pdf", &[c.to_string()]);
        let text = read_pdf(&p);
        // No italic mark: once "**" pairs are taken out, no '*' is left.
        assert!(!text.replace("**", "").contains('*'), "{text}");
        assert_eq!(without_marks(&text), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// Ruling 6, Edge's shape: every face a Type0 font over a CIDFontType2,
    /// Flags 4 (regular, bold) or 68 (italic faces), ItalicAngle -11 on the
    /// italic faces, no FontWeight. The Type0/CID path reads the
    /// descendant's descriptor. Control: fails on f60ab93.
    #[test]
    fn pdf_format_edge_shape_type0_cid_fonts_mark() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.cid("F1", "BAAAAA+Calibri", 4, 0.0);
        b.cid("F2", "AAAAAA+Calibri-Bold", 4, 0.0);
        b.cid("F3", "CAAAAA+Calibri-Italic", 68, -11.0);
        b.cid("F4", "DAAAAA+Calibri-BoldItalic", 68, -11.0);
        let c = b.standard("F1", "F2", "F3", "F4");
        let p = b.save(dir.path(), "edge.pdf", &[c]);
        let text = read_pdf(&p);
        assert_eq!(marked_view(&text), FMT_STANDARD_VIEW, "{text}");
        assert_eq!(without_marks(&text), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// Ruling 6, Word's shape: simple TrueType, Flags 32 on every face,
    /// FontWeight 400/700, ItalicAngle -11 on the italic faces and the
    /// Italic flag NOT set. Control: fails on f60ab93.
    #[test]
    fn pdf_format_word_shape_truetype_fonts_mark() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.truetype("F1", "BCDFEE+Calibri", 32, 0.0, 52, Some(400));
        b.truetype("F2", "BCDEEE+Calibri-Bold", 32, 0.0, 53, Some(700));
        b.truetype("F3", "BCDGEE+Calibri-Italic", 32, -11.0, 52, Some(400));
        b.truetype("F4", "BCDHEE+Calibri-BoldItalic", 32, -11.0, 53, Some(700));
        let c = b.standard("F1", "F2", "F3", "F4");
        let p = b.save(dir.path(), "word.pdf", &[c]);
        let text = read_pdf(&p);
        assert_eq!(marked_view(&text), FMT_STANDARD_VIEW, "{text}");
        assert_eq!(without_marks(&text), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// Each signal alone, on faces whose names say nothing: ForceBold and
    /// mode 2 are bold; the Italic flag (on a CID face), ItalicAngle and a
    /// skewed matrix are italic. FontWeight 700 alone and StemV 140 alone
    /// are NOT bold (ruling 1: neither is used). Control: fails on f60ab93.
    #[test]
    fn pdf_format_each_signal_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.truetype("F1", "ABCDEF+Face", 32, 0.0, 80, Some(400));
        b.truetype("F2", "ABCDEF+FaceA", 32 | FMT_FLAG_FORCE_BOLD, 0.0, 80, None);
        b.truetype("F3", "ABCDEF+FaceB", 32, 0.0, 80, Some(700));
        b.truetype("F4", "ABCDEF+FaceC", 32, 0.0, 140, None);
        b.truetype("F5", "ABCDEF+FaceD", 32, -9.5, 80, None);
        b.cid("F6", "ABCDEF+FaceE", 68, 0.0);
        let c = [
            b.line(720, &[("F1", "plain01 "), ("F2", "bold01"), ("F1", " plain02")]),
            b.line(700, &[("F1", "plain03 "), ("F3", "plain04"), ("F1", " plain05")]),
            b.line(680, &[("F1", "plain06 "), ("F4", "plain07"), ("F1", " plain08")]),
            b.line(660, &[("F1", "plain09 "), ("F5", "ital01"), ("F1", " plain10")]),
            b.line(640, &[("F1", "plain11 "), ("F6", "ital02"), ("F1", " plain12")]),
            "BT 1 0 0 1 72 620 Tm /F1 11 Tf (plain13 ) Tj 2 Tr (bold02) Tj 0 Tr ( plain14) Tj ET\n".to_string(),
            "BT 1 0 0.25 1 72 600 Tm /F1 11 Tf (ital03) Tj ET\n".to_string(),
            b.line(580, &[("F1", "plain15 plain16 plain17 plain18 plain19 plain20 plain21")]),
        ]
        .concat();
        let p = b.save(dir.path(), "signals.pdf", &[c]);
        let text = read_pdf(&p);
        assert_eq!(
            marked_view(&text),
            [
                "plain01 **bold01** plain02",
                "plain03 plain04 plain05",
                "plain06 plain07 plain08",
                "plain09 *ital01* plain10",
                "plain11 *ital02* plain12",
                "plain13 **bold02** plain14",
                "*ital03*",
                "plain15 plain16 plain17 plain18 plain19 plain20 plain21",
            ],
            "{text}"
        );
    }

    /// Alignment: a TJ array shows one string per element, and a form
    /// XObject drawn with Do shows its strings in place, in its own
    /// font resources (here its F1 is the bold face, not the page's).
    /// Every style lands on its own characters. Control: fails on f60ab93.
    #[test]
    fn pdf_format_tj_arrays_and_forms_keep_styles_aligned() {
        use lopdf::dictionary;
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        b.base14("F3", "Helvetica-Oblique");
        let bold_id = b.doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold", "Encoding" => "WinAnsiEncoding",
        });
        b.form("X1", "BT 1 0 0 1 72 680 Tm /F1 11 Tf [(bold05) -20 ( bold06)] TJ ET\n", Some(dictionary! { "F1" => bold_id }));
        b.form("X2", "BT 1 0 0 1 72 660 Tm /F3 11 Tf (ital03) Tj ET\n", None);
        let c = "BT 1 0 0 1 72 720 Tm /F1 11 Tf [(plain01 ) -30 (plain02 ) 20 (plain03 )] TJ /F2 11 Tf (bold01) Tj \
                 /F1 11 Tf [( plain04 )] TJ /F3 11 Tf [(ital01) -30 ( ital02)] TJ ET\n\
                 BT 1 0 0 1 72 700 Tm /F2 11 Tf [(bold02 ) (bold03)] TJ /F1 11 Tf ( plain05) Tj ET\n\
                 /X1 Do /X2 Do\n\
                 BT 1 0 0 1 72 640 Tm /F1 11 Tf (plain06 ) Tj /F2 11 Tf (bold07) Tj /F1 11 Tf ( plain07) Tj ET\n\
                 /X2 Do\n\
                 BT 1 0 0 1 72 600 Tm /F1 11 Tf (plain08 plain09 plain10 plain11 plain12 plain13) Tj ET\n";
        let p = b.save(dir.path(), "align.pdf", &[c.to_string()]);
        let text = read_pdf(&p);
        let view = marked_view(&text);
        assert_eq!(view[0], "plain01 plain02 plain03 **bold01** plain04 *ital01 ital02*", "{text}");
        assert_eq!(view[1], "**bold02 bold03** plain05", "{text}");
        assert!(view.iter().any(|l| l == "**bold05 bold06**"), "{text}");
        assert!(view.iter().any(|l| l == "plain06 **bold07** plain07"), "{text}");
        assert!(view.iter().filter(|l| l.contains("*ital03*")).count() >= 1, "{text}");
        assert!(view.iter().any(|l| l == "plain08 plain09 plain10 plain11 plain12 plain13"), "{text}");
        assert_eq!(without_marks(&text), pdf_text_before_marks(&p, u64::MAX).0);
    }

    /// A page whose shows cannot be lined up with the crate's (here a form
    /// nested deeper than the walk follows) reads with no marks on that
    /// page, exactly as f60ab93 read it; the other page keeps its marks.
    #[test]
    fn pdf_format_unaligned_page_reads_unmarked() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        let depth = 40;
        for i in (0..depth).rev() {
            let body = if i + 1 == depth {
                "BT 1 0 0 1 72 600 Tm /F2 11 Tf (bold09) Tj ET\n".to_string()
            } else {
                format!("/N{} Do\n", i + 1)
            };
            b.form(&format!("N{i}"), &body, None);
        }
        let page1 = b.line(720, &[("F1", "plain01 "), ("F2", "bold01"), ("F1", " plain02")]) + "/N0 Do\n";
        let page2 = b.line(720, &[("F1", "plain03 "), ("F2", "bold02"), ("F1", " plain04")]);
        let p = b.save(dir.path(), "deep.pdf", &[page1, page2]);
        let text = read_pdf(&p);
        let old = pdf_text_before_marks(&p, u64::MAX).0;
        assert!(old.contains("bold09"), "{old}");
        assert!(!text.contains("**bold01**") && !text.contains("**bold09**"), "{text}");
        assert!(text.contains("**bold02**"), "{text}");
        assert_eq!(without_marks(&text), old);
    }

    /// Ruling 3: a line marked as a heading by size gets no bold or italic
    /// marks (the docx reader marks no run in a heading paragraph either):
    /// "# Annual Results", never "# **Annual Results**", and an italic
    /// heading reads "## Harbour Notes". Body lines keep theirs.
    /// Control: fails on f60ab93 (the body bold is not marked there).
    #[test]
    fn pdf_format_size_heading_is_not_double_marked() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        b.base14("F4", "Helvetica-Oblique");
        let c = "BT /F2 16 Tf 1 0 0 1 72 720 Tm (Annual Results) Tj ET\n\
                 BT /F1 11 Tf 1 0 0 1 72 696 Tm (The harbour ) Tj /F2 11 Tf (office) Tj /F1 11 Tf ( handled more passengers.) Tj ET\n\
                 BT /F4 14 Tf 1 0 0 1 72 672 Tm (Harbour Notes) Tj ET\n\
                 BT /F1 11 Tf 1 0 0 1 72 648 Tm (The ferry ran on time on most days of the year.) Tj ET\n";
        let p = b.save(dir.path(), "head.pdf", &[c.to_string()]);
        let text = read_pdf(&p);
        assert_eq!(
            marked_view(&text),
            ["# Annual Results", "The harbour **office** handled more passengers.", "## Harbour Notes", "The ferry ran on time on most days of the year."],
            "{text}"
        );
    }

    /// Ruling 4: a literal "*" in a PDF's text is not escaped, as in the
    /// docx reader; a line keeps its marks only when the writer's own
    /// parse of the marked line gives back its text with exactly the
    /// styled spans (markers_parse_back), and otherwise reads unmarked.
    /// Control: fails on f60ab93 (no marks at all).
    #[test]
    fn pdf_format_literal_star_follows_the_docx_rule() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        let c = [
            b.line(720, &[("F1", "2 * 3 makes "), ("F2", "six")]),
            b.line(700, &[("F2", "rate*"), ("F1", "x and more")]),
            b.line(680, &[("F1", "plain01 plain02 plain03 plain04 plain05 plain06 plain07")]),
        ]
        .concat();
        let p = b.save(dir.path(), "star.pdf", &[c]);
        let text = read_pdf(&p);
        let view = marked_view(&text);
        assert_eq!(view[0], "2 * 3 makes **six**", "{text}");
        assert_eq!(view[1], "rate*x and more", "{text}");
    }

    /// A PDF with no styled run (regular faces only, a code line, a
    /// footnote, two pages) reads byte for byte as f60ab93 read it, at
    /// every window. No control: equal by design on both.
    #[test]
    fn pdf_format_unstyled_pdf_reads_byte_identical() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F3", "Courier");
        b.base14("F5", "Times-Roman");
        b.truetype("F6", "ABCDEF+ArialMT", 32, 0.0, 80, Some(400));
        b.cid("F7", "BAAAAA+Calibri", 4, 0.0);
        let page = [
            b.line(720, &[("F1", "The harbour office keeps the daily routine below.")]),
            b.line(700, &[("F3", "ledger --close --date today")]),
            b.line(680, &[("F5", "The first clerk checks the overnight log.")]),
            b.line(660, &[("F6", "Confirm the crew list against the rota.")]),
            b.line(640, &[("F7", "plain01 plain02 plain03")]),
        ]
        .concat();
        let p = b.save(dir.path(), "plain.pdf", &[page.clone(), page]);
        for want in [0, 1, 3, 6, u64::MAX] {
            assert_eq!(extract(&p, 0, want).unwrap(), pdf_text_before_marks(&p, want), "want {want}");
        }
        // Two repo fixtures in regular faces: no '*' added, and the text is
        // the crate's own apart from f60ab93's heading marks.
        for f in ["synth-plain.pdf", "synth-flate.pdf"] {
            let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/office").join(f);
            let text = read_pdf(&fx);
            assert!(!text.contains('*'), "{f}: {text}");
            assert_eq!(unmarked(&text), pdf_text_before_marks(&fx, u64::MAX).0, "{f}");
        }
    }

    /// The window and the stop: on a styled three-page PDF, every want_lines
    /// gives the same line count, the same "more follows" stop and, with
    /// the marks taken off, the same text as f60ab93. Marks never add a
    /// line. Control: fails on f60ab93 (no marks).
    #[test]
    fn pdf_format_window_and_stop_unchanged_apart_from_marks() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        b.base14("F3", "Helvetica-Oblique");
        let mut pages = Vec::new();
        for pg in 0..3 {
            let mut c = String::new();
            for i in 0..30u32 {
                let n = pg * 30 + i;
                c += &b.line(740 - 20 * i, &[("F1", &format!("line{n} starts ")), ("F2", "bold"), ("F1", " then "), ("F3", "ital"), ("F1", " ends")]);
            }
            pages.push(c);
        }
        let p = b.save(dir.path(), "long.pdf", &pages);
        let mut stops = 0;
        for want in [0, 1, 5, 29, 31, 45, 61, 200, u64::MAX] {
            let (text, complete) = extract(&p, 0, want).unwrap();
            let (old, old_complete) = pdf_text_before_marks(&p, want);
            assert_eq!(complete, old_complete, "want {want}");
            assert_eq!(text.lines().count(), old.lines().count(), "want {want}");
            assert_eq!(without_marks(&text), old, "want {want}");
            assert!(text.contains("**bold**") && text.contains("*ital*"), "want {want}");
            stops += usize::from(!complete);
        }
        assert!(stops >= 2, "the stop fired {stops} times");
    }

    /// Unstyled Markdown documents the writer must render byte for byte as
    /// f60ab93 did: headings, lists, code, a long paragraph that wraps, a
    /// word longer than a line, a wrapping list item, a tab, characters
    /// outside WinAnsi, an empty document and a multi-page one.
    fn fmt_unstyled_docs() -> Vec<(&'static str, String)> {
        let long = "The harbour office keeps a ledger of every crossing, and the clerk on the early shift copies the night watch totals into it before the first ferry leaves the quay at six.";
        let mut multi = String::from("# Long Document\n\n");
        for i in 1..=120 {
            if i % 15 == 1 {
                multi += &format!("## Section {i}\n\n");
            }
            multi += &format!("Paragraph {i} of the long document about the harbour.\n\n");
        }
        vec![
            ("handbook", PDF_F1_MD.to_string()),
            ("wrap", format!("{long}\n\n{}\n\n- {long}\n1. {long}\n\nTab\there and \u{3b1}\u{3b2} and \u{201c}quotes\u{201d}.\n", "x".repeat(200))),
            ("empty", String::new()),
            ("multi", multi),
        ]
    }

    /// The sha256 of each fmt_unstyled_docs() document as f60ab93 wrote it
    /// (printed by this test on the writer as f60ab93 left it; "handbook"
    /// equals pdf-format-p0's cost-temur-handbook.pdf, written at c7c08c6).
    const FMT_UNSTYLED_SHA256: [(&str, &str); 4] = [
        ("handbook", "27a5204277ce124759a8d7deef568aa1f7fa37a222f9f551a9d95971bb40dbd1"),
        ("wrap", "46b5f2e49f25d3884f131f82dbec2b897a1c912c06bd9cd64100fa111608af81"),
        ("empty", "42fbf43d815e192bba49bed830655134f21ac4e04732309e8a1a87733568ecf6"),
        ("multi", "dcd4dbef6aa4bfeccb072780c24382065549b41ad4a209cff6cd63f626661aff"),
    ];

    /// Step 2: an unstyled Markdown document writes a PDF byte-identical to
    /// f60ab93's (no F4/F5 in its fonts, one Tf per line, the same wrap).
    /// No control: equal by design on both.
    #[test]
    fn pdf_format_unstyled_markdown_writes_byte_identical() {
        use sha2::Digest;
        let dir = tempfile::tempdir().unwrap();
        let mut got = Vec::new();
        for (name, md) in fmt_unstyled_docs() {
            let p = dir.path().join(format!("{name}.pdf"));
            write_markdown_as_pdf(&p, &md).unwrap();
            let d = sha2::Sha256::digest(std::fs::read(&p).unwrap());
            got.push((name, d.iter().map(|x| format!("{x:02x}")).collect::<String>()));
        }
        println!("FMT_UNSTYLED_SHA256 {got:?}");
        for ((n, h), (wn, wh)) in got.iter().zip(FMT_UNSTYLED_SHA256.iter()) {
            assert_eq!((n, h.as_str()), (wn, *wh));
        }
    }

    /// pdf-format-p0's two temur source documents (T1, T2), with bold,
    /// italic and both, mid-line, whole-line and in list items.
    const FMT_T1_MD: &str = "# headone headtwo\n\nplain01 plain02 **bold01** plain03 *ital01* plain04 ***both01*** plain05\n\n**bold02 bold03 bold04**\n\n*ital02 ital03 ital04*\n\n***both02 both03 both04***\n\nplain06 plain07 plain08 plain09 plain10 plain11 plain12 plain13 plain14 plain15 plain16\n";
    const FMT_T2_MD: &str = "## headthree\n\n- plain01 **bold01** plain02\n- *ital01* plain03\n\n### headfour headfive\n\nplain04 plain05 plain06 plain07 plain08 plain09 plain10 plain11 plain12 plain13\n";

    /// Step 2: a temur-written PDF keeps its bold, italic and bold-italic
    /// runs (F2, F4 and F5 inside a line), and reads them back with the
    /// same marks; headings read as headings with no marks.
    /// Control: fails on f60ab93, whose writer drops every mark.
    #[test]
    fn pdf_format_writer_keeps_runs_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let p1 = dir.path().join("t1.pdf");
        write_markdown_as_pdf(&p1, FMT_T1_MD).unwrap();
        assert_eq!(
            marked_view(&read_pdf(&p1)),
            [
                "# headone headtwo",
                "plain01 plain02 **bold01** plain03 *ital01* plain04 ***both01*** plain05",
                "**bold02 bold03 bold04**",
                "*ital02 ital03 ital04*",
                "***both02 both03 both04***",
                "plain06 plain07 plain08 plain09 plain10 plain11 plain12 plain13 plain14 plain15 plain16",
            ]
        );
        let p2 = dir.path().join("t2.pdf");
        write_markdown_as_pdf(&p2, FMT_T2_MD).unwrap();
        assert_eq!(
            marked_view(&read_pdf(&p2)),
            [
                "## headthree",
                "- plain01 **bold01** plain02",
                "- *ital01* plain03",
                "### headfour headfive",
                "plain04 plain05 plain06 plain07 plain08 plain09 plain10 plain11 plain12 plain13",
            ]
        );
        let doc = lopdf::Document::load(&p1).unwrap();
        let fonts: Vec<String> = doc
            .objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .filter_map(|d| d.get(b"BaseFont").ok().and_then(|b| b.as_name().ok()).map(|n| String::from_utf8_lossy(n).into_owned()))
            .collect();
        for f in ["Helvetica", "Helvetica-Bold", "Helvetica-Oblique", "Helvetica-BoldOblique"] {
            assert!(fonts.iter().any(|x| x == f), "{f}: {fonts:?}");
        }
    }

    /// Step 2 MARK-LEAK: no literal '*' in a written PDF's text layer when
    /// the source's marks are well formed, for T1, T2 and a styled
    /// document long enough to wrap. Control: passes on f60ab93 too (its
    /// writer drops the marks); pinned so the new writer never prints one.
    #[test]
    fn pdf_format_writer_prints_no_marks() {
        let dir = tempfile::tempdir().unwrap();
        let long = "plain01 plain02 **bold01 bold02 bold03** plain03 *ital01 ital02* plain04 ***both01 both02*** plain05 plain06 plain07 plain08 **bold04** plain09 plain10 plain11 *ital03* plain12 plain13\n";
        for (n, md) in [("t1", FMT_T1_MD), ("t2", FMT_T2_MD), ("long", long)] {
            let p = dir.path().join(format!("{n}.pdf"));
            write_markdown_as_pdf(&p, md).unwrap();
            let raw = pdf_text_before_marks(&p, u64::MAX).0;
            assert!(!raw.contains('*'), "{n}: {raw}");
        }
    }

    /// Step 2: run-aware wrapping keeps the character budget. A styled
    /// paragraph breaks at the same places as its plain text, each run
    /// keeps its style across the break, and a bold run that wraps reads
    /// back bold on both lines. Control: fails on f60ab93 (no marks).
    #[test]
    fn pdf_format_styled_paragraph_wraps_as_plain_text_does() {
        let dir = tempfile::tempdir().unwrap();
        let words: Vec<String> = (1..=30).map(|i| format!("word{i:02}")).collect();
        let plain = words.join(" ");
        let styled = format!("{} **{}** {}", words[..10].join(" "), words[10..16].join(" "), words[16..].join(" "));
        let pp = dir.path().join("plain.pdf");
        let ps = dir.path().join("styled.pdf");
        write_markdown_as_pdf(&pp, &plain).unwrap();
        write_markdown_as_pdf(&ps, &styled).unwrap();
        let a = marked_view(&read_pdf(&pp));
        let b = marked_view(&read_pdf(&ps));
        assert_eq!(a.len(), 3, "{a:?}");
        assert_eq!(b.iter().map(|l| without_marks(l)).collect::<Vec<_>>(), a);
        assert!(b[0].ends_with("**word11 word12 word13**"), "{b:?}");
        assert!(b[1].starts_with("**word14 word15 word16**"), "{b:?}");
    }

    /// wrap_styled over unstyled text gives wrap_chars's lines, character
    /// for character, at both budgets and at small widths. No control:
    /// wrap_styled is new.
    #[test]
    fn pdf_format_wrap_styled_matches_wrap_chars() {
        let samples = [
            "",
            "one",
            "  lead and   inner   spaces  ",
            "The harbour office keeps a ledger of every crossing, and the clerk on the early shift copies the night watch totals.",
            &"y".repeat(250),
            "short then a verylongwordthatrunspasttheedgeofthelineandkeepsgoingforawhile and more",
            "tab\there\u{a0}nbsp \u{3b1}\u{3b2}\u{3b3} end",
        ];
        for s in samples {
            for w in [90, 88, 78, 10, 3, 1] {
                let chars: Vec<(char, u8)> = s.chars().map(|c| (c, 0)).collect();
                let got: Vec<String> = wrap_styled(&chars, w).iter().map(|l| l.iter().map(|(c, _)| *c).collect()).collect();
                assert_eq!(got, wrap_chars(s, w), "{s:?} at {w}");
            }
        }
    }

    /// Step 2 round trip: read -> write -> read keeps every bold, italic
    /// and bold-italic run on P1-P5 (pdf-format-p0's shapes, built here)
    /// and on the temur-written T1 and T2. Control: fails on f60ab93.
    #[test]
    fn pdf_format_round_trip_keeps_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut srcs: Vec<std::path::PathBuf> = Vec::new();
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        b.base14("F3", "Times-Italic");
        b.base14("F4", "Courier-BoldOblique");
        let c = b.standard("F1", "F2", "F3", "F4");
        srcs.push(b.save(dir.path(), "p1.pdf", &[c]));
        let mut b = FmtPdf::new();
        b.truetype("F1", "ABCDEF+ArialMT", 32, 0.0, 80, Some(400));
        b.truetype("F2", "ABCDEF+Arial-BoldMT", 32 | FMT_FLAG_FORCE_BOLD, 0.0, 136, Some(700));
        b.truetype("F3", "ABCDEF+Arial-ItalicMT", 32 | FMT_FLAG_ITALIC, -12.0, 80, Some(400));
        b.truetype("F4", "ABCDEF+Arial-BoldItalicMT", 32 | FMT_FLAG_ITALIC | FMT_FLAG_FORCE_BOLD, -12.0, 136, Some(700));
        let c = b.standard("F1", "F2", "F3", "F4");
        srcs.push(b.save(dir.path(), "p2a.pdf", &[c]));
        let mut b = FmtPdf::new();
        b.truetype("F1", "BCDEEE+Calibri", 32, 0.0, 80, None);
        b.truetype("F2", "BCDEFF+Calibri-Bold", 32, 0.0, 80, None);
        b.truetype("F3", "BCDEGG+Calibri-Italic", 32, -11.0, 80, None);
        b.truetype("F4", "BCDEHH+Calibri-BoldItalic", 32, -11.0, 80, None);
        let c = b.standard("F1", "F2", "F3", "F4");
        srcs.push(b.save(dir.path(), "p2b.pdf", &[c]));
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        let c = "BT 1 0 0 1 72 720 Tm /F1 11 Tf (plain01 plain02 ) Tj 2 Tr (bold01) Tj 0 Tr ( plain03 plain04) Tj ET\n\
                 BT 1 0 0 1 72 700 Tm /F1 11 Tf 2 Tr (bold02 bold03 bold04) Tj 0 Tr ET\n\
                 BT 1 0 0 1 72 680 Tm /F1 11 Tf (plain11 plain12 plain13 plain14 plain15 plain16 plain17 plain18) Tj ET\n";
        srcs.push(b.save(dir.path(), "p3.pdf", &[c.to_string()]));
        let mut b = FmtPdf::new();
        b.truetype("F1", "ABCDEF+Garamond", 32, 0.0, 80, Some(400));
        b.truetype("F2", "ABCDEF+Garamond-Bold", 32, 0.0, 80, Some(400));
        let c = [b.line(720, &[("F1", "plain01 plain02 plain03 plain04")]), b.line(700, &[("F2", "plain05 plain06 plain07")]), b.line(680, &[("F1", "plain08 plain09 plain10 plain11 plain12")])].concat();
        srcs.push(b.save(dir.path(), "p4.pdf", &[c]));
        let mut b = FmtPdf::new();
        b.base14("F1", "Helvetica");
        b.base14("F2", "Helvetica-Bold");
        let c = "BT 1 0 0 1 72 720 Tm /F1 11 Tf (plain01 plain02 ) Tj ET BT 1 0 0.21 1 140 720 Tm /F1 11 Tf (ital01) Tj ET BT 1 0 0 1 180 720 Tm /F1 11 Tf (plain03) Tj ET\n\
                 BT 1 0 0.21 1 72 700 Tm /F1 11 Tf (ital02 ital03 ital04) Tj ET\n\
                 BT 1 0 0 1 72 660 Tm /F2 11 Tf (bold01 bold02) Tj ET\n\
                 BT 1 0 0 1 72 640 Tm /F1 11 Tf (plain04 plain05 plain06 plain07 plain08 plain09) Tj ET\n";
        srcs.push(b.save(dir.path(), "p5.pdf", &[c.to_string()]));
        for (n, md) in [("t1", FMT_T1_MD), ("t2", FMT_T2_MD)] {
            let p = dir.path().join(format!("{n}.pdf"));
            write_markdown_as_pdf(&p, md).unwrap();
            srcs.push(p);
        }
        for src in &srcs {
            let first = read_pdf(src);
            assert!(first.contains('*'), "{}: {first}", src.display());
            let again = src.with_extension("again.pdf");
            write_markdown_as_pdf(&again, &first).unwrap();
            let second = read_pdf(&again);
            assert_eq!(marked_view(&second), marked_view(&first), "{}", src.display());
            assert!(!pdf_text_before_marks(&again, u64::MAX).0.contains('*'), "{}", src.display());
        }
    }
}
