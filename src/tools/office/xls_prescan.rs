//! v0.45.4 (X2): the .xls layout, measured before calamine is handed the
//! path.
//!
//! calamine 0.36.1 lays out EVERY sheet of an .xls inside its open
//! (xls.rs:600-688), so no check placed after `open_workbook_auto` can
//! bound it. Per sheet it reserves `rows * cols` cells for the DIMENSIONS
//! record (xls.rs:616-621, rows a u32 in the BIFF8 form), then allocates a
//! dense range over the extreme cell positions for the values and another
//! for the formulas (xls.rs:677-678, lib.rs:942-976). A cell position is a
//! u16 pair, so one sheet can span 65,536 x 65,536 cells from a file of a
//! few kilobytes. On i686 that is a capacity-overflow panic or an
//! allocation failure, and an allocation failure aborts.
//!
//! This walks the compound file and the BIFF records the way calamine
//! does, with its own bounds, and measures what calamine would allocate.
//! It never panics, never indexes out of range and never allocates in
//! proportion to a number read from the file before checking that number
//! against the file's length. Every offset, size and count read from the
//! file is held as a u64. Anything it cannot walk is `Malformed`: by
//! construction each such file is one calamine would itself reject, panic
//! on, or loop on.
//!
//! v0.45.5 (X4): it also bounds the text calamine builds at open, which a
//! crafted file can make hundreds of times its own size without moving a
//! cell (formula text, shared-string copies, names; see the BIFF part).

/// What the scan found.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Scan {
    /// calamine may open it: the layout is within both caps.
    Fits,
    /// The workbook is encrypted (FILEPASS). calamine refuses it during
    /// the globals, before any sheet is laid out, with its own password
    /// error, so it is handed through.
    Encrypted,
    /// The layout would exceed a cap; the figure is the cells counted at
    /// the check that failed.
    TooLarge(u64),
    /// The text and record structures would exceed the text cap; the
    /// figure is the bytes counted.
    TooMuchText(u64),
    /// Opening it would take time that grows with the square of its size:
    /// sheets walked over and over, a long CONTINUE list after an SST, or
    /// formula text moved byte by byte (v0.45.5, see the work section).
    TooSlow,
    /// The scan could not walk the file to its end.
    Malformed,
}

const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const RESERVED_SECTORS: u32 = 0xFFFF_FFFA;
const DIFSECT: u32 = 0xFFFF_FFFC;
const MINI_SECTOR: u64 = 64;
/// calamine's cutoff for a stream read from the mini stream (cfb.rs:174).
const MINI_CUTOFF: u64 = 4096;

/// The internal result type: `Err(Scan)` ends the scan with that verdict.
type Walk<T> = Result<T, Scan>;

fn u16_at(b: &[u8], at: u64) -> Walk<u16> {
    let at = usize::try_from(at).map_err(|_| Scan::Malformed)?;
    match b.get(at..at.checked_add(2).ok_or(Scan::Malformed)?) {
        Some(s) => Ok(u16::from_le_bytes([s[0], s[1]])),
        None => Err(Scan::Malformed),
    }
}

fn u32_at(b: &[u8], at: u64) -> Walk<u32> {
    let at = usize::try_from(at).map_err(|_| Scan::Malformed)?;
    match b.get(at..at.checked_add(4).ok_or(Scan::Malformed)?) {
        Some(s) => Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]])),
        None => Err(Scan::Malformed),
    }
}

fn u64_at(b: &[u8], at: u64) -> Walk<u64> {
    let lo = u64::from(u32_at(b, at)?);
    let hi = u64::from(u32_at(b, at + 4)?);
    Ok(lo | (hi << 32))
}

/// Scan the bytes of an .xls file against `cells` cells and `text` bytes.
pub(super) fn scan(file: &[u8], cells: u64, text: u64) -> Scan {
    match walk(file, cells, text) {
        Ok(()) => Scan::Fits,
        Err(verdict) => verdict,
    }
}

fn walk(file: &[u8], cells: u64, text: u64) -> Walk<()> {
    let cfb = Cfb::open(file, cells)?;
    let stream = cfb.workbook_stream()?;
    let f = biff(&stream, cells)?;
    if f.text > text {
        return Err(Scan::TooMuchText(f.text));
    }
    if f.sst_moves > MAX_SST_MOVES || f.formula_moves > MAX_FORMULA_MOVES {
        return Err(Scan::TooSlow);
    }
    Ok(())
}

/// The work figures alone, uncapped (the sheet walk keeps its own early
/// stop), for tests: `[sst_moves, formula_moves]`.
pub(super) fn work_figures(file: &[u8], cells: u64) -> Option<[u64; 2]> {
    let cfb = Cfb::open(file, cells).ok()?;
    let stream = cfb.workbook_stream().ok()?;
    let f = biff(&stream, u64::MAX).ok()?;
    Some([f.sst_moves, f.formula_moves])
}

/// The text figure alone, with no cap on it or on the cells (the DIFAT
/// bound still uses `cells`), for tests that compare it with what calamine
/// holds. `None` where the scan does not reach the end.
pub(super) fn text_figure(file: &[u8], cells: u64) -> Option<u64> {
    let cfb = Cfb::open(file, cells).ok()?;
    let stream = cfb.workbook_stream().ok()?;
    biff(&stream, u64::MAX).ok().map(|f| f.text)
}

// ------------------------------------------------------------------ CFB

struct Cfb<'a> {
    file: &'a [u8],
    /// Sector size in bytes, 512 or 4096.
    size: u64,
    /// Whole sectors after the header. Sector k is at (k + 1) * size.
    sectors: u64,
    /// The bytes of a partial last sector, sector `sectors`, if the file
    /// ends inside one. calamine returns such a sector short (cfb.rs:
    /// 293-312); v0.45.5 (X3 a) reads it where it completes a sized chain.
    partial: u64,
    fat: Vec<u32>,
    dirs: Vec<Dir>,
    mini_stream: Vec<u8>,
    mini_fat: Vec<u32>,
}

struct Dir {
    /// The first 32 UTF-16 units of the name.
    name: [u16; 32],
    start: u32,
    len: u64,
}

impl Dir {
    /// calamine decodes all 64 name bytes and truncates at the first NUL
    /// (cfb.rs:344-348), so a name matches when its units are followed by
    /// a NUL unit.
    fn is(&self, name: &str) -> bool {
        let units: Vec<u16> = name.encode_utf16().collect();
        units.len() < 32 && self.name[..units.len()] == units[..] && self.name[units.len()] == 0
    }
}

