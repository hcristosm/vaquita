//! Minimal FITS reader: the first 2-D image of a file, plain or
//! RICE-compressed, following the FITS Standard 4.0 (sections 4, 7 and 10).
//!
//! Scaling is done in f64: ZTF difference images use ZZERO near 1e9, which
//! wipes out the signal in f32 arithmetic.
// ponytail: no GZIP/HCOMPRESS tiles, no 64-bit pixels, reports them as errors;
// add when a survey we read needs them.

use std::ops::Range;
use std::path::Path;

type Result<T> = std::result::Result<T, String>;

pub struct Header(Vec<(String, String)>);

impl Header {
    pub fn text(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn get<T: std::str::FromStr>(&self, key: &str) -> Result<T> {
        let v = self.text(key).ok_or(format!("missing keyword {key}"))?;
        v.parse().map_err(|_| format!("bad value for {key}: {v}"))
    }

    fn or<T: std::str::FromStr>(&self, key: &str, default: T) -> Result<T> {
        if self.text(key).is_some() { self.get(key) } else { Ok(default) }
    }
}

/// Row-major image, first row at the bottom of the sky frame as stored.
/// Pixels without data are NaN.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
    pub header: Header,
}

pub fn read(path: impl AsRef<Path>) -> Result<Image> {
    read_rows(path, 0..usize::MAX)
}

/// Only some rows of the image, which becomes that much shorter.
pub fn read_rows(path: impl AsRef<Path>, rows: Range<usize>) -> Result<Image> {
    let path = path.as_ref();
    std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| decode_rows(&b, rows))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Header and size of the image, without decoding the pixels.
pub fn read_header(path: impl AsRef<Path>) -> Result<(Header, usize, usize)> {
    let path = path.as_ref();
    let size = |file: Vec<u8>| {
        let (header, _) = locate(&file)?;
        let z = if header.text("ZIMAGE") == Some("T") { "Z" } else { "" };
        let (w, h) = (header.get(&format!("{z}NAXIS1"))?, header.get(&format!("{z}NAXIS2"))?);
        Ok((header, w, h))
    };
    std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(size)
        .map_err(|e: String| format!("{}: {e}", path.display()))
}

pub fn decode(file: &[u8]) -> Result<Image> {
    decode_rows(file, 0..usize::MAX)
}

fn decode_rows(file: &[u8], rows: Range<usize>) -> Result<Image> {
    let (header, data) = locate(file)?;
    if header.text("ZIMAGE") == Some("T") {
        compressed(header, data, rows)
    } else {
        plain(header, data, rows)
    }
}

/// The first 2-D image: its header and raw data.
fn locate(file: &[u8]) -> Result<(Header, &[u8])> {
    let mut at = 0;
    while at < file.len() {
        let (header, start) = parse_header(file, at)?;
        let mut size: usize = if header.get::<usize>("NAXIS")? == 0 { 0 } else { 1 };
        for i in 1..=header.get::<usize>("NAXIS")? {
            size = checked(size, header.get(&format!("NAXIS{i}"))?)?;
        }
        let bytes = header.get::<i64>("BITPIX")?.unsigned_abs() as usize / 8;
        let heap = header.or("PCOUNT", 0usize)?;
        let size = checked(size.checked_add(heap).ok_or("size overflow")?, bytes)?;
        let end = start.checked_add(size).ok_or("size overflow")?;
        let data = file.get(start..end).ok_or("file is truncated")?;
        let image = matches!(header.text("XTENSION"), None | Some("IMAGE"));
        let flat = image && header.get::<usize>("NAXIS")? == 2;
        if flat || header.text("ZIMAGE") == Some("T") {
            return Ok((header, data));
        }
        at = end.div_ceil(2880) * 2880;
    }
    Err("no 2-D image found".into())
}

fn checked(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or("size overflow".into())
}

fn parse_header(file: &[u8], start: usize) -> Result<(Header, usize)> {
    let mut cards = Vec::new();
    for (i, card) in file[start..].as_chunks::<80>().0.iter().enumerate() {
        let card = std::str::from_utf8(card).map_err(|_| "header is not ASCII")?;
        let key = card.get(..8).ok_or("header is not ASCII")?.trim_end();
        if key == "END" {
            return Ok((Header(cards), start + ((i + 1) * 80).div_ceil(2880) * 2880));
        }
        if let Some(v) = card[8..].strip_prefix("= ") {
            let v = v.trim_start();
            let v = match v.strip_prefix('\'') {
                Some(s) => s.split('\'').next().unwrap_or("").trim_end(),
                None => v.split('/').next().unwrap_or("").trim_end(),
            };
            cards.push((key.to_string(), v.to_string()));
        }
    }
    Err("header has no END".into())
}

