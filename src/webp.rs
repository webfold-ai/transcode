//! Lossless WebP (VP8L) encoder for RGBA8 input.
//!
//! The bitstream is valid VP8L with no predictive transform, no colour cache, and flat
//! 8-bit prefix codes for the four literal channels. That is correct but not compact: each
//! pixel costs about four bytes before the RIFF wrapper. Entropy coding (per-image prefix
//! codes, transforms, colour cache) is the next step if output size matters.
//!
//! Lossy encoding is not implemented. An opt-in decoder supports still lossy and lossless WebP.

/// Encode `pixels` (RGBA8, row-major, `width * height * 4` bytes) as a lossless WebP file.
pub fn encode(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err(format!(
            "webp: dimensions {width}x{height} out of range (1..=16384)"
        ));
    }
    let expected = width as usize * height as usize * 4;
    if pixels.len() != expected {
        return Err(format!(
            "webp: expected {expected} RGBA bytes, got {}",
            pixels.len()
        ));
    }

    let mut bits = BitWriter::default();
    // VP8L signature, then width-1 and height-1 (14 bits each), alpha hint, version 0.
    bits.put(0x2f, 8);
    bits.put(width - 1, 14);
    bits.put(height - 1, 14);
    bits.put(1, 1);
    bits.put(0, 3);
    // No transform, no colour cache, no meta prefix codes.
    bits.put(0, 1);
    bits.put(0, 1);
    bits.put(0, 1);
    // Prefix codes: green (256 literals + 24 length prefixes), red, blue, alpha, distance.
    write_flat_literal_code(&mut bits, 280);
    write_flat_literal_code(&mut bits, 256);
    write_flat_literal_code(&mut bits, 256);
    write_flat_literal_code(&mut bits, 256);
    // Distance code: a single symbol, so it costs no bits per use (back-references are unused).
    bits.put(1, 1); // simple code
    bits.put(0, 1); // one symbol
    bits.put(0, 1); // symbol fits in one bit
    bits.put(0, 1); // symbol 0

    for px in pixels.chunks_exact(4) {
        // Bitstream order per pixel: green, red, blue, alpha.
        bits.put(reverse8(px[1]), 8);
        bits.put(reverse8(px[0]), 8);
        bits.put(reverse8(px[2]), 8);
        bits.put(reverse8(px[3]), 8);
    }
    let payload = bits.finish();
    Ok(riff_wrap(&payload))
}

/// Canonical code for a symbol in an alphabet where every literal has length 8: the code is the
/// symbol itself. The code is read MSB-first, so the bits are written reversed.
fn write_flat_literal_code(bits: &mut BitWriter, alphabet: usize) {
    // Normal (not simple) code.
    bits.put(0, 1);
    // Code-length code: only symbols 0 and 8 are used, each with length 1. The order table
    // below is fixed by the spec; symbol 8 sits at index 11, so 12 entries are sent.
    const ORDER: [usize; 19] = [
        17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    ];
    let needed = ORDER.iter().position(|&s| s == 8).map_or(0, |p| p + 1);
    bits.put((needed - 4) as u32, 4);
    for &sym in ORDER.iter().take(needed) {
        let len = if sym == 0 || sym == 8 { 1 } else { 0 };
        bits.put(len, 3);
    }
    // Use every symbol (no max_symbol limit).
    bits.put(0, 1);
    // Code lengths, each sent with the 1-bit code: 0 → "0", 8 → "1".
    for symbol in 0..alphabet {
        bits.put(u32::from(symbol < 256), 1);
    }
}

fn reverse8(v: u8) -> u32 {
    u32::from(v.reverse_bits())
}

fn riff_wrap(payload: &[u8]) -> Vec<u8> {
    let pad = payload.len() % 2;
    let chunk_len = payload.len() as u32;
    let riff_len = 4 + 8 + chunk_len + pad as u32;
    let mut out = Vec::with_capacity(12 + 8 + payload.len() + pad);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8L");
    out.extend_from_slice(&chunk_len.to_le_bytes());
    out.extend_from_slice(payload);
    if pad == 1 {
        out.push(0);
    }
    out
}