fn to_u32s(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

impl<'a> Cfb<'a> {
    fn open(file: &'a [u8], cap: u64) -> Walk<Self> {
        let len = file.len() as u64;
        if len < 512 || file[..8] != *b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1" {
            return Err(Scan::Malformed);
        }
        let version = u16_at(file, 26)?;
        let size: u64 = match u16_at(file, 30)? {
            0x0009 => 512,
            0x000C => 4096,
            _ => return Err(Scan::Malformed),
        };
        if u16_at(file, 32)? != 0x0006 || len < size {
            return Err(Scan::Malformed);
        }
        let sectors = len / size - 1;
        // calamine reserves a DIFAT Vec from a u32 that straddles the
        // minifat start and count (cfb.rs:258-260, `buf[62..76]`). It is
        // 0xFFFF in an ordinary file; bound its bytes by the same budget.
        let difat_cap = u64::from(u32_at(file, 62)?);
        if difat_cap.saturating_mul(4) > cap.saturating_mul(32) {
            return Err(Scan::Malformed);
        }
        // `Vec::with_capacity(fat_len)` (cfb.rs:122).
        if u64::from(u32_at(file, 44)?) > sectors {
            return Err(Scan::Malformed);
        }
        let dir_start = u32_at(file, 48)?;
        let mini_fat_start = u32_at(file, 60)?;
        let mini_fat_len = u64::from(u32_at(file, 64)?);
        let difat_start = u32_at(file, 68)?;
        if mini_fat_len > sectors {
            return Err(Scan::Malformed);
        }

        let mut cfb = Cfb {
            file,
            size,
            sectors,
            partial: len % size,
            fat: Vec::new(),
            dirs: Vec::new(),
            mini_stream: Vec::new(),
            mini_fat: Vec::new(),
        };

        // The DIFAT, as cfb.rs:111-118: append the sector's entries, pop
        // the last as the next sector. calamine has no cycle check there
        // ("TODO: check if in infinite loop"); this one stops after more
        // steps than the file has sectors.
        let mut difat = to_u32s(&file[76..512]);
        let mut id = difat_start;
        let mut steps: u64 = 0;
        while id < RESERVED_SECTORS {
            steps += 1;
            if steps > sectors {
                return Err(Scan::Malformed);
            }
            difat.extend(to_u32s(cfb.sector(id)?));
            id = difat.pop().ok_or(Scan::Malformed)?;
        }
        // The FAT, from every DIFAT entry below DIFSECT (cfb.rs:123-125).
        // Entries may repeat, so their count is bounded by the sectors the
        // file has: otherwise chained DIFAT sectors naming one sector over
        // and over build a FAT that grows with the square of the file size.
        let fat_ids: Vec<u32> = difat.into_iter().filter(|id| *id < DIFSECT).collect();
        if fat_ids.len() as u64 > sectors {
            return Err(Scan::Malformed);
        }
        let mut fat = Vec::new();
        for id in fat_ids {
            fat.extend(to_u32s(cfb.sector(id)?));
        }
        cfb.fat = fat;

        // The directory chain, read to its end (cfb.rs:130).
        let dirs = cfb.chain(dir_start, u64::MAX)?;
        let mut parsed = Vec::new();
        for c in dirs.chunks(128) {
            if c.len() < 128 {
                return Err(Scan::Malformed);
            }
            let mut name = [0u16; 32];
            for (i, u) in name.iter_mut().enumerate() {
                *u = u16_at(c, (i * 2) as u64)?;
            }
            let start = u32_at(c, 116)?;
            // calamine unwraps a u64 size into usize for 4096-byte sectors
            // (cfb.rs:354), a panic on i686 above u32::MAX. Refused on every
            // target so the verdict does not depend on the target.
            let len = if size == 512 {
                u64::from(u32_at(c, 120)?)
            } else {
                let l = u64_at(c, 120)?;
                if l > u64::from(u32::MAX) {
                    return Err(Scan::Malformed);
                }
                l
            };
            parsed.push(Dir { name, start, len });
        }
        // cfb.rs:136-138.
        match parsed.first() {
            None => return Err(Scan::Malformed),
            Some(root) if version != 3 && root.start == ENDOFCHAIN => return Err(Scan::Malformed),
            Some(_) => {}
        }
        cfb.dirs = parsed;

        // The mini stream and minifat (cfb.rs:142-155).
        if mini_fat_len > 0 {
            let (root_start, root_len) = (cfb.dirs[0].start, cfb.dirs[0].len);
            if root_len > len {
                return Err(Scan::Malformed);
            }
            cfb.mini_stream = cfb.chain(root_start, root_len)?;
            let mf = cfb.chain(mini_fat_start, mini_fat_len * size)?;
            cfb.mini_fat = to_u32s(&mf);
        }
        Ok(cfb)
    }

    /// Sector `id`, whole, or `Malformed`.
    fn sector(&self, id: u32) -> Walk<&'a [u8]> {
        let id = u64::from(id);
        if id >= self.sectors {
            return Err(Scan::Malformed);
        }
        let start = (id + 1) * self.size;
        let s = usize::try_from(start).map_err(|_| Scan::Malformed)?;
        let e = usize::try_from(start + self.size).map_err(|_| Scan::Malformed)?;
        self.file.get(s..e).ok_or(Scan::Malformed)
    }

    /// A FAT chain, as calamine's `get_chain` (cfb.rs:314-333): take the
    /// sector, keep up to `len` bytes in all, stop at `len` or ENDOFCHAIN.
    /// Every next id must index the FAT (calamine panics otherwise), and a
    /// chain longer than the file has sectors is a cycle (calamine copies
    /// round a cycle until it has `len` bytes; refusing it is stricter).
    fn chain(&self, start: u32, len: u64) -> Walk<Vec<u8>> {
        self.chain_or_beyond(start, len).map_err(|_| Scan::Malformed)
    }

    /// `chain`, telling apart the one break calamine reports as an error
    /// rather than a panic: a sector id past `file length / size`
    /// (SectorBeyondEof, cfb.rs:109 and 294). `Err(true)` is that one.
    ///
    /// The last sector may be partial (X3 a) only if the bytes the file
    /// holds of it complete the chain's `len`: a stream cut short stays
    /// refused, which is stricter than calamine (it returns a short stream).
    /// No byte past the file's end is ever taken, so calamine's zero-filled
    /// re-read of a partial sector cannot differ from it.
    fn chain_or_beyond(&self, start: u32, len: u64) -> Result<Vec<u8>, bool> {
        let maxid = self.file.len() as u64 / self.size;
        let mut out = Vec::new();
        let mut id = start;
        let mut steps: u64 = 0;
        while id != ENDOFCHAIN {
            steps += 1;
            if steps > self.sectors + 1 {
                return Err(false);
            }
            if u64::from(id) > maxid {
                return Err(true);
            }
            let sector = match self.sector(id) {
                Ok(s) => s,
                Err(_) if u64::from(id) == self.sectors && self.partial > 0 => {
                    &self.file[((self.sectors + 1) * self.size) as usize..]
                }
                Err(_) => return Err(false),
            };
            let remaining = len - out.len() as u64;
            let take = (sector.len() as u64).min(remaining) as usize;
            out.extend_from_slice(&sector[..take]);
            if out.len() as u64 >= len {
                break;
            }
            if (sector.len() as u64) < self.size {
                return Err(false);
            }
            id = *self.fat.get(id as usize).ok_or(false)?;
        }
        Ok(out)
    }

    /// A minifat chain over the mini stream. calamine reads a mini sector
    /// past the mini stream from wherever its file reader stands
    /// (cfb.rs:159, 287-310); here every mini sector must lie inside it.
    /// `Err(true)` for a mini sector id past calamine's mini maxid,
    /// `file length / size * 8` (cfb.rs:159, checked in `Sectors::get`,
    /// cfb.rs:294), which calamine reports as an error.
    fn mini_chain(&self, start: u32, len: u64) -> Result<Vec<u8>, bool> {
        let maxid = self.file.len() as u64 / self.size * 8;
        let mut out = Vec::new();
        let mut id = start;
        let mut steps: u64 = 0;
        let limit = self.mini_stream.len() as u64 / MINI_SECTOR;
        while id != ENDOFCHAIN {
            steps += 1;
            if steps > limit {
                return Err(false);
            }
            if u64::from(id) > maxid {
                return Err(true);
            }
            let s = u64::from(id) * MINI_SECTOR;
            let e = s + MINI_SECTOR;
            if e > self.mini_stream.len() as u64 {
                return Err(false);
            }
            let block = &self.mini_stream[s as usize..e as usize];
            let remaining = len - out.len() as u64;
            let take = MINI_SECTOR.min(remaining) as usize;
            out.extend_from_slice(&block[..take]);
            if out.len() as u64 >= len {
                break;
            }
            id = *self.mini_fat.get(id as usize).ok_or(false)?;
        }
        Ok(out)
    }

    /// The stream calamine reads (xls.rs:474-479): the first entry named
    /// Workbook, else Book, WORKBOOK, BOOK. As calamine's `.or_else`, a
    /// name whose chain ends in calamine's error (a sector past maxid) falls
    /// through to the next name (X3 c); any other break in a present entry
    /// is a panic or a loop in calamine and is refused. A stream under 4096
    /// bytes with no mini stream stays refused (X3 b).
    fn workbook_stream(&self) -> Walk<Vec<u8>> {
        for name in ["Workbook", "Book", "WORKBOOK", "BOOK"] {
            let Some(dir) = self.dirs.iter().find(|d| d.is(name)) else {
                continue;
            };
            if dir.len > self.file.len() as u64 {
                return Err(Scan::Malformed);
            }
            let walked = if dir.len < MINI_CUTOFF {
                if self.mini_stream.is_empty() {
                    return Err(Scan::Malformed);
                }
                self.mini_chain(dir.start, dir.len)
            } else {
                self.chain_or_beyond(dir.start, dir.len)
            };
            match walked {
                Ok(s) => return Ok(s),
                Err(true) => continue,
                Err(false) => return Err(Scan::Malformed),
            }
        }
        Err(Scan::Malformed)
    }
}

