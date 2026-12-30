//! RIFF multiplexing for the WebP subset consumed by the proxy.
use super::{
    lossless::LosslessDecoder,
    lossy::{encoder::encode_frame_lossy, Vp8Decoder},
};
use crate::png::Image;
const MAX_BYTES: usize = 64 << 20;

fn le24(s: &[u8]) -> u32 {
    u32::from_le_bytes([s[0], s[1], s[2], 0])
}
fn field(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes()[..3]);
}
fn size(w: u32, h: u32, cap: u64) -> Result<usize, String> {
    let n = u64::from(w) * u64::from(h);
    if n == 0 || n > cap.min(25_000_000) || w.max(h) > 16384 {
        return Err("WebP dimension limit".into());
    }
    Ok(n as usize)
}
fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], v: &[u8]) -> Result<(), String> {
    if v.len() > MAX_BYTES || out.len() + 8 + v.len() + (v.len() & 1) > MAX_BYTES {
        return Err("WebP output limit".into());
    }
    out.extend_from_slice(tag);
    out.extend_from_slice(&(v.len() as u32).to_le_bytes());
    out.extend_from_slice(v);
    if v.len() % 2 != 0 {
        out.push(0)
    }
    Ok(())
}
fn next<'a>(data: &mut &'a [u8]) -> Result<(&'a [u8], &'a [u8]), String> {
    let h = data.get(..8).ok_or("short WebP chunk")?;
    let n = u32::from_le_bytes(h[4..].try_into().unwrap()) as usize;
    let tail = &data[8..];
    let body = tail.get(..n).ok_or("bad WebP chunk length")?;
    *data = tail.get(n + (n & 1)..).ok_or("missing WebP pad")?;
    Ok((&h[..4], body))
}
fn alpha(p: &mut [u8], data: &[u8], w: u32, h: u32) -> Result<(), String> {
    let (&flags, payload) = data.split_first().ok_or("missing ALPH flags")?;
    if flags & 0xe2 != 0 {
        return Err("unsupported ALPH".into());
    }
    let mut values = Vec::new();
    let raw = if flags & 1 == 1 {
        values.resize(p.len(), 0);
        LosslessDecoder::new(payload)
            .decode_frame(w, h, true, &mut values)
            .map_err(|_| "bad compressed ALPH")?;
        for i in 0..p.len() / 4 {
            values[i] = values[i * 4 + 1]
        }
        &values[..p.len() / 4]
    } else {
        payload
    };
    if raw.len() != p.len() / 4 {
        return Err("ALPH length".into());
    }
    let w = w as usize;
    for (i, &a) in raw.iter().enumerate() {
        let get = |k| i32::from(p[4 * k + 3]);
        let pred = match (flags >> 2) & 3 {
            0 => 0,
            _ if i == 0 => 0,
            _ if i < w => get(i - 1),
            _ if i % w == 0 => get(i - w),
            1 => get(i - 1),
            2 => get(i - w),
            _ => (get(i - 1) + get(i - w) - get(i - w - 1)).clamp(0, 255),
        };
        p[4 * i + 3] = a.wrapping_add(pred as u8);
    }
    Ok(())
}
fn dimensions(tag: &[u8], body: &[u8]) -> Result<(u32, u32), String> {
    match tag {
        b"VP8L" if body.len() >= 5 && body[0] == 47 && body[4] >> 5 == 0 => {
            let d = u32::from_le_bytes(body[1..5].try_into().unwrap());
            Ok(((d & 16383) + 1, ((d >> 14) & 16383) + 1))
        }
        b"VP8 " if body.len() >= 10 && body[0] & 17 == 16 && body[3..6] == [157, 1, 42] => Ok((
            u16::from_le_bytes([body[6], body[7]]) as u32 & 16383,
            u16::from_le_bytes([body[8], body[9]]) as u32 & 16383,
        )),
        _ => Err("invalid WebP frame".into()),
    }
}
fn pixels(
    tag: &[u8],
    body: &[u8],
    a: Option<&[u8]>,
    cap: u64,
    expected: Option<(u32, u32)>,
) -> Result<Image, String> {
    let (width, height) = dimensions(tag, body)?;
    if expected.is_some_and(|wh| wh != (width, height)) {
        return Err("WebP frame size mismatch".into());
    }
    let n = size(width, height, cap)?;
    let mut pixels = vec![255; 4 * n];
    if tag == b"VP8L" {
        if a.is_some() {
            return Err("ALPH with VP8L".into());
        }
        LosslessDecoder::new(body)
            .decode_frame(width, height, false, &mut pixels)
            .map_err(|_| "invalid VP8L")?;
    } else {
        Vp8Decoder::decode_frame(body)
            .map_err(|_| "invalid VP8")?
            .rgba(&mut pixels);
        if let Some(a) = a {
            alpha(&mut pixels, a, width, height)?
        }
    }
    Ok(Image {
        width,
        height,
        pixels,
    })
}
/// Return the first displayed frame on a transparent canvas, ignoring optional background hints.
pub fn decode(data: &[u8], max_pixels: u64) -> Result<Image, String> {
    if data.len() < 12
        || data.len() > MAX_BYTES
        || &data[..4] != b"RIFF"
        || &data[8..12] != b"WEBP"
        || u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize != data.len() - 8
    {
        return Err("WebP envelope".into());
    }
    let mut src = &data[12..];
    let (mut canvas, mut a, mut decoded) = (None, None, None);
    let (mut animated, mut anim_header) = (false, false);
    while !src.is_empty() {
        let first = src.len() == data.len() - 12;
        let (tag, body) = next(&mut src)?;
        match tag {
            b"VP8X" if first && body.len() == 10 => {
                let wh = (le24(&body[4..]) + 1, le24(&body[7..]) + 1);
                size(wh.0, wh.1, max_pixels)?;
                canvas = Some(wh);
                animated = body[0] & 2 != 0;
            }
            b"ANIM" if animated && !anim_header && body.len() == 6 => anim_header = true,
            b"ANMF" if anim_header && body.len() >= 16 => {
                let (width, height) = canvas.ok_or("missing WebP canvas")?;
                let (x, y) = (le24(body) * 2, le24(&body[3..]) * 2);
                let (w, h) = (le24(&body[6..]) + 1, le24(&body[9..]) + 1);
                if x + w > width || y + h > height || body[15] & !3 != 0 {
                    return Err("WebP frame bounds".into());
                }
                let mut sub = &body[16..];
                let mut frame = next(&mut sub)?;
                let alpha = if frame.0 == b"ALPH" {
                    let v = frame.1;
                    frame = next(&mut sub)?;
                    Some(v)
                } else {
                    None
                };
                if dimensions(frame.0, frame.1)? != (w, h) {
                    return Err("WebP frame dimensions".into());
                }
                if decoded.is_none() {
                    let img = pixels(frame.0, frame.1, alpha, max_pixels, Some((w, h)))?;
                    if (w, h) == (width, height) {
                        decoded = Some(img)
                    } else {
                        let mut buf = vec![0; size(width, height, max_pixels)? * 4];
                        for (j, row) in img.pixels.chunks_exact(w as usize * 4).enumerate() {
                            let pos = ((j + y as usize) * width as usize + x as usize) * 4;
                            buf[pos..pos + row.len()].copy_from_slice(row)
                        }
                        decoded = Some(Image {
                            width,
                            height,
                            pixels: buf,
                        })
                    }
                }
            }
            b"ALPH" if !animated && canvas.is_some() && a.is_none() && decoded.is_none() => {
                a = Some(body)
            }
            b"VP8 " | b"VP8L" if !animated && decoded.is_none() => {
                decoded = Some(pixels(tag, body, a.take(), max_pixels, canvas)?)
            }
            b"VP8X" | b"ANIM" | b"ANMF" | b"ALPH" | b"VP8 " | b"VP8L" => {
                return Err("misplaced WebP chunk".into())
            }
            _ => {}
        }
    }
    decoded.ok_or("missing WebP frame".into())
}
fn header(out: &mut Vec<u8>, w: u32, h: u32, flags: u8) -> Result<(), String> {
    let mut v = vec![flags, 0, 0, 0];
    field(&mut v, w - 1);
    field(&mut v, h - 1);
    chunk(out, b"VP8X", &v)
}
fn finish(mut out: Vec<u8>) -> Vec<u8> {
    let size = out.len() as u32 - 8;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    out
}
fn valid(img: &Image) -> Result<bool, String> {
    if size(img.width, img.height, 25_000_000)? * 4 != img.pixels.len() {
        return Err("invalid WebP RGBA buffer".into());
    }
    Ok(img.pixels.chunks_exact(4).any(|p| p[3] != 255))
}
// Headerless VP8L green plane with a single distance (the preceding pixel).
// The first 232 symbols use 8 bits, the remaining 48 use 9. The tree is complete.
fn compressed_alpha(samples: &[u8]) -> Vec<u8> {
    let mut b = super::BitWriter::default();
    b.put(0, 3); // transforms, cache and meta-prefix flags
    b.put(0, 1);
    b.put(9, 4);
    for i in 0..13 {
        b.put(u32::from(i == 11 || i == 12), 3)
    }
    b.put(0, 1);
    for i in 0..280 {
        b.put(u32::from(i >= 232), 1)
    }
    for symbol in [0, 0, 0, 1] {
        b.put(1, 3);
        b.put(symbol, 1)
    }
    let code = |b: &mut super::BitWriter, k: u32| {
        if k < 232 {
            b.put(k.reverse_bits() >> 24, 8)
        } else {
            b.put((k + 232).reverse_bits() >> 23, 9)
        }
    };
    let mut i = 0;
    while i < samples.len() {
        let x = samples[i];
        code(&mut b, x as u32);
        i += 1;
        let mut end = i;
        while end < samples.len() && samples[end] == x {
            end += 1
        }
        while i < end {
            let n = (end - i).min(4096) as u32;
            let v = n - 1;
            if v < 4 {
                code(&mut b, v + 256)
            } else {
                let extra = v.ilog2() - 1;
                code(&mut b, 256 + 2 * extra + (v >> extra));
                b.put(v & ((1 << extra) - 1), extra);
            }
            i += n as usize;
        }
    }
    b.finish()
}

