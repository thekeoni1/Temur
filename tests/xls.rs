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

// ======================================================= v0.45.5 (X4)
//
// The text calamine builds at open: formula text, shared strings and their
// per-cell copies, names and sheet names. These files reach tens of MiB of
// text, so they use a compound file with 4096-byte sectors and as many FAT
// sectors as the stream needs.

use calamine::{Data, Reader, Xls};
use std::io::Cursor;

const TEXT_CAP: u64 = 67_108_864;

fn too_much_text(n: u64) -> String {
    format!(
        "This .xls workbook could take {n} bytes of memory to open, over the 67108864 byte \
         limit for .xls workbooks temur reads; ask the user to save it as .xlsx, or extract \
         the part you need with bash."
    )
}

fn is_text_refusal(err: &str) -> bool {
    err.starts_with("This .xls workbook could take ")
        && err.contains(" bytes of memory to open, over the 67108864 byte limit")
}

/// A version 4 compound file (4096-byte sectors): the header's DIFAT names
/// up to 109 FAT sectors, then the directory, then the stream.
fn cfb4(stream: &[u8]) -> Vec<u8> {
    const S: usize = 4096;
    // Under 4096 bytes calamine looks in the mini stream; pad as Excel does.
    let mut stream = stream.to_vec();
    if stream.len() < S {
        stream.resize(S, 0);
    }
    let stream = &stream[..];
    let nsec = stream.len().div_ceil(S).max(1);
    let mut nfat = 1;
    while nfat + 1 + nsec > nfat * 1024 {
        nfat += 1;
    }
    assert!(nfat <= 109);
    let first = (nfat + 1) as u32;
    let mut fat = vec![FATSECT; nfat];
    fat.push(ENDOFCHAIN); // the directory
    for i in 0..nsec {
        fat.push(if i + 1 < nsec { first + i as u32 + 1 } else { ENDOFCHAIN });
    }
    fat.resize(nfat * 1024, FREESECT);
    let mut h = vec![0u8; S];
    h[..8].copy_from_slice(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1");
    for (at, v) in [(24, 0x003Eu16), (26, 4), (28, 0xFFFE), (30, 12), (32, 6)] {
        h[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    let fields = [1u32, nfat as u32, nfat as u32, 0, 4096, ENDOFCHAIN, 0, ENDOFCHAIN, 0];
    h[40..76].copy_from_slice(&le32s(&fields));
    let mut difat: Vec<u32> = (0..nfat as u32).collect();
    difat.resize(109, FREESECT);
    h[76..512].copy_from_slice(&le32s(&difat));
    // A v4 root entry may not start at ENDOFCHAIN (cfb.rs:136): point it at
    // the stream with size 0.
    let mut root = dirent("Root Entry", 5, 1, first, 0);
    let mut wb = dirent("Workbook", 2, NOSTREAM, first, 0);
    wb[120..128].copy_from_slice(&(stream.len() as u64).to_le_bytes());
    root[120..128].copy_from_slice(&0u64.to_le_bytes());
    let mut dirs = cat(&[&root, &wb]);
    dirs.resize(S, 0);
    let mut body = stream.to_vec();
    body.resize(nsec * S, 0);
    cat(&[&h, &le32s(&fat), &dirs, &body])
}

fn codepage(cp: u16) -> Vec<u8> {
    rec(0x0042, &cp.to_le_bytes())
}

/// EXTERNSHEET with one XTI naming sheet 0.
fn externsheet_one() -> Vec<u8> {
    rec(0x0017, &[1, 0, 0, 0, 0, 0, 0, 0])
}

/// BIFF8 LBL with a compressed (flag 0) name and `rgce`.
fn lbl(name: &[u8], rgce: &[u8]) -> Vec<u8> {
    let mut d = vec![0, 0, 0, name.len() as u8];
    d.extend_from_slice(&(rgce.len() as u16).to_le_bytes());
    d.extend_from_slice(&[0; 8]);
    d.push(0);
    d.extend_from_slice(name);
    d.extend_from_slice(rgce);
    rec(0x0018, &d)
}

/// The v054 defined name: 255 bytes of UTF-16 CJK with the high-byte flag,
/// which calamine reads as 127 characters, 381 UTF-8 bytes.
fn cjk_lbl() -> Vec<u8> {
    let mut d = vec![0, 0, 0, 255, 0, 0];
    d.extend_from_slice(&[0; 8]);
    d.push(1);
    d.extend((0..255).map(|i| if i % 2 == 0 { 0x00 } else { 0x4E }));
    rec(0x0018, &d)
}

/// BOUNDSHEET with a UTF-16 name.
fn boundsheet_u16(pos: u32, name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut d = pos.to_le_bytes().to_vec();
    d.extend_from_slice(&[0, 0, units.len() as u8, 1]);
    d.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    rec(0x0085, &d)
}

/// FORMULA with a cached number and the given parsed expression.
fn formula_rgce(row: u16, col: u16, cached: f64, rgce: &[u8]) -> Vec<u8> {
    let mut d = rc(row, col);
    d.extend_from_slice(&cached.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&(rgce.len() as u16).to_le_bytes());
    d.extend_from_slice(rgce);
    rec(0x0006, &d)
}

/// `first` and then `(first, op)` repeated, as long as one FORMULA record
/// allows (`k` given or the most that fit).
fn chain(first: &[u8], op: u8, k: Option<usize>) -> Vec<u8> {
    let unit = first.len() + 1;
    let k = k.unwrap_or((65535 - 22 - first.len()) / unit);
    let mut v = first.to_vec();
    for _ in 0..k {
        v.extend_from_slice(first);
        v.push(op);
    }
    v
}

const PTG_NAME1: [u8; 5] = [0x23, 1, 0, 0, 0];

/// A Workbook stream with arbitrary globals and sheet records, and a
/// BOUNDSHEET builder (UTF-16 names when `wide`).
fn stream(globals: &[u8], sheets: &[(&str, Vec<u8>)], wide: bool) -> Vec<u8> {
    let bs = |p: u32, n: &str| if wide { boundsheet_u16(p, n) } else { boundsheet(p, n) };
    let g = |pos: &[u32]| {
        let mut g = bof(0x0005);
        g.extend_from_slice(globals);
        for ((n, _), p) in sheets.iter().zip(pos) {
            g.extend(bs(*p, n));
        }
        g.extend(eof());
        g
    };
    let mut off = g(&vec![0; sheets.len()]).len() as u32;
    let mut pos = Vec::new();
    let mut bodies = Vec::new();
    for (_, recs) in sheets {
        let body = cat(&[&bof(0x0010), recs, &eof()]);
        pos.push(off);
        off += body.len() as u32;
        bodies.push(body);
    }
    let mut s = g(&pos);
    for b in bodies {
        s.extend(b);
    }
    s
}

/// The bytes calamine holds once open that can be seen from outside: every
/// cell string, every formula text, every defined name and its formula, and
/// each sheet name three times. The pre-scan's figure must be at least
/// this. None if calamine refuses or panics.
fn calamine_bytes(bytes: &[u8]) -> Option<u64> {
    let bytes = bytes.to_vec();
    let hushed = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let r = std::panic::catch_unwind(move || {
        let mut x = Xls::new(Cursor::new(bytes)).ok()?;
        let mut n: u64 = 0;
        for (name, f) in x.defined_names() {
            n += (name.len() + f.len()) as u64;
        }
        for name in x.sheet_names() {
            n += 3 * name.len() as u64;
            if let Ok(r) = x.worksheet_range(&name) {
                for c in r.used_cells() {
                    if let Data::String(s) = c.2 {
                        n += s.len() as u64;
                    }
                }
            }
            if let Ok(f) = x.worksheet_formula(&name) {
                for c in f.used_cells() {
                    n += c.2.len() as u64;
                }
            }
        }
        Some(n)
    });
    std::panic::set_hook(hushed);
    r.ok().flatten()
}

fn figure(bytes: &[u8]) -> u64 {
    temur::tools::xls_text_figure(bytes).expect("the pre-scan walks the file")
}

/// The figure is at least what calamine holds, and calamine reads it.
fn assert_bounded(name: &str, bytes: &[u8]) {
    let held = calamine_bytes(bytes).unwrap_or_else(|| panic!("{name}: calamine opens it"));
    let fig = figure(bytes);
    assert!(fig >= held, "{name}: figure {fig} < calamine {held}");
}

// ------------------------------------------- f-names, at the boundary

/// The v054 shape: one sheet, the 381-byte name, `full` formulas of
/// `ptgName (ptgName &)*k` and one more of k2 tokens. The figure is:
///   sheet "Data": 3 x 4 + 512 = 524
///   the name: 381 + 64, and 19 for its empty formula ("empty rgce" <= 19)
///   each formula: 381 + 383 k (a name, then "&" and a name per pair)
///   the largest one again twice (it and a split_off copy while it builds).
fn f_names(full: usize, k: usize, k2: usize) -> (Vec<u8>, u64) {
    let t = |k: usize| 381 + 383 * k as u64;
    let mut recs = dimensions(0, full as u32 + 1, 0, 1);
    for r in 0..full {
        recs.extend(formula_rgce(r as u16, 0, 0.0, &chain(&PTG_NAME1, 0x08, Some(k))));
    }
    recs.extend(formula_rgce(full as u16, 0, 0.0, &chain(&PTG_NAME1, 0x08, Some(k2))));
    let fig = 524 + 381 + 64 + 19 + full as u64 * t(k) + t(k2) + 2 * t(k.max(k2));
    (cfb4(&stream(&cjk_lbl(), &[("Data", recs)], false)), fig)
}

#[test]
fn formula_text_just_under_the_cap_reads_and_one_token_more_is_refused() {
    let (full, k) = (15, 10_000);
    let (_, base) = f_names(full, k, 0);
    // One more formula of k2 pairs, as many as fit under the cap.
    let k2 = ((TEXT_CAP - base) / 383) as usize;
    let (under, fig) = f_names(full, k, k2);
    assert!(fig <= TEXT_CAP && TEXT_CAP - fig < 383, "{fig}");
    assert_eq!(figure(&under), fig);
    assert!(read_bytes(&under).is_ok());
    let (over, fig) = f_names(full, k, k2 + 1);
    assert!(fig > TEXT_CAP);
    assert_eq!(refused(&over), too_much_text(fig));
}

#[test]
fn formula_text_over_two_sheets_is_refused_when_each_is_under() {
    let sheet = |n: usize| {
        let mut recs = dimensions(0, n as u32, 0, 1);
        for r in 0..n {
            recs.extend(formula_rgce(r as u16, 0, 0.0, &chain(&PTG_NAME1, 0x08, None)));
        }
        recs
    };
    let one = cfb4(&stream(&cjk_lbl(), &[("A", sheet(9))], false));
    let two = cfb4(&stream(&cjk_lbl(), &[("A", sheet(9)), ("B", sheet(9))], false));
    assert!(figure(&one) <= TEXT_CAP);
    assert!(is_text_refusal(&refused(&two)), "{}", refused(&two));
}

// ---------------------------------- each amplifier over 8x is refused

fn assert_text_refused(name: &str, bytes: &[u8]) {
    assert!(bytes.len() <= 8 * 1024 * 1024, "{name}: {} bytes", bytes.len());
    let err = refused(bytes);
    assert!(is_text_refusal(&err), "{name}: {err}");
}

/// The longest sheet name: 255 CJK characters, 765 UTF-8 bytes.
fn long_sheet() -> String {
    "\u{4e00}".repeat(255)
}

#[test]
fn a_shared_string_copied_into_many_cells_is_refused() {
    // One SST string of 65,535 characters (196,605 UTF-8 bytes) and 350
    // LabelSst cells, all at A1: each is a clone (xls.rs:1057).
    let chars: Vec<u8> = (0..65535u32).flat_map(|_| [0x00, 0x4E]).collect();
    let mut first = vec![1, 0, 0, 0, 1, 0, 0, 0, 0xFF, 0xFF, 1];
    let room = (65535 - first.len()) / 2 * 2;
    first.extend_from_slice(&chars[..room]);
    let mut g = rec(0x00FC, &first);
    for part in chars[room..].chunks(65534) {
        g.extend(rec(0x003C, &cat(&[&[1], part])));
    }
    let cells: Vec<u8> = (0..350).flat_map(|_| labelsst(0, 0, 0)).collect();
    let f = cfb4(&stream(&g, &[("Data", cat(&[&dimensions(0, 1, 0, 1), &cells]))], false));
    assert_text_refused("sst-clone", &f);
}

#[test]
fn a_long_sheet_name_through_3d_references_is_refused() {
    for (name, first) in [
        ("f-sheetref", vec![0x3A, 0, 0, 0, 0, 0, 0]),
        ("f-area3d", vec![0x3B, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
    ] {
        let n = if first.len() == 7 { 12 } else { 16 };
        let mut recs = dimensions(0, n, 0, 1);
        for r in 0..n {
            recs.extend(formula_rgce(r as u16, 0, 0.0, &chain(&first, 0x08, None)));
        }
        let sheet = long_sheet();
        let f = cfb4(&stream(&externsheet_one(), &[(&sheet, recs)], true));
        assert_text_refused(name, &f);
    }
}

#[test]
fn attr_space_and_long_numbers_in_formulas_are_refused() {
    for (name, first, n) in [
        ("f-attrspace", vec![0x1E, 0, 0, 0x19, 0x40, 0x00, 0xFF], 36),
        ("f-num", cat(&[&[0x1F], &(-2.2250738585072014e-308f64).to_le_bytes()]), 34),
    ] {
        let mut recs = dimensions(0, n, 0, 1);
        for r in 0..n {
            recs.extend(formula_rgce(r as u16, 0, 0.0, &chain(&first, 0x08, None)));
        }
        let f = cfb4(&stream(&[], &[("Data", recs)], false));
        assert_text_refused(name, &f);
    }
}

#[test]
fn many_defined_names_on_a_long_sheet_name_are_refused() {
    // Each LBL is "<765-byte sheet name>!$A$1" from 26 bytes.
    let one = lbl(b"", &[0x3A, 0, 0, 0, 0, 0, 0]);
    let g = cat(&[&externsheet_one(), &one.repeat(90_000)]);
    let sheet = long_sheet();
    let f = cfb4(&stream(&g, &[(&sheet, dimensions(0, 1, 0, 1))], true));
    assert_text_refused("lbl-flood", &f);
}

#[test]
fn many_sheets_are_refused() {
    // 140,000 BOUNDSHEETs, each with its own empty substream.
    let n = 140_000;
    let names: Vec<String> = (0..n).map(|i| format!("{i:x}")).collect();
    let sheets: Vec<(&str, Vec<u8>)> = names.iter().map(|s| (s.as_str(), Vec::new())).collect();
    let f = cfb4(&stream(&[], &sheets, false));
    assert_text_refused("boundsheet-flood", &f);
}

#[test]
fn labels_that_reserve_more_than_they_hold_are_refused() {
    // LABEL with cch 65,535 and no characters: calamine reserves cch bytes
    // before it decodes (xls.rs:1021).
    let one = rec(0x0204, &cat(&[&rc(0, 0), &[0xFF, 0xFF, 0]]));
    let f = cfb4(&stream(&[], &[("Data", cat(&[&dimensions(0, 1, 0, 1), &one.repeat(1100)]))], false));
    assert_text_refused("label-cap", &f);
}

// ------------------- routes too small to pass the cap in 8 MiB: bounded

#[test]
fn routes_under_8x_are_counted_at_least_as_calamine_holds_them_and_read() {
    let sheet_of = |recs: Vec<u8>| cat(&[&dimensions(0, 1, 0, 1), &recs]);
    let formulas = |first: &[u8]| {
        (0..4).flat_map(|r| formula_rgce(r, 0, 0.0, &chain(first, 0x08, None))).collect::<Vec<u8>>()
    };
    let label_80 = rec(0x0204, &cat(&[&rc(0, 0), &[0xF0, 0x00, 0], &[0x80; 240]]));
    let merges = rec(0x00E5, &cat(&[&(8191u16).to_le_bytes(), &[0, 0, 1, 0, 0, 0, 1, 0].repeat(8191)]));
    let mut sst_empty = vec![0u8; 8];
    sst_empty.extend(vec![0u8; 3 * 20_000]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("f-err", cfb4(&stream(&[], &[("Data", sheet_of(formulas(&[0x1C, 0x2B])))], false))),
        ("f-funcvar", cfb4(&stream(&[], &[("Data", sheet_of(formulas(&[0x22, 0, 0x7E, 0x01])))], false))),
        ("f-unrec", cfb4(&stream(&[], &[("Data", sheet_of(formula_rgce(9, 9, 0.0, &[]).repeat(20_000)))], false))),
        ("sst-empty", cfb4(&stream(&rec(0x00FC, &sst_empty), &[("Data", sheet_of(Vec::new()))], false))),
        ("label-cp1252", cfb4(&stream(&codepage(1252), &[("Data", sheet_of(label_80.repeat(200)))], false))),
        ("f-str", cfb4(&stream(&codepage(1252), &[("Data", sheet_of(formulas(&cat(&[&[0x17, 0xFF, 0x00], &[0x80; 255]]))))], false))),
        ("cont-flood", cfb4(&stream(&cat(&[&rec(0x00FF, &[0; 8]), &rec(0x003C, &[]).repeat(50_000)]), &[("Data", sheet_of(Vec::new()))], false))),
        ("mergecells", cfb4(&stream(&[], &[("Data", sheet_of(merges.repeat(4)))], false))),
    ];
    for (name, f) in cases {
        assert_bounded(name, &f);
        assert!(read_bytes(&f).is_ok(), "{name} reads");
    }
}

// ------------------------------------------ an honest workbook, with names

#[test]
fn an_honest_workbook_with_a_defined_name_and_formulas_reads_with_its_exact_text() {
    // Total = Data!$A$1:$A$3; B1 = SUM(Total), C1 = PI(), D1 = "a"&"b",
    // E1 = Data!$A$1 (3D), with cached values.
    let area3d = [0x3B, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0];
    let g = cat(&[&externsheet_one(), &lbl(b"Total", &area3d)]);
    let ab = cat(&[&[0x17, 1, 0, b'a', 0x17, 1, 0, b'b', 0x08]]);
    let mut d1 = rc(0, 3);
    d1.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0xFF, 0xFF]);
    d1.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    d1.extend_from_slice(&(ab.len() as u16).to_le_bytes());
    d1.extend_from_slice(&ab);
    let recs = cat(&[
        &dimensions(0, 3, 0, 5),
        &number(0, 0, 1.0),
        &number(1, 0, 2.0),
        &number(2, 0, 3.0),
        &formula_rgce(0, 1, 6.0, &[0x23, 1, 0, 0, 0, 0x22, 1, 4, 0]),
        &formula_rgce(0, 2, 3.5, &[0x21, 19, 0]),
        &rec(0x0006, &d1),
        &string("ab"),
        &formula_rgce(0, 4, 1.0, &[0x3A, 0, 0, 0, 0, 0, 0]),
    ]);
    let f = cfb4(&stream(&g, &[("Data", recs)], false));
    // calamine parsed every formula, and the figure covers what it holds.
    let mut x = Xls::new(Cursor::new(f.clone())).unwrap();
    let texts: Vec<String> = x.worksheet_formula("Data").unwrap().used_cells().map(|c| c.2.clone()).collect();
    assert_eq!(texts, ["SUM(Total)", "PI()", "\"a\"&\"b\"", "Data!A1"]);
    assert_eq!(x.defined_names(), [("Total".to_string(), "Data!$A$1:$A$3".to_string())]);
    assert_bounded("honest-names", &f);
    let out = read_bytes(&f).unwrap();
    assert_eq!(
        content_of(&out.output),
        "\n1: == Sheet: Data ==\n2: 1,6,3.5,ab,1\n3: 2\n4: 3\n5: \n\n(End of file - total 5 lines)\n"
    );
}

// --------------------------------------- the bound, token by token

/// A small seeded generator, so the token mix is the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// One whole token of every kind parse_formula knows, with values that keep
/// calamine's debug-build arithmetic from overflowing (no row 65535, no
/// name index 0), and now and then one it does not know.
fn token(rng: &mut Rng) -> Vec<u8> {
    let b = |rng: &mut Rng| rng.below(256) as u8;
    let row = |rng: &mut Rng| (rng.below(65535) as u16).to_le_bytes();
    match rng.below(31) {
        0 => cat(&[&[0x3A], &[0, 0], &row(rng), &[b(rng), b(rng)]]),
        1 => cat(&[&[0x3B], &[0, 0], &row(rng), &row(rng), &[b(rng), b(rng), b(rng), b(rng)]]),
        2 => vec![0x3C, 0, 0, 0, 0, 0, 0],
        3 => vec![0x3D, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        4 => vec![0x01, 0, 0, 0, 0],
        5 | 6 | 7 => vec![0x03 + rng.below(15) as u8],
        8 => vec![0x12 + rng.below(4) as u8],
        9 => vec![0x16],
        10 => {
            let n = rng.below(40) as usize;
            let flag = rng.below(2) as u8;
            cat(&[&[0x17, n as u8, flag], &(0..n).map(|_| b(rng)).collect::<Vec<u8>>()])
        }
        11 => vec![0x18, 0, 0, 0, 0, 0],
        12 => vec![0x19, [0x01, 0x02, 0x08, 0x20, 0x21][rng.below(5) as usize], 0, 0],
        13 => {
            let n = rng.below(4) as u16;
            cat(&[&[0x19, 0x04], &n.to_le_bytes(), &vec![0; 2 * (n as usize + 1)]])
        }
        14 => vec![0x19, 0x10, 0, 0],
        15 => vec![0x19, 0x40, rng.below(7) as u8, rng.below(30) as u8],
        16 => vec![0x1C, [0x00, 0x07, 0x0F, 0x17, 0x1D, 0x24, 0x2A, 0x2B, 0x33][rng.below(9) as usize]],
        17 => vec![0x1D, b(rng)],
        18 => cat(&[&[0x1E], &row(rng)]),
        19 => cat(&[&[0x1F], &f64::from_bits(rng.next()).to_le_bytes()]),
        20 => vec![0x20, 0, 0, 0, 0, 0, 0, 0],
        21 => cat(&[&[0x21], &(rng.below(500) as u16).to_le_bytes()]),
        22 => cat(&[&[0x22, rng.below(4) as u8], &(rng.below(500) as u16).to_le_bytes()]),
        23 => cat(&[&[0x23], &(1 + rng.below(3) as u32).to_le_bytes()]),
        24 => cat(&[&[0x24], &row(rng), &[b(rng), b(rng)]]),
        25 => cat(&[&[0x25], &row(rng), &row(rng), &[b(rng), b(rng), b(rng), b(rng)]]),
        26 => vec![0x2A, 0, 0, 0, 0],
        27 => vec![0x2B, 0, 0, 0, 0, 0, 0, 0, 0],
        28 => vec![0x39, 0, 0, 0, 0, 0, 0],
        29 => vec![0x1E, 1, 0],
        _ => vec![[0x02, 0x26, 0x29, 0x2C, 0xFF][rng.below(5) as usize]],
    }
}

#[test]
fn the_figure_covers_calamine_for_seeded_random_formulas() {
    let names = cat(&[&lbl(b"One", &[0x3A, 0, 0, 0, 0, 0, 0]), &cjk_lbl(), &lbl(b"Three", &[])]);
    let g = cat(&[&externsheet_one(), &names]);
    let mut rng = Rng(0x2026_1203_0055);
    let mut opened = 0;
    for case in 0..400 {
        let mut recs = dimensions(0, 8, 0, 1);
        for r in 0..8 {
            let mut rgce = Vec::new();
            for _ in 0..rng.below(60) {
                rgce.extend(token(&mut rng));
            }
            recs.extend(formula_rgce(r, 0, 0.0, &rgce));
        }
        for cp in [None, Some(1252)] {
            let g = match cp {
                Some(c) => cat(&[&codepage(c), &g]),
                None => g.clone(),
            };
            let sheet = if case % 2 == 0 { "Data".to_string() } else { long_sheet() };
            let f = cfb4(&stream(&g, &[(&sheet, recs.clone())], case % 2 == 1));
            if let Some(held) = calamine_bytes(&f) {
                opened += 1;
                let fig = figure(&f);
                assert!(fig >= held, "case {case} cp {cp:?}: figure {fig} < calamine {held}");
            }
        }
    }
    assert!(opened > 700, "{opened}");
}

#[test]
fn the_figure_covers_calamine_for_strings_in_every_form() {
    // Cell strings, shared strings over CONTINUEs with a flag change, sheet
    // names and a BOM-led UTF-16 string, under codepage 1200 and 1252.
    let mut rng = Rng(7);
    for cp in [None, Some(1252u16), Some(65001)] {
        let mut sst_d = vec![3, 0, 0, 0, 3, 0, 0, 0];
        sst_d.extend_from_slice(&[4, 0, 1, 0xFF, 0xFE, 0x41, 0x00, 0x42, 0x00, 0x43, 0x00]);
        sst_d.extend_from_slice(&[4, 0, 1, 0xFE, 0xFF, 0x00, 0x41]);
        let mut cont = vec![0];
        cont.extend_from_slice(&[0x80, 0x81]);
        cont.extend_from_slice(&[3, 0, 0, b'x', 0xE9, b'z']);
        let mut g = cp.map(codepage).unwrap_or_default();
        g.extend(rec(0x00FC, &sst_d));
        g.extend(rec(0x003C, &cont));
        let mut recs = cat(&[&dimensions(0, 4, 0, 4), &labelsst(0, 0, 0), &labelsst(0, 1, 1), &labelsst(0, 2, 2)]);
        for c in 0..3u16 {
            let n = rng.below(200) as u16;
            let flag = rng.below(2) as u8;
            let body: Vec<u8> = (0..n * (1 + flag as u16)).map(|_| rng.below(256) as u8).collect();
            recs.extend(rec(0x0204, &cat(&[&rc(1, c), &n.to_le_bytes(), &[flag], &body])));
        }
        let f = cfb4(&stream(&g, &[("D\u{e9}ta\u{4e00}", recs)], true));
        assert_bounded(&format!("strings cp {cp:?}"), &f);
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn the_x86_64_sizes_the_figure_uses_are_the_real_ones() {
    use std::mem::size_of;
    assert_eq!(size_of::<String>(), 24);
    assert_eq!(size_of::<(String, (Option<usize>, String))>(), 64);
    assert_eq!(size_of::<calamine::Dimensions>(), 16);
    assert_eq!(size_of::<&[u8]>(), 16);
    assert_eq!(size_of::<calamine::Sheet>(), 32);
    assert_eq!(size_of::<(usize, String)>(), 32);
}

#[test]
fn cells_near_their_cap_and_text_near_its_cap_read_together() {
    // Ruling (1): the budgets are separate. 1,999,000 value cells from two
    // corners plus 16 formula cells, and the f-names text just under 64 MiB.
    let (full, k) = (15, 10_000);
    let t = |k: usize| 381 + 383 * k as u64;
    let base = 524 + 381 + 64 + 19 + full as u64 * t(k) + 2 * t(k);
    let k2 = ((TEXT_CAP - base - 381) / 383) as usize;
    let mut recs = cat(&[&dimensions(0, 1, 0, 1), &number(0, 0, 1.0), &number(1998, 999, 2.0)]);
    for r in 0..=full {
        let kk = if r < full { k } else { k2 };
        recs.extend(formula_rgce(r as u16, 0, 0.0, &chain(&PTG_NAME1, 0x08, Some(kk))));
    }
    let f = cfb4(&stream(&cjk_lbl(), &[("Data", recs)], false));
    let fig = base + t(k2);
    assert!(fig <= TEXT_CAP && TEXT_CAP - fig < 383, "{fig}");
    assert_eq!(figure(&f), fig);
    let out = read_bytes(&f).unwrap();
    assert!(out.output.contains("== Sheet: Data =="), "{}", out.output);
}

// ============================================== v0.45.5 (X3 a and c)

/// The honest workbook in a stream that ends 100 bytes into its last
/// 512-byte sector, with the file's last sector unpadded: the stream is
/// complete in the bytes the file holds.
fn honest_unpadded() -> (Vec<u8>, usize) {
    let mut s = workbook(&[("Data", honest_sheet())], &["item", "value", "calc"], &[]);
    s.resize(4096 + 100, 0);
    let f = cfb(&s, false);
    // header, FAT and directory sectors, then the stream's 4,196 bytes.
    let end = 3 * 512 + s.len();
    (f, end)
}

#[test]
fn a_last_sector_cut_short_after_the_stream_reads() {
    let (f, end) = honest_unpadded();
    assert!(f.len() > end, "the builder pads the last sector");
    assert!(Xls::new(Cursor::new(f[..end].to_vec())).is_ok());
    let out = read_bytes(&f[..end]).unwrap();
    assert_eq!(content_of(&out.output), HONEST_CONTENT);
}

#[test]
fn a_last_sector_cut_inside_the_stream_is_still_refused() {
    let (f, end) = honest_unpadded();
    assert_eq!(refused(&f[..end - 50]), MALFORMED);
    assert_eq!(refused(&f[..end - 1]), MALFORMED);
}

/// The honest file with a "Book" entry beside "Workbook", both naming the
/// same stream, and then "Workbook" broken by `breaker`.
fn with_book(breaker: impl Fn(&mut Vec<u8>)) -> Vec<u8> {
    let mut f = honest_file();
    // The directory is sector 1 (offset 1024): Root, Workbook, then two
    // empty entries; the third becomes "Book".
    let wb = f[1024 + 128..1024 + 256].to_vec();
    let mut book = dirent("Book", 2, NOSTREAM, 0, 0);
    book[116..124].copy_from_slice(&wb[116..124]);
    f[1024 + 256..1024 + 384].copy_from_slice(&book);
    breaker(&mut f);
    f
}

#[test]
fn a_broken_workbook_stream_falls_back_to_book() {
    // "Workbook" starts at a sector past the end of the file: calamine's
    // SectorBeyondEof, and its `.or_else` reads "Book" (xls.rs:474-479).
    let f = with_book(|f| set32(f, 1024 + 128 + 116, 0x00FF_0000));
    assert!(Xls::new(Cursor::new(f.clone())).is_ok());
    let out = read_bytes(&f).unwrap();
    assert_eq!(content_of(&out.output), HONEST_CONTENT);
}

/// Whether calamine itself panics opening `f` (the hook silenced).
fn calamine_panics(f: &[u8]) -> bool {
    let f = f.to_vec();
    let hushed = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let r = std::panic::catch_unwind(move || Xls::new(Cursor::new(f)).is_ok());
    std::panic::set_hook(hushed);
    r.is_err()
}

#[test]
fn a_workbook_stream_broken_in_a_way_calamine_panics_on_is_still_refused() {
    // 130 more sectors of zeros put maxid at 141, past the one FAT sector's
    // 128 entries. "Workbook" starts at sector 135: the file holds it and
    // it is not past maxid, so calamine reads it and then indexes the FAT
    // at 135 and panics (cfb.rs:330) instead of falling through to "Book".
    let f = with_book(|f| {
        f.extend(vec![0u8; 130 * 512]);
        set32(f, 1024 + 128 + 116, 135);
    });
    assert!(calamine_panics(&f));
    assert_eq!(refused(&f), MALFORMED);
}

#[test]
fn a_workbook_stream_whose_chain_reads_empty_at_the_end_is_refused_though_calamine_falls_back() {
    // Stricter than calamine, and deliberate: "Workbook" starts at sector
    // 10 of a file that holds sectors 0-9. calamine reads it as empty (it
    // starts exactly at the end of what it has read), follows the FAT to
    // FREESECT, errors past maxid and falls back to "Book". The pre-scan
    // falls through only when the chain names a sector past maxid; it
    // stops at the empty sector before that, so this is refused.
    let f = with_book(|f| set32(f, 1024 + 128 + 116, 10));
    assert!(!calamine_panics(&f));
    assert_eq!(refused(&f), MALFORMED);
}

// ======================================= v0.45.5: the work bound
//
// Tested by the pre-scan's own work counts, never by wall-clock time.

const SLOW: &str = "This .xls workbook is built in a way that would take too long to open; ask the user \
                    to save it as .xlsx, or extract the part you need with bash.";
const MAX_SST_MOVES: u64 = 1 << 26;
const MAX_FORMULA_MOVES: u64 = 1 << 31;

fn work(bytes: &[u8]) -> [u64; 2] {
    temur::tools::xls_work_figures(bytes).expect("the pre-scan walks the file")
}

/// One formula: PtgInt 0, then `k` PtgAttrSpace tokens of 255 spaces, each
/// inserted at the start of the text (the only operand starts at 0).
fn attr_space_at_zero(k: usize) -> Vec<u8> {
    let mut rgce = vec![0x1E, 0, 0];
    for _ in 0..k {
        rgce.extend_from_slice(&[0x19, 0x40, 0x00, 0xFF]);
    }
    cfb4(&stream(&[], &[("Data", cat(&[&dimensions(0, 1, 0, 1), &formula_rgce(0, 0, 0.0, &rgce)]))], false))
}

/// The moves counted for `attr_space_at_zero(k)`: before the i-th token
/// the text bound is 1 + 255 i ("0" and i runs of spaces), and its 255
/// inserts each move at most that plus the spaces already inserted.
fn attr_moves(k: u64) -> u64 {
    (0..k).map(|i| 255 * (1 + 255 * i + 255)).sum()
}

#[test]
fn formula_inserts_at_the_limit_pass_and_one_token_more_is_refused() {
    let mut k = 1;
    while attr_moves(k + 1) <= MAX_FORMULA_MOVES {
        k += 1;
    }
    let at = attr_space_at_zero(k as usize);
    assert_eq!(work(&at)[1], attr_moves(k));
    assert!(attr_moves(k) <= MAX_FORMULA_MOVES);
    assert!(read_bytes(&at).is_ok());
    let over = attr_space_at_zero(k as usize + 1);
    assert_eq!(work(&over)[1], attr_moves(k + 1));
    assert_eq!(refused(&over), SLOW);
}

#[test]
fn a_long_continue_list_after_an_sst_at_the_limit_reads_and_one_more_is_refused() {
    let sst_with = |n: usize| {
        let g = cat(&[&rec(0x00FC, &[0; 8]), &rec(0x003C, &[]).repeat(n)]);
        cfb4(&stream(&g, &[("Data", cat(&[&dimensions(0, 1, 0, 1), &number(0, 0, 1.0)]))], false))
    };
    let at = sst_with(8192);
    assert_eq!(work(&at)[0], MAX_SST_MOVES);
    assert!(read_bytes(&at).is_ok());
    let over = sst_with(8193);
    assert_eq!(work(&over)[0], 8193 * 8193);
    assert_eq!(refused(&over), SLOW);
}

#[test]
fn sheets_that_walk_the_same_records_again_are_refused_after_two_passes() {
    // BOUNDSHEETs whose offset is 0, the globals BOF: each sheet walk is
    // the globals. Two sheets over a padded stream read. With 400 the
    // globals are the stream (no padding) and the third walk passes two
    // passes over it, so it is refused before that walk ends.
    let globals = |n: usize| {
        let mut g = bof(0x0005);
        for i in 0..n {
            g.extend(boundsheet(0, &format!("S{i}")));
        }
        g.extend(eof());
        cfb4(&g)
    };
    assert!(read_bytes(&globals(2)).is_ok());
    assert_eq!(refused(&globals(400)), SLOW);
    assert_eq!(refused(&globals(10_000)), SLOW);
}

#[test]
fn the_r_cpu_shapes_are_refused() {
    // v055 R's quadratic shapes at their smallest R size: 1,000 inserts of
    // 255 at offset 0, 10,000 sheets at offset 0, 50,000 empty CONTINUEs.
    assert_eq!(refused(&attr_space_at_zero(1000)), SLOW);
    let g = cat(&[&rec(0x00FC, &[0; 8]), &rec(0x003C, &[]).repeat(50_000)]);
    let f = cfb4(&stream(&g, &[("Data", dimensions(0, 1, 0, 1))], false));
    assert_eq!(refused(&f), SLOW);
}

#[test]
fn honest_files_do_no_counted_work_worth_the_name() {
    // The honest workbooks above: work figures far under both limits.
    for f in [honest_file(), cfb(&workbook(&[("Data", honest_sheet())], &["item", "value", "calc"], &[]), false)] {
        let [sst, fmla] = work(&f);
        assert!(sst <= 1 && fmla <= 64, "{sst} {fmla}");
    }
}

// ================================ v0.45.5: the reserve of a name (B check)

/// A BIFF5 workbook: BOF version 0x0500, `globals`, one sheet "Data".
fn biff5(globals: &[u8]) -> Vec<u8> {
    let bof5 = |dt: u16| rec(0x0809, &cat(&[&0x0500u16.to_le_bytes(), &dt.to_le_bytes(), &[0; 4]]));
    let g = |pos: u32| {
        let mut d = pos.to_le_bytes().to_vec();
        d.extend_from_slice(&[0, 0, 4]);
        d.extend_from_slice(b"Data");
        cat(&[&bof5(0x0005), globals, &rec(0x0085, &d), &eof()])
    };
    let off = g(0).len() as u32;
    let sheet = cat(&[&bof5(0x0010), &dimensions(0, 1, 0, 1), &number(0, 0, 1.0), &eof()]);
    cfb4(&cat(&[&g(off), &sheet]))
}

/// A BIFF5 LBL of 14 data bytes: cch 255, no characters, no formula.
/// calamine keeps a String with 255 bytes reserved (xls.rs:793-796).
fn lbl5_empty() -> Vec<u8> {
    rec(0x0018, &[0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
}

#[test]
fn a_name_counts_the_bytes_calamine_reserves_for_it() {
    // Each such name: its reserve (255), its entry (64) and "empty rgce"
    // (counted as 19).
    let none = biff5(&[]);
    let some = biff5(&lbl5_empty().repeat(100));
    assert!(read_bytes(&some).is_ok());
    assert_eq!(figure(&some) - figure(&none), 100 * (255 + 64 + 19));
}

#[test]
fn many_empty_biff5_names_are_refused() {
    // 200,000 records of 18 bytes, about 3.4 MiB: 67.6 MB counted.
    let f = biff5(&lbl5_empty().repeat(200_000));
    assert_text_refused("lbl5-reserve", &f);
}