// ----------------------------------------------------------------- BIFF

/// One record as calamine's `RecordIter` yields it (xls.rs:1302-1346): its
/// type and data, where its CONTINUE records start and how many there are,
/// and the offset after them. `Ok(None)` at the end of the stream.
struct Rec<'a> {
    typ: u16,
    data: &'a [u8],
    cont: usize,
    conts: u64,
    next: usize,
}

fn record(s: &[u8], at: usize) -> Walk<Option<Rec<'_>>> {
    let rest = &s[at..];
    if rest.len() < 4 {
        return if rest.is_empty() { Ok(None) } else { Err(Scan::Malformed) };
    }
    let typ = u16::from_le_bytes([rest[0], rest[1]]);
    let len = usize::from(u16::from_le_bytes([rest[2], rest[3]]));
    if rest.len() < len + 4 {
        return Err(Scan::Malformed);
    }
    let data = &rest[4..4 + len];
    let cont = at + 4 + len;
    let mut next = cont;
    let mut conts: u64 = 0;
    let is_cont = |p: usize| s.len() - p > 4 && s[p] == 0x3C && s[p + 1] == 0x00;
    while is_cont(next) {
        let l = usize::from(u16::from_le_bytes([s[next + 2], s[next + 3]]));
        if s.len() - next < l + 4 {
            return Err(Scan::Malformed);
        }
        next += l + 4;
        conts += 1;
    }
    Ok(Some(Rec { typ, data, cont, conts, next }))
}

/// The CONTINUE payloads of one record, in order, as calamine's
/// `Record::continue_record` hands them out (xls.rs:1257-1264).
struct Pieces<'a> {
    s: &'a [u8],
    at: usize,
    end: usize,
}

impl<'a> Pieces<'a> {
    fn new(s: &'a [u8], r: &Rec<'_>) -> Self {
        Pieces { s, at: r.cont, end: r.next }
    }

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.at >= self.end {
            return None;
        }
        // `record` checked every header and length up to `end`.
        let l = usize::from(u16::from_le_bytes([self.s[self.at + 2], self.s[self.at + 3]]));
        let piece = &self.s[self.at + 4..self.at + 4 + l];
        self.at += 4 + l;
        Some(piece)
    }
}

/// Extreme positions of the cells calamine collects for one range.
#[derive(Default)]
struct Span {
    any: bool,
    rows: (u32, u32),
    cols: (u32, u32),
}

impl Span {
    fn add(&mut self, row: u32, col: u32) {
        if !self.any {
            self.any = true;
            self.rows = (row, row);
            self.cols = (col, col);
        } else {
            self.rows = (self.rows.0.min(row), self.rows.1.max(row));
            self.cols = (self.cols.0.min(col), self.cols.1.max(col));
        }
    }

    /// The cells `Range::from_sparse` allocates (lib.rs:958-961).
    fn cells(&self) -> u64 {
        if !self.any {
            return 0;
        }
        let rows = u64::from(self.rows.1 - self.rows.0) + 1;
        let cols = u64::from(self.cols.1 - self.cols.0) + 1;
        rows.saturating_mul(cols)
    }
}

/// The reserve a DIMENSIONS record asks for, as parse_dimensions
/// (xls.rs:1063-1102) and the reserve (xls.rs:617-620) compute it,
/// including the u32 wrap of `end - start + 1` in a release build.
fn dimensions_reserve(d: &[u8]) -> Walk<u64> {
    let (rf, rl, mut cf, cl) = match d.len() {
        10 => (
            u32::from(u16_at(d, 0)?),
            u32::from(u16_at(d, 2)?),
            u32::from(u16_at(d, 4)?),
            u32::from(u16_at(d, 6)?),
        ),
        14 => (
            u32_at(d, 0)?,
            u32_at(d, 4)?,
            u32::from(u16_at(d, 8)?),
            u32::from(u16_at(d, 10)?),
        ),
        _ => return Err(Scan::Malformed),
    };
    if 0xFF < cf || cl < cf {
        cf = 0;
    }
    let (start, end) = if 1 <= rl && 1 <= cl {
        ((rf, cf), (rl - 1, cl - 1))
    } else {
        ((rf, cf), (rf, cf))
    };
    let rows = u64::from(end.0.wrapping_sub(start.0).wrapping_add(1));
    let cols = u64::from(end.1.wrapping_sub(start.1).wrapping_add(1));
    Ok(rows.saturating_mul(cols))
}

fn need(d: &[u8], min: usize) -> Walk<()> {
    if d.len() < min {
        Err(Scan::Malformed)
    } else {
        Ok(())
    }
}

fn pos(d: &[u8]) -> Walk<(u32, u32)> {
    Ok((u32::from(u16_at(d, 0)?), u32::from(u16_at(d, 2)?)))
}

// ------------------------------------------------------------------ text
//
// v0.45.5 (X4): calamine also builds text at open, for every sheet: each
// formula's text (xls.rs:657-672), every shared string and a copy of it per
// LabelSst cell (xls.rs:1057), the defined names and every sheet name three
// times. A small .xls can make that text hundreds of times its own size
// (v055 R). The walk below adds up an upper bound on it, in bytes, at the
// x86_64 sizes on every target so the verdict does not depend on the target.
// Every figure is a maximum of what the calamine code it names can store;
// allocator capacity slack is outside it, as Vec capacity is outside the
// cell count. The cell checks above are separate and unchanged.

/// x86_64 sizes, fixed so every target gives the same verdict. A test pins
/// them against `size_of` on 64-bit targets.
const STRING: u64 = 24;
/// A defined name: `(String, (Option<usize>, String))`.
const NAME_ENTRY: u64 = 64;
/// One sheet: its `Sheet` in the metadata (32), its `(usize, String)` in
/// `sheet_names` (32), its name in `fmla_sheet_names` (24), and its key and
/// `SheetData` in the map (128) at a half-full B-tree node, with room for
/// Vec growth.
const SHEET_ENTRY: u64 = 512;
/// `Dimensions`, two `(u32, u32)`.
const MERGE: u64 = 16;
/// `&[u8]`, one per CONTINUE in a record's `cont` Vec.
const CONT_REF: u64 = 16;
/// Calamine's "Unrecognised formula for cell (r, c): {e:?}", at most 95
/// bytes for the errors parse_formula returns.
const FORMULA_ERROR: u64 = 128;
/// "#REF", what a missing sheet name becomes (xls.rs:1468, 1483).
const NO_SHEET: u64 = 4;

