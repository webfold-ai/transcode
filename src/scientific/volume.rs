//! Scalar planes in storage order. No coordinate transforms or external files.
use super::{planes::plane, size, Plane};
use crate::png::{crc32, inflate_exact};
use std::borrow::Cow;

const HEADER: usize = 65536;
fn gzip(d: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if d.len() < 18 || !d.starts_with(&[31, 139, 8]) || d[3] & 0xe0 != 0 {
        return Err("gzip header".into());
    }
    let (body, end) = d.split_at(d.len() - 8);
    let n = u32::from_le_bytes(end[4..].try_into().unwrap()) as usize;
    if n > limit {
        return Err("gzip output limit".into());
    }
    let mut pos = 10;
    if d[3] & 4 != 0 {
        pos += 2 + u16::from_le_bytes([d[10], d[11]]) as usize;
    }
    for flag in [8, 16] {
        if d[3] & flag != 0 {
            pos += body
                .get(pos..)
                .ok_or("gzip metadata")?
                .iter()
                .take(HEADER)
                .position(|&v| v == 0)
                .ok_or("gzip text")?
                + 1;
        }
    }
    if d[3] & 2 != 0 {
        let h = body.get(pos..pos + 2).ok_or("gzip header checksum")?;
        if crc32(&body[..pos]) as u16 != u16::from_le_bytes([h[0], h[1]]) {
            return Err("gzip header checksum".into());
        }
        pos += 2;
    }
    let data = inflate_exact(body.get(pos..).ok_or("gzip payload")?, n, true)?;
    if data.len() != n || crc32(&data).to_le_bytes() != end[..4] {
        return Err("gzip checksum or size".into());
    }
    Ok(data)
}
struct Volume {
    w: usize,
    h: usize,
    count: usize,
    slice: usize,
}
impl Volume {
    fn new(dims: &[usize], slice: usize, limit: usize) -> Result<Self, String> {
        if !(2..=4).contains(&dims.len()) {
            return Err("unsupported dimension".into());
        }
        let count = dims.iter().try_fold(1, |n, &d| size(n, d, limit))?;
        let (w, h) = (dims[0], dims[1]);
        if slice >= count / (w * h) {
            return Err("slice outside volume".into());
        }
        Ok(Self { w, h, count, slice })
    }
    fn read(&self, raw: &[u8], kind: u8, b: usize, le: bool) -> Result<Plane, String> {
        if raw.len() != self.count * b {
            return Err("volume payload size".into());
        }
        let len = self.w * self.h * b;
        let start = self.slice * len;
        plane(
            &raw[start..start + len],
            self.w,
            self.h,
            kind,
            b,
            le,
            self.count,
        )
    }
}

/// NIfTI-1 single-file .nii or single-member .nii.gz. Zero-based plane z + depth*t.
/// Limit counts all samples. Coordinates are voxel indices.
pub fn nifti_slice(input: &[u8], slice: usize, limit: usize) -> Result<Plane, String> {
    let d = if input.starts_with(&[31, 139]) {
        Cow::Owned(gzip(input, HEADER + 8 * limit.min(25_000_000))?)
    } else {
        Cow::Borrowed(input)
    };
    if d.len() < 352 || &d[344..348] != b"n+1\0" {
        return Err("NIfTI-1 single-file header".into());
    }
    let le = match u32::from_le_bytes(d[..4].try_into().unwrap()) {
        348 => true,
        v if v.swap_bytes() == 348 => false,
        _ => return Err("NIfTI header size".into()),
    };
    let short = |i: usize| {
        let a = [d[i], d[i + 1]];
        if le {
            i16::from_le_bytes(a)
        } else {
            i16::from_be_bytes(a)
        }
    };
    let float = |i: usize| {
        let a = d[i..i + 4].try_into().unwrap();
        if le {
            f32::from_le_bytes(a)
        } else {
            f32::from_be_bytes(a)
        }
    };
    let rank = short(40);
    if !(2..=4).contains(&rank) {
        return Err("NIfTI dimensions".into());
    }
    let dims = (0..rank as usize)
        .map(|i| short(42 + 2 * i).max(0) as usize)
        .collect::<Vec<_>>();
    let v = Volume::new(&dims, slice, limit)?;
    let (kind, b) = match short(70) {
        2 => (b'u', 1),
        4 => (b'i', 2),
        8 => (b'i', 4),
        16 => (b'f', 4),
        64 => (b'f', 8),
        256 => (b'i', 1),
        512 => (b'u', 2),
        768 => (b'u', 4),
        1024 => (b'i', 8),
        1280 => (b'u', 8),
        _ => return Err("NIfTI scalar type".into()),
    };
    let off = float(108);
    if short(72) != 8 * b || !(352.0..=HEADER as f32).contains(&off) || off.fract() != 0. {
        return Err("NIfTI bitpix or vox_offset".into());
    }
    let mut out = v.read(
        d.get(off as usize..).ok_or("NIfTI vox_offset")?,
        kind,
        b as usize,
        le,
    )?;
    let slope = float(112) as f64;
    if slope != 0. {
        let intercept = float(116) as f64;
        if !slope.is_finite() || !intercept.is_finite() {
            return Err("NIfTI scaling".into());
        }
        if slope != 1. || intercept != 0. {
            for x in &mut out.samples {
                *x = *x * slope + intercept;
            }
        }
    }
    Ok(out)
}

