//! Pixel-only still-image sanitizer for local branding assets.
//!
//! Does not fetch URLs or retain input bytes/metadata. This is an explicit
//! subset of Pillow's accepted inputs, not a drop-in replacement: PNG is non-interlaced or Adam7 (8/16-bit or packed grayscale/indexed), JPEG sequential or opt-in progressive, WebP still (feature-enabled).
use crate::png::Image;
use crate::{jpeg, png, webp};

pub const MAX_INPUT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 25_000_000;
pub const MAX_SIDE: u32 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}
impl Format {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
}

/// Admit by format framing, never external MIME. A strict still decoder
/// additionally verifies supported structure; no original bytes are forwarded.
pub fn sanitize_still(data: &[u8], max_input_bytes: usize) -> Result<(Format, Vec<u8>), String> {
    sanitize_image(data, max_input_bytes, false)
}

/// Branding-compatible first-frame policy, explicitly enabled for animated WebP.
/// Non-animated images follow the same bounded redraw path; APNG is still refused.
pub fn sanitize_first_frame(
    data: &[u8],
    max_input_bytes: usize,
) -> Result<(Format, Vec<u8>), String> {
    sanitize_image(data, max_input_bytes, true)
}

fn sanitize_image(
    data: &[u8],
    max_input_bytes: usize,
    first_frame: bool,
) -> Result<(Format, Vec<u8>), String> {
    let limit = max_input_bytes.min(MAX_INPUT_BYTES);
    if data.is_empty() || data.len() > limit {
        return Err("image: input byte budget exceeded".into());
    }
    let (format, raster) = if data.starts_with(b"\x89PNG\r\n\x1a\n")
        && data.ends_with(b"IEND\xaeB\x60\x82")
    {
        (
            Format::Png,
            png::decode_bounded_for_branding(data, limit, MAX_PIXELS)?,
        )
    } else if data.starts_with(b"\xff\xd8\xff") && data.ends_with(b"\xff\xd9") {
        (Format::Jpeg, decode_jpeg(data, limit)?)
    } else if data.len() >= 12
        && &data[..4] == b"RIFF"
        && &data[8..12] == b"WEBP"
        && u64::from(u32::from_le_bytes(data[4..8].try_into().unwrap())) + 8 == data.len() as u64
    {
        (
            Format::Webp,
            if first_frame
                && data.get(12..16) == Some(b"VP8X")
                && data.get(20).is_some_and(|f| f & 2 != 0)
            {
                webp::decode_first_frame_bounded(data, limit, MAX_PIXELS)?
            } else {
                webp::decode_bounded(data, limit, MAX_PIXELS)?
            },
        )
    } else {
        return Err("image: unsupported type or incomplete framing".into());
    };
    let raster = thumbnail(raster);
    let encoded = match format {
        Format::Png => png::encode(
            raster.width,
            raster.height,
            &raster.pixels,
            raster.pixels.chunks_exact(4).any(|p| p[3] != 255),
        ),
        Format::Jpeg => jpeg::encode(raster.width, raster.height, &raster.pixels, 90),
        Format::Webp => encode_webp_compact(&raster),
    }?;
    Ok((format, encoded))
}

fn decode_jpeg(data: &[u8], limit: usize) -> Result<Image, String> {
    match jpeg::decode_bounded(data, limit, MAX_PIXELS) {
        #[cfg(feature = "jpeg-progressive")]
        Err(e) if e == jpeg::PROGRESSIVE_UNSUPPORTED => {
            jpeg::decode_progressive_bounded(data, limit, MAX_PIXELS)
        }
        other => other,
    }
}

/// The same feature-pinned Rust WebP codec provides predictive lossless encoding
/// for small branding assets. Pixel fidelity is preferred to lossy approximation;
/// the default native literal lossless encoder remains unchanged.
fn encode_webp_compact(raster: &Image) -> Result<Vec<u8>, String> {
    if raster.width == 0
        || raster.height == 0
        || raster.width > MAX_SIDE
        || raster.height > MAX_SIDE
        || raster.pixels.len() != raster.width as usize * raster.height as usize * 4
    {
        return Err("webp: invalid thumbnail raster".into());
    }
    let mut out = Vec::new();
    image_webp::WebPEncoder::new(&mut out)
        .encode(
            &raster.pixels,
            raster.width,
            raster.height,
            image_webp::ColorType::Rgba8,
        )
        .map_err(|_| "webp: failed to encode thumbnail")?;
    Ok(out)
}

