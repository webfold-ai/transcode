//! Scalar planes in storage order. Spatial metadata is separate from storage order. No external files.
use super::{planes::plane, size, Plane};
use crate::png::{crc32, inflate_exact};
use std::borrow::Cow;

const HEADER: usize = 65536;
pub(super) fn gzip(d: &[u8], limit: usize) -> Result<Vec<u8>, String> {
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

/// Maps zero-based voxel centre coordinates to the named world space.
#[derive(Clone, Debug, PartialEq)]
pub struct Affine {
    pub code: i32,
    pub rows: [[f64; 4]; 3],
}
impl Affine {
    pub fn point(&self, x: f64, y: f64, z: f64) -> [f64; 3] {
        self.rows.map(|[a, b, c, d]| a * x + b * y + c * z + d)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    Nifti {
        version: u8,
        spacing: [f64; 4],
        units: u8,
        qform: Option<Affine>,
        sform: Option<Affine>,
        time_offset: f64,
    },
    // Preserve all NRRD fields including direction vectors, units, nonspatial axes,
    // reference frames and axis kinds. Values retain case and original units.
    Nrrd(std::collections::BTreeMap<String, String>),
}
/// Borrows uncompressed data. Compressed volumes inflate once per reader.
/// No external file resolution. The limit applies to the entire scalar dataset.
pub struct VolumeReader<'a> {
    data: Cow<'a, [u8]>,
    offset: usize,
    dims: Vec<usize>,
    kind: u8,
    b: usize,
    le: bool,
    slope: f64,
    intercept: f64,
    geometry: Geometry,
}
impl VolumeReader<'_> {
    pub fn geometry(&self) -> &Geometry {
        &self.geometry
    }
    pub fn dimensions(&self) -> &[usize] {
        &self.dims
    }
    pub fn slice(&self, index: usize) -> Result<Plane, String> {
        let v = Volume::new(&self.dims, index, 25_000_000)?;
        let mut out = v.read(&self.data[self.offset..], self.kind, self.b, self.le)?;
        if self.slope != 1. || self.intercept != 0. {
            for x in &mut out.samples {
                *x = *x * self.slope + self.intercept;
            }
        }
        Ok(out)
    }
}
pub fn nifti_slice(input: &[u8], slice: usize, limit: usize) -> Result<Plane, String> {
    nifti(input, limit)?.slice(slice)
}
/// NIfTI-1 / NIfTI-2 single-file, raw or single-member gzip. Both transforms
/// are retained. A missing transform never gets replaced with an assumed identity.
pub fn nifti(input: &[u8], limit: usize) -> Result<VolumeReader<'_>, String> {
    let d = if input.starts_with(&[31, 139]) {
        Cow::Owned(gzip(input, HEADER + 8 * limit.min(25_000_000))?)
    } else {
        Cow::Borrowed(input)
    };
    let header = u32::from_le_bytes(d.get(..4).ok_or("short NIfTI")?.try_into().unwrap());
    let le = matches!(header, 348 | 540);
    let v2 = match if le { header } else { header.swap_bytes() } {
        348 if d.len() >= 352 && &d[344..348] == b"n+1\0" => false,
        540 if d.len() >= 544 && &d[4..12] == b"n+2\0\r\n\x1a\n" => true,
        _ => return Err("NIfTI single-file header".into()),
    };
    let short = |i: usize| {
        let a = [d[i], d[i + 1]];
        if le {
            i16::from_le_bytes(a)
        } else {
            i16::from_be_bytes(a)
        }
    };
    let int = |i: usize| {
        let a = d[i..i + 4].try_into().unwrap();
        if le {
            i32::from_le_bytes(a)
        } else {
            i32::from_be_bytes(a)
        }
    };
    let long = |i: usize| {
        let a = d[i..i + 8].try_into().unwrap();
        if le {
            i64::from_le_bytes(a)
        } else {
            i64::from_be_bytes(a)
        }
    };
    let number = |i: usize, j: usize, k: usize| {
        if v2 {
            f64::from_bits(long(j + 8 * k) as u64)
        } else {
            f32::from_bits(int(i + 4 * k) as u32) as f64
        }
    };
    let dim = |k: usize| {
        if v2 {
            long(16 + k * 8)
        } else {
            short(40 + k * 2) as i64
        }
    };
    let rank = dim(0);
    if !(2..=4).contains(&rank) {
        return Err("NIfTI dimensions".into());
    }
    let dims = (1..=rank as usize)
        .map(|i| usize::try_from(dim(i)).map_err(|_| "NIfTI dimension overflow"))
        .collect::<Result<Vec<_>, _>>()?;
    let v = Volume::new(&dims, 0, limit)?;
    let dtype = if v2 { 12 } else { 70 };
    let (kind, b) = match short(dtype) {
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
    let off = if v2 {
        long(168) as f64
    } else {
        number(108, 0, 0)
    };
    let start = if v2 { 544. } else { 352. };
    if short(dtype + 2) != 8 * b as i16
        || !(start..=HEADER as f64).contains(&off)
        || off.fract() != 0.
        || d.len() != off as usize + v.count * b
    {
        return Err("NIfTI payload or bitpix".into());
    }
    let slope = number(112, 176, 0);
    let (slope, intercept) = if slope == 0. {
        (1., 0.)
    } else {
        (slope, number(116, 184, 0))
    };
    let spacing: [f64; 4] = std::array::from_fn(|i| number(76, 104, i + 1));
    let time_offset = number(136, 216, 0);
    if !slope.is_finite()
        || !intercept.is_finite()
        || !time_offset.is_finite()
        || spacing.iter().any(|x| !x.is_finite())
    {
        return Err("nonfinite NIfTI metadata".into());
    }
    let units = if v2 {
        u8::try_from(int(500)).map_err(|_| "NIfTI units")?
    } else {
        d[123]
    };
    let code = |k: usize| {
        if v2 {
            int(344 + 4 * k)
        } else {
            short(252 + 2 * k) as i32
        }
    };
    let affine = |code: i32, rows: [[f64; 4]; 3]| -> Result<Option<Affine>, String> {
        if code == 0 {
            return Ok(None);
        }
        if code < 0 || rows.iter().flatten().any(|v| !v.is_finite()) {
            return Err("invalid NIfTI transform".into());
        }
        Ok(Some(Affine { code, rows }))
    };
    let sform = affine(
        code(1),
        std::array::from_fn(|i| std::array::from_fn(|j| number(280, 400, 4 * i + j))),
    )?;
    let qform = if code(0) == 0 {
        None
    } else {
        let q = |k| number(256, 352, k);
        let (mut x, mut y, mut z) = (q(0), q(1), q(2));
        let norm = x * x + y * y + z * z;
        let sign = number(76, 104, 0);
        if !(0.0..=1.000001).contains(&norm)
            || !matches!(sign, -1. | 0. | 1.)
            || spacing[..3].iter().any(|&v| v <= 0.)
        {
            return Err("NIfTI quaternion or spacing".into());
        }
        let a = if 1. - norm < 1e-7 {
            let r = norm.sqrt();
            x /= r;
            y /= r;
            z /= r;
            0.
        } else {
            (1. - norm).sqrt()
        };
        let [sx, sy, sz, _] = spacing;
        let sz = if sign < 0. { -sz } else { sz };
        affine(
            code(0),
            [
                [
                    (1. - 2. * (y * y + z * z)) * sx,
                    2. * (x * y - a * z) * sy,
                    2. * (x * z + a * y) * sz,
                    q(3),
                ],
                [
                    2. * (x * y + a * z) * sx,
                    (1. - 2. * (x * x + z * z)) * sy,
                    2. * (y * z - a * x) * sz,
                    q(4),
                ],
                [
                    2. * (x * z - a * y) * sx,
                    2. * (y * z + a * x) * sy,
                    (1. - 2. * (x * x + y * y)) * sz,
                    q(5),
                ],
            ],
        )?
    };
    let geometry = Geometry::Nifti {
        version: if v2 { 2 } else { 1 },
        spacing,
        units,
        qform,
        sform,
        time_offset,
    };
    Ok(VolumeReader {
        data: d,
        offset: off as usize,
        dims,
        kind,
        b,
        le,
        slope,
        intercept,
        geometry,
    })
}