/// LSB-first bit writer: values are appended from the least significant bit upward.
#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    nbits: u32,
}

impl BitWriter {
    fn put(&mut self, value: u32, n: u32) {
        debug_assert!(n <= 32);
        self.acc |= u64::from(value) << self.nbits;
        self.nbits += n;
        while self.nbits >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.nbits -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn decode(webp: &[u8]) -> (u32, u32, bool, Vec<u8>) {
        let mut dec = image_webp::WebPDecoder::new(Cursor::new(webp)).expect("valid webp header");
        let (w, h) = dec.dimensions();
        let mut buf = vec![0u8; dec.output_buffer_size().expect("buffer size")];
        dec.read_image(&mut buf).expect("decode");
        (w, h, dec.has_alpha(), buf)
    }

    #[test]
    fn round_trips_every_pixel_exactly() {
        let (w, h) = (5u32, 3u32);
        let pixels: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                [
                    (i * 37) as u8,
                    (i * 91) as u8,
                    (i * 13) as u8,
                    (255 - i) as u8,
                ]
            })
            .collect();
        let webp = encode(w, h, &pixels).expect("encode");
        assert_eq!(&webp[0..4], b"RIFF");
        assert_eq!(&webp[8..12], b"WEBP");
        let (dw, dh, has_alpha, decoded) = decode(&webp);
        assert_eq!((dw, dh), (w, h));
        assert!(has_alpha);
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn odd_payload_length_is_padded_to_even() {
        let webp = encode(1, 1, &[1, 2, 3, 4]).expect("encode");
        let riff_len = u32::from_le_bytes([webp[4], webp[5], webp[6], webp[7]]) as usize;
        assert_eq!(riff_len + 8, webp.len());
        assert_eq!(webp.len() % 2, 0);
    }

    #[test]
    fn rejects_bad_dimensions_and_buffer_sizes() {
        assert!(encode(0, 1, &[]).is_err());
        assert!(encode(2, 2, &[0; 4]).is_err());
    }
}

/// Decode one still WebP image into the crate's canonical RGBA8 raster.
///
/// Opt-in: the default sovereign encoder and PNG/JPEG preview path do not
/// acquire a new dependency. Both lossless VP8L and lossy VP8 are supported
/// by the existing independent Rust WebP decoder when this feature is on.
/// Metadata is not returned. Animated images are refused rather than silently
/// taking one frame. The input-byte and pixel budgets are checked before image
/// materialization; the decoder's internal workspace is not an RSS guarantee.
/// Callers may set stricter limits (maximum 25 MiB encoded, 25 million pixels).
#[cfg(feature = "webp-decode")]
pub fn decode_bounded(
    data: &[u8],
    max_input_bytes: usize,
    max_pixels: u64,
) -> Result<crate::png::Image, String> {
    use std::io::Cursor;

    const INPUT_LIMIT: usize = 25 * 1024 * 1024;
    const PIXEL_LIMIT: u64 = 25_000_000;
    if max_input_bytes == 0 || max_pixels == 0 || data.len() > max_input_bytes.min(INPUT_LIMIT) {
        return Err("webp: input budget exceeded".into());
    }
    let mut decoder =
        image_webp::WebPDecoder::new(Cursor::new(data)).map_err(|_| "webp: invalid header")?;
    if decoder.is_animated() {
        return Err("webp: animated input is unsupported".into());
    }
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > max_pixels.min(PIXEL_LIMIT) {
        return Err("webp: pixel budget exceeded".into());
    }
    let size = usize::try_from(pixels)
        .ok()
        .and_then(|n| n.checked_mul(4))
        .ok_or("webp: raster length overflow")?;
    let has_alpha = decoder.has_alpha();
    let input_size = if has_alpha { size } else { size / 4 * 3 };
    if decoder.output_buffer_size() != Some(input_size) {
        return Err("webp: inconsistent raster length".into());
    }
    decoder.set_memory_limit(size);
    // Reserve the final RGBA length once; RGB is expanded backwards in place.
    let mut raster = Vec::new();
    raster
        .try_reserve_exact(size)
        .map_err(|_| "webp: allocation refused")?;
    raster.resize(input_size, 0);
    decoder
        .read_image(&mut raster)
        .map_err(|_| "webp: invalid raster")?;
    if !has_alpha {
        raster.resize(size, 0);
        for i in (0..size / 4).rev() {
            let rgb = [raster[3 * i], raster[3 * i + 1], raster[3 * i + 2], 255];
            raster[4 * i..4 * i + 4].copy_from_slice(&rgb);
        }
    }
    Ok(crate::png::Image {
        width,
        height,
        pixels: raster,
    })
}

