//! Bounded native Part 10 monochrome images. No remote references or clinical interpretation.
use super::{size, Plane};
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
    let mut syntax = None;
    let mut values = std::collections::BTreeMap::new();
    let mut last = 0;
    for _ in 0..16384 {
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
        if len % 2 != 0 {
            return Err("unsupported undefined or odd length".into());
        }
        let (v, rest) = d[off..].split_at_checked(len).ok_or("short DICOM field")?;
        d = rest;
        match tag {
            0x00020010 => {
                syntax = Some(match text(v)? {
                    "1.2.840.10008.1.2.1" => true,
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
                if len != count + count % 2
                    || slope == 0.
                    || !slope.is_finite()
                    || !intercept.is_finite()
                {
                    return Err("invalid DICOM data".into());
                }
                let mut samples = Vec::with_capacity(n);
                for chunk in v[index * stride..(index + 1) * stride].chunks_exact(bytes) {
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