/// The string encoding as calamine holds it: the codepage (UTF-16LE, 1200,
/// unless a CodePage record names another, xls.rs:500-509) and whether the
/// BOF said BIFF8 (xls.rs:723-748).
#[derive(Clone, Copy)]
struct Enc {
    utf16: bool,
    biff8: bool,
}

/// A bound on what one `XlsEncoding::decode_to` call (cfb.rs:483-512)
/// appends, with the characters and bytes it consumes, as calamine computes
/// them. `flag` is the high-byte flag calamine passes (None for BIFF5).
///
/// Under codepage 1200 a compressed string (flag 0) is each byte widened
/// to a UTF-16 unit, so 1 UTF-8 byte under 0x80 and 2 above; an uncompressed
/// one is bounded per UTF-16 unit, 1, 2 or 3 bytes (a surrogate pair is 4
/// for two units). Two byte orders change the decoder through the BOM sniff
/// (UTF-16BE for FE FF, UTF-8 for EF BB BF) and take the general rule. Under
/// any other codepage the general rule: 3n + 3 for n decoder input bytes,
/// encoding_rs's own worst case (`max_utf8_buffer_length`, lib.rs:3806-3830),
/// with n = 2l, since a flag-0 string is widened before it is decoded and a
/// None flag is widened unless the encoding is single-byte.
fn decoded(enc: Enc, bytes: &[u8], chars: u64, flag: Option<bool>) -> (u64, u64, usize) {
    let wide = flag == Some(true);
    let (l, at) = if wide {
        let l = (bytes.len() as u64 / 2).min(chars);
        (l, (l * 2) as usize)
    } else {
        let l = (bytes.len() as u64).min(chars);
        (l, l as usize)
    };
    let input = &bytes[..at];
    let general = l.saturating_mul(6).saturating_add(3);
    let bound = if !enc.utf16 {
        general
    } else if !wide {
        input.iter().map(|b| if *b < 0x80 { 1 } else { 2 }).sum()
    } else if input.starts_with(&[0xFE, 0xFF]) || input.starts_with(&[0xEF, 0xBB, 0xBF]) {
        general
    } else {
        input
            .chunks_exact(2)
            .map(|u| match u16::from_le_bytes([u[0], u[1]]) {
                0..=0x7F => 1,
                0x80..=0x7FF => 2,
                _ => 3,
            })
            .sum()
    };
    (bound, l, at)
}

/// `parse_string` (xls.rs:1001-1024): an XLUnicodeString, or a BIFF5 one.
/// calamine reserves `cch` bytes before it decodes (xls.rs:1021), so a
/// 13-byte LABEL can hold 65,535 bytes with no characters in them (v055 R,
/// label-cap); the bound is the larger of the two.
fn string_bound(enc: Enc, d: &[u8]) -> u64 {
    let (flag, head) = if enc.biff8 {
        (d.get(2).map(|b| b & 1 != 0), 3)
    } else {
        (None, 2)
    };
    if d.len() < head {
        return 0;
    }
    let cch = u64::from(u16::from_le_bytes([d[0], d[1]]));
    decoded(enc, &d[head..], cch, flag).0.max(cch)
}

/// `parse_short_string` (xls.rs:972-999), for a BOUNDSHEET name: the bound
/// on its text, and on the String calamine first builds, which reserves
/// `cch` bytes before it decodes (xls.rs:995) and is the one kept in
/// `sheet_names` (the other two copies are clones of the text).
fn short_string_bound(enc: Enc, d: &[u8]) -> (u64, u64) {
    if d.is_empty() || (enc.biff8 && d.len() < 2) {
        return (0, 0);
    }
    let cch = u64::from(d[0]);
    let b = if enc.biff8 {
        decoded(enc, &d[2..], cch, Some(d[1] & 1 != 0)).0
    } else {
        decoded(enc, &d[1..], cch, None).0
    };
    (b, b.max(cch))
}

/// The name of an LBL record (xls.rs:786-800): the bound on its text, which
/// every ptgName to it copies, and on the String calamine keeps, which
/// reserves `cch` bytes before it decodes (xls.rs:793). A BIFF5 LBL of 14
/// data bytes keeps a reserve of up to 255 with no characters in it (v055
/// B check). A record too short for the name is one calamine panics on, so
/// it holds none.
fn lbl_name_bound(enc: Enc, d: &[u8]) -> (u64, u64) {
    if d.len() < 6 {
        return (0, 0);
    }
    let cch = u64::from(d[3]);
    let b = if enc.biff8 {
        // `read_unicode_string_no_cch`: the flag, then exactly cch bytes.
        let cch_bytes = usize::from(d[3]);
        match d.get(14..15 + cch_bytes) {
            Some(b) => decoded(enc, &b[1..], cch, Some(b[0] & 1 != 0)).0,
            None => return (0, 0),
        }
    } else {
        match d.get(14..) {
            Some(b) => decoded(enc, b, cch, None).0,
            None => return (0, 0),
        }
    };
    (b, b.max(cch))
}

/// Whether an LBL's formula is a 3D reference, which calamine prefixes with
/// a sheet name (xls.rs:1365-1428, 584-597).
fn lbl_is_3d(d: &[u8]) -> bool {
    if d.len() < 6 {
        return false;
    }
    let cce = usize::from(u16::from_le_bytes([d[4], d[5]]));
    match d.len().checked_sub(cce).map(|at| &d[at..]) {
        Some([p, ..]) => matches!(p, 0x3A..=0x3D | 0x5A..=0x5D | 0x7A..=0x7D),
        _ => false,
    }
}

/// A bound on each string of one SST record (xls.rs:1107-1125), mirroring
/// `read_rich_extended_string` and `read_dbcs` across its CONTINUE records
/// (xls.rs:1170-1244). `None` where calamine returns an error or panics,
/// which ends the open; the strings counted so far are what it built.
fn sst_bounds(enc: Enc, s: &[u8], r: &Rec<'_>, out: &mut Vec<u32>) {
    out.clear();
    let mut pieces = Pieces::new(s, r);
    if r.data.len() < 8 {
        return;
    }
    let mut cur: &[u8] = &r.data[8..];
    loop {
        if cur.is_empty() {
            match pieces.next() {
                Some(p) => cur = p,
                None => return,
            }
        }
        match sst_string(enc, &mut cur, &mut pieces) {
            Some(b) => out.push(u32::try_from(b).unwrap_or(u32::MAX)),
            None => return,
        }
    }
}

fn sst_string<'a>(enc: Enc, cur: &mut &'a [u8], pieces: &mut Pieces<'a>) -> Option<u64> {
    if cur.is_empty() {
        return Some(0);
    }
    if cur.len() < 3 {
        return None;
    }
    let mut left = u64::from(u16::from_le_bytes([cur[0], cur[1]]));
    let flags = cur[2];
    *cur = &cur[3..];
    let mut runs: u64 = 0;
    let mut ext: u64 = 0;
    if flags & 0x8 != 0 {
        runs = u64::from(u16::from_le_bytes([*cur.first()?, *cur.get(1)?]));
        *cur = &cur[2..];
    }
    if flags & 0x4 != 0 {
        let v = i32::from_le_bytes([*cur.first()?, *cur.get(1)?, *cur.get(2)?, *cur.get(3)?]);
        // A negative cbExtRst is a huge usize in calamine: its skip runs out.
        ext = u64::try_from(v).ok()?;
        *cur = &cur[4..];
    }
    let mut high = flags & 1 != 0;
    let mut bound: u64 = 0;
    while left > 0 {
        let (b, l, at) = decoded(enc, cur, left, Some(high));
        bound = bound.saturating_add(b);
        *cur = &cur[at..];
        left -= l;
        if left > 0 {
            let p = pieces.next()?;
            high = *p.first()? & 1 != 0;
            *cur = &p[1..];
        }
    }
    skip(cur, pieces, runs * 4)?;
    skip(cur, pieces, ext)?;
    Some(bound)
}

