//! Blosc 1 frames. The caller supplies the exact decoded chunk budget.
use super::array::{check, R};

fn word(d: &[u8], p: usize) -> R<usize> {
    Ok(u32::from_le_bytes(
        d.get(p..)
            .and_then(|s| s.get(..4))
            .ok_or("Blosc word")?
            .try_into()
            .unwrap(),
    ) as usize)
}
fn byte(d: &mut &[u8]) -> R<usize> {
    let (&x, rest) = d.split_first().ok_or("short compressed block")?;
    *d = rest;
    Ok(x as usize)
}
fn extend(d: &mut &[u8], mut n: usize) -> R<usize> {
    loop {
        let add = byte(d)?;
        n = n.checked_add(add).ok_or("length overflow")?;
        if add != 255 {
            return Ok(n);
        }
    }
}
fn lz(mut d: &[u8], len: usize, lz4: bool) -> R<Vec<u8>> {
    let mut out = Vec::with_capacity(len);
    while !d.is_empty() {
        let mut token = byte(&mut d)?;
        if !lz4 && out.is_empty() {
            token &= 31
        }
        let (n, dist) = if lz4 || token < 32 {
            let mut n = if lz4 { token >> 4 } else { token + 1 };
            if lz4 && n == 15 {
                n = extend(&mut d, n)?
            }
            check(n <= len - out.len())?;
            let (literal, tail) = d.split_at_checked(n).ok_or("truncated literals")?;
            out.extend_from_slice(literal);
            d = tail;
            if !lz4 || d.is_empty() {
                continue;
            }
            let dist = byte(&mut d)? + 256 * byte(&mut d)?;
            let n = 4 + (token & 15);
            (if n == 19 { extend(&mut d, n)? } else { n }, dist)
        } else {
            let n = (token >> 5) + 2;
            let n = if n == 9 { extend(&mut d, n)? } else { n };
            let mut dist = ((token & 31) << 8) + byte(&mut d)? + 1;
            if dist == 8192 {
                dist += 256 * byte(&mut d)? + byte(&mut d)?
            }
            (n, dist)
        };
        check(dist > 0 && dist <= out.len() && n <= len - out.len())?;
        for _ in 0..n {
            out.push(out[out.len() - dist])
        }
    }
    check(out.len() == len)?;
    Ok(out)
}
fn unshuffle(src: &[u8], out: &mut [u8], width: usize, mode: u8) {
    let count = src.len() / width;
    if mode == 1 {
        for (i, p) in out.chunks_exact_mut(width).enumerate() {
            for (j, b) in p.iter_mut().enumerate() {
                *b = src[j * count + i]
            }
        }
    } else if mode == 4 && count % 8 == 0 {
        for (i, p) in out.chunks_exact_mut(width).enumerate() {
            for (j, b) in p.iter_mut().enumerate() {
                for bit in 0..8 {
                    *b |= ((src[(j * 8 + bit) * (count / 8) + i / 8] >> (i % 8)) & 1) << bit;
                }
            }
        }
    } else {
        out.copy_from_slice(src);
        return;
    }
    out[count * width..].copy_from_slice(&src[count * width..])
}
pub(super) fn decode(d: &[u8], size: usize) -> R<Vec<u8>> {
    check(
        d.len() >= 16
            && d[0] == 2
            && d[1] == 1
            && size > 0
            && word(d, 4)? == size
            && word(d, 12)? == d.len(),
    )?;
    let flags = d[2];
    let width = d[3] as usize;
    let block = word(d, 8)?;
    check(width != 0 && block != 0 && block <= size && flags & 8 == 0 && flags & 5 != 5)?;
    if flags & 2 != 0 {
        check(d.len() == 16 + size)?;
        return Ok(d[16..].to_vec());
    }
    let codec = flags >> 5;
    let count = size.div_ceil(block);
    check(matches!(codec, 0 | 1 | 3 | 4) && count <= 65536)?;
    // Blocks may be written out of order by a threaded compressor.
    let mut offsets = (0..count)
        .map(|i| Ok((word(d, 16 + 4 * i)?, i)))
        .collect::<R<Vec<_>>>()?;
    offsets.sort_unstable();
    check(offsets[0].0 == 16 + 4 * count)?;
    offsets.push((d.len(), count));
    let mut out = vec![0; size];
    for pair in offsets.windows(2) {
        let (start, i) = pair[0];
        let mut buf = d.get(start..pair[1].0).ok_or("block offset")?;
        let dest = &mut out[i * block..size.min((i + 1) * block)];
        let streams = if flags & 16 == 0 && dest.len() == block {
            width
        } else {
            1
        };
        check(dest.len() % streams == 0)?;
        let len = dest.len() / streams;
        let mut uncompressed = Vec::with_capacity(dest.len());
        for _ in 0..streams {
            let n = word(buf, 0)?;
            let (stream, rest) = buf[4..].split_at_checked(n).ok_or("truncated stream")?;
            buf = rest;
            if n == len {
                uncompressed.extend_from_slice(stream)
            } else if codec == 4 {
                let bytes = wirefold_zstd::decode(stream, len)?;
                check(bytes.len() == len)?;
                uncompressed.extend(bytes)
            } else if codec == 3 {
                uncompressed.extend(crate::png::zlib_decompress(stream, len)?)
            } else {
                uncompressed.extend(lz(stream, len, codec == 1)?)
            }
        }
        check(buf.is_empty() && uncompressed.len() == dest.len())?;
        unshuffle(&uncompressed, dest, width, flags & 5)
    }
    Ok(out)
}
