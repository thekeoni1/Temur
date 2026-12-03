//! v0.45.4 (X2): .xls workbooks, built here byte by byte so no binary
//! fixture is checked in. The builder writes the smallest compound file
//! calamine 0.36.1 reads (version 3, 512-byte sectors, one FAT sector, one
//! directory sector) around a Workbook stream of BIFF8 records, either in
//! regular sectors (4096 bytes or more) or in the mini stream (less).
//! All data is fictional.

use serde_json::json;
use temur::tools::{Registry, ToolCtx, ToolError, ToolOutput};

const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FREESECT: u32 = 0xFFFF_FFFF;
const FATSECT: u32 = 0xFFFF_FFFD;
const NOSTREAM: u32 = 0xFFFF_FFFF;

const MALFORMED: &str = "temur could not read this workbook: it is malformed or not a spreadsheet.";

fn too_large(n: u64) -> String {
    format!(
        "This .xls workbook would lay out {n} cells, over the 2000000 cell limit for .xls \
         workbooks temur reads; ask the user to save it as .xlsx, or extract the part you \
         need with bash."
    )
}

// ------------------------------------------------------------ BIFF8

fn rec(typ: u16, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&typ.to_le_bytes());
    v.extend_from_slice(&(data.len() as u16).to_le_bytes());
    v.extend_from_slice(data);
    v
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn bof(dt: u16) -> Vec<u8> {
    let mut d = Vec::new();
    for x in [0x0600u16, dt, 0x0DBB, 0x07CC] {
        d.extend_from_slice(&x.to_le_bytes());
    }
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&0x0206u32.to_le_bytes());
    rec(0x0809, &d)
}

fn eof() -> Vec<u8> {
    rec(0x000A, &[])
}

fn boundsheet(pos: u32, name: &str) -> Vec<u8> {
    let mut d = pos.to_le_bytes().to_vec();
    d.extend_from_slice(&[0, 0, name.len() as u8, 0]);
    d.extend_from_slice(name.as_bytes());
    rec(0x0085, &d)
}

fn sst(strings: &[&str]) -> Vec<u8> {
    let mut d = Vec::new();
    d.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    d.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    for s in strings {
        d.extend_from_slice(&(s.len() as u16).to_le_bytes());
        d.push(0);
        d.extend_from_slice(s.as_bytes());
    }
    rec(0x00FC, &d)
}

/// DIMENSIONS, BIFF8 form: rows [rf, rl), cols [cf, cl).
fn dimensions(rf: u32, rl: u32, cf: u16, cl: u16) -> Vec<u8> {
    let mut d = Vec::new();
    d.extend_from_slice(&rf.to_le_bytes());
    d.extend_from_slice(&rl.to_le_bytes());
    d.extend_from_slice(&cf.to_le_bytes());
    d.extend_from_slice(&cl.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes());
    rec(0x0200, &d)
}

fn rc(row: u16, col: u16) -> Vec<u8> {
    let mut d = row.to_le_bytes().to_vec();
    d.extend_from_slice(&col.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes()); // ixfe
    d
}

fn number(row: u16, col: u16, v: f64) -> Vec<u8> {
    let mut d = rc(row, col);
    d.extend_from_slice(&v.to_le_bytes());
    rec(0x0203, &d)
}

fn labelsst(row: u16, col: u16, idx: u32) -> Vec<u8> {
    let mut d = rc(row, col);
    d.extend_from_slice(&idx.to_le_bytes());
    rec(0x00FD, &d)
}

fn blank(row: u16, col: u16) -> Vec<u8> {
    rec(0x0201, &rc(row, col))
}

fn boolerr(row: u16, col: u16, b: bool) -> Vec<u8> {
    let mut d = rc(row, col);
    d.extend_from_slice(&[b as u8, 0]);
    rec(0x0205, &d)
}

/// FORMULA "=7" with a cached value: Some(number), or None for "a STRING
/// record follows".
fn formula(row: u16, col: u16, cached: Option<f64>) -> Vec<u8> {
    let mut d = rc(row, col);
    match cached {
        Some(v) => d.extend_from_slice(&v.to_le_bytes()),
        None => d.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0xFF, 0xFF]),
    }
    d.extend_from_slice(&0u16.to_le_bytes()); // grbit
    d.extend_from_slice(&0u32.to_le_bytes()); // chn
    d.extend_from_slice(&3u16.to_le_bytes()); // cce
    d.extend_from_slice(&[0x1E, 7, 0]); // PtgInt 7
    rec(0x0006, &d)
}

