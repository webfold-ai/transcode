//! Bounded Part 10 monochrome images. No remote references or clinical interpretation.
use super::{array::check, size, Plane};
type R<T> = Result<T, String>;
fn u16le(d: &[u8]) -> R<u16> {
    Ok(u16::from_le_bytes(
        d.get(..2).ok_or("short US")?.try_into().unwrap(),
    ))
}
fn text(d: &[u8]) -> R<&str> {
    Ok(std::str::from_utf8(d)
        .map_err(|_| "invalid DICOM text")?
        .trim_end_matches(['\0', ' '])
        .trim_start())
}
/// Return one zero-based frame with signed stored bits and linear modality scaling.
/// MONOCHROME1 values remain in sample order. No display window is applied.
pub fn dicom_frame(data: &[u8], index: usize, limit: usize) -> R<Plane> {
    if data.get(128..132) != Some(b"DICM") {
        return Err("DICOM Part 10 header".into());
    }
    let mut d = &data[132..];
    let mut meta_end = None;
    let mut deflated = false;
    let inflated = std::cell::OnceCell::new();
    let mut codec = None;
    let mut syntax = None;
    let mut values = std::collections::BTreeMap::new();
    let mut last = 0;
    for _ in 0..16384 {
        if deflated {
            let end = meta_end.ok_or("missing file meta length")?;
            check(d.len() >= end)?;
            if d.len() == end {
                let bytes = inflate(d, limit.min(25_000_000) * 4 + 1_048_576)?;
                inflated.set(bytes).map_err(|_| "nested dataset")?;
                d = inflated.get().unwrap();
                deflated = false;
            }
        }
        let h = d.get(..8).ok_or("short DICOM element")?;
        let group = u16le(h)?;
        let tag = ((group as u32) << 16) | u16le(&h[2..])? as u32;
        if group < 2 || tag <= last {
            return Err("unordered DICOM element".into());
        }
        last = tag;
        let explicit = group == 2 || syntax.ok_or("missing transfer syntax")?;
        let (off, len) = if explicit
            && !matches!(
                &h[4..6],
                b"OB"
                    | b"OD"
                    | b"OF"
                    | b"OL"
                    | b"OV"
                    | b"OW"
                    | b"SQ"
                    | b"SV"
                    | b"UC"
                    | b"UN"
                    | b"UR"
                    | b"UT"
                    | b"UV"
            ) {
            (8, u16le(&h[6..])? as usize)
        } else {
            let off = if explicit { 12 } else { 8 };
            (
                off,
                u32::from_le_bytes(
                    d.get(off - 4..off)
                        .ok_or("DICOM length")?
                        .try_into()
                        .unwrap(),
                ) as usize,
            )
        };
        let encapsulated = tag == 0x7fe00010 && codec.is_some();
        if encapsulated {
            check(len == u32::MAX as usize && &h[4..6] == b"OB")?;
        } else if len % 2 != 0 {
            return Err("unsupported undefined or odd length".into());
        }
        let (v, rest) = d[off..]
            .split_at_checked(if encapsulated { d.len() - off } else { len })
            .ok_or("short DICOM field")?;
        d = rest;
        match tag {
            0x00020000 => {
                check(len == 4)?;
                meta_end = Some(d.len().checked_sub(word(v, 0)?).ok_or("meta length")?)
            }
            0x00020010 => {
                syntax = Some(match text(v)? {
                    "1.2.840.10008.1.2.1" => true,
                    "1.2.840.10008.1.2.1.99" => {
                        deflated = true;
                        true
                    }
                    "1.2.840.10008.1.2.5" => {
                        codec = Some(Codec::Rle);
                        true
                    }
                    "1.2.840.10008.1.2.8.1" => {
                        codec = Some(Codec::Deflate);
                        true
                    }
                    uid @ ("1.2.840.10008.1.2.4.80" | "1.2.840.10008.1.2.4.81") => {
                        codec = Some(Codec::Ls(uid.ends_with("81")));
                        true
                    }
                    "1.2.840.10008.1.2.4.90" => {
                        codec = Some(Codec::J2k);
                        true
                    }
                    "1.2.840.10008.1.2.4.50" => {
                        codec = Some(Codec::Jpeg);
                        true
                    }
                    "1.2.840.10008.1.2" => false,
                    _ => return Err("unsupported DICOM syntax".into()),
                })
            }
            0x00280002
            | 0x00280004
            | 0x00280008
            | 0x00280010
            | 0x00280011
            | 0x00280100..=0x00280103
            | 0x00281052
            | 0x00281053 => {
                if len > 64 {
                    return Err("DICOM field size".into());
                }
                values.insert(tag, v);
            }
            0x00283000 | 0x52009229 | 0x52009230 => {
                return Err("unsupported modality or frame transforms".into())
            }
            0x7fe00010 => {
                if explicit && !matches!(&h[4..6], b"OB" | b"OW") {
                    return Err("DICOM pixel VR".into());
                }
                let field = |k| values.get(&k).copied().ok_or("missing DICOM attribute");
                let us = |k| -> R<usize> {
                    let x = field(k)?;
                    if x.len() != 2 {
                        return Err("invalid DICOM US".into());
                    }
                    Ok(u16le(x)? as usize)
                };
                let w = us(0x00280011)?;
                let height = us(0x00280010)?;
                let n = size(w, height, limit)?;
                let frames = field(0x00280008).map_or(Ok(1), |x| {
                    text(x)?
                        .parse::<usize>()
                        .map_err(|_| "bad frames".to_string())
                })?;
                let bits = us(0x00280100)?;
                let used = us(0x00280101)?;
                let signed = us(0x00280103)?;
                if index >= frames
                    || frames > limit.min(25_000_000) / n
                    || us(0x00280002)? != 1
                    || !matches!(text(field(0x00280004)?)?, "MONOCHROME1" | "MONOCHROME2")
                    || !matches!(bits, 8 | 16 | 32)
                    || used == 0
                    || used > bits
                    || us(0x00280102)? + 1 != used
                    || signed > 1
                {
                    return Err("DICOM layout or budget".into());
                }
                let (slope, intercept) = match (field(0x00281053), field(0x00281052)) {
                    (Err(_), Err(_)) => (1., 0.),
                    (Ok(a), Ok(b)) => (
                        text(a)?.parse::<f64>().map_err(|_| "slope")?,
                        text(b)?.parse::<f64>().map_err(|_| "intercept")?,
                    ),
                    _ => return Err("incomplete modality scaling".into()),
                };
                let bytes = bits / 8;
                let stride = n * bytes;
                let count = stride * frames;
                if (!encapsulated && len != count + count % 2)
                    || slope == 0.
                    || !slope.is_finite()
                    || !intercept.is_finite()
                {
                    return Err("invalid DICOM data".into());
                }
                let decoded;
                let raw = if let Some(c) = codec {
                    let compressed = fragments(v, frames, index, 2 * stride + 65536, c)?;
                    decoded = match c {
                        Codec::Rle => rle(&compressed, n, bytes)?,
                        Codec::Deflate => inflate(&compressed, stride)?,
                        Codec::Ls(near) => {
                            check(bits == used.div_ceil(8) * 8 && (!near || signed == 0))?;
                            super::jpegls::decode(&compressed, w, height, used, near)?
                        }
                        Codec::J2k => {
                            check(bits == used.div_ceil(8) * 8)?;
                            super::j2k::decode(&compressed, w, height, used, signed == 1)?
                        }
                        Codec::Jpeg => {
                            check(bits == 8 && used == 8 && signed == 0)?;
                            jpeg(&compressed, w, height)?
                        }
                    };
                    check(decoded.len() == stride)?;
                    &decoded[..]
                } else {
                    &v[index * stride..(index + 1) * stride]
                };
                let mut samples = Vec::with_capacity(n);
                for chunk in raw.chunks_exact(bytes) {
                    let mut x = [0; 4];
                    x[..bytes].copy_from_slice(chunk);
                    let raw = u32::from_le_bytes(x) << (32 - used);
                    let val = if signed == 1 {
                        ((raw as i32) >> (32 - used)) as f64
                    } else {
                        (raw >> (32 - used)) as f64
                    };
                    let val = val * slope + intercept;
                    if !val.is_finite() {
                        return Err("DICOM scaling overflow".into());
                    }
                    samples.push(val)
                }
                return Ok(Plane {
                    width: w,
                    height,
                    samples,
                });
            }
            _ => {}
        }
    }
    Err("DICOM element budget".into())
}

