//! Floating-point scientific planes. Independent from the web image allowlist.
mod blosc;
mod zarr;
pub use zarr::{ome_level, zarr_slice, OmeLevel};
mod hdf;
pub use hdf::hdf5_slice;
mod array;
mod dicom;
mod j2k;
mod jpegls;
pub use dicom::dicom_frame;
mod netcdf;
pub use netcdf::netcdf_slice;
mod mrc;
pub use mrc::{mrc, Mrc};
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
/// Read the ordinary two-dimensional primary image.
pub fn fits(data: &[u8], limit: usize) -> Result<Plane, String> {
    read_fits(data, 0, 0, limit, true)
}
/// Select an uncompressed primary or IMAGE extension by zero-based HDU number.
/// Axis 1 runs fastest, then axis 2, then flattened higher axes. The sample
/// budget applies to the selected HDU. Traversal skips payloads without decoding.
pub fn fits_slice(data: &[u8], hdu: usize, index: usize, limit: usize) -> Result<Plane, String> {
    read_fits(data, hdu, index, limit, false)
}
fn read_fits(
    mut data: &[u8],
    hdu: usize,
    index: usize,
    limit: usize,
    only_2d: bool,
) -> Result<Plane, String> {
    if hdu >= 1024 {
        return Err("FITS HDU limit".into());
    }
    for current in 0..=hdu {
        if !data.starts_with(if current == 0 {
            b"SIMPLE  = "
        } else {
            b"XTENSION= "
        }) {
            return Err("FITS HDU magic".into());
        }
        let mut fields = std::collections::BTreeMap::new();
        let mut offset = None;
        for (i, card) in data.chunks_exact(80).take(8192).enumerate() {
            if !card.is_ascii() {
                return Err("non-ASCII FITS card".into());
            }
            let text = std::str::from_utf8(card).map_err(|_| "FITS card")?;
            let key = text[..8].trim();
            if key == "END" {
                offset = Some(((i + 1) * 80).div_ceil(2880) * 2880);
                break;
            }
            if &text[8..10] == "= "
                && (key.starts_with("NAXIS")
                    || matches!(
                        key,
                        "SIMPLE"
                            | "XTENSION"
                            | "BITPIX"
                            | "BSCALE"
                            | "BZERO"
                            | "BLANK"
                            | "GROUPS"
                            | "PCOUNT"
                            | "GCOUNT"
                    ))
                && fields
                    .insert(key, text[10..].split('/').next().unwrap().trim())
                    .is_some()
            {
                return Err("duplicate FITS card".into());
            }
        }
        let off = offset.ok_or("missing FITS END")?;
        let get = |k: &str| fields.get(k).copied().ok_or("missing FITS card");
        let number = |k: &str| get(k)?.parse::<usize>().map_err(|_| "invalid FITS size");
        if (current == 0 && get("SIMPLE")? != "T") || get("GROUPS") == Ok("T") {
            return Err("unsupported FITS groups".into());
        }
        let bits = get("BITPIX")?.parse::<i32>().map_err(|_| "BITPIX")?;
        if !matches!(bits, 8 | 16 | 32 | 64 | -32 | -64) {
            return Err("unsupported BITPIX".into());
        }
        let step = bits.unsigned_abs() as usize / 8;
        let rank = number("NAXIS")?;
        if rank > 999 {
            return Err("invalid FITS rank".into());
        }
        let mut count = usize::from(rank != 0);
        for i in 1..=rank {
            count = count
                .checked_mul(number(&format!("NAXIS{i}"))?)
                .ok_or("FITS count overflow")?;
        }
        let (p, g) = if current > 0 {
            (number("PCOUNT")?, number("GCOUNT")?)
        } else {
            (0, 1)
        };
        if g == 0 {
            return Err("invalid GCOUNT".into());
        }
        let len = count
            .checked_add(p)
            .and_then(|n| n.checked_mul(g))
            .and_then(|n| n.checked_mul(step))
            .ok_or("FITS byte overflow")?;
        let payload = data
            .get(off..)
            .and_then(|d| d.get(..len))
            .ok_or("truncated FITS HDU")?;
        if current < hdu {
            let padded = len.div_ceil(2880).checked_mul(2880).ok_or("FITS padding")?;
            data = data
                .get(off..)
                .and_then(|d| d.get(padded..))
                .ok_or("FITS traversal")?;
            continue;
        }
        if rank < 2
            || (only_2d && rank != 2)
            || count == 0
            || count > limit.min(25_000_000)
            || p != 0
            || g != 1
            || (current > 0 && get("XTENSION")?.trim_matches('\'').trim() != "IMAGE")
        {
            return Err("expected a bounded FITS image".into());
        }
        let width = number("NAXIS1")?;
        let height = number("NAXIS2")?;
        let n = size(width, height, limit)?;
        if index >= count / n {
            return Err("FITS slice out of bounds".into());
        }
        let bytes = &payload[index * n * step..(index + 1) * n * step];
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
        if bits < 0 && blank.is_some() {
            return Err("BLANK requires integer FITS".into());
        }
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
        return Ok(Plane {
            width,
            height,
            samples,
        });
    }
    Err("missing FITS HDU".into())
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
