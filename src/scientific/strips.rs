//! Bounded TIFF strip and tile decoders. TIFF LZW is MSB-first with early
//! code-width changes. Reject dictionary references beyond the current table.
pub(super) fn decode(tag: usize, data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    match tag {
        1 if data.len() == limit => out.extend_from_slice(data),
        8 | 32946 => out = crate::png::zlib_decompress(data, limit)?,
        32773 => {
            let mut src = data;
            while let Some((&n, tail)) = src.split_first() {
                src = tail;
                if n == 128 {
                    continue;
                }
                let len = if n < 128 {
                    n as usize + 1
                } else {
                    257 - n as usize
                };
                if len > limit - out.len() {
                    return Err("PackBits overflow".into());
                }
                if n < 128 {
                    out.extend_from_slice(src.get(..len).ok_or("short PackBits run")?);
                    src = &src[len..];
                } else {
                    let (&v, rest) = src.split_first().ok_or("short PackBits repeat")?;
                    out.resize(out.len() + len, v);
                    src = rest
                }
            }
        }
        5 => {
            let mut dict = [(0usize, 0usize); 4096];
            let (mut next, mut bits, mut index, mut acc, mut have) = (258, 9, 0, 0usize, 0);
            let mut last = None;
            loop {
                while have < bits {
                    acc = (acc << 8) | usize::from(*data.get(index).ok_or("short LZW")?);
                    index += 1;
                    have += 8
                }
                have -= bits;
                let code = (acc >> have) & ((1 << bits) - 1);
                let pos = out.len();
                match code {
                    256 => {
                        next = 258;
                        bits = 9;
                        last = None;
                        continue;
                    }
                    257 => break,
                    0..=255 if pos < limit => out.push(code as u8),
                    258..=4095 if code <= next => {
                        let (start, len) = if code == next {
                            let x = last.ok_or("LZW prefix")?;
                            (x, pos - x + 1)
                        } else {
                            dict[code]
                        };
                        if len > limit - pos {
                            return Err("LZW overflow".into());
                        }
                        for j in 0..len {
                            out.push(out[start + j])
                        }
                    }
                    _ => return Err("bad TIFF LZW code".into()),
                }
                if let Some(start) = last {
                    if next < 4096 {
                        dict[next] = (start, pos - start + 1);
                        next += 1;
                        if next == (1 << bits) - 1 && bits < 12 {
                            bits += 1
                        }
                    }
                }
                last = Some(pos)
            }
        }
        _ => return Err("unsupported compression or bad strip length".into()),
    }
    if out.len() != limit {
        return Err("TIFF decoded length mismatch".into());
    }
    Ok(out)
}
pub(super) fn undo(row: &mut [u8], bytes: usize, predictor: usize, le: bool) {
    match predictor {
        2 => {
            for i in (bytes..row.len()).step_by(bytes) {
                let mut carry = 0;
                for k in 0..bytes {
                    let j = i + if le { k } else { bytes - 1 - k };
                    let sum = row[j] as u16 + row[j - bytes] as u16 + carry;
                    row[j] = sum as u8;
                    carry = sum >> 8;
                }
            }
        }
        3 => {
            for i in 1..row.len() {
                row[i] = row[i].wrapping_add(row[i - 1])
            }
            let src = row.to_vec();
            let width = row.len() / bytes;
            for (i, pixel) in row.chunks_exact_mut(bytes).enumerate() {
                for (j, b) in pixel.iter_mut().enumerate() {
                    *b = src[width * if le { bytes - 1 - j } else { j } + i]
                }
            }
        }
        _ => (),
    }
}