/// `Record::skip` (xls.rs:1266-1278).
fn skip<'a>(cur: &mut &'a [u8], pieces: &mut Pieces<'a>, mut len: u64) -> Option<()> {
    while len > 0 {
        if cur.is_empty() {
            *cur = pieces.next()?;
        }
        let l = (cur.len() as u64).min(len);
        *cur = &cur[l as usize..];
        len -= l;
    }
    Some(())
}

/// Counts the bytes `Display` writes, without allocating.
struct Count(u64);

impl std::fmt::Write for Count {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0 += s.len() as u64;
        Ok(())
    }
}

fn shown(v: impl std::fmt::Display) -> u64 {
    use std::fmt::Write;
    let mut c = Count(0);
    let _ = write!(c, "{v}");
    c.0
}

/// One formula, as calamine's `parse_formula` (xls.rs:1439-1796) walks it.
enum Formula {
    /// calamine keeps the text; `built` is its bound.
    Text { built: u64 },
    /// calamine returns an error and keeps its sentence instead; `built` is
    /// the bound on the text it built first.
    Error { built: u64 },
    /// calamine panics on a short token, which ends the open.
    Panic { built: u64 },
}

// The function names and fixed argument counts of calamine 0.36.1's FTAB
// and FTAB_ARGC (src/utils.rs:182-1162 of calamine 0.36.1, MIT licence,
// Copyright (c) 2016 Johann Tuffe; temur is MIT too, Cargo.toml `license`
// and LICENSE). Only the name LENGTHS are copied. Generated from that file;
// a test checks the longest is 18 and that entry 382 is 18 long.
const FTAB_NAME_LEN: [u8; 485] = [
    5, 2, 4, 7, 3, 7, 3, 3, 3, 6, 2, 3, 5, 6, 5, 3, 3, 3, 4, 2, 4, 3, 2, 5, 3,
    3, 4, 5, 6, 5, 4, 3, 3, 5, 4, 5, 3, 2, 3, 3, 6, 4, 8, 4, 4, 6, 3, 4, 4, 6,
    5, 6, 6, 4, 4, 6, 2, 2, 4, 3, 4, 4, 3, 4, 5, 4, 4, 3, 5, 4, 7, 4, 6, 6, 3,
    5, 4, 7, 6, 6, 6, 8, 6, 9, 5, 4, 4, 4, 8, 6, 5, 7, 6, 9, 11, 9, 6, 5, 4, 4,
    6, 7, 7, 5, 5, 5, 11, 8, 9, 3, 4, 4, 5, 5, 6, 4, 5, 5, 4, 7, 10, 4, 5, 9,
    4, 4, 5, 6, 8, 7, 1, 1, 5, 6, 5, 7, 5, 8, 6, 4, 9, 9, 3, 3, 3, 7, 7, 7, 8,
    8, 4, 7, 8, 11, 14, 13, 14, 8, 11, 14, 14, 10, 5, 7, 8, 5, 5, 4, 4, 6, 10,
    3, 5, 5, 4, 8, 7, 4, 7, 9, 7, 4, 7, 7, 4, 8, 13, 10, 12, 8, 9, 8, 4, 6, 4,
    7, 5, 5, 9, 7, 10, 10, 0, 0, 8, 5, 7, 8, 5, 6, 4, 4, 7, 9, 3, 4, 4, 0, 0,
    7, 7, 5, 3, 4, 7, 6, 8, 6, 10, 4, 4, 4, 5, 5, 5, 4, 13, 8, 10, 11, 13, 15,
    13, 8, 4, 5, 10, 2, 5, 0, 0, 6, 9, 11, 14, 4, 13, 8, 11, 8, 14, 10, 9, 12,
    12, 11, 10, 11, 12, 6, 8, 7, 7, 9, 7, 6, 6, 10, 9, 4, 9, 5, 4, 6, 9, 5, 9,
    8, 7, 11, 11, 6, 12, 8, 9, 7, 8, 11, 3, 6, 7, 5, 7, 7, 8, 8, 7, 6, 5, 8, 5,
    9, 7, 3, 5, 5, 5, 4, 5, 7, 7, 5, 4, 4, 5, 5, 5, 8, 10, 11, 4, 8, 4, 0, 13,
    9, 11, 5, 14, 15, 15, 14, 7, 7, 8, 5, 7, 10, 12, 17, 5, 7, 10, 12, 5, 11,
    11, 8, 12, 9, 8, 8, 4, 4, 7, 5, 6, 4, 8, 13, 9, 15, 12, 13, 16, 11, 13, 11,
    8, 3, 9, 10, 18, 16, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 5, 5, 7, 5, 6, 4,
    6, 7, 5, 5, 5, 10, 11, 9, 6, 7, 5, 9, 9, 10, 6, 8, 5, 6, 6, 5, 6, 3, 4, 7,
    7, 7, 7, 4, 4, 8, 8, 7, 8, 4, 9, 9, 7, 10, 10, 5, 5, 8, 8, 7, 6, 8, 7, 5,
    7, 8, 9, 8, 10, 7, 7, 7, 8, 9, 9, 9, 9, 9, 11, 7, 9, 8, 7, 7, 8, 7, 11, 3,
    11, 3, 10, 13, 7, 12, 7, 8, 6, 9, 10,
];

const FTAB_ARGC: [u8; 485] = [
    255, 3, 1, 1, 255, 255, 255, 255, 1, 1, 0, 254, 255, 2, 3, 1, 1, 1, 1, 0,
    1, 1, 1, 1, 1, 1, 1, 2, 3, 4, 2, 3, 1, 1, 0, 0, 255, 255, 1, 2, 3, 3, 3, 3,
    3, 3, 255, 3, 2, 4, 4, 4, 4, 1, 1, 1, 5, 5, 5, 5, 6, 3, 2, 0, 3, 3, 3, 1,
    1, 1, 2, 1, 1, 1, 0, 1, 1, 1, 5, 2, 2, 3, 3, 1, 2, 0, 1, 1, 2, 0, 1, 2, 2,
    2, 0, 0, 1, 2, 1, 1, 255, 4, 4, 2, 7, 1, 1, 2, 2, 2, 4, 1, 1, 1, 1, 2, 2,
    2, 1, 4, 4, 1, 3, 1, 3, 2, 1, 1, 1, 1, 1, 1, 2, 1, 1, 1, 2, 2, 2, 2, 1, 1,
    3, 4, 5, 3, 2, 2, 2, 255, 255, 1, 4, 5, 5, 5, 5, 1, 3, 4, 3, 1, 1, 1, 1, 1,
    2, 6, 6, 255, 2, 4, 1, 0, 0, 2, 2, 3, 2, 1, 1, 1, 4, 255, 1, 2, 1, 2, 2, 3,
    1, 3, 4, 255, 255, 3, 3, 2, 1, 3, 1, 1, 0, 0, 2, 3, 3, 4, 2, 2, 3, 3, 2, 2,
    1, 1, 3, 0, 0, 5, 3, 0, 7, 0, 1, 0, 3, 255, 255, 1, 1, 1, 1, 1, 1, 3, 11,
    1, 0, 2, 3, 5, 4, 4, 1, 0, 5, 5, 1, 0, 0, 1, 2, 2, 1, 255, 1, 1, 2, 3, 3,
    1, 1, 1, 2, 3, 3, 3, 2, 255, 5, 1, 5, 4, 2, 2, 2, 3, 3, 1, 3, 3, 3, 1, 1,
    2, 4, 3, 2, 4, 3, 3, 3, 4, 1, 3, 1, 3, 1, 2, 3, 3, 4, 2, 2, 2, 2, 2, 2, 3,
    2, 2, 2, 2, 2, 2, 4, 4, 255, 255, 255, 255, 255, 255, 3, 2, 2, 2, 2, 3,
    255, 2, 2, 4, 4, 3, 255, 2, 9, 2, 3, 4, 1, 1, 255, 3, 2, 1, 2, 1, 4, 3, 1,
    2, 2, 4, 5, 2, 128, 2, 1, 255, 255, 255, 255, 255, 255, 255, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 255, 255, 3, 3, 4, 2, 1, 2, 2, 2, 2, 2, 2, 1, 1, 2, 2, 2,
    2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 255, 255, 4, 1, 1, 2, 2, 2, 1,
    1, 2, 2, 1, 2, 2, 2, 2, 3, 3, 6, 6, 5, 5, 5, 5, 5, 3, 3, 3, 7, 7, 2, 2, 2,
    2, 6, 6, 2, 2, 3, 4, 4, 4, 4, 4, 4, 6, 6, 8, 8, 8, 8, 2, 2, 7, 7, 8, 8, 5,
    3, 3, 255, 255, 255, 2, 4, 5, 1, 2, 128, 129, 3, 129,
];