/// Inline NRRD, first axis fastest. Flatten trailing axes for the zero-based
/// slice. Limits cover the entire volume, including unselected slices.
pub fn nrrd_slice(d: &[u8], slice: usize, limit: usize) -> Result<Plane, String> {
    let mut lines = d[..d.len().min(HEADER)].split_inclusive(|&v| v == b'\n');
    let magic = lines.next().ok_or("NRRD header")?;
    if !magic.starts_with(b"NRRD000")
        || !matches!(
            &magic[7..],
            [b'1'..=b'5', b'\n'] | [b'1'..=b'5', b'\r', b'\n']
        )
    {
        return Err("NRRD magic".into());
    }
    let mut offset = magic.len();
    let mut fields = std::collections::BTreeMap::new();
    loop {
        let line = lines.next().ok_or("missing NRRD terminator")?;
        offset += line.len();
        if line == b"\n" || line == b"\r\n" {
            break;
        }
        if line.starts_with(b"#") {
            continue;
        }
        let line = std::str::from_utf8(line).map_err(|_| "NRRD header encoding")?;
        let (key, value) = line.split_once(':').ok_or("NRRD field")?;
        if value.starts_with('=') {
            continue;
        }
        let key = key.trim().to_ascii_lowercase();
        match key.as_str() {
            "data file" | "datafile" | "block size" | "blocksize" => {
                return Err("unsupported NRRD storage".into())
            }
            "byte skip" | "byteskip" | "line skip" | "lineskip" if value.trim() != "0" => {
                return Err("NRRD skip".into())
            }
            _ => (),
        }
        if fields
            .insert(key, value.trim().to_ascii_lowercase())
            .is_some()
        {
            return Err("duplicate NRRD field".into());
        }
    }
    let get = |key: &str| {
        fields
            .get(key)
            .map(String::as_str)
            .ok_or("missing NRRD field")
    };
    let dims = get("sizes")?
        .split_whitespace()
        .map(str::parse::<usize>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "NRRD sizes")?;
    if get("dimension")?.parse::<usize>().ok() != Some(dims.len()) {
        return Err("NRRD rank".into());
    }
    let v = Volume::new(&dims, slice, limit)?;
    let (kind, b) = match get("type")? {
        "signed char" | "int8" | "int8_t" => (b'i', 1),
        "uchar" | "unsigned char" | "uint8" | "uint8_t" => (b'u', 1),
        "short" | "short int" | "signed short" | "signed short int" | "int16" | "int16_t" => {
            (b'i', 2)
        }
        "ushort" | "unsigned short" | "unsigned short int" | "uint16" | "uint16_t" => (b'u', 2),
        "int" | "signed int" | "int32" | "int32_t" => (b'i', 4),
        "uint" | "unsigned int" | "uint32" | "uint32_t" => (b'u', 4),
        "longlong"
        | "long long"
        | "long long int"
        | "signed long long"
        | "signed long long int"
        | "int64"
        | "int64_t" => (b'i', 8),
        "ulonglong" | "unsigned long long" | "unsigned long long int" | "uint64" | "uint64_t" => {
            (b'u', 8)
        }
        "float" => (b'f', 4),
        "double" => (b'f', 8),
        _ => return Err("NRRD scalar type".into()),
    };
    let le = match get("endian") {
        Ok("little") => true,
        Ok("big") => false,
        Err(_) if b == 1 => true,
        _ => return Err("NRRD byte order".into()),
    };
    let raw = &d[offset..];
    match get("encoding")? {
        "raw" => v.read(raw, kind, b, le),
        "gzip" | "gz" => v.read(&gzip(raw, v.count * b)?, kind, b, le),
        _ => Err("unsupported NRRD encoding".into()),
    }
}