#[cfg(all(test, feature = "webp-decode"))]
mod bounded_decode_tests {
    use super::{decode_bounded, encode};
    use image_webp::{ColorType, WebPDecoder, WebPEncoder};
    use std::io::Cursor;

    #[test]
    fn native_encoder_rgba_roundtrip_and_exact_admission_limits() {
        let pixels = [
            10, 20, 30, 40, 50, 60, 70, 255, 80, 90, 100, 0, 110, 120, 130, 128,
        ];
        let bytes = encode(2, 2, &pixels).unwrap();
        let image = decode_bounded(&bytes, bytes.len(), 4).unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        assert_eq!(image.pixels, pixels);
        assert!(decode_bounded(&bytes, bytes.len() - 1, 4).is_err());
        assert!(decode_bounded(&bytes, bytes.len(), 3).is_err());
        assert!(decode_bounded(&bytes, bytes.len(), 0).is_err());
        assert!(decode_bounded(b"not an image", 1024, 25).is_err());
    }

    #[test]
    fn external_lossless_rgb_expands_and_metadata_is_not_reencoded() {
        let rgb = [12, 34, 56, 70, 80, 90, 100, 110, 120, 200, 210, 220];
        let mut bytes = Vec::new();
        let mut encoder = WebPEncoder::new(&mut bytes);
        encoder.set_xmp_metadata(b"synthetic metadata".to_vec());
        encoder.encode(&rgb, 2, 2, ColorType::Rgb8).unwrap();
        let mut original = WebPDecoder::new(Cursor::new(&bytes)).unwrap();
        assert_eq!(
            original.xmp_metadata().unwrap().as_deref(),
            Some(b"synthetic metadata".as_slice())
        );
        assert!(!original.has_alpha());
        let image = decode_bounded(&bytes, bytes.len(), 4).unwrap();
        assert_eq!(
            image.pixels,
            [12, 34, 56, 255, 70, 80, 90, 255, 100, 110, 120, 255, 200, 210, 220, 255]
        );
        let output = encode(image.width, image.height, &image.pixels).unwrap();
        let mut cleaned = WebPDecoder::new(Cursor::new(&output)).unwrap();
        assert_eq!(cleaned.xmp_metadata().unwrap(), None);
        assert_eq!(cleaned.exif_metadata().unwrap(), None);
        assert_eq!(cleaned.icc_profile().unwrap(), None);
        assert_eq!(
            decode_bounded(&output, output.len(), 4).unwrap().pixels,
            image.pixels
        );
    }