/// Aspect-ratio-preserving fit, no upscale. Choose the integer short edge
/// minimizing aspect error rather than distorting one-pixel-wide logos.
fn dimensions(w: u32, h: u32) -> (u32, u32) {
    if w <= MAX_SIDE && h <= MAX_SIDE {
        return (w, h);
    }
    let a = f64::from(w) / f64::from(h);
    if w <= h {
        let target = f64::from(MAX_SIDE) * a;
        let f = target.floor().max(1.0);
        let c = target.ceil().max(1.0);
        let short = if (a - f / f64::from(MAX_SIDE)).abs() <= (a - c / f64::from(MAX_SIDE)).abs() {
            f
        } else {
            c
        };
        (short as u32, MAX_SIDE)
    } else {
        let target = f64::from(MAX_SIDE) / a;
        let f = target.floor().max(1.0);
        let c = target.ceil().max(1.0);
        let short = if (a - f64::from(MAX_SIDE) / f).abs() <= (a - f64::from(MAX_SIDE) / c).abs() {
            f
        } else {
            c
        };
        (MAX_SIDE, short as u32)
    }
}

/// Box-area downsample with exact integer overlap weights, premultiplied
/// alpha accumulation to avoid transparent-color bleeding. Not Pillow bicubic.
fn thumbnail(image: Image) -> Image {
    let (dw, dh) = dimensions(image.width, image.height);
    if (dw, dh) == (image.width, image.height) {
        return image;
    }
    let (sw, sh) = (u64::from(image.width), u64::from(image.height));
    let (dw64, dh64) = (u64::from(dw), u64::from(dh));
    let mut output = vec![0u8; dw as usize * dh as usize * 4];
    for y in 0..dh64 {
        let (y0, y1) = (y * sh, (y + 1) * sh);
        for x in 0..dw64 {
            let (x0, x1) = (x * sw, (x + 1) * sw);
            let (mut a, mut color) = (0u64, [0u64; 3]);
            for sy in y0 / dh64..y1.div_ceil(dh64) {
                let wy = ((sy + 1) * dh64).min(y1) - (sy * dh64).max(y0);
                for sx in x0 / dw64..x1.div_ceil(dw64) {
                    let wx = ((sx + 1) * dw64).min(x1) - (sx * dw64).max(x0);
                    let pix = &image.pixels[((sy * sw + sx) * 4) as usize..][..4];
                    let wa = wx * wy * u64::from(pix[3]);
                    a += wa;
                    for c in 0..3 {
                        color[c] += wa * u64::from(pix[c]);
                    }
                }
            }
            let dst = &mut output[((y * dw64 + x) * 4) as usize..][..4];
            if a > 0 {
                for c in 0..3 {
                    dst[c] = ((color[c] + a / 2) / a) as u8;
                }
            }
            let area = sw * sh;
            dst[3] = ((a + area / 2) / area) as u8;
        }
    }
    Image {
        width: dw,
        height: dh,
        pixels: output,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aspect_no_upscale_and_alpha_reduction() {
        assert_eq!(dimensions(7, 3), (7, 3));
        assert_eq!(dimensions(1024, 512), (512, 256));
        assert_eq!(dimensions(1, 2000), (1, 512));
        let mut pixels = Vec::new();
        for _ in 0..512 {
            pixels.extend_from_slice(&[255, 0, 0, 255, 0, 0, 255, 0]);
        }
        let out = thumbnail(Image {
            width: 1024,
            height: 1,
            pixels,
        });
        assert_eq!((out.width, out.height), (512, 1));
        assert!(out.pixels.chunks_exact(4).all(|p| p == [255, 0, 0, 128]));
    }
    #[test]
    fn same_format_without_upscale_and_budget() {
        let rgba = [100, 50, 150, 255, 50, 100, 150, 255];
        for data in [
            png::encode(2, 1, &rgba, false).unwrap(),
            jpeg::encode(2, 1, &rgba, 90).unwrap(),
            webp::encode(2, 1, &rgba).unwrap(),
        ] {
            let (kind, out) = sanitize_still(&data, data.len()).unwrap();
            assert_eq!(sanitize_still(&out, out.len()).unwrap().0, kind);
            assert!(sanitize_still(&data, data.len() - 1).is_err());
        }
    }
}