/// The text bound of one FORMULA's parsed expression. `rgce` is the record
/// from offset 20 (`&r.data[20..]`, xls.rs:658). `stack` is scratch space,
/// the text length at each operand's start as calamine's stack holds it.
fn formula(
    rgce: &[u8],
    enc: Enc,
    names: &[u32],
    sheet: u64,
    stack: &mut Vec<u64>,
    work: &mut u64,
) -> Formula {
    stack.clear();
    if rgce.len() < 2 {
        return Formula::Panic { built: 0 };
    }
    let cce = usize::from(u16::from_le_bytes([rgce[0], rgce[1]]));
    let Some(mut r) = rgce.get(2..2 + cce) else {
        return Formula::Panic { built: 0 };
    };
    let mut len: u64 = 0;
    // A token cut short is where calamine panics; whatever the token would
    // have added is at most this.
    const CUT: u64 = 4096;
    macro_rules! need {
        ($n:expr) => {
            if r.len() < $n {
                return Formula::Panic { built: len.saturating_add(CUT) };
            }
        };
    }
    macro_rules! last {
        () => {
            if stack.is_empty() {
                return Formula::Error { built: len };
            }
        };
    }
    // The bytes after the last operand's start: what an insert there, or a
    // split_off there, moves. A stack entry is the text bound when that
    // operand was pushed, so the difference bounds what was added since.
    macro_rules! tail {
        () => {
            stack.last().map_or(0, |p| len - p)
        };
    }
    macro_rules! moved {
        ($n:expr) => {
            *work = work.saturating_add($n)
        };
    }
    while let Some((&ptg, rest)) = r.split_first() {
        r = rest;
        let add: u64 = match ptg {
            // Ref3d, Area3d, RefErr3d, AreaErr3d: a sheet name, "!", a
            // reference of at most 22 bytes or "#REF!".
            0x3A | 0x5A | 0x7A => {
                need!(6);
                r = &r[6..];
                stack.push(len);
                sheet + 12
            }
            0x3B | 0x5B | 0x7B => {
                need!(10);
                r = &r[10..];
                stack.push(len);
                sheet + 23
            }
            0x3C | 0x5C | 0x7C => {
                need!(6);
                r = &r[6..];
                stack.push(len);
                sheet + 6
            }
            0x3D | 0x5D | 0x7D => {
                need!(10);
                r = &r[10..];
                stack.push(len);
                sheet + 6
            }
            // Exp: no text.
            0x01 => {
                need!(4);
                r = &r[4..];
                stack.push(len);
                0
            }
            // Binary operators: at most two bytes.
            // split_off of the second operand, written back (xls.rs:1539-1540).
            0x03..=0x11 => {
                let Some(e2) = stack.pop() else {
                    return Formula::Error { built: len };
                };
                moved!((len - e2).saturating_mul(2));
                2
            }
            // An insert at the last operand's start (xls.rs:1544-1556).
            0x12 | 0x13 => {
                last!();
                moved!(tail!());
                1
            }
            0x14 => 1,
            0x15 => {
                last!();
                moved!(tail!());
                2
            }
            0x16 => {
                stack.push(len);
                0
            }
            // Str: quotes and the decoded string, then 2 + cch bytes on.
            0x17 => {
                stack.push(len);
                need!(2);
                let cch = usize::from(r[0]);
                need!(2 + cch);
                let b = decoded(enc, &r[2..2 + cch], cch as u64, Some(r[1] & 1 != 0)).0;
                r = &r[2 + cch..];
                2 + b
            }
            0x18 => {
                need!(5);
                r = &r[5..];
                0
            }
            0x19 => {
                need!(1);
                let etpg = r[0];
                r = &r[1..];
                match etpg {
                    0x01 | 0x02 | 0x08 | 0x20 | 0x21 => {
                        need!(2);
                        r = &r[2..];
                        0
                    }
                    0x04 => {
                        need!(2);
                        let n = usize::from(u16::from_le_bytes([r[0], r[1]])) + 1;
                        need!(2 + 2 * n);
                        r = &r[2 + 2 * n..];
                        0
                    }
                    0x10 => {
                        need!(2);
                        r = &r[2..];
                        last!();
                        moved!(tail!().saturating_mul(2));
                        5
                    }
                    // cch inserts, one character each, at the last
                    // operand's start (xls.rs:1602-1604).
                    0x40 | 0x41 => {
                        last!();
                        need!(1);
                        if r[0] > 0x06 {
                            return Formula::Error { built: len };
                        }
                        need!(2);
                        let cch = u64::from(r[1]);
                        r = &r[2..];
                        moved!(cch.saturating_mul(tail!() + cch));
                        cch
                    }
                    _ => return Formula::Error { built: len },
                }
            }
            0x1C => {
                stack.push(len);
                need!(1);
                let e = r[0];
                r = &r[1..];
                match e {
                    0x00 | 0x1D => 6,
                    0x07 | 0x0F => 7,
                    0x17 | 0x24 => 5,
                    0x2A => 4,
                    0x2B => 13,
                    _ => return Formula::Error { built: len },
                }
            }
            0x1D => {
                stack.push(len);
                need!(1);
                let b = if r[0] == 0 { 5 } else { 4 };
                r = &r[1..];
                b
            }
            0x1E => {
                stack.push(len);
                need!(2);
                let v = u16::from_le_bytes([r[0], r[1]]);
                r = &r[2..];
                shown(v)
            }
            0x1F => {
                stack.push(len);
                need!(8);
                let v = f64::from_le_bytes([r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]]);
                r = &r[8..];
                shown(v)
            }
            0x20 | 0x40 | 0x60 => {
                stack.push(len);
                need!(7);
                r = &r[7..];
                10
            }
            // Func and FuncVar: the name, "(", the arguments' commas, ")".
            0x21 | 0x22 | 0x41 | 0x42 | 0x61 | 0x62 => {
                let (iftab, argc) = if matches!(ptg, 0x22 | 0x42 | 0x62) {
                    need!(3);
                    let argc = usize::from(r[0]);
                    let iftab = usize::from(u16::from_le_bytes([r[1], r[2]]));
                    r = &r[3..];
                    (iftab, argc)
                } else {
                    need!(2);
                    let iftab = usize::from(u16::from_le_bytes([r[0], r[1]]));
                    if iftab >= FTAB_ARGC.len() {
                        return Formula::Error { built: len };
                    }
                    r = &r[2..];
                    (iftab, usize::from(FTAB_ARGC[iftab]))
                };
                if stack.len() < argc {
                    return Formula::Error { built: len };
                }
                if argc > 0 {
                    let start = stack[stack.len() - argc];
                    stack.truncate(stack.len() - argc);
                    stack.push(start);
                    // split_off of the arguments, copied back in pieces.
                    moved!((len - start).saturating_mul(2));
                } else {
                    stack.push(len);
                }
                let Some(name) = FTAB_NAME_LEN.get(iftab) else {
                    return Formula::Error { built: len };
                };
                u64::from(*name) + argc.max(1) as u64 + 1
            }
            0x23 | 0x43 | 0x63 => {
                need!(4);
                let i = u32::from_le_bytes([r[0], r[1], r[2], r[3]]).wrapping_sub(1);
                r = &r[4..];
                stack.push(len);
                names.get(i as usize).map_or(5, |b| u64::from(*b))
            }
            // Ref, Area, RefErr, AreaErr: BIFF8 and earlier sizes differ.
            0x24 | 0x44 | 0x64 | 0x2A | 0x4A | 0x6A => {
                stack.push(len);
                let n = if enc.biff8 { 4 } else { 3 };
                need!(n);
                r = &r[n..];
                if ptg & 0x0F == 0x04 { 11 } else { 5 }
            }
            0x25 | 0x45 | 0x65 | 0x2B | 0x4B | 0x6B => {
                stack.push(len);
                let n = if enc.biff8 { 8 } else { 6 };
                need!(n);
                r = &r[n..];
                if ptg & 0x0F == 0x05 { 23 } else { 5 }
            }
            0x39 | 0x59 => {
                stack.push(len);
                need!(6);
                r = &r[6..];
                10
            }
            _ => return Formula::Error { built: len },
        };
        len = len.saturating_add(add);
    }
    if stack.len() == 1 {
        Formula::Text { built: len.max(rgce.len() as u64) }
    } else {
        Formula::Error { built: len }
    }
}