fn plain(header: Header, data: &[u8], keep: Range<usize>) -> Result<Image> {
    let (w, h): (usize, usize) = (header.get("NAXIS1")?, header.get("NAXIS2")?);
    let keep = keep.start.min(h)..keep.end.min(h);
    let line = w * header.get::<i64>("BITPIX")?.unsigned_abs() as usize / 8;
    let data = &data[keep.start * line..keep.end * line];
    let (scale, zero) = (header.or("BSCALE", 1.0)?, header.or("BZERO", 0.0)?);
    let blank: Option<i64> = header.text("BLANK").and_then(|v| v.parse().ok());
    let int = |v: i64| {
        if Some(v) == blank { f32::NAN } else { (v as f64 * scale + zero) as f32 }
    };
    let data = match header.get::<i64>("BITPIX")? {
        8 => data.iter().map(|&b| int(b as i64)).collect(),
        16 => be::<2>(data).map(|b| int(i16::from_be_bytes(b) as i64)).collect(),
        32 => be::<4>(data).map(|b| int(i32::from_be_bytes(b) as i64)).collect(),
        -32 => {
            be::<4>(data).map(|b| (f32::from_be_bytes(b) as f64 * scale + zero) as f32).collect()
        }
        b => return Err(format!("BITPIX {b} not supported")),
    };
    Ok(Image { w, h: keep.len(), data, header })
}

fn be<const N: usize>(data: &[u8]) -> impl Iterator<Item = [u8; N]> {
    data.as_chunks().0.iter().copied()
}

fn compressed(header: Header, data: &[u8], keep: Range<usize>) -> Result<Image> {
    let kind = header.text("ZCMPTYPE").unwrap_or("");
    if !matches!(kind, "RICE_1" | "RICE_ONE") || header.get::<i64>("ZBITPIX")? != -32 {
        return Err(format!("compression {kind} with this pixel type not supported"));
    }
    if header.get::<usize>("ZNAXIS")? != 2 {
        return Err("compressed image is not 2-D".into());
    }
    let (w, h): (usize, usize) = (header.get("ZNAXIS1")?, header.get("ZNAXIS2")?);
    let (tw, th): (usize, usize) = (header.or("ZTILE1", w)?, header.or("ZTILE2", 1)?);
    let (row, rows): (usize, usize) = (header.get("NAXIS1")?, header.get("NAXIS2")?);
    if tw == 0 || th == 0 || rows != checked(w.div_ceil(tw), h.div_ceil(th))? {
        return Err("tile layout does not match the table".into());
    }
    let mut block = 32;
    for i in 1.. {
        match header.text(&format!("ZNAME{i}")) {
            Some("BLOCKSIZE") => block = header.get(&format!("ZVAL{i}"))?,
            Some("BYTEPIX") if header.get::<usize>(&format!("ZVAL{i}"))? != 4 => {
                return Err("RICE BYTEPIX other than 4 not supported".into());
            }
            Some(_) => {}
            None => break,
        }
    }
    if block == 0 {
        return Err("RICE BLOCKSIZE is 0".into());
    }
    let dither = match header.text("ZQUANTIZ").unwrap_or("NO_DITHER") {
        "NO_DITHER" => None,
        "SUBTRACTIVE_DITHER_1" => Some(header.get::<usize>("ZDITHER0")?),
        q => return Err(format!("quantization {q} not supported")),
    };
    let blank: Option<i32> = header.text("ZBLANK").and_then(|v| v.parse().ok());

    let table = checked(row, rows)?;
    let heap = data.get(header.or("THEAP", table)?..).ok_or("bad THEAP")?;
    let column = |name: &str| column(&header, name);
    let (cdata, wide) = match column("COMPRESSED_DATA")? {
        (at, 'P') => (at, false),
        (at, 'Q') => (at, true),
        _ => return Err("COMPRESSED_DATA is not a variable-length column".into()),
    };
    let ((cscale, 'D'), (czero, 'D')) = (column("ZSCALE")?, column("ZZERO")?) else {
        return Err("ZSCALE or ZZERO is not a double column".into());
    };

    let random = dither.map(|_| random_table());
    let keep = keep.start.min(h)..keep.end.min(h);
    let mut out = vec![f32::NAN; checked(w, keep.len())?];
    for n in 0..rows {
        let (x0, y0) = (n % w.div_ceil(tw) * tw, n / w.div_ceil(tw) * th);
        let (x1, y1) = ((x0 + tw).min(w), (y0 + th).min(h));
        if y1 <= keep.start || y0 >= keep.end {
            continue;
        }
        let r = data.get(n * row..(n + 1) * row).ok_or("table is truncated")?;
        let word = |at: usize| -> Result<u64> {
            let b = r.get(at..at + 8).ok_or("table row is too short")?;
            Ok(u64::from_be_bytes(b.try_into().unwrap()))
        };
        let (len, off) = if wide {
            (word(cdata)? as usize, word(cdata + 8)? as usize)
        } else {
            let d = word(cdata)?;
            ((d >> 32) as usize, d as u32 as usize)
        };
        let (scale, zero) = (f64::from_bits(word(cscale)?), f64::from_bits(word(czero)?));
        let bytes = off.checked_add(len).and_then(|e| heap.get(off..e));
        let pixels = rice(
            bytes.filter(|b| !b.is_empty()).ok_or(format!("tile {n} has no RICE data"))?,
            (x1 - x0) * (y1 - y0),
            block,
        )?;
        let mut noise = random.as_ref().map(|t| Dither::new(t, n + dither.unwrap_or(1)));
        for (k, v) in pixels.into_iter().enumerate() {
            // The sequence advances on blank pixels too.
            let d = noise.as_mut().map_or(0.0, |n| n.next() - 0.5);
            let (x, y) = (x0 + k % (x1 - x0), y0 + k / (x1 - x0));
            if Some(v) != blank && keep.contains(&y) {
                out[(y - keep.start) * w + x] = ((v as f64 - d) * scale + zero) as f32;
            }
        }
    }
    Ok(Image { w, h: keep.len(), data: out, header })
}