    // Independently encoded synthetic uniform RGB, 4x3, VP8 quality 90.
    #[test]
    fn independent_lossy_vp8_rgb_is_decoded() {
        let bytes = [
            82, 73, 70, 70, 60, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 32, 48, 0, 0, 0, 240, 1, 0,
            157, 1, 42, 4, 0, 3, 0, 0, 192, 18, 37, 152, 2, 116, 186, 1, 248, 0, 4, 200, 0, 0, 254,
            218, 38, 255, 234, 208, 249, 192, 126, 90, 31, 185, 247, 255, 59, 6, 196, 187, 94, 0,
            0, 0, 0,
        ];
        let image = decode_bounded(&bytes, bytes.len(), 12).unwrap();
        assert_eq!((image.width, image.height), (4, 3));
        assert_eq!(image.pixels.len(), 48);
        for pixel in image.pixels.chunks_exact(4) {
            assert!(pixel[0].abs_diff(90) <= 2);
            assert!(pixel[1].abs_diff(130) <= 2);
            assert!(pixel[2].abs_diff(180) <= 2);
            assert_eq!(pixel[3], 255);
        }
    }

    // Independently encoded uniform RGB with a nonuniform lossless alpha plane.
    #[test]
    fn independent_lossy_vp8_with_alpha_retains_exact_alpha() {
        let bytes = [
            82, 73, 70, 70, 100, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88, 10, 0, 0, 0, 16, 0, 0, 0,
            3, 0, 0, 2, 0, 0, 65, 76, 80, 72, 13, 0, 0, 0, 0, 0, 32, 64, 96, 128, 160, 200, 220,
            240, 255, 60, 180, 0, 86, 80, 56, 32, 48, 0, 0, 0, 240, 1, 0, 157, 1, 42, 4, 0, 3, 0,
            0, 192, 18, 37, 152, 2, 116, 186, 1, 248, 0, 4, 200, 0, 0, 254, 218, 38, 255, 234, 208,
            249, 192, 126, 90, 31, 185, 247, 255, 59, 6, 196, 187, 94, 0, 0, 0, 0,
        ];
        let image = decode_bounded(&bytes, bytes.len(), 12).unwrap();
        assert_eq!((image.width, image.height), (4, 3));
        assert_eq!(
            image
                .pixels
                .chunks_exact(4)
                .map(|p| p[3])
                .collect::<Vec<_>>(),
            [0, 32, 64, 96, 128, 160, 200, 220, 240, 255, 60, 180]
        );
        let clean = encode(image.width, image.height, &image.pixels).unwrap();
        assert_eq!(
            decode_bounded(&clean, clean.len(), 12).unwrap().pixels,
            image.pixels
        );
    }

    // Independently encoded synthetic two-frame, 2x2 red/blue animation.
    #[test]
    fn refuses_animation_without_silently_selecting_one_frame() {
        let bytes = [
            82, 73, 70, 70, 132, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88, 10, 0, 0, 0, 2, 0, 0, 0,
            1, 0, 0, 1, 0, 0, 65, 78, 73, 77, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 65, 78, 77, 70, 40, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 2, 86, 80, 56, 76, 15, 0, 0, 0,
            47, 1, 64, 0, 0, 7, 16, 253, 143, 254, 7, 34, 162, 255, 1, 0, 65, 78, 77, 70, 40, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 0, 86, 80, 56, 76, 15, 0, 0, 0, 47,
            1, 64, 0, 0, 7, 16, 209, 255, 254, 7, 34, 162, 255, 1, 0,
        ];
        assert_eq!(
            decode_bounded(&bytes, bytes.len(), 4).err().as_deref(),
            Some("webp: animated input is unsupported")
        );
    }
}

