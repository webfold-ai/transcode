//! Single-plane sample I/O. Do not promote these formats to web upload types.
use super::{size, Plane};
fn plane(
    raw: &[u8],
    width: usize,
    height: usize,
    kind: u8,
    b: usize,
    le: bool,
    limit: usize,
) -> Result<Plane, String> {
    let n = size(width, height, limit)?;
    if !matches!((kind, b), (b'u' | b'i', 1 | 2 | 4 | 8) | (b'f', 4 | 8)) || raw.len() != n * b {
        return Err("invalid scalar plane length or type".into());
    }
    let samples = raw
        .chunks_exact(b)
        .map(|v| {
            let mut bytes = [0u8; 8];
            bytes[..b].copy_from_slice(v);
            if !le {
                bytes[..b].reverse()
            }
            let k = u64::from_le_bytes(bytes);
            match kind {
                b'f' if b == 4 => f32::from_bits(k as u32) as f64,
                b'f' => f64::from_bits(k),
                b'i' => {
                    let shift = 64 - b * 8;
                    (((k << shift) as i64) >> shift) as f64
                }
                _ => k as f64,
            }
        })
        .collect();
    Ok(Plane {
        width,
        height,
        samples,
    })
}
/// NPY 1/2/3 numeric, C-order two-dimensional arrays. Never evaluate Python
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
    let (mut ty, mut dims, mut c) = (None, None, false);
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
            "'fortran_order'" | "\"fortran_order\"" if !c => {
                s = s.strip_prefix("False").ok_or("NPY requires row major")?;
                c = true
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
    if !c || !matches!(endian, b'<' | b'>' | b'|') || (endian == b'|' && len != b'1') {
        return Err("invalid NPY layout".into());
    }
    plane(
        &d[start + n..],
        w,
        h,
        kind,
        len.wrapping_sub(b'0') as usize,
        endian != b'>',
        limit,
    )
}
/// Classic TIFF, first directory. Uncompressed strips, top-left BlackIsZero,
/// one sample per pixel. Offsets always reference the original file.
pub fn tiff(d: &[u8], limit: usize) -> Result<Plane, String> {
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
    let base = read(4, 4)?;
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
        if n == 0 || n > 65536 || (!matches!(tag, 273 | 279) && n != 1) || matches!(tag, 322..=325)
        {
            return Err("bad TIFF field count or tiled data".into());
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
    let rows = scalar(278, h)?;
    if !matches!(bits, 8 | 16 | 32 | 64)
        || rows == 0
        || scalar(262, 0)? != 1
        || [259, 274, 277, 284, 317]
            .iter()
            .any(|&t| scalar(t, 1) != Ok(1))
    {
        return Err("unsupported TIFF layout".into());
    }
    let kind = match scalar(339, 1)? {
        1 => b'u',
        2 => b'i',
        3 => b'f',
        _ => return Err("TIFF sample type".into()),
    };
    let strips = h.div_ceil(rows);
    let field = |tag, i| -> Result<usize, String> {
        let &(p, b, n) = tags.get(&tag).ok_or("missing strip field")?;
        if n != strips {
            return Err("strip count mismatch".into());
        }
        read(p + b * i, b)
    };
    let mut bytes = Vec::new();
    if count * (bits / 8) > d.len() {
        return Err("impossible TIFF size".into());
    }
    for i in 0..strips {
        let p = field(273, i)?;
        let n = field(279, i)?;
        if n != w * rows.min(h - i * rows) * (bits / 8) || p > d.len() || n > d.len() - p {
            return Err("strip outside data".into());
        }
        bytes.extend_from_slice(&d[p..p + n])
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
        self.check()?;
        let mut out = b"II*\0\x08\0\0\0".to_vec();
        let tags = [
            (256u16, 4u16, self.width),
            (257, 4, self.height),
            (258, 3, 64),
            (259, 3, 1),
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
