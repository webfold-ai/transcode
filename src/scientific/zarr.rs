//! Zarr v2 stored chunks and OME-NGFF 0.4 metadata. Storage stays caller-owned.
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
/// The loader receives a relative chunk key, such as 0.1.2. Only an absent
/// chunk should return Ok(None). I/O errors must be propagated.
pub fn zarr_slice(
    metadata: &str,
    index: usize,
    limit: usize,
    mut load: impl FnMut(&str) -> R<Option<Vec<u8>>>,
) -> R<Plane> {
    let m = Value::parse(metadata)?;
    check(
        m.get("zarr_format")?.number()? == 2.
            && m.get("order")?.text()? == "C"
            && matches!(m.get("filters")?, Value::Null),
    )?;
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
    let a = Array::new(m.get("shape")?.dims()?, ty, index, limit)?;
    let fill = match m.get("fill_value")? {
        Value::Text("NaN") if ty.kind == b'f' => Some(f64::NAN),
        Value::Null => None,
        x => Some(x.number()?),
    };
    let codec = match m.get("compressor")? {
        Value::Null => "raw",
        v => v.get("id")?.text()?,
    };
    check(matches!(codec, "raw" | "gzip" | "zlib"))?;
    a.chunks(
        &m.get("chunks")?.dims()?,
        fill.unwrap_or(0.),
        |key, _, bytes| {
            let key = key
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(sep);
            let Some(raw) = load(&key)? else {
                check(fill.is_some())?;
                return Ok(None);
            };
            check(raw.len() <= 2 * bytes + 65536)?;
            Ok(Some(match codec {
                "gzip" => super::volume::gzip(&raw, bytes)?,
                "zlib" => crate::png::zlib_decompress(&raw, bytes)?,
                _ => raw,
            }))
        },
    )
}
pub struct OmeLevel {
    pub path: String,
    pub axes: Vec<String>,
    pub units: Vec<Option<String>>,
    pub scale: Vec<f64>,
    pub translation: Vec<f64>,
}
/// Resolve an NGFF 0.4 level. Apply the dataset transform before the shared
/// multiscale transform. Physical coordinates equal index * scale + translation.
pub fn ome_level(attrs: &str, series: usize, level: usize) -> R<OmeLevel> {
    let m = Value::parse(attrs)?;
    let s = m
        .get("multiscales")?
        .list()?
        .get(series)
        .ok_or("OME series")?;
    check(s.get("version")?.text()? == "0.4")?;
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
