//! Floating-point scientific planes. Independent from the web image allowlist.
mod volume;
pub use volume::{nifti, nifti_slice, nrrd, nrrd_slice, Affine, Geometry, NrrdSpace, VolumeReader};
mod planes;
mod strips;
pub use planes::{npy, tiff, tiff_page};
#[derive(Debug, PartialEq)]
pub struct Plane {
    pub width: usize,
    pub height: usize,
    pub samples: Vec<f64>,
}
fn size(w: usize, h: usize, limit: usize) -> Result<usize, String> {
    w.checked_mul(h)
        .filter(|&n| n > 0 && n <= limit.min(25_000_000))
        .ok_or("invalid plane size".into())
}
/// Uncompressed primary image, FITS axis 1 fastest. Undefined samples become NaN.
pub fn fits(data: &[u8], limit: usize) -> Result<Plane, String> {
    if !data.starts_with(b"SIMPLE  = ") {
        return Err("missing SIMPLE".into());
    }
    let mut fields = std::collections::BTreeMap::new();
    let mut offset = None;
    for (i, card) in data.chunks_exact(80).take(8192).enumerate() {
        let card = std::str::from_utf8(card).map_err(|_| "FITS header")?;
        if !card.is_ascii() {
            return Err("FITS header".into());
        }
        let key = card[..8].trim();
        if key == "END" {
            offset = Some(((i + 1) * 80).div_ceil(2880) * 2880);
            break;
        }
        if &card[8..10] == "= "
            && matches!(
                key,
                "SIMPLE"
                    | "BITPIX"
                    | "NAXIS"
                    | "NAXIS1"
                    | "NAXIS2"
                    | "BSCALE"
                    | "BZERO"
                    | "BLANK"
                    | "GROUPS"
            )
            && fields
                .insert(key, card[10..].split('/').next().unwrap().trim())
                .is_some()
        {
            return Err("duplicate FITS card".into());
        }
    }
    let off = offset.ok_or("missing END")?;
    let get = |key: &str| fields.get(key).copied().ok_or("missing FITS card");
    if get("SIMPLE")? != "T" || get("NAXIS")? != "2" || get("GROUPS") == Ok("T") {
        return Err("only simple 2D FITS supported".into());
    }
    let parse = |s: &str| {
        s.replace('D', "E")
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .ok_or("invalid FITS scale")
    };
    let scale = parse(get("BSCALE").unwrap_or("1"))?;
    let zero = parse(get("BZERO").unwrap_or("0"))?;
    let blank = fields
        .get("BLANK")
        .map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "bad BLANK")?;
    let width = get("NAXIS1")?.parse().map_err(|_| "width")?;
    let height = get("NAXIS2")?.parse().map_err(|_| "height")?;
    let n = size(width, height, limit)?;
    let bits = get("BITPIX")?.parse::<i32>().map_err(|_| "BITPIX")?;
    if !matches!(bits, 8 | 16 | 32 | 64 | -32 | -64) {
        return Err("unsupported BITPIX".into());
    }
    let step = bits.unsigned_abs() as usize / 8;
    let bytes = data
        .get(off..off + n * step)
        .ok_or("truncated FITS plane")?;
    let samples = bytes
        .chunks_exact(step)
        .map(|b| {
            let raw = match bits {
                -64 => f64::from_be_bytes(b.try_into().unwrap()),
                -32 => f32::from_be_bytes(b.try_into().unwrap()) as f64,
                _ => {
                    let i = match bits {
                        8 => b[0] as i64,
                        16 => i16::from_be_bytes(b.try_into().unwrap()) as i64,
                        32 => i32::from_be_bytes(b.try_into().unwrap()) as i64,
                        _ => i64::from_be_bytes(b.try_into().unwrap()),
                    };
                    if Some(i) == blank {
                        return f64::NAN;
                    }
                    i as f64
                }
            };
            raw * scale + zero
        })
        .collect();
    Ok(Plane {
        width,
        height,
        samples,
    })
}
impl Plane {
    pub fn encode_fits(&self) -> Result<Vec<u8>, String> {
        if size(self.width, self.height, usize::MAX)? != self.samples.len() {
            return Err("sample count".into());
        }
        let mut out = Vec::new();
        for (k, v) in [
            ("SIMPLE", "T".into()),
            ("BITPIX", "-64".into()),
            ("NAXIS", "2".into()),
            ("NAXIS1", self.width.to_string()),
            ("NAXIS2", self.height.to_string()),
        ] {
            out.extend_from_slice(format!("{k:<8}= {v:>20}{:50}", "").as_bytes());
        }
        out.extend_from_slice(b"END");
        out.resize(2880, b' ');
        for v in &self.samples {
            out.extend_from_slice(&v.to_be_bytes())
        }
        out.resize(out.len().div_ceil(2880) * 2880, 0);
        Ok(out)
    }
}
/// Portable Float Map, single channel. Return top-left origin samples.
pub fn pfm(data: &[u8], limit: usize) -> Result<Plane, String> {
    let mut lines = data.splitn(4, |&c| c == b'\n');
    let mut line = || {
        std::str::from_utf8(lines.next().ok_or("short PFM")?)
            .map(str::trim)
            .map_err(|_| "PFM header")
    };
    if line()? != "Pf" {
        return Err("expected grayscale Pf".into());
    }
    let mut dims = line()?.split_whitespace();
    let width = dims.next().ok_or("width")?.parse().map_err(|_| "width")?;
    let height = dims.next().ok_or("height")?.parse().map_err(|_| "height")?;
    let n = size(width, height, limit)?;
    let scale = line()?.parse::<f64>().map_err(|_| "scale")?;
    let bytes = lines.next().ok_or("missing samples")?;
    if dims.next().is_some() || scale == 0. || !scale.is_finite() || bytes.len() != n * 4 {
        return Err("bad PFM".into());
    }
    let samples = bytes
        .chunks_exact(4 * width)
        .rev()
        .flat_map(|r| r.chunks_exact(4))
        .map(|b| {
            let b = b.try_into().unwrap();
            (if scale < 0. {
                f32::from_le_bytes(b)
            } else {
                f32::from_be_bytes(b)
            }) as f64
                * scale.abs()
        })
        .collect();
    Ok(Plane {
        width,
        height,
        samples,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let p = Plane {
            width: 2,
            height: 1,
            samples: vec![-1.25, 3.5],
        };
        let b = p.encode_fits().unwrap();
        assert_eq!(b.len(), 5760);
        assert_eq!(fits(&b, 2).unwrap(), p);
        assert!(fits(&b, 1).is_err());
        assert!(fits(&b[..2895], 2).is_err());
    }
    #[test]
    fn order_and_scale() {
        let mut data = b"Pf\n1 2\n-2\n".to_vec();
        for f in [1f32, 3.] {
            data.extend(f.to_le_bytes())
        }
        assert_eq!(pfm(&data, 2).unwrap().samples, [6., 2.]);
        assert!(pfm(&data, 1).is_err())
    }
}