/// Explicit branding policy: decode one composited first frame, never the
/// remaining animation. Before calling the existing still codec, verify exact
/// RIFF framing, canvas and frame rectangles, first-frame coded dimensions,
/// finite chunk/frame counts, and bounded total declared frame area.
/// The still decoder's internal workspace is not a hard process RSS limit.
#[cfg(feature = "webp-decode")]
pub fn decode_first_frame_bounded(
    data: &[u8],
    max_input_bytes: usize,
    max_pixels: u64,
) -> Result<crate::png::Image, String> {
    const MAX_FRAMES: usize = 128;
    const MAX_CHUNKS: usize = 1024;
    let byte_limit = max_input_bytes.min(2 * 1024 * 1024);
    let pixel_limit = max_pixels.min(25_000_000);
    if data.len() < 12
        || data.len() > byte_limit
        || pixel_limit == 0
        || &data[..4] != b"RIFF"
        || &data[8..12] != b"WEBP"
        || u64::from(u32::from_le_bytes(data[4..8].try_into().unwrap())) + 8 != data.len() as u64
    {
        return Err("webp: animation input framing/budget".into());
    }
    let mut offset = 12;
    let (tag, header, _) = animation_chunk(data, &mut offset)?;
    if tag != b"VP8X"
        || header.len() != 10
        || header[0] & 2 == 0
        || header[0] & 0xc1 != 0
        || header[1..4] != [0, 0, 0]
    {
        return Err("webp: unsupported animated canvas header".into());
    }
    let alpha_canvas = header[0] & 0x10 != 0;
    let (width, height) = (u24(&header[4..7]) + 1, u24(&header[7..10]) + 1);
    let canvas_pixels = u64::from(width) * u64::from(height);
    if canvas_pixels > pixel_limit {
        return Err("webp: animated canvas pixel budget exceeded".into());
    }
    let mut anim = false;
    let mut count = 0usize;
    let mut chunks = 1usize;
    let mut total_pixels = 0u64;
    let mut first = None;
    while offset < data.len() {
        chunks += 1;
        if chunks > MAX_CHUNKS {
            return Err("webp: animation chunk budget exceeded".into());
        }
        let (tag, body, _) = animation_chunk(data, &mut offset)?;
        match tag {
            b"ANIM" if !anim && count == 0 && body.len() == 6 => {
                anim = true;
            }
            b"ANMF" if anim => {
                count += 1;
                if count > MAX_FRAMES {
                    return Err("webp: animation frame count exceeded".into());
                }
                let frame = validated_frame(body, width, height, alpha_canvas)?;
                total_pixels = total_pixels
                    .checked_add(u64::from(frame.width) * u64::from(frame.height))
                    .ok_or("webp: frame area overflow")?;
                if total_pixels > pixel_limit * 4 {
                    return Err("webp: aggregate frame area exceeded".into());
                }
                if first.is_none() {
                    first = Some(frame);
                }
            }
            b"ICCP" | b"EXIF" | b"XMP " => {} // metadata is never returned
            _ => return Err("webp: unsupported animation chunk order/type".into()),
        }
    }
    let first = first.ok_or("webp: missing first frame")?;

    // Construct a finite still-image RIFF from only the validated first frame's
    // coded chunks. A lossy alpha plane requires an extended still header.
    let mut still = Vec::new();
    still.extend_from_slice(b"RIFF\0\0\0\0WEBP");
    if first.extended_alpha {
        still.extend_from_slice(b"VP8X");
        still.extend_from_slice(&10u32.to_le_bytes());
        still.extend_from_slice(&[0x10, 0, 0, 0]);
        still.extend_from_slice(&(first.width - 1).to_le_bytes()[..3]);
        still.extend_from_slice(&(first.height - 1).to_le_bytes()[..3]);
    }
    still.extend_from_slice(first.payload);
    let len = u32::try_from(still.len() - 8).map_err(|_| "webp: still length overflow")?;
    still[4..8].copy_from_slice(&len.to_le_bytes());
    let frame = decode_bounded(&still, byte_limit, pixel_limit)?;
    if (frame.width, frame.height) != (first.width, first.height) {
        return Err("webp: first frame raster mismatch".into());
    }
    // The common full-canvas case already owns the exact raster: do not
    // allocate and copy a second canvas before the thumbnail stage.
    if first.x == 0 && first.y == 0 && (frame.width, frame.height) == (width, height) {
        return Ok(frame);
    }
    let size = usize::try_from(canvas_pixels)
        .ok()
        .and_then(|n| n.checked_mul(4))
        .ok_or("webp: canvas length overflow")?;
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(size)
        .map_err(|_| "webp: canvas allocation refused")?;
    pixels.resize(size, 0);
    if !alpha_canvas {
        for p in pixels.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }
    // The initial canvas is transparent black (opaque black for RGB-only
    // images). ANIM background is a display hint, not a pixel fill. The first
    // frame has no previous frame; both blend modes place it on this canvas.
    // Disposal affects the next frame only, which is deliberately never decoded.
    let row = first.width as usize * 4;
    for y in 0..first.height as usize {
        let dest = ((first.y as usize + y) * width as usize + first.x as usize) * 4;
        pixels[dest..dest + row].copy_from_slice(&frame.pixels[y * row..(y + 1) * row]);
    }
    Ok(crate::png::Image {
        width,
        height,
        pixels,
    })
}