#[derive(Clone, Copy)]
enum Codec {
    J2k,
    Ls(bool),
    Rle,
    Deflate,
    Jpeg,
}
fn word(d: &[u8], p: usize) -> R<usize> {
    Ok(u32::from_le_bytes(
        d.get(p..p + 4)
            .ok_or("short DICOM word")?
            .try_into()
            .unwrap(),
    ) as usize)
}
fn inflate(d: &[u8], limit: usize) -> R<Vec<u8>> {
    crate::png::inflate_exact(d, limit, true).or_else(|err| {
        let buf = d.strip_suffix(&[0]).ok_or(err)?;
        crate::png::inflate_exact(buf, limit, true)
    })
}
// Offsets count the item headers too. Validate the entire table, copying only the selected frame.
fn fragments(d: &[u8], frames: usize, index: usize, cap: usize, codec: Codec) -> R<Vec<u8>> {
    check(word(d, 0)? == 0xe000fffe)?;
    let len = word(d, 4)?;
    check(len == 0 || len == 4 * frames)?;
    let table = d.get(8..8 + len).ok_or("offset table")?;
    let mut rest = &d[8 + len..];
    let start = rest.len();
    let mut frame = 0;
    let mut out = Vec::new();
    for i in 0..=1_000_000 {
        let item = word(rest, 0)?;
        let n = word(rest, 4)?;
        if item == 0xe0ddfffe {
            check(n == 0 && i > 0 && frame + 1 == frames && !out.is_empty())?;
            return Ok(out);
        }
        check(item == 0xe000fffe && n > 0 && n % 2 == 0 && n <= cap)?;
        let offset = start - rest.len();
        if table.is_empty() {
            if frames > 1 {
                frame = i;
            }
        } else if i == 0 {
            check(word(table, 0)? == 0)?
        } else if frame + 1 < frames {
            let next = word(table, 4 * (frame + 1))?;
            check(next >= offset)?;
            if next == offset {
                frame += 1
            }
        }
        check(
            frame < frames
                && (matches!(codec, Codec::Jpeg | Codec::Ls(_) | Codec::J2k) || frame == i),
        )?;
        let (buf, tail) = rest[8..].split_at_checked(n).ok_or("short fragment")?;
        if frame == index {
            check(n <= cap - out.len())?;
            out.extend_from_slice(buf)
        }
        rest = tail;
    }
    Err("fragment budget".into())
}
fn rle(d: &[u8], samples: usize, bytes: usize) -> R<Vec<u8>> {
    check(
        word(d, 0)? == bytes
            && word(d, 4)? == 64
            && d.get(4 + 4 * bytes..64)
                .is_some_and(|v| v.iter().all(|&x| x == 0)),
    )?;
    let mut out = vec![0; samples * bytes];
    for plane in 0..bytes {
        let start = word(d, 4 + plane * 4)?;
        let end = if plane + 1 == bytes {
            d.len()
        } else {
            word(d, 8 + plane * 4)?
        };
        check(start % 2 == 0)?;
        let encoded = d.get(start..end).ok_or("RLE segment")?;
        let raw = super::strips::decode(32773, encoded, samples).or_else(|err| {
            super::strips::decode(32773, encoded.strip_suffix(&[0]).ok_or(err)?, samples)
        })?;
        for (pixel, b) in out.chunks_exact_mut(bytes).zip(raw) {
            pixel[bytes - 1 - plane] = b
        }
    }
    Ok(out)
}
fn jpeg(d: &[u8], w: usize, h: usize) -> R<Vec<u8>> {
    let d = d.strip_suffix(&[0]).unwrap_or(d);
    check(d.ends_with(&[255, 217]))?;
    let mut p = d.strip_prefix(&[255, 216]).ok_or("JPEG start")?;
    loop {
        check(p.first() == Some(&255))?;
        let m = *p.get(1).ok_or("JPEG marker")?;
        if m == 255 {
            p = &p[1..];
            continue;
        }
        let size =
            u16::from_be_bytes(p.get(2..4).ok_or("JPEG length")?.try_into().unwrap()) as usize;
        check(size >= 2)?;
        if m == 192 {
            check(size == 11 && p.get(4) == Some(&8) && p.get(9) == Some(&1))?;
            break;
        }
        check(matches!(m, 196 | 219 | 221 | 224..=239 | 254))?;
        p = p.get(size + 2..).ok_or("JPEG marker length")?;
    }
    let img = crate::jpeg::decode_limited(d, (w * h) as u64)?;
    check(img.width as usize == w && img.height as usize == h)?;
    Ok(img.pixels.chunks_exact(4).map(|p| p[0]).collect())
}