/// Inline NRRD, first axis fastest. Flatten trailing axes for the zero-based
/// slice. Limits cover the entire volume, including unselected slices.
pub fn nrrd_slice(d: &[u8], slice: usize, limit: usize) -> Result<Plane, String> {
    nrrd(d, limit)?.slice(slice)
}
pub fn nrrd(d: &[u8], limit: usize) -> Result<VolumeReader<'_>, String> {
    let mut original = std::collections::BTreeMap::new();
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
        original.insert(key.clone(), value.trim().to_owned());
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
    let v = Volume::new(&dims, 0, limit)?;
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

    let data = match get("encoding")? {
        "raw" => Cow::Borrowed(raw),
        "gzip" | "gz" => Cow::Owned(gzip(raw, v.count * b)?),
        _ => return Err("unsupported NRRD encoding".into()),
    };
    if data.len() != v.count * b {
        return Err("NRRD payload size".into());
    }
    Ok(VolumeReader {
        data,
        offset: 0,
        dims,
        kind,
        b,
        le,
        slope: 1.,
        intercept: 0.,
        geometry: Geometry::Nrrd(original),
    })
}

/// NRRD world coordinates in the file's declared space and units.
/// A None direction represents a non-spatial axis, e.g. a sequence index.
#[derive(Clone, Debug, PartialEq)]
pub struct NrrdSpace {
    pub origin: [f64; 3],
    pub directions: Vec<Option<[f64; 3]>>,
}
impl NrrdSpace {
    /// Integer indices denote sample centres. Fractional coordinates are allowed.
    pub fn point(&self, indices: &[f64]) -> Result<[f64; 3], String> {
        if indices.len() != self.directions.len() || indices.iter().any(|x| !x.is_finite()) {
            return Err("invalid NRRD coordinates".into());
        }
        let mut out = self.origin;
        for (v, &x) in self.directions.iter().zip(indices) {
            if let Some(d) = v {
                for i in 0..3 {
                    out[i] += x * d[i]
                }
            }
        }
        if out.iter().all(|x| x.is_finite()) {
            Ok(out)
        } else {
            Err("NRRD coordinate overflow".into())
        }
    }
}
impl VolumeReader<'_> {
    /// Require explicit three-dimensional origin and axis directions. No guessed orientation.
    pub fn nrrd_space(&self) -> Result<NrrdSpace, String> {
        let Geometry::Nrrd(fields) = &self.geometry else {
            return Err("expected NRRD".into());
        };
        if fields.get("space dimension").is_some_and(|s| s != "3") {
            return Err("expected 3D NRRD space".into());
        }
        fn vector(s: &str) -> Result<([f64; 3], &str), String> {
            let (body, rest) = s
                .strip_prefix('(')
                .and_then(|v| v.split_once(')'))
                .ok_or("NRRD vector syntax")?;
            let mut parts = body.split(',');
            let mut v = [0.; 3];
            for x in &mut v {
                *x = parts
                    .next()
                    .and_then(|s| s.trim().parse::<f64>().ok())
                    .filter(|x| x.is_finite())
                    .ok_or("invalid NRRD value")?;
            }
            if parts.next().is_some() || rest.starts_with(|c: char| !c.is_whitespace()) {
                return Err("bad NRRD vector".into());
            }
            Ok((v, rest.trim_start()))
        }
        let (origin, extra) = vector(fields.get("space origin").ok_or("missing NRRD origin")?)?;
        if !extra.is_empty() {
            return Err("extra NRRD origin".into());
        }
        let mut s = fields
            .get("space directions")
            .ok_or("missing NRRD directions")?
            .as_str();
        let mut directions = Vec::with_capacity(self.dims.len());
        for _ in &self.dims {
            if s.split_whitespace()
                .next()
                .is_some_and(|v| v.eq_ignore_ascii_case("none"))
            {
                directions.push(None);
                s = s[4..].trim_start()
            } else {
                let (v, rest) = vector(s)?;
                directions.push(Some(v));
                s = rest
            }
        }
        if !s.is_empty() {
            return Err("extra NRRD directions".into());
        }
        Ok(NrrdSpace { origin, directions })
    }
}