/// Byte offset and type letter of a binary table column.
fn column(header: &Header, name: &str) -> Result<(usize, char)> {
    let mut at = 0;
    for i in 1..=header.get::<usize>("TFIELDS")? {
        let form = header.get::<String>(&format!("TFORM{i}"))?;
        let digits = form.chars().take_while(char::is_ascii_digit).count();
        let repeat: usize = if digits == 0 { 1 } else { form[..digits].parse().unwrap_or(0) };
        let letter = form[digits..].chars().next().ok_or("empty TFORM")?;
        let size = match letter {
            'L' | 'B' | 'A' => 1,
            'I' => 2,
            'J' | 'E' => 4,
            'K' | 'D' | 'P' => 8,
            'Q' => 16,
            _ => return Err(format!("column type {form} not supported")),
        };
        if header.text(&format!("TTYPE{i}")) == Some(name) {
            return Ok((at, letter));
        }
        at += checked(repeat, size)?;
    }
    Err(format!("missing column {name}"))
}

/// Park-Miller sequence of Appendix I of the FITS Standard.
fn random_table() -> Vec<f64> {
    let mut seed = 1u64;
    (0..10_000)
        .map(|_| {
            seed = seed * 16_807 % 2_147_483_647;
            // The standard keeps these as single precision.
            (seed as f64 / 2_147_483_647.0) as f32 as f64
        })
        .collect()
}

struct Dither<'a> {
    table: &'a [f64],
    seed: usize,
    at: usize,
}

impl<'a> Dither<'a> {
    /// `tile` counts from 0 and already includes ZDITHER0.
    fn new(table: &'a [f64], tile: usize) -> Self {
        let seed = tile.saturating_sub(1) % table.len();
        Self { table, seed, at: (table[seed] * 500.0) as usize }
    }