/// STRING, the cached text of the formula before it.
fn string(s: &str) -> Vec<u8> {
    let mut d = (s.len() as u16).to_le_bytes().to_vec();
    d.push(0);
    d.extend_from_slice(s.as_bytes());
    rec(0x0207, &d)
}

/// A Workbook stream: globals (BOF, `extra_globals`, BOUNDSHEETs, SST,
/// EOF), then each sheet's substream (BOF, its records, EOF).
fn workbook(sheets: &[(&str, Vec<u8>)], strings: &[&str], extra_globals: &[u8]) -> Vec<u8> {
    let globals = |pos: &[u32]| {
        let mut g = bof(0x0005);
        g.extend_from_slice(extra_globals);
        for ((name, _), p) in sheets.iter().zip(pos) {
            g.extend(boundsheet(*p, name));
        }
        if !strings.is_empty() {
            g.extend(sst(strings));
        }
        g.extend(eof());
        g
    };
    let mut off = globals(&vec![0; sheets.len()]).len() as u32;
    let mut pos = Vec::new();
    let mut bodies = Vec::new();
    for (_, recs) in sheets {
        let body = cat(&[&bof(0x0010), recs, &eof()]);
        pos.push(off);
        off += body.len() as u32;
        bodies.push(body);
    }
    let mut s = globals(&pos);
    for b in bodies {
        s.extend(b);
    }
    s
}

// -------------------------------------------------------------- CFB

fn le32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn dirent(name: &str, typ: u8, child: u32, start: u32, size: u32) -> Vec<u8> {
    let mut e = vec![0u8; 128];
    if !name.is_empty() {
        let n: Vec<u8> = name.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect();
        e[..n.len()].copy_from_slice(&n);
        e[64..66].copy_from_slice(&(n.len() as u16).to_le_bytes());
    }
    e[66] = typ;
    e[67] = 1;
    e[68..72].copy_from_slice(&NOSTREAM.to_le_bytes());
    e[72..76].copy_from_slice(&NOSTREAM.to_le_bytes());
    e[76..80].copy_from_slice(&child.to_le_bytes());
    e[116..120].copy_from_slice(&start.to_le_bytes());
    e[120..124].copy_from_slice(&size.to_le_bytes());
    e
}

