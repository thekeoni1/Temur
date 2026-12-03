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

/// Scan the bytes of an .xls file against `cap` cells.
pub(super) fn scan(file: &[u8], cap: u64) -> Scan {
    match walk(file, cap) {
        Ok(()) => Scan::Fits,
        Err(verdict) => verdict,
    }
}

fn walk(file: &[u8], cap: u64) -> Walk<()> {
    let cfb = Cfb::open(file, cap)?;
    let stream = cfb.workbook_stream()?;
    biff(&stream, cap)
}

// ------------------------------------------------------------------ CFB

struct Cfb<'a> {
    file: &'a [u8],
    /// Sector size in bytes, 512 or 4096.
    size: u64,
    /// Whole sectors after the header. Sector k is at (k + 1) * size; a
    /// sector the file does not hold whole is refused, which is stricter
    /// than calamine (it accepts a partial last sector and panics on the
    /// one after, cfb.rs:294-306).
    sectors: u64,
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
    /// chain longer than the file has sectors is a cycle.
    fn chain(&self, start: u32, len: u64) -> Walk<Vec<u8>> {
        let mut out = Vec::new();
        let mut id = start;
        let mut steps: u64 = 0;
        while id != ENDOFCHAIN {
            steps += 1;
            if steps > self.sectors {
                return Err(Scan::Malformed);
            }
            let sector = self.sector(id)?;
            let remaining = len - out.len() as u64;
            let take = (sector.len() as u64).min(remaining) as usize;
            out.extend_from_slice(&sector[..take]);
            if out.len() as u64 >= len {
                break;
            }
            id = *self.fat.get(id as usize).ok_or(Scan::Malformed)?;
        }
        Ok(out)
    }

    /// A minifat chain over the mini stream. calamine reads a mini sector
    /// past the mini stream from wherever its file reader stands
    /// (cfb.rs:159, 287-310); here every mini sector must lie inside it.
    fn mini_chain(&self, start: u32, len: u64) -> Walk<Vec<u8>> {
        let mut out = Vec::new();
        let mut id = start;
        let mut steps: u64 = 0;
        let limit = self.mini_stream.len() as u64 / MINI_SECTOR;
        while id != ENDOFCHAIN {
            steps += 1;
            if steps > limit {
                return Err(Scan::Malformed);
            }
            let s = u64::from(id) * MINI_SECTOR;
            let e = s + MINI_SECTOR;
            if e > self.mini_stream.len() as u64 {
                return Err(Scan::Malformed);
            }
            let block = &self.mini_stream[s as usize..e as usize];
            let remaining = len - out.len() as u64;
            let take = MINI_SECTOR.min(remaining) as usize;
            out.extend_from_slice(&block[..take]);
            if out.len() as u64 >= len {
                break;
            }
            id = *self.mini_fat.get(id as usize).ok_or(Scan::Malformed)?;
        }
        Ok(out)
    }

    /// The stream calamine reads (xls.rs:474-479): the first entry named
    /// Workbook, else Book, WORKBOOK, BOOK. If the first one present cannot
    /// be walked the file is refused, even where calamine would fall
    /// through to a later name.
    fn workbook_stream(&self) -> Walk<Vec<u8>> {
        let dir = ["Workbook", "Book", "WORKBOOK", "BOOK"]
            .iter()
            .find_map(|n| self.dirs.iter().find(|d| d.is(n)))
            .ok_or(Scan::Malformed)?;
        if dir.len > self.file.len() as u64 {
            return Err(Scan::Malformed);
        }
        if dir.len < MINI_CUTOFF {
            if self.mini_stream.is_empty() {
                return Err(Scan::Malformed);
            }
            self.mini_chain(dir.start, dir.len)
        } else {
            self.chain(dir.start, dir.len)
        }
    }
}

// ----------------------------------------------------------------- BIFF

/// One record as calamine's `RecordIter` yields it (xls.rs:1302-1346):
/// type, data, and the offset after it and any CONTINUE records folded
/// into it. `Ok(None)` at the end of the stream.
fn record(s: &[u8], at: usize) -> Walk<Option<(u16, &[u8], usize)>> {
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
    let mut next = at + 4 + len;
    let cont = |p: usize| s.len() - p > 4 && s[p] == 0x3C && s[p + 1] == 0x00;
    if cont(next) {
        while cont(next) {
            let l = usize::from(u16::from_le_bytes([s[next + 2], s[next + 3]]));
            if s.len() - next < l + 4 {
                return Err(Scan::Malformed);
            }
            next += l + 4;
        }
    }
    Ok(Some((typ, data, next)))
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

fn biff(stream: &[u8], cap: u64) -> Walk<()> {
    // Globals, to the first EOF (xls.rs:496-560).
    let mut sheets: Vec<u64> = Vec::new();
    let mut at = 0usize;
    while let Some((typ, d, next)) = record(stream, at)? {
        at = next;
        match typ {
            0x002F => {
                need(d, 2)?;
                if u16_at(d, 0)? != 0 {
                    return Err(Scan::Encrypted);
                }
            }
            // BOUNDSHEET: calamine reads the offset and indexes data[4] and
            // data[5] (xls.rs:756-768).
            0x0085 => {
                need(d, 6)?;
                sheets.push(u64::from(u32_at(d, 0)?));
            }
            0x000A => break,
            _ => {}
        }
    }

    // Every sheet, in BOUNDSHEET order, from its offset to the first EOF or
    // the end of the stream (xls.rs:600-676).
    let mut total: u64 = 0;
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
        while let Some((typ, d, next)) = record(stream, at)? {
            at = next;
            match typ {
                0x0200 => reserve = reserve.max(dimensions_reserve(d)?),
                // Number, Label, RString, BoolErr, Rk, LabelSst: each needs
                // calamine's own minimum length or calamine errors.
                0x0203 | 0x0204 | 0x00D6 | 0x0205 | 0x027E | 0x00FD => {
                    let min = match typ {
                        0x0203 => 14,
                        0x0204 | 0x00D6 => 6,
                        0x0205 => 8,
                        _ => 10,
                    };
                    need(d, min)?;
                    // LabelSst is counted whatever its index: a dangling
                    // index is the only over-count, and only widens a span.
                    let (r, c) = pos(d)?;
                    values.add(r, c);
                    pushed += 1;
                }
                // String, the cached text of the last formula (xls.rs:627-631).
                0x0207 => {
                    values.add(fmla_pos.0, fmla_pos.1);
                    pushed += 1;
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
                // Formula (xls.rs:637-675): a value cell unless the cached
                // value is the string marker, and always a formula cell.
                0x0006 => {
                    need(d, 20)?;
                    let (r, c) = pos(d)?;
                    fmla_pos = (r, c);
                    let string_follows = d[6] == 0x00 && d[12] == 0xFF && d[13] == 0xFF;
                    if !string_follows {
                        values.add(r, c);
                        pushed += 1;
                    }
                    formulas.add(r, c);
                }
                0x000A => break,
                _ => {}
            }
        }
        // The reserve is calamine's `cells` Vec, freed per sheet when
        // from_sparse consumes it, so it is checked per sheet; the ranges
        // stay for the life of the workbook, so they are summed.
        let transient = reserve.saturating_add(pushed);
        if transient > cap {
            return Err(Scan::TooLarge(transient));
        }
        total = total
            .saturating_add(values.cells())
            .saturating_add(formulas.cells());
        if total > cap {
            return Err(Scan::TooLarge(total));
        }
    }
    Ok(())
}