    fn next(&mut self) -> f64 {
        let v = self.table[self.at];
        self.at += 1;
        if self.at == self.table.len() {
            self.seed = (self.seed + 1) % self.table.len();
            self.at = (self.table[self.seed] * 500.0) as usize;
        }
        v
    }
}

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The next bits, at least 57 of them, zeros past the end.
    fn peek(&self) -> u64 {
        let rest = self.bytes.get(self.at / 8..).unwrap_or(&[]);
        let word = match rest.first_chunk() {
            Some(w) => *w,
            None => std::array::from_fn(|i| rest.get(i).copied().unwrap_or(0)),
        };
        u64::from_be_bytes(word) << (self.at % 8)
    }

    fn take(&mut self, n: usize) -> Result<u32> {
        if self.at + n > self.bytes.len() * 8 {
            return Err("RICE data is truncated".into());
        }
        let v = self.peek();
        self.at += n;
        Ok(if n == 0 { 0 } else { (v >> (64 - n)) as u32 })
    }

    /// Counts zeros up to the next one, which is skipped.
    fn zeros(&mut self) -> Result<u32> {
        let mut n = 0;
        loop {
            // Only the first 57 bits are sure to come from the data.
            let z = self.peek().leading_zeros().min(57);
            n += z;
            self.at += z as usize;
            if z < 57 {
                self.take(1)?;
                return Ok(n);
            }
            if self.at >= self.bytes.len() * 8 {
                return Err("RICE data is truncated".into());
            }
        }
    }
}

/// RICE_1 with 4-byte pixels (section 10.4.1).
fn rice(bytes: &[u8], n: usize, block: usize) -> Result<Vec<i32>> {
    let mut bits = Bits { bytes, at: 0 };
    let mut last = bits.take(32)? as i32;
    // Not trusting `n` for the allocation: a pixel can cost almost no bits.
    let mut out = Vec::new();
    while out.len() < n {
        let fs = bits.take(5)?;
        for _ in 0..block.min(n - out.len()) {
            let d = match fs {
                0 => 0,
                26.. => bits.take(32)?,
                _ => {
                    let high = bits.zeros()?;
                    high.wrapping_shl(fs - 1) | bits.take(fs as usize - 1)?
                }
            };
            last = last.wrapping_add((d >> 1) as i32 ^ -((d & 1) as i32));
            out.push(last);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(cards: &[&str], data: &[u8]) -> Vec<u8> {
        let mut f: Vec<u8> = cards.iter().flat_map(|c| format!("{c:<80}").into_bytes()).collect();
        f.resize(f.len().div_ceil(2880) * 2880, b' ');
        f.extend(data);
        f.resize(f.len().div_ceil(2880) * 2880, 0);
        f
    }

    #[test]
    fn plain_integers_with_scale_and_blank() {
        let cards = [
            "SIMPLE  =                    T",
            "BITPIX  =                   16 / bits",
            "NAXIS   =                    2",
            "NAXIS1  =                    2",
            "NAXIS2  =                    1",
            "BZERO   =              32768.0",
            "BLANK   =                   -1",
            "NAME    = 'a / b   '           / text",
            "END",
        ];
        let f = file(&cards, &[0x80, 0x01, 0xff, 0xff]);
        let i = decode(&f).unwrap();
        assert_eq!((i.w, i.h, i.data[0]), (2, 1, 1.0));
        assert!(i.data[1].is_nan());
        assert_eq!(i.header.text("NAME"), Some("a / b"));
        assert!(decode(&f[..2880]).is_err(), "truncated file must not panic");

        let cards = ["BITPIX  = 8", "NAXIS   = 2", "NAXIS1  = 2", "NAXIS2  = 3", "END"];
        let i = decode_rows(&file(&cards, &[1, 2, 3, 4, 5, 6]), 1..9).unwrap();
        assert_eq!((i.h, i.data), (2, vec![3.0, 4.0, 5.0, 6.0]));
    }

    #[test]
    fn rice_codes() {
        // last=5, fs code 2 (1 low bit): +1 = 2 -> "01"+"0", -1 = 1 -> "1"+"1"
        let bits = [0, 0, 0, 5, 0b0001_0010, 0b1100_0000];
        assert_eq!(rice(&bits, 2, 32).unwrap(), [6, 5]);
        assert_eq!(rice(&[0, 0, 0, 9, 0], 3, 32).unwrap(), [9, 9, 9]);
        assert!(rice(&bits, 40, 32).is_err());
        // Code 1 (no low bits): 100 zeros and a one mean +50.
        let mut long = [0u8; 18];
        (long[3], long[4], long[17]) = (5, 0b0000_1000, 0b0100_0000);
        assert_eq!(rice(&long, 1, 32).unwrap(), [55]);
        assert!(rice(&long[..17], 1, 32).is_err());
    }

    #[test]
    fn park_miller_check_value() {
        // Appendix I: the 10000th seed must be 1043618065.
        let last = *random_table().last().unwrap();
        assert_eq!(last, (1_043_618_065f64 / 2_147_483_647.0) as f32 as f64);
    }
}