#[cfg(feature = "webp-decode")]
fn u24(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], 0])
}
#[cfg(feature = "webp-decode")]
fn animation_chunk<'a>(
    data: &'a [u8],
    offset: &mut usize,
) -> Result<(&'a [u8], &'a [u8], &'a [u8]), String> {
    let start = *offset;
    let head_end = start.checked_add(8).ok_or("webp: chunk offset overflow")?;
    let h = data
        .get(start..head_end)
        .ok_or("webp: incomplete chunk header")?;
    let len = u32::from_le_bytes(h[4..8].try_into().unwrap()) as usize;
    let body_end = head_end
        .checked_add(len)
        .ok_or("webp: chunk length overflow")?;
    let end = body_end
        .checked_add(len % 2)
        .ok_or("webp: chunk padding overflow")?;
    let body = data
        .get(head_end..body_end)
        .ok_or("webp: incomplete chunk body")?;
    let whole = data
        .get(start..end)
        .ok_or("webp: incomplete chunk padding")?;
    if len % 2 != 0 && whole.last() != Some(&0) {
        return Err("webp: invalid chunk padding".into());
    }
    *offset = end;
    Ok((&h[..4], body, whole))
}
#[cfg(feature = "webp-decode")]
struct FirstFrame<'a> {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    extended_alpha: bool,
    payload: &'a [u8],
}
#[cfg(feature = "webp-decode")]
fn validated_frame(
    body: &[u8],
    cw: u32,
    ch: u32,
    alpha_canvas: bool,
) -> Result<FirstFrame<'_>, String> {
    let header = body.get(..16).ok_or("webp: incomplete frame header")?;
    let (x, y) = (u24(&header[..3]) * 2, u24(&header[3..6]) * 2);
    let (width, height) = (u24(&header[6..9]) + 1, u24(&header[9..12]) + 1);
    if header[15] & !3 != 0
        || width > 16384
        || height > 16384
        || x.checked_add(width).is_none_or(|n| n > cw)
        || y.checked_add(height).is_none_or(|n| n > ch)
    {
        return Err("webp: unsupported frame geometry".into());
    }
    let payload = &body[16..];
    let mut off = 0;
    let (mut tag, mut coded, _) = animation_chunk(payload, &mut off)?;
    let extended_alpha = tag == b"ALPH";
    if extended_alpha {
        if coded.is_empty() {
            return Err("webp: incomplete alpha plane".into());
        }
        (tag, coded, _) = animation_chunk(payload, &mut off)?;
        if tag != b"VP8 " {
            return Err("webp: invalid alpha/color plane order".into());
        }
    }
    if off != payload.len() {
        return Err("webp: unsupported extra frame chunks".into());
    }
    let (coded_w, coded_h, coded_alpha) = match tag {
        b"VP8L" if coded.len() >= 5 && coded[0] == 0x2f => {
            let h = u32::from_le_bytes(coded[1..5].try_into().unwrap());
            if h >> 29 != 0 {
                return Err("webp: unsupported lossless frame version".into());
            }
            (
                (h & 0x3fff) + 1,
                ((h >> 14) & 0x3fff) + 1,
                h & (1 << 28) != 0,
            )
        }
        b"VP8 " if coded.len() >= 10 && coded[0] & 1 == 0 && coded[3..6] == [0x9d, 0x01, 0x2a] => (
            u32::from(u16::from_le_bytes([coded[6], coded[7]]) & 0x3fff),
            u32::from(u16::from_le_bytes([coded[8], coded[9]]) & 0x3fff),
            extended_alpha,
        ),
        _ => return Err("webp: unsupported animation frame codec".into()),
    };
    if (coded_w, coded_h) != (width, height) || (coded_alpha && !alpha_canvas) {
        return Err("webp: coded frame dimensions/alpha disagree".into());
    }
    Ok(FirstFrame {
        x,
        y,
        width,
        height,
        extended_alpha,
        payload,
    })
}