/// What the walk measures.
#[derive(Default)]
struct Tally {
    /// Text and record structures calamine keeps (see the module text).
    text: u64,
    /// The largest text one formula builds; it and a `split_off` copy of it
    /// exist at once while it is built.
    built: u64,
    /// The longest CONTINUE list one record collects.
    conts: u64,
    /// See `Work`.
    sst_moves: u64,
    formula_moves: u64,
}

// ------------------------------------------------------------------ work
//
// v0.45.5: three shapes make calamine's open take time that grows with the
// square of the file (v055 R): BOUNDSHEET offsets that make the sheet walks
// cover the same records again and again (xls.rs:605-676, and the walk
// below did the same), a long CONTINUE list after an SST, from which
// calamine takes each piece with `Vec::remove(0)` (xls.rs:1261), and
// formula text that calamine moves on every insert or split_off
// (xls.rs:1539, 1544-1556, 1585, 1602-1604, 1680). Each is counted in
// units of the work it is and held to a fixed figure; honest files are
// orders of magnitude under each.

/// The sheet walks may cover the stream at most this many times. Honest
/// sheets are disjoint (one pass); 2 leaves room for one sheet whose EOF
/// is missing.
const SHEET_PASSES: u64 = 2;
/// The sum over SST records of their CONTINUE count squared: the slots
/// `remove(0)` shifts, within a factor of 2. 8,192 CONTINUEs in one SST.
const MAX_SST_MOVES: u64 = 1 << 26;
/// The bytes formula inserts and split_offs move, summed over every
/// formula: about a second of memmove on the slowest target.
const MAX_FORMULA_MOVES: u64 = 1 << 31;

/// The work figures one walk measures.
struct Figures {
    text: u64,
    sst_moves: u64,
    formula_moves: u64,
}

impl Tally {
    fn add(&mut self, n: u64) {
        self.text = self.text.saturating_add(n);
    }

    fn record(&mut self, r: &Rec<'_>) {
        self.conts = self.conts.max(r.conts);
    }

    fn total(&self) -> u64 {
        self.text
            .saturating_add(self.built.saturating_mul(2))
            .saturating_add(self.conts.saturating_mul(CONT_REF))
    }
}