fn lossy(out: &mut Vec<u8>, img: &Image, quality: u8, alpha: bool) -> Result<(), String> {
    if quality > 100 || img.width.max(img.height) > 16383 {
        return Err("invalid VP8 parameters".into());
    }
    if alpha {
        let mut a = vec![0];
        a.extend(img.pixels.chunks_exact(4).map(|p| p[3]));
        let compressed = compressed_alpha(&a[1..]);
        if compressed.len() < a.len() - 1 {
            a.truncate(1);
            a[0] = 1;
            a.extend(compressed);
        }
        chunk(out, b"ALPH", &a)?
    }
    let mut v = Vec::new();
    encode_frame_lossy(&mut v, &img.pixels, img.width, img.height, quality)
        .map_err(|_| "VP8 encoding failed")?;
    chunk(out, b"VP8 ", &v)
}
pub fn encode_lossy(image: &Image, quality: u8) -> Result<Vec<u8>, String> {
    let a = valid(image)?;
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    if a {
        header(&mut out, image.width, image.height, 16)?
    }
    lossy(&mut out, image, quality, a)?;
    Ok(finish(out))
}
/// Encode full-canvas frames with source replacement. None selects VP8L.
/// Durations use milliseconds and a loop count of zero requests indefinite playback.
pub fn encode_animation(
    frames: &[(&Image, u32)],
    loops: u16,
    quality: Option<u8>,
) -> Result<Vec<u8>, String> {
    let &(first, _) = frames.first().ok_or("empty animation")?;
    let (w, h) = (first.width, first.height);
    if frames.len() > 4096 || size(w, h, 25_000_000)? as u64 * frames.len() as u64 > 64_000_000 {
        return Err("animation budget".into());
    }
    let mut alpha = false;
    for &(img, ms) in frames {
        if img.width != w || img.height != h || !(1..=0xffffff).contains(&ms) {
            return Err("inconsistent animation".into());
        }
        alpha |= valid(img)?;
    }
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    header(&mut out, w, h, if alpha { 18 } else { 2 })?;
    let mut anim = [0; 6];
    anim[4..].copy_from_slice(&loops.to_le_bytes());
    chunk(&mut out, b"ANIM", &anim)?;
    for &(img, ms) in frames {
        let mut v = vec![0; 6];
        field(&mut v, w - 1);
        field(&mut v, h - 1);
        field(&mut v, ms);
        v.push(2);
        if let Some(q) = quality {
            lossy(&mut v, img, q, valid(img)?)?
        } else {
            let encoded = super::encode(w, h, &img.pixels)?;
            v.extend_from_slice(&encoded[12..])
        }
        chunk(&mut out, b"ANMF", &v)?;
    }
    Ok(finish(out))
}