#[cfg(all(test, feature = "webp-decode"))]
mod first_frame_tests {
    use super::*;
    // Independent valid synthetic WebP anim; expected first pixel from external decode: (90, 130, 180, 128).
    const OFFSET_BLEND_0: &[u8] = &[
        82, 73, 70, 70, 134, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88, 10, 0, 0, 0, 18, 0, 0, 0, 3,
        0, 0, 3, 0, 0, 65, 78, 73, 77, 6, 0, 0, 0, 255, 0, 0, 255, 0, 0, 65, 78, 77, 70, 42, 0, 0,
        0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 0, 86, 80, 56, 76, 17, 0, 0, 0, 47, 1,
        64, 0, 16, 7, 80, 193, 106, 149, 182, 128, 129, 136, 232, 127, 0, 0, 65, 78, 77, 70, 40, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 3, 0, 0, 100, 0, 0, 2, 86, 80, 56, 76, 15, 0, 0, 0, 47, 3,
        192, 0, 0, 7, 16, 209, 255, 254, 7, 34, 162, 255, 1, 0,
    ];
    // Independent valid synthetic WebP anim; expected first pixel from external decode: (90, 130, 180, 255).
    const OFFSET_OPAQUE: &[u8] = &[
        82, 73, 70, 70, 134, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88, 10, 0, 0, 0, 2, 0, 0, 0, 3,
        0, 0, 3, 0, 0, 65, 78, 73, 77, 6, 0, 0, 0, 255, 0, 0, 255, 0, 0, 65, 78, 77, 70, 42, 0, 0,
        0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 2, 86, 80, 56, 76, 17, 0, 0, 0, 47, 1,
        64, 0, 0, 7, 80, 193, 106, 149, 182, 255, 129, 136, 232, 127, 0, 0, 65, 78, 77, 70, 40, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 3, 0, 0, 100, 0, 0, 2, 86, 80, 56, 76, 15, 0, 0, 0, 47, 3,
        192, 0, 0, 7, 16, 209, 255, 254, 7, 34, 162, 255, 1, 0,
    ];
    // Independent valid synthetic WebP anim; expected first pixel from external decode: (90, 130, 180, 128).
    const OFFSET_LOSSY_ALPHA: &[u8] = &[
        82, 73, 70, 70, 178, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88, 10, 0, 0, 0, 18, 0, 0, 0, 3,
        0, 0, 3, 0, 0, 65, 78, 73, 77, 6, 0, 0, 0, 255, 0, 0, 255, 0, 0, 65, 78, 77, 70, 86, 0, 0,
        0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 2, 65, 76, 80, 72, 5, 0, 0, 0, 0, 128,
        128, 128, 128, 0, 86, 80, 56, 32, 48, 0, 0, 0, 240, 1, 0, 157, 1, 42, 2, 0, 2, 0, 0, 192,
        18, 37, 152, 2, 116, 186, 1, 248, 0, 4, 200, 0, 0, 254, 218, 38, 255, 234, 208, 249, 192,
        126, 90, 31, 185, 247, 255, 59, 6, 196, 187, 94, 0, 0, 0, 0, 65, 78, 77, 70, 40, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 3, 0, 0, 3, 0, 0, 100, 0, 0, 2, 86, 80, 56, 76, 15, 0, 0, 0, 47, 3, 192,
        0, 0, 7, 16, 209, 255, 254, 7, 34, 162, 255, 1, 0,
    ];
    // Independent valid synthetic WebP anim; expected first pixel from external decode: (90, 130, 180, 0).
    const OFFSET_HIDDEN: &[u8] = &[
        82, 73, 70, 70, 132, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88, 10, 0, 0, 0, 18, 0, 0, 0, 3,
        0, 0, 3, 0, 0, 65, 78, 73, 77, 6, 0, 0, 0, 255, 0, 0, 255, 0, 0, 65, 78, 77, 70, 40, 0, 0,
        0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 0, 86, 80, 56, 76, 16, 0, 0, 0, 47, 1,
        64, 0, 16, 7, 80, 193, 106, 149, 54, 2, 17, 209, 255, 0, 65, 78, 77, 70, 40, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 3, 0, 0, 3, 0, 0, 100, 0, 0, 2, 86, 80, 56, 76, 15, 0, 0, 0, 47, 3, 192, 0, 0,
        7, 16, 209, 255, 254, 7, 34, 162, 255, 1, 0,
    ];

