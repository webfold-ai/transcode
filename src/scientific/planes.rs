//! Single-plane sample I/O. Do not promote these formats to web upload types.
use super::{size, Plane};
pub(super) fn plane(
    raw: &[u8],
    width: usize,
    height: usize,
    kind: u8,
    b: usize,
    le: bool,
    limit: usize,
) -> Result<Plane, String> {
    let n = size(width, height, limit)?;
    if !matches!((kind, b), (b'u' | b'i', 1 | 2 | 4 | 8) | (b'f', 2 | 4 | 8)) || raw.len() != n * b
    {
        return Err("invalid scalar plane length or type".into());
    }
    let samples = match (kind, b, le) {
        (b'f', 8, true) => raw
            .chunks_exact(8)
            .map(|v| f64::from_le_bytes(v.try_into().unwrap()))
            .collect(),
        (b'f', 8, false) => raw
            .chunks_exact(8)
            .map(|v| f64::from_be_bytes(v.try_into().unwrap()))
            .collect(),
        (b'f', 4, true) => raw
            .chunks_exact(4)
            .map(|v| f32::from_le_bytes(v.try_into().unwrap()) as f64)
            .collect(),
        (b'f', 4, false) => raw
            .chunks_exact(4)
            .map(|v| f32::from_be_bytes(v.try_into().unwrap()) as f64)
            .collect(),
        _ => raw
            .chunks_exact(b)
            .map(|v| {
                let mut bytes = [0u8; 8];
                bytes[..b].copy_from_slice(v);
                if !le {
                    bytes[..b].reverse()
                }
                let k = u64::from_le_bytes(bytes);
                match kind {
                    b'f' if b == 2 => {
                        let sign = if k & 32768 == 0 { 1.0 } else { -1.0 };
                        let mant = (k & 1023) as f64 / 1024.;
                        sign * match (k >> 10) & 31 {
                            0 => mant * 2f64.powi(-14),
                            31 if mant == 0. => f64::INFINITY,
                            31 => f64::NAN,
                            e => (1. + mant) * 2f64.powi(e as i32 - 15),
                        }
                    }
                    b'i' => {
                        let shift = 64 - b * 8;
                        (((k << shift) as i64) >> shift) as f64
                    }
                    _ => k as f64,
                }
            })
            .collect(),
    };
    Ok(Plane {
        width,
        height,
        samples,
    })
}
/// NPY 1/2/3 numeric, C- or Fortran-order two-dimensional arrays. Never evaluate Python
/// expressions or unpickle objects. Reject unknown or duplicate dictionary keys.
pub fn npy(d: &[u8], limit: usize) -> Result<Plane, String> {
    if d.len() < 12 || &d[..6] != b"\x93NUMPY" || d[7] != 0 {
        return Err("NPY header".into());
    }
    let (start, n) = match d[6] {
        1 => (10, u16::from_le_bytes([d[8], d[9]]) as usize),
        2 | 3 => (
            12,
            u32::from_le_bytes(d[8..12].try_into().unwrap()) as usize,
        ),
        _ => return Err("NPY version".into()),
    };
    if n > 65536 || n > d.len() - start {
        return Err("NPY header length".into());
    }
    let header = std::str::from_utf8(&d[start..start + n])
        .map_err(|_| "NPY text")?
        .trim();
    let mut s = header
        .strip_prefix('{')
        .and_then(|x| x.strip_suffix('}'))
        .ok_or("NPY dictionary")?
        .trim();
    let (mut ty, mut dims, mut c) = (None, None, None);
    while !s.is_empty() {
        let (k, rest) = s.split_once(':').ok_or("NPY key")?;
        s = rest.trim_start();
        match k.trim() {
            "'descr'" | "\"descr\"" if ty.is_none() => {
                let quote = s
                    .chars()
                    .next()
                    .filter(|q| matches!(q, '\'' | '"'))
                    .ok_or("NPY dtype")?;
                let (code, rest) = s[1..].split_once(quote).ok_or("NPY dtype")?;
                ty = Some(code.as_bytes());
                s = rest;
            }
            "'fortran_order'" | "\"fortran_order\"" if c.is_none() => {
                if let Some(rest) = s.strip_prefix("False") {
                    s = rest;
                    c = Some(false)
                } else {
                    s = s.strip_prefix("True").ok_or("NPY order")?;
                    c = Some(true)
                }
            }
            "'shape'" | "\"shape\"" if dims.is_none() => {
                let (shape, rest) = s
                    .strip_prefix('(')
                    .and_then(|v| v.split_once(')'))
                    .ok_or("NPY shape")?;
                let (h, w) = shape.split_once(',').ok_or("expected two axes")?;
                dims = Some((
                    w.trim().parse().map_err(|_| "NPY width")?,
                    h.trim().parse().map_err(|_| "NPY height")?,
                ));
                s = rest;
            }
            _ => return Err("NPY field".into()),
        }
        s = s.trim_start();
        if !s.is_empty() {
            s = s
                .strip_prefix(',')
                .ok_or("NPY field delimiter")?
                .trim_start()
        }
    }
    let (w, h) = dims.ok_or("missing shape")?;
    let &[endian, kind, len] = ty.ok_or("missing dtype")? else {
        return Err("unsupported NPY dtype".into());
    };
    if c.is_none() || !matches!(endian, b'<' | b'>' | b'|') || (endian == b'|' && len != b'1') {
        return Err("invalid NPY layout".into());
    }
    let mut p = plane(
        &d[start + n..],
        w,
        h,
        kind,
        len.wrapping_sub(b'0') as usize,
        endian != b'>',
        limit,
    )?;
    if c == Some(true) {
        p.samples = (0..w * h).map(|i| p.samples[(i % w) * h + i / w]).collect()
    }
    Ok(p)
}
/// Read the first single-channel BlackIsZero plane of a classic TIFF.
pub fn tiff(d: &[u8], limit: usize) -> Result<Plane, String> {
    tiff_page(d, 0, limit)
}
/// Zero-based IFD index. Strips or tiles, uncompressed, Deflate, LZW or PackBits.
pub fn tiff_page(d: &[u8], page: usize, limit: usize) -> Result<Plane, String> {
    let le = match d.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return Err("classic TIFF header".into()),
    };
    let read = |i: usize, b: usize| -> Result<usize, String> {
        let bytes = d
            .get(i..)
            .and_then(|s| s.get(..b))
            .ok_or("short TIFF field")?;
        let mut x = [0; 4];
        x[..b].copy_from_slice(bytes);
        if !le {
            x[..b].reverse()
        }
        Ok(u32::from_le_bytes(x) as usize)
    };
    if page >= 4096 {
        return Err("TIFF page limit".into());
    }
    let mut base = read(4, 4)?;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..page {
        if base < 8 || !seen.insert(base) {
            return Err("missing or repeated TIFF page".into());
        }
        let n = read(base, 2)?;
        if n > 1024 || d.len() - base < 6 + 12 * n {
            return Err("short TIFF directory".into());
        }
        base = read(base + 2 + n * 12, 4)?;
    }
    if seen.contains(&base) {
        return Err("TIFF page cycle".into());
    }
    let count = read(base, 2)?;
    if count > 1024 || base < 8 || d.len() - base < 6 + 12 * count {
        return Err("invalid TIFF directory".into());
    }
    let mut tags = std::collections::BTreeMap::new();
    for i in 0..count {
        let p = base + 2 + 12 * i;
        let tag = read(p, 2)?;
        if !matches!(
            tag,
            256 | 257 | 258 | 259 | 262 | 273 | 274 | 277 | 278 | 279 | 284 | 317 | 322..=325 | 339
        ) {
            continue;
        }
        let b = match read(p + 2, 2)? {
            3 => 2,
            4 => 4,
            _ => return Err("unsupported TIFF field".into()),
        };
        let n = read(p + 4, 4)?;
        if n == 0 || n > 65536 || (!matches!(tag, 273 | 279 | 324 | 325) && n != 1) {
            return Err("bad TIFF field count".into());
        }
        let at = if n * b <= 4 { p + 8 } else { read(p + 8, 4)? };
        if at > d.len() || n * b > d.len() - at || tags.insert(tag, (at, b, n)).is_some() {
            return Err("TIFF field bounds or duplicate".into());
        }
    }
    let scalar = |t, default| match tags.get(&t) {
        Some(&(at, b, _)) => read(at, b),
        None => Ok(default),
    };
    let w = scalar(256, 0)?;
    let h = scalar(257, 0)?;
    let count = size(w, h, limit)?;
    let bits = scalar(258, 1)?;
    let tiled = tags.contains_key(&322);
    let (tw, rows, offsets, counts) = if tiled {
        if tags.contains_key(&273) || tags.contains_key(&279) {
            return Err("mixed TIFF layout".into());
        }
        (scalar(322, 0)?, scalar(323, 0)?, 324, 325)
    } else {
        (w, scalar(278, h)?.min(h), 273, 279)
    };
    let compression = scalar(259, 1)?;
    let predictor = scalar(317, 1)?;
    if !matches!(bits, 8 | 16 | 32 | 64)
        || rows == 0
        || tw == 0
        || !matches!(predictor, 1..=3)
        || scalar(262, 0)? != 1
        || [274, 277, 284].iter().any(|&t| scalar(t, 1) != Ok(1))
    {
        return Err("unsupported TIFF layout".into());
    }
    let kind = match scalar(339, 1)? {
        1 => b'u',
        2 => b'i',
        3 => b'f',
        _ => return Err("TIFF sample type".into()),
    };
    if (predictor == 3 && kind != b'f') || (predictor == 2 && kind == b'f') {
        return Err("TIFF predictor type".into());
    }
    let across = w.div_ceil(tw);
    let strips = across * h.div_ceil(rows);
    let b = bits / 8;
    let block = tw
        .checked_mul(rows)
        .filter(|&n| n <= 25_000_000)
        .ok_or("TIFF block size")?;
    if strips > 65536
        || block
            .checked_mul(strips)
            .is_none_or(|n| n > count.saturating_mul(4).max(1_048_576))
    {
        return Err("TIFF padding limit".into());
    }
    let field = |tag, i| -> Result<usize, String> {
        let &(p, b, n) = tags.get(&tag).ok_or("missing strip field")?;
        if n != strips {
            return Err("strip count mismatch".into());
        }
        read(p + b * i, b)
    };
    let mut bytes = vec![0; count * b];
    for i in 0..strips {
        let p = field(offsets, i)?;
        let n = field(counts, i)?;
        let x = (i % across) * tw;
        let y = (i / across) * rows;
        let rh = if tiled { rows } else { rows.min(h - y) };
        let src = d
            .get(p..)
            .and_then(|t| t.get(..n))
            .ok_or("TIFF data outside file")?;
        let mut data = super::strips::decode(compression, src, tw * rh * b)?;
        for (j, row) in data.chunks_exact_mut(tw * b).take(h - y).enumerate() {
            super::strips::undo(row, b, predictor, le);
            let start = ((y + j) * w + x) * b;
            let len = tw.min(w - x) * b;
            bytes[start..start + len].copy_from_slice(&row[..len]);
        }
    }
    plane(&bytes, w, h, kind, bits / 8, le, limit)
}
impl Plane {
    fn check(&self) -> Result<(), String> {
        if size(self.width, self.height, usize::MAX)? != self.samples.len() {
            return Err("wrong sample count".into());
        }
        Ok(())
    }
    pub fn encode_npy(&self) -> Result<Vec<u8>, String> {
        self.check()?;
        let h = format!(
            "{{'descr': '<f8', 'fortran_order': False, 'shape': ({}, {}), }}",
            self.height, self.width
        );
        let len = (h.len() + 11).next_multiple_of(64);
        let mut out = b"\x93NUMPY\x01\x00".to_vec();
        out.extend(((len - 10) as u16).to_le_bytes());
        out.extend(h.as_bytes());
        out.resize(len - 1, b' ');
        out.push(b'\n');
        for v in &self.samples {
            out.extend(v.to_le_bytes())
        }
        Ok(out)
    }
    pub fn encode_pfm(&self) -> Result<Vec<u8>, String> {
        self.check()?;
        let mut out = format!("Pf\n{} {}\n-1\n", self.width, self.height).into_bytes();
        for row in self.samples.chunks_exact(self.width).rev() {
            for &x in row {
                out.extend((x as f32).to_le_bytes())
            }
        }
        Ok(out)
    }
    /// One little-endian, double-precision strip, no compression.
    pub fn encode_tiff(&self) -> Result<Vec<u8>, String> {
        self.write_tiff(false)
    }
    /// Lossless Adobe Deflate compression with an exact f64 sample format.
    pub fn encode_tiff_deflate(&self) -> Result<Vec<u8>, String> {
        self.write_tiff(true)
    }
    fn write_tiff(&self, compress: bool) -> Result<Vec<u8>, String> {
        self.check()?;
        let mut out = b"II*\0\x08\0\0\0".to_vec();
        let tags = [
            (256u16, 4u16, self.width),
            (257, 4, self.height),
            (258, 3, 64),
            (259, 3, if compress { 8 } else { 1 }),
            (262, 3, 1),
            (273, 4, 136),
            (277, 3, 1),
            (278, 4, self.height),
            (279, 4, self.samples.len() * 8),
            (339, 3, 3),
        ];
        out.extend((tags.len() as u16).to_le_bytes());
        for (tag, t, value) in tags {
            out.extend(tag.to_le_bytes());
            out.extend(t.to_le_bytes());
            out.extend(1u32.to_le_bytes());
            out.extend((value as u32).to_le_bytes())
        }
        out.resize(136, 0);
        for v in &self.samples {
            out.extend(v.to_le_bytes())
        }
        if compress {
            let packed = crate::png::zlib_compress(&out[136..]);
            out.truncate(136);
            let offset = 10 + 8 * 12 + 8;
            out[offset..offset + 4].copy_from_slice(&(packed.len() as u32).to_le_bytes());
            out.extend(packed)
        }
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_formats() {
        let p = Plane {
            width: 2,
            height: 2,
            samples: vec![-1.25, 3., 0., 123456.],
        };
        for (d, decode) in [
            (
                p.encode_tiff().unwrap(),
                tiff as fn(&[u8], usize) -> Result<Plane, String>,
            ),
            (p.encode_npy().unwrap(), npy),
            (p.encode_tiff_deflate().unwrap(), tiff),
            (p.encode_pfm().unwrap(), super::super::pfm),
        ] {
            assert_eq!(decode(&d, 4).unwrap(), p);
            assert!(decode(&d, 3).is_err());
            for i in 0..d.len() {
                assert!(decode(&d[..i], 4).is_err())
            }
        }
    }
    #[test]
    fn big_endian_signed() {
        let h = b"{'shape': (1, 2), 'descr': '>i2', 'fortran_order': False, }\n";
        let mut d = b"\x93NUMPY\x01\0".to_vec();
        d.extend((h.len() as u16).to_le_bytes());
        d.extend(h);
        d.extend([255, 254, 0, 33]);
        assert_eq!(npy(&d, 2).unwrap().samples, [-2., 33.]);
        let pos = d.windows(3).position(|x| x == b">i2").unwrap();
        d[pos + 1] = b'O';
        assert!(npy(&d, 2).is_err());
    }
}