/// Walks the records, checks the cells against `cells_cap` and the sheet
/// walks against SHEET_PASSES, and returns the text and work figures.
fn biff(stream: &[u8], cells_cap: u64) -> Walk<Figures> {
    let mut tally = Tally::default();
    let mut enc = Enc { utf16: true, biff8: true };
    // Globals, to the first EOF (xls.rs:496-560).
    let mut sheets: Vec<u64> = Vec::new();
    let mut names: Vec<u32> = Vec::new();
    let mut strings: Vec<u32> = Vec::new();
    let mut scratch: Vec<u32> = Vec::new();
    let mut sheet: u64 = NO_SHEET;
    let mut names_3d: u64 = 0;
    let mut rrtab: u64 = 0;
    let mut at = 0usize;
    while let Some(r) = record(stream, at)? {
        at = r.next;
        tally.record(&r);
        let d = r.data;
        match r.typ {
            0x002F => {
                need(d, 2)?;
                if u16_at(d, 0)? != 0 {
                    return Err(Scan::Encrypted);
                }
            }
            // CodePage. One calamine cannot read (under 2 bytes, xls.rs:508)
            // is left to calamine, which panics on it; the general string
            // bound applies after it.
            0x0042 => enc.utf16 = d.len() >= 2 && u16_at(d, 0)? == 1200,
            // BOF (xls.rs:723-748). One under 2 bytes is left to calamine.
            0x0809 if d.len() >= 2 => {
                let v = u16_at(d, 0)?;
                let dt = if d.len() >= 4 { u16_at(d, 2)? } else { 0 };
                enc.biff8 = match v {
                    0x0200 | 0x0002 | 0x0007 | 0x0300 | 0x0400 | 0x0500 => false,
                    0 => dt != 0x1000,
                    _ => true,
                };
            }
            // BOUNDSHEET: calamine reads the offset and indexes data[4] and
            // data[5] (xls.rs:756-768); its name is kept three times.
            0x0085 => {
                need(d, 6)?;
                sheets.push(u64::from(u32_at(d, 0)?));
                let (b, kept) = short_string_bound(enc, &d[6..]);
                sheet = sheet.max(b);
                tally.add(b.saturating_mul(2).saturating_add(kept).saturating_add(SHEET_ENTRY));
            }
            // LBL: the name, kept and copied by every ptgName to it, and the
            // formula text; a 3D one gains a sheet name, counted once the
            // longest is known.
            0x0018 => {
                let (b, kept) = lbl_name_bound(enc, d);
                names.push(u32::try_from(b).unwrap_or(u32::MAX));
                tally.add(kept.saturating_add(NAME_ENTRY));
                if lbl_is_3d(d) {
                    names_3d += 1;
                } else {
                    tally.add(19);
                }
            }
            // SST: each string and its slot. calamine keeps the last SST's
            // strings for the LabelSst cells (xls.rs:548).
            0x00FC => {
                tally.sst_moves = tally.sst_moves.saturating_add(r.conts.saturating_mul(r.conts));
                sst_bounds(enc, stream, &r, &mut scratch);
                for b in &scratch {
                    tally.add(u64::from(*b).saturating_add(STRING));
                }
                std::mem::swap(&mut strings, &mut scratch);
            }
            // RRTabId: a reserve of len / 2 entries on two Vecs of 32-byte
            // items (xls.rs:512-516). A reserve does not add to one already
            // made, so the largest counts.
            0x013D => rrtab = rrtab.max(d.len() as u64 / 2 * 64),
            0x000A => break,
            _ => {}
        }
    }
    tally.add(rrtab);
    tally.add(names_3d.saturating_mul(sheet.saturating_add(24)));
    drop(scratch);

    // Every sheet, in BOUNDSHEET order, from its offset to the first EOF or
    // the end of the stream (xls.rs:600-676).
    let mut total: u64 = 0;
    let mut stack: Vec<u64> = Vec::new();
    let mut walked: u64 = 0;
    let passes = (stream.len() as u64).saturating_mul(SHEET_PASSES);
    for start in sheets {
        // calamine slices `&stream[pos..]` (xls.rs:606).
        if start > stream.len() as u64 {
            return Err(Scan::Malformed);
        }
        let mut at = start as usize;
        let mut values = Span::default();
        let mut formulas = Span::default();
        let mut reserve: u64 = 0;
        let mut pushed: u64 = 0;
        let mut fmla_pos = (0u32, 0u32);
        while let Some(r) = record(stream, at)? {
            walked += (r.next - at) as u64;
            if walked > passes {
                return Err(Scan::TooSlow);
            }
            at = r.next;
            tally.record(&r);
            let d = r.data;
            match r.typ {
                0x0200 => reserve = reserve.max(dimensions_reserve(d)?),
                // Number, Label, RString, BoolErr, Rk, LabelSst: each needs
                // calamine's own minimum length or calamine errors.
                0x0203 | 0x0204 | 0x00D6 | 0x0205 | 0x027E | 0x00FD => {
                    let min = match r.typ {
                        0x0203 => 14,
                        0x0204 | 0x00D6 => 6,
                        0x0205 => 8,
                        _ => 10,
                    };
                    need(d, min)?;
                    // LabelSst is counted whatever its index: a dangling
                    // index is the only over-count, and only widens a span.
                    let (row, col) = pos(d)?;
                    values.add(row, col);
                    pushed += 1;
                    match r.typ {
                        0x0204 | 0x00D6 => tally.add(string_bound(enc, &d[6..])),
                        // A clone of the shared string (xls.rs:1057).
                        0x00FD => {
                            let i = u64::from(u32_at(d, 6)?);
                            let b = usize::try_from(i).ok().and_then(|i| strings.get(i));
                            tally.add(b.map_or(0, |b| u64::from(*b)));
                        }
                        _ => {}
                    }
                }
                // String, the cached text of the last formula (xls.rs:627-631).
                0x0207 => {
                    values.add(fmla_pos.0, fmla_pos.1);
                    pushed += 1;
                    tally.add(string_bound(enc, d));
                }
                // MulRk (xls.rs:918-948).
                0x00BD => {
                    need(d, 6)?;
                    let row = u32::from(u16_at(d, 0)?);
                    let first = u16_at(d, 2)?;
                    let last = u16_at(d, d.len() as u64 - 2)?;
                    let n = (d.len() - 6) / 6;
                    let want = usize::from(last.wrapping_sub(first).wrapping_add(1));
                    if d.len() != 6 + 6 * want {
                        return Err(Scan::Malformed);
                    }
                    if n > 0 {
                        let first = u32::from(first);
                        values.add(row, first);
                        values.add(row, first + (n as u32 - 1));
                        pushed += n as u64;
                    }
                }
                // MergeCells: the entries pushed before calamine reads past
                // the record, if it does (xls.rs:898-916).
                0x00E5 if d.len() >= 2 => {
                    let n = u64::from(u16_at(d, 0)?).min((d.len() as u64 - 2) / 8);
                    tally.add(n * MERGE);
                }
                // Formula (xls.rs:637-675): a value cell unless the cached
                // value is the string marker, and always a formula cell.
                0x0006 => {
                    need(d, 20)?;
                    let (row, col) = pos(d)?;
                    fmla_pos = (row, col);
                    let string_follows = d[6] == 0x00 && d[12] == 0xFF && d[13] == 0xFF;
                    if !string_follows {
                        values.add(row, col);
                        pushed += 1;
                    }
                    formulas.add(row, col);
                    let built = match formula(&d[20..], enc, &names, sheet, &mut stack, &mut tally.formula_moves) {
                        Formula::Text { built } => {
                            tally.add(built);
                            built
                        }
                        Formula::Error { built } => {
                            tally.add(FORMULA_ERROR);
                            built
                        }
                        Formula::Panic { built } => built,
                    };
                    tally.built = tally.built.max(built);
                }
                0x000A => break,
                _ => {}
            }
        }
        // The reserve is calamine's `cells` Vec, freed per sheet when
        // from_sparse consumes it, so it is checked per sheet; the ranges
        // stay for the life of the workbook, so they are summed.
        let transient = reserve.saturating_add(pushed);
        if transient > cells_cap {
            return Err(Scan::TooLarge(transient));
        }
        total = total
            .saturating_add(values.cells())
            .saturating_add(formulas.cells());
        if total > cells_cap {
            return Err(Scan::TooLarge(total));
        }
    }
    Ok(Figures {
        text: tally.total(),
        sst_moves: tally.sst_moves,
        formula_moves: tally.formula_moves,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ftab_tables_match_calamine_where_it_matters() {
        // CUBEMEMBERPROPERTY, the longest name; COUNT, IF, SUM, PI.
        assert_eq!(FTAB_NAME_LEN.iter().max(), Some(&18));
        assert_eq!(FTAB_NAME_LEN[382], 18);
        assert_eq!((FTAB_NAME_LEN[0], FTAB_NAME_LEN[1], FTAB_NAME_LEN[4], FTAB_NAME_LEN[19]), (5, 2, 3, 2));
        assert_eq!((FTAB_ARGC[0], FTAB_ARGC[1], FTAB_ARGC[19]), (255, 3, 0));
    }

    #[test]
    fn the_string_bound_is_exact_under_codepage_1200_and_general_otherwise() {
        let utf16 = Enc { utf16: true, biff8: true };
        let other = Enc { utf16: false, biff8: true };
        // Compressed: 1 byte under 0x80, 2 above.
        assert_eq!(decoded(utf16, b"a\xe9", 2, Some(false)), (3, 2, 2));
        // UTF-16: "a", "\u{e9}", "\u{4e00}".
        assert_eq!(decoded(utf16, &[0x61, 0, 0xE9, 0, 0x00, 0x4E], 3, Some(true)), (6, 3, 6));
        // A UTF-16BE BOM switches the decoder: the general rule.
        assert_eq!(decoded(utf16, &[0xFE, 0xFF, 0, 0x41], 2, Some(true)).0, 2 * 6 + 3);
        // Any other codepage: 3 per widened byte, plus 3.
        assert_eq!(decoded(other, b"\x80\x80", 2, Some(false)).0, 2 * 6 + 3);
        // calamine takes no more characters than asked.
        assert_eq!(decoded(utf16, b"abcdef", 2, Some(false)), (2, 2, 2));
    }

    #[test]
    fn a_zero_argument_function_counts_its_parentheses() {
        // PI(): "PI()" is 4 bytes; a FuncVar SUM of one argument "SUM(7)".
        let mut stack = Vec::new();
        let enc = Enc { utf16: true, biff8: true };
        let pi = [3u8, 0, 0x21, 19, 0];
        assert!(matches!(formula(&pi, enc, &[], 4, &mut stack, &mut 0), Formula::Text { built: 5 }));
        let sum = [7u8, 0, 0x1E, 7, 0, 0x22, 1, 4, 0];
        assert!(matches!(formula(&sum, enc, &[], 4, &mut stack, &mut 0), Formula::Text { built: 9 }));
    }
}