    #[test]
    fn independently_encoded_offset_alpha_color_and_background() {
        for (data, inside, outside) in [
            (OFFSET_BLEND_0, [90, 130, 180, 128], [0, 0, 0, 0]),
            (OFFSET_OPAQUE, [90, 130, 180, 255], [0, 0, 0, 255]),
            (OFFSET_LOSSY_ALPHA, [90, 130, 180, 128], [0, 0, 0, 0]),
            (OFFSET_HIDDEN, [90, 130, 180, 0], [0, 0, 0, 0]),
        ] {
            let raster = decode_first_frame_bounded(data, data.len(), 16).unwrap();
            assert_eq!((raster.width, raster.height), (4, 4));
            for y in 0..4usize {
                for x in 0..4usize {
                    let expected = if x >= 2 && y >= 2 { inside } else { outside };
                    assert_eq!(&raster.pixels[(y * 4 + x) * 4..][..4], &expected);
                }
            }
            assert!(decode_first_frame_bounded(data, data.len(), 15).is_err());
            assert!(decode_first_frame_bounded(data, data.len() - 1, 16).is_err());
            assert!(decode_bounded(data, data.len(), 16).is_err()); // still policy remains
        }
    }
    fn add_chunk(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 != 0 {
            out.push(0);
        }
    }
    fn many_frames(n: usize) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
        add_chunk(&mut out, b"VP8X", &[0x12, 0, 0, 0, 1, 0, 0, 1, 0, 0]);
        add_chunk(&mut out, b"ANIM", &[0; 6]);
        let still = encode(2, 2, &[100; 16]).unwrap();
        let mut frame = vec![0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 2];
        frame.extend_from_slice(&still[12..]);
        for _ in 0..n {
            add_chunk(&mut out, b"ANMF", &frame);
        }
        let size = (out.len() - 8) as u32;
        out[4..8].copy_from_slice(&size.to_le_bytes());
        out
    }
    #[test]
    fn bounded_valid_animation_count_and_declared_area() {
        let four = many_frames(4);
        assert_eq!(
            decode_first_frame_bounded(&four, four.len(), 4)
                .unwrap()
                .pixels,
            [100; 16]
        );
        let five = many_frames(5);
        assert_eq!(
            decode_first_frame_bounded(&five, five.len(), 4)
                .err()
                .as_deref(),
            Some("webp: aggregate frame area exceeded")
        );
        let many = many_frames(129);
        assert_eq!(
            decode_first_frame_bounded(&many, many.len(), 1000)
                .err()
                .as_deref(),
            Some("webp: animation frame count exceeded")
        );
    }
}
