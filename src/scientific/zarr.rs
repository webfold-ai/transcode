//! Zarr v2/v3 stored chunks and OME-NGFF 0.4/0.5 metadata. Storage stays caller-owned.
use super::{array::*, Plane};
use std::collections::BTreeMap;

// Only metadata needed for scalar arrays. Reject duplicate names and escapes
// rather than giving two different interpretations to a store path.
enum Value<'a> {
    Map(BTreeMap<&'a str, Self>),
    List(Vec<Self>),
    Text(&'a str),
    Number(&'a str),
    Null,
    Bool,
}
struct Parser<'a> {
    s: &'a str,
    left: usize,
}
impl<'a> Parser<'a> {
    fn take(&mut self, c: char) -> bool {
        self.s = self.s.trim_start_matches([' ', '\t', '\n', '\r']);
        if let Some(s) = self.s.strip_prefix(c) {
            self.s = s;
            true
        } else {
            false
        }
    }
    fn text(&mut self) -> R<&'a str> {
        check(self.take('"'))?;
        let (t, rest) = self.s.split_once('"').ok_or("Zarr string")?;
        check(!t.bytes().any(|v| v < 32 || v == b'\\'))?;
        self.s = rest;
        Ok(t)
    }
    fn value(&mut self, depth: usize) -> R<Value<'a>> {
        check(depth < 20 && self.left > 0)?;
        self.left -= 1;
        if self.take('{') {
            let mut m = BTreeMap::new();
            if !self.take('}') {
                loop {
                    let key = self.text()?;
                    check(self.take(':'))?;
                    check(m.insert(key, self.value(depth + 1)?).is_none())?;
                    if self.take('}') {
                        break;
                    }
                    check(self.take(','))?
                }
            }
            Ok(Value::Map(m))
        } else if self.take('[') {
            let mut v = vec![];
            if !self.take(']') {
                loop {
                    v.push(self.value(depth + 1)?);
                    if self.take(']') {
                        break;
                    }
                    check(self.take(','))?
                }
            }
            Ok(Value::List(v))
        } else if self.s.starts_with('"') {
            Ok(Value::Text(self.text()?))
        } else {
            let len = self
                .s
                .find([',', ']', '}', ' ', '\r', '\t', '\n'])
                .unwrap_or(self.s.len());
            let (s, r) = self.s.split_at(len);
            self.s = r;
            match s {
                "true" | "false" => Ok(Value::Bool),
                "null" => Ok(Value::Null),
                _ => {
                    let unsigned = s.strip_prefix('-').unwrap_or(s);
                    check(
                        unsigned.as_bytes().first().is_some_and(u8::is_ascii_digit)
                            && !(unsigned.starts_with('0')
                                && unsigned.as_bytes().get(1).is_some_and(u8::is_ascii_digit)),
                    )?;
                    check(
                        !s.ends_with('.')
                            && !s.contains(".e")
                            && !s.contains(".E")
                            && s.parse::<f64>().is_ok_and(f64::is_finite),
                    )?;
                    Ok(Value::Number(s))
                }
            }
        }
    }
}
impl<'a> Value<'a> {
    fn parse(s: &'a str) -> R<Self> {
        check(s.len() <= 1_048_576)?;
        let mut p = Parser { s, left: 16384 };
        let v = p.value(0)?;
        check(p.s.trim().is_empty())?;
        Ok(v)
    }
    fn get(&self, key: &str) -> R<&Self> {
        if let Self::Map(m) = self {
            if let Some(v) = m.get(key) {
                return Ok(v);
            }
        }
        Err(format!("missing Zarr property {key}"))
    }
    fn list(&self) -> R<&[Self]> {
        match self {
            Self::List(v) => Ok(v),
            _ => Err("expected Zarr list".into()),
        }
    }
    fn text(&self) -> R<&'a str> {
        match self {
            Self::Text(v) => Ok(v),
            _ => Err("expected Zarr text".into()),
        }
    }
    fn number(&self) -> R<f64> {
        match self {
            Self::Number(v) => v.parse().map_err(|_| "Zarr number".into()),
            _ => Err("expected Zarr number".into()),
        }
    }
    fn dims(&self) -> R<Vec<usize>> {
        self.list()?
            .iter()
            .map(|v| match v {
                Self::Number(s) => s.parse().map_err(|_| "Zarr dimension".into()),
                _ => Err("Zarr shape".into()),
            })
            .collect()
    }
}
fn crc32c(d: &[u8]) -> u32 {
    let mut x = !0u32;
    for b in d {
        x ^= *b as u32;
        for _ in 0..8 {
            x = (x >> 1) ^ (0x82f63b78 & (x & 1).wrapping_neg())
        }
    }
    !x
}
// A shard index is an array of absolute (offset, length) pairs in C order.
// Entries may occur in a different order in the payload (e.g. Morton order).
struct Shard {
    grid: Vec<usize>,
    first: bool,
    crc: bool,
    little: bool,
}
fn checked_crc(d: &[u8]) -> R<&[u8]> {
    let n = d.len().checked_sub(4).ok_or("missing CRC32C")?;
    check(d[n..] == crc32c(&d[..n]).to_le_bytes())?;
    Ok(&d[..n])
}
impl Shard {
    fn read(&self, buf: &[u8]) -> R<Vec<std::ops::Range<usize>>> {
        let count = product(&self.grid, 65536)?;
        let len = 16 * count + 4 * usize::from(self.crc);
        let n = buf.len().checked_sub(len).ok_or("truncated shard")?;
        let (data, index) = if self.first {
            (len..buf.len(), &buf[..len])
        } else {
            (0..n, &buf[n..])
        };
        let index = if self.crc { checked_crc(index)? } else { index };
        let word = |v: &[u8]| {
            let b = v.try_into().unwrap();
            if self.little {
                u64::from_le_bytes(b)
            } else {
                u64::from_be_bytes(b)
            }
        };
        let mut spans = Vec::with_capacity(count);
        let mut allocated = vec![];
        for pair in index.chunks_exact(16) {
            let (p, l) = (word(&pair[..8]), word(&pair[8..]));
            if p == u64::MAX && l == u64::MAX {
                spans.push(0..0);
                continue;
            }
            let p = usize::try_from(p).map_err(|_| "shard offset")?;
            let l = usize::try_from(l).map_err(|_| "shard length")?;
            check(data.contains(&p) && l > 0 && l <= data.end - p)?;
            spans.push(p..p + l);
            allocated.push((p, p + l));
        }
        allocated.sort_unstable();
        check(allocated.windows(2).all(|w| w[0].1 <= w[1].0))?;
        Ok(spans)
    }
}
/// The loader receives a relative chunk key, such as 0.1.2. Only an absent
/// chunk should return Ok(None). I/O errors must be propagated.
pub fn zarr_slice(
    metadata: &str,
    index: usize,
    limit: usize,
    mut load: impl FnMut(&str) -> R<Option<Vec<u8>>>,
) -> R<Plane> {
    let m = Value::parse(metadata)?;
    let mut shard = None;
    let (ty, chunk, sep, prefix, codec, crc) = match m.get("zarr_format")?.number()? {
        2. => {
            check(m.get("order")?.text()? == "C" && matches!(m.get("filters")?, Value::Null))?;
            let sep = m.get("dimension_separator").map_or(Ok("."), Value::text)?;
            check(matches!(sep, "." | "/"))?;
            let dtype = m.get("dtype")?.text()?.as_bytes();
            check(
                dtype.len() == 3
                    && matches!(dtype[0], b'<' | b'>' | b'|')
                    && dtype[2].is_ascii_digit()
                    && (dtype[0] != b'|' || dtype[2] == b'1'),
            )?;
            let ty = Scalar {
                kind: dtype[1],
                bytes: (dtype[2] - b'0') as usize,
                le: dtype[0] != b'>',
            };
            let codec = match m.get("compressor")? {
                Value::Null => "raw",
                v => v.get("id")?.text()?,
            };
            check(matches!(codec, "raw" | "gzip" | "zlib" | "blosc" | "zstd"))?;
            (ty, m.get("chunks")?.dims()?, sep, false, codec, false)
        }
        3. => {
            check(m.get("node_type")?.text()? == "array")?;
            if let Ok(t) = m.get("storage_transformers") {
                check(t.list()?.is_empty())?
            }
            let grid = m.get("chunk_grid")?;
            check(grid.get("name")?.text()? == "regular")?;
            let chunk = grid.get("configuration")?.get("chunk_shape")?.dims()?;
            let keys = m.get("chunk_key_encoding")?;
            let prefix = match keys.get("name")?.text()? {
                "default" => true,
                "v2" => false,
                _ => return Err("chunk keys".into()),
            };
            let sep = match keys.get("configuration") {
                Ok(c) => c.get("separator")?.text()?,
                Err(_) if prefix => "/",
                _ => ".",
            };
            check(matches!(sep, "." | "/"))?;
            let name = m.get("data_type")?.text()?;
            let (kind, bits) = if let Some(x) = name.strip_prefix("uint") {
                (b'u', x)
            } else if let Some(x) = name.strip_prefix("int") {
                (b'i', x)
            } else {
                (b'f', name.strip_prefix("float").ok_or("Zarr type")?)
            };
            let bytes = match bits {
                "8" => 1,
                "16" => 2,
                "32" => 4,
                "64" => 8,
                _ => return Err("Zarr width".into()),
            };
            let mut codecs = m.get("codecs")?.list()?;
            let mut chunk = chunk;
            if let [single] = codecs {
                if single.get("name")?.text()? == "sharding_indexed" {
                    let c = single.get("configuration")?;
                    let shape = c.get("chunk_shape")?.dims()?;
                    check(shape.len() == chunk.len() && shape.len() <= 16)?;
                    let mut grid = vec![];
                    for (&outer, &inner) in chunk.iter().zip(&shape) {
                        check(inner > 0 && outer > 0 && outer % inner == 0)?;
                        grid.push(outer / inner)
                    }
                    product(&grid, 65536)?;
                    let first = match c.get("index_location")?.text()? {
                        "start" => true,
                        "end" => false,
                        _ => return Err("shard index location".into()),
                    };
                    let index = c.get("index_codecs")?.list()?;
                    check(
                        matches!(index.len(), 1 | 2) && index[0].get("name")?.text()? == "bytes",
                    )?;
                    let little = match index[0].get("configuration")?.get("endian")?.text()? {
                        "little" => true,
                        "big" => false,
                        _ => return Err("index endian".into()),
                    };
                    check(index.len() == 1 || index[1].get("name")?.text()? == "crc32c")?;
                    shard = Some(Shard {
                        grid,
                        first,
                        little,
                        crc: index.len() == 2,
                    });
                    codecs = c.get("codecs")?.list()?;
                    chunk = shape;
                }
            }
            let (first, rest) = codecs.split_first().ok_or("missing bytes codec")?;
            check(first.get("name")?.text()? == "bytes")?;
            let le = match first.get("configuration").and_then(|c| c.get("endian")) {
                Ok(v) => match v.text()? {
                    "little" => true,
                    "big" => false,
                    _ => return Err("byte order".into()),
                },
                Err(_) if bytes == 1 => true,
                _ => return Err("byte order".into()),
            };
            let mut codec = "raw";
            let mut crc = false;
            for c in rest {
                check(!crc)?;
                match c.get("name")?.text()? {
                    "crc32c" => crc = true,
                    name @ ("blosc" | "gzip" | "zstd") if codec == "raw" => codec = name,
                    _ => return Err("unsupported Zarr codec sequence".into()),
                }
            }
            (Scalar { kind, bytes, le }, chunk, sep, prefix, codec, crc)
        }
        _ => return Err("Zarr version".into()),
    };
    let a = Array::new(m.get("shape")?.dims()?, ty, index, limit)?;
    let fill = match m.get("fill_value")? {
        Value::Text("NaN") if ty.kind == b'f' => Some(f64::NAN),
        Value::Null => None,
        x => Some(x.number()?),
    };
    let mut cached = None;
    let mut fetched = 0usize;
    a.chunks(&chunk, fill.unwrap_or(0.), |key, _, bytes| {
        let mut inner = 0;
        let path = key
            .iter()
            .enumerate()
            .map(|(axis, &i)| {
                let step = shard.as_ref().map_or(1, |s| s.grid[axis]);
                inner = inner * step + i % step;
                (i / step).to_string()
            })
            .collect::<Vec<_>>()
            .join(sep);
        let path = if prefix {
            format!("c{sep}{path}")
        } else {
            path
        };
        let absent = || {
            check(fill.is_some())?;
            Ok(None)
        };
        let raw;
        let mut data = if let Some(shard) = &shard {
            if !matches!(&cached,Some((old,_)) if old==&path) {
                let entry = if let Some(buf) = load(&path)? {
                    check(buf.len() <= 64 * 1024 * 1024)?;
                    fetched += buf.len();
                    check(fetched <= 512 * 1024 * 1024)?;
                    let index = shard.read(&buf)?;
                    Some((buf, index))
                } else {
                    None
                };
                cached = Some((path, entry))
            }
            let Some((buf, index)) = &cached.as_ref().unwrap().1 else {
                return absent();
            };
            let range = index[inner].clone();
            if range.is_empty() {
                return absent();
            }
            &buf[range]
        } else {
            let Some(v) = load(&path)? else {
                return absent();
            };
            raw = v;
            &raw[..]
        };
        check(data.len() <= 2 * bytes + 65536)?;
        if crc {
            data = checked_crc(data)?
        }
        Ok(Some(match codec {
            "blosc" => super::blosc::decode(data, bytes)?,
            "gzip" => super::volume::gzip(data, bytes)?,
            "zlib" => crate::png::zlib_decompress(data, bytes)?,
            "zstd" => wirefold_zstd::decode(data, bytes)?,
            _ => data.to_vec(),
        }))
    })
}
pub struct OmeLevel {
    pub path: String,
    pub axes: Vec<String>,
    pub units: Vec<Option<String>>,
    pub scale: Vec<f64>,
    pub translation: Vec<f64>,
}
/// Resolve an NGFF 0.4 or 0.5 level. Apply the dataset transform before the shared
/// multiscale transform. Physical coordinates equal index * scale + translation.
pub fn ome_level(attrs: &str, series: usize, level: usize) -> R<OmeLevel> {
    let m = Value::parse(attrs)?;
    let m = if let Ok(v) = m.get("zarr_format") {
        check(v.number()? == 3. && m.get("node_type")?.text()? == "group")?;
        let ome = m.get("attributes")?.get("ome")?;
        check(ome.get("version")?.text()? == "0.5")?;
        ome
    } else {
        &m
    };
    let s = m
        .get("multiscales")?
        .list()?
        .get(series)
        .ok_or("OME series")?;
    if m.get("version").is_err() {
        check(s.get("version")?.text()? == "0.4")?;
    } else {
        check(m.get("version")?.text()? == "0.5")?;
    }
    let d = s.get("datasets")?.list()?.get(level).ok_or("OME level")?;
    let path = d.get("path")?.text()?;
    check(path.split('/').all(|p| {
        !matches!(p, "" | "." | "..")
            && p.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
    }))?;
    let mut axes = vec![];
    let mut units = vec![];
    for axis in s.get("axes")?.list()? {
        let name = axis.get("name")?.text()?.to_string();
        check(!name.is_empty() && !axes.contains(&name))?;
        axes.push(name);
        units.push(
            axis.get("unit")
                .ok()
                .map(|u| u.text().map(str::to_owned))
                .transpose()?,
        );
    }
    let rank = axes.len();
    check((2..=5).contains(&rank) && axes[rank - 2] == "y" && axes[rank - 1] == "x")?;
    let mut scale = vec![1.; rank];
    let mut translation = vec![0.; rank];
    for seq in std::iter::once(d.get("coordinateTransformations")?)
        .chain(s.get("coordinateTransformations").ok())
    {
        let list = seq.list()?;
        check(matches!(list.len(), 1 | 2))?;
        for (j, t) in list.iter().enumerate() {
            let key = if j == 0 { "scale" } else { "translation" };
            check(t.get("type")?.text()? == key)?;
            let v = t.get(key)?.list()?;
            check(v.len() == rank)?;
            for (i, x) in v.iter().enumerate() {
                let x = x.number()?;
                if j == 0 {
                    check(x > 0.)?;
                    scale[i] *= x;
                    translation[i] *= x
                } else {
                    translation[i] += x
                }
                check(scale[i].is_finite() && scale[i] > 0. && translation[i].is_finite())?
            }
        }
    }
    Ok(OmeLevel {
        path: path.to_owned(),
        axes,
        units,
        scale,
        translation,
    })
}
impl OmeLevel {
    pub fn slice(
        &self,
        metadata: &str,
        index: usize,
        limit: usize,
        load: impl FnMut(&str) -> R<Option<Vec<u8>>>,
    ) -> R<Plane> {
        check(Value::parse(metadata)?.get("shape")?.list()?.len() == self.axes.len())?;
        zarr_slice(metadata, index, limit, load)
    }
}