fn header(minifat_start: u32, minifat_len: u32) -> Vec<u8> {
    let mut h = vec![0u8; 512];
    h[..8].copy_from_slice(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1");
    for (at, v) in [(24, 0x003Eu16), (26, 3), (28, 0xFFFE), (30, 9), (32, 6)] {
        h[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    let fields = [0u32, 1, 1, 0, 4096, minifat_start, minifat_len, ENDOFCHAIN, 0];
    h[40..76].copy_from_slice(&le32s(&fields));
    let mut difat = vec![FREESECT; 109];
    difat[0] = 0;
    h[76..512].copy_from_slice(&le32s(&difat));
    h
}

/// The compound file. A stream of 4096 bytes or more (padded to it unless
/// `mini`) lives in regular sectors 2..; with `mini` the stream must be
/// under 4096 bytes and lives in the mini stream (sector 2 is the minifat,
/// 3.. the mini stream).
fn cfb(stream: &[u8], mini: bool) -> Vec<u8> {
    let mut stream = stream.to_vec();
    if !mini && stream.len() < 4096 {
        stream.resize(4096, 0);
    }
    assert!(!mini || stream.len() < 4096);
    let mut fat = vec![FATSECT, ENDOFCHAIN];
    let (dirs, body) = if mini {
        let nmini = stream.len().div_ceil(64);
        let mut ministream = stream.clone();
        ministream.resize(nmini * 64, 0);
        let nsec = ministream.len().div_ceil(512);
        fat.push(ENDOFCHAIN); // sector 2: the minifat
        for i in 0..nsec {
            fat.push(if i + 1 < nsec { 3 + i as u32 + 1 } else { ENDOFCHAIN });
        }
        let mut minifat: Vec<u32> = (0..nmini)
            .map(|i| if i + 1 < nmini { i as u32 + 1 } else { ENDOFCHAIN })
            .collect();
        minifat.resize(128, FREESECT);
        let mut body = le32s(&minifat);
        ministream.resize(nsec * 512, 0);
        body.extend(ministream);
        let d = cat(&[
            &dirent("Root Entry", 5, 1, 3, (nmini * 64) as u32),
            &dirent("Workbook", 2, NOSTREAM, 0, stream.len() as u32),
        ]);
        (d, body)
    } else {
        let nsec = stream.len().div_ceil(512);
        for i in 0..nsec {
            fat.push(if i + 1 < nsec { 2 + i as u32 + 1 } else { ENDOFCHAIN });
        }
        let mut body = stream.clone();
        body.resize(nsec * 512, 0);
        let d = cat(&[
            &dirent("Root Entry", 5, 1, ENDOFCHAIN, 0),
            &dirent("Workbook", 2, NOSTREAM, 2, stream.len() as u32),
        ]);
        (d, body)
    };
    assert!(fat.len() <= 128, "one FAT sector only");
    fat.resize(128, FREESECT);
    let mut dirs = dirs;
    dirs.extend(dirent("", 0, NOSTREAM, 0, 0));
    dirs.extend(dirent("", 0, NOSTREAM, 0, 0));
    let h = if mini { header(2, 1) } else { header(ENDOFCHAIN, 0) };
    cat(&[&h, &le32s(&fat), &dirs, &body])
}

fn one_sheet(recs: &[Vec<u8>]) -> Vec<u8> {
    cfb(&workbook(&[("Data", recs.concat())], &[], &[]), false)
}

// ---------------------------------------------------------- running

fn read_bytes(bytes: &[u8]) -> Result<ToolOutput, ToolError> {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("book.xls");
    std::fs::write(&p, bytes).unwrap();
    let reg = Registry::standard();
    let mut ctx = ToolCtx::new(dir.path().to_path_buf());
    reg.execute("read", json!({"filePath": p.to_str().unwrap()}), &mut ctx)
}

fn content_of(out: &str) -> String {
    let start = out.find("<content>").expect("content") + "<content>".len();
    let end = out.find("</content>").expect("/content");
    out[start..end].to_string()
}

fn refused(bytes: &[u8]) -> String {
    read_bytes(bytes).unwrap_err().to_string()
}

// ------------------------------------------------------- honest files

/// Numbers, SST strings, a formula with a cached number, a formula with a
/// cached string, a blank (which calamine drops) and a boolean.
fn honest_sheet() -> Vec<u8> {
    cat(&[
        &dimensions(0, 4, 0, 3),
        &labelsst(0, 0, 0),
        &labelsst(0, 1, 1),
        &labelsst(0, 2, 2),
        &number(1, 0, 1.0),
        &number(1, 1, 2.5),
        &formula(1, 2, Some(7.0)),
        &number(2, 0, 3.0),
        &blank(2, 1),
        &formula(2, 2, None),
        &string("seven"),
        &number(3, 0, 4.0),
        &boolerr(3, 1, true),
    ])
}

/// The read's whole <content>, framing included: the line numbers, the
/// empty line after the last row's newline, and the end-of-file footer.
const HONEST_CONTENT: &str = "\n1: == Sheet: Data ==\n2: item,value,calc\n3: 1,2.5,7\n4: 3,,seven\n5: 4,true\n6: \n\n(End of file - total 6 lines)\n";

#[test]
fn an_honest_xls_reads_with_its_exact_text() {
    let file = cfb(&workbook(&[("Data", honest_sheet())], &["item", "value", "calc"], &[]), false);
    let out = read_bytes(&file).unwrap();
    assert_eq!(content_of(&out.output), HONEST_CONTENT, "{}", out.output);
}

#[test]
fn an_honest_xls_in_the_mini_stream_reads_the_same() {
    let stream = workbook(&[("Data", honest_sheet())], &["item", "value", "calc"], &[]);
    assert!(stream.len() < 4096);
    let out = read_bytes(&cfb(&stream, true)).unwrap();
    assert_eq!(content_of(&out.output), HONEST_CONTENT, "{}", out.output);
}

#[test]
fn an_honest_two_sheet_xls_reads_both_sheets() {
    let first = cat(&[&dimensions(0, 2, 0, 2), &labelsst(0, 0, 0), &number(0, 1, 10.0), &labelsst(1, 0, 1), &number(1, 1, 20.0)]);
    let second = cat(&[&dimensions(0, 1, 0, 3), &number(0, 0, 1.0), &number(0, 1, 2.0), &number(0, 2, 3.0)]);
    let file = cfb(&workbook(&[("North", first), ("South", second)], &["ash", "oak"], &[]), false);
    let out = read_bytes(&file).unwrap();
    assert_eq!(
        content_of(&out.output),
        "\n1: == Sheet: North ==\n2: ash,10\n3: oak,20\n4: == Sheet: South ==\n5: 1,2,3\n6: \n\n(End of file - total 6 lines)\n",
        "{}",
        out.output
    );
}

// ----------------------------------------------------- the layout cap

#[test]
fn a_huge_dimensions_record_is_refused_before_calamine_lays_it_out() {
    // rows 0..0xFFFFFFFF by cols 0..0x100: calamine's reserve is
    // 4,294,967,295 x 256 cells, a capacity-overflow panic on i686 (R).
    let err = refused(&one_sheet(&[dimensions(0, u32::MAX, 0, 0x100), number(0, 0, 1.0)]));
    assert_eq!(err, too_large(4_294_967_295 * 256 + 1), "{err}");
}

#[test]
fn two_far_apart_cells_are_refused_before_calamine_lays_them_out() {
    // DIMENSIONS cannot cover column 65535 (colMac is a u16), so it says
    // 1x1; the span calamine would allocate is 65,536 x 65,536. If calamine
    // were reached (these tests run as i686), that allocation would end in
    // a capacity-overflow panic, never in this refusal's text.
    let err = refused(&one_sheet(&[dimensions(0, 1, 0, 1), number(0, 0, 1.0), number(65535, 65535, 2.0)]));
    assert_eq!(err, too_large(65_536 * 65_536), "{err}");
}

#[test]
fn far_cells_with_honest_dimensions_are_refused() {
    // R's b3: the DIMENSIONS covers both cells, 65,536 x 256, which is the
    // reserve, checked before the range.
    let err = refused(&one_sheet(&[dimensions(0, 65536, 0, 256), number(0, 0, 1.0), number(65535, 255, 2.0)]));
    assert_eq!(err, too_large(65_536 * 256 + 2), "{err}");
}

/// A sheet whose value span is `rows` x `cols` from two corner cells.
fn corner_sheet(rows: u16, cols: u16) -> Vec<u8> {
    cat(&[&dimensions(0, 1, 0, 1), &number(0, 0, 1.0), &number(rows - 1, cols - 1, 2.0)])
}

#[test]
fn spans_summed_over_two_sheets_are_refused_when_each_is_under() {
    // 1,200 x 1,000 = 1,200,000 cells each: each under 2,000,000, the two
    // together over it.
    let file = cfb(&workbook(&[("A", corner_sheet(1200, 1000)), ("B", corner_sheet(1200, 1000))], &[], &[]), false);
    assert_eq!(refused(&file), too_large(2_400_000));
}

#[test]
fn formula_spans_count_toward_the_cap() {
    // A formula at each corner is both a value cell and a formula cell, so
    // 1,000 x 1,000 counts twice: 2,000,000 reads, one more column refuses.
    let sheet = |cols: u16| cat(&[&dimensions(0, 1, 0, 1), &formula(0, 0, Some(1.0)), &formula(999, cols - 1, Some(2.0))]);
    assert!(read_bytes(&one_sheet(&[sheet(1000)])).is_ok());
    assert_eq!(refused(&one_sheet(&[sheet(1001)])), too_large(2_002_000));
}

#[test]
fn a_layout_at_the_cap_reads_and_one_cell_more_is_refused() {
    // 2,000 x 1,000 = 2,000,000 exactly: the boundary reads, and calamine
    // lays it out (the "More of this document" window proves the read got
    // through). 2,000 x 1,000 plus one more row of 1,000 is refused.
    let out = read_bytes(&one_sheet(&[corner_sheet(2000, 1000)])).unwrap();
    assert!(out.output.contains("== Sheet: Data =="), "{}", out.output);
    let over = cat(&[&dimensions(0, 1, 0, 1), &number(0, 0, 1.0), &number(2000, 999, 2.0)]);
    assert_eq!(refused(&one_sheet(&[over])), too_large(2_001_000));
}

#[test]
fn a_reserve_at_the_cap_reads_and_one_more_is_refused() {
    // Reserve plus cells pushed, per sheet: 1,999,999 + 1 reads,
    // 2,000,000 + 1 is refused.
    assert!(read_bytes(&one_sheet(&[dimensions(0, 1_999_999, 0, 1), number(0, 0, 1.0)])).is_ok());
    assert_eq!(refused(&one_sheet(&[dimensions(0, 2_000_000, 0, 1), number(0, 0, 1.0)])), too_large(2_000_001));
}

#[test]
fn an_encrypted_xls_still_gets_the_password_message() {
    // FILEPASS is handed through: calamine refuses it before any sheet.
    let filepass = rec(0x002F, &[1, 0, 0, 0]);
    let file = cfb(&workbook(&[("Data", corner_sheet(65535, 65535))], &[], &filepass), false);
    let err = refused(&file);
    assert!(err.contains("password protected"), "{err}");
}

// --------------------------------------------------- malformed files

fn honest_file() -> Vec<u8> {
    cfb(&workbook(&[("Data", honest_sheet())], &["item", "value", "calc"], &[]), false)
}

fn set32(f: &mut [u8], at: usize, v: u32) {
    f[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

#[test]
fn a_fat_cycle_is_refused_without_a_panic() {
    // The directory sector (1) chains to itself: calamine reads the
    // directory to ENDOFCHAIN with no length limit and never gets there.
    let mut f = honest_file();
    set32(&mut f, 512 + 4, 1);
    assert_eq!(refused(&f), MALFORMED);
}

#[test]
fn a_difat_cycle_is_refused_without_a_panic() {
    // The header names the last stream sector as a DIFAT sector, and its
    // last entry names itself: calamine's DIFAT loop never ends.
    let mut f = honest_file();
    let last = (f.len() / 512 - 2) as u32;
    let at = f.len() - 4;
    set32(&mut f, at, last);
    set32(&mut f, 68, last);
    assert_eq!(refused(&f), MALFORMED);
}

#[test]
fn more_fat_sectors_than_the_file_has_are_refused_without_a_panic() {
    // Every header DIFAT entry names sector 0: 109 FAT sectors from a file
    // of 11. Chained DIFAT sectors doing the same would build a FAT that
    // grows with the square of the file size.
    let mut f = honest_file();
    for i in 0..109 {
        set32(&mut f, 76 + 4 * i, 0);
    }
    assert_eq!(refused(&f), MALFORMED);
}

#[test]
fn a_truncated_xls_is_refused_without_a_panic() {
    let f = honest_file();
    assert_eq!(refused(&f[..f.len() - 700]), MALFORMED);
    assert_eq!(refused(&f[..300]), MALFORMED);
}

#[test]
fn a_sector_shift_out_of_range_is_refused_without_a_panic() {
    let mut f = honest_file();
    f[30] = 0x0A;
    assert_eq!(refused(&f), MALFORMED);
}

#[test]
fn a_directory_entry_past_the_end_is_refused_without_a_panic() {
    let mut f = honest_file();
    // The Workbook entry is the second directory entry, in sector 1.
    let entry = 1024 + 128;
    set32(&mut f, entry + 116, 100_000);
    assert_eq!(refused(&f), MALFORMED);
    let mut f = honest_file();
    set32(&mut f, entry + 120, 1_000_000);
    assert_eq!(refused(&f), MALFORMED);
}

#[test]
fn a_boundsheet_offset_past_the_stream_is_refused_without_a_panic() {
    // calamine slices `&stream[pos..]` and panics past the end.
    let stream = workbook(&[("Data", honest_sheet())], &[], &[]);
    let mut stream = stream;
    let at = stream.windows(2).position(|w| w == [0x85, 0x00]).unwrap() + 4;
    stream[at..at + 4].copy_from_slice(&1_000_000u32.to_le_bytes());
    assert_eq!(refused(&cfb(&stream, false)), MALFORMED);
}

// ------------------------------------------- a panic inside calamine

#[test]
fn a_calamine_panic_on_an_xls_is_the_malformed_sentence() {
    // A CodePage record of one byte: the pre-scan does not read CodePage,
    // so the file passes it, and calamine's read_u16 panics on it during
    // the open. v0.45.3 exited 101 on this file (v053-logs/B).
    let codepage = rec(0x0042, &[0xE4]);
    let file = cfb(&workbook(&[("Data", honest_sheet())], &["item", "value", "calc"], &codepage), false);
    assert_eq!(refused(&file), MALFORMED);
}
