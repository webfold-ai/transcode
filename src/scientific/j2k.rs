//! ISO 15444-1. Reversible, monochrome, single tile, one LRCP layer.
//! Each resolution's subbands must fit a single codeblock.
use super::array::{check, R};

// Annex C MQ probability estimates and state transitions.
const QE: [u32; 47] = [
    0x5601, 0x3401, 0x1801, 0x0ac1, 0x0521, 0x0221, 0x5601, 0x5401, 0x4801, 0x3801, 0x3001, 0x2401,
    0x1c01, 0x1601, 0x5601, 0x5401, 0x5101, 0x4801, 0x3801, 0x3401, 0x3001, 0x2801, 0x2401, 0x2201,
    0x1c01, 0x1801, 0x1601, 0x1401, 0x1201, 0x1101, 0x0ac1, 0x09c1, 0x08a1, 0x0521, 0x0441, 0x02a1,
    0x0221, 0x0141, 0x0111, 0x0085, 0x0049, 0x0025, 0x0015, 0x0009, 0x0005, 0x0001, 0x5601,
];
const MPS: [usize; 47] = [
    1, 2, 3, 4, 5, 38, 7, 8, 9, 10, 11, 12, 13, 29, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
    27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 45, 46,
];
const LPS: [usize; 47] = [
    1, 6, 9, 12, 29, 33, 6, 14, 14, 14, 17, 18, 20, 21, 14, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22,
    23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 46,
];
struct Mq<'a> {
    d: &'a [u8],
    a: u32,
    c: u32,
    n: u8,
    ctx: [(usize, bool); 19],
    pads: usize,
}
impl<'a> Mq<'a> {
    fn start(d: &'a [u8]) -> R<Self> {
        let mut ctx = [(0, false); 19];
        ctx[0].0 = 4;
        ctx[17].0 = 3;
        ctx[18].0 = 46;
        let mut r = Self {
            d,
            a: 32768,
            c: (*d.first().ok_or("empty codeblock")? as u32) << 16,
            n: 0,
            ctx,
            pads: 0,
        };
        r.load()?;
        r.c <<= 7;
        r.n -= 7;
        Ok(r)
    }
    fn load(&mut self) -> R<()> {
        let stuffed = self.d.first() == Some(&255);
        if !self.d.is_empty() {
            self.d = &self.d[1..]
        }
        let next = self.d.first().copied().unwrap_or(255);
        if self.d.is_empty() {
            self.pads += 1;
            check(self.pads <= 3)?
        } else if stuffed {
            check(next <= 143)?
        }
        self.n = if stuffed && !self.d.is_empty() { 7 } else { 8 };
        self.c = self.c.wrapping_add((next as u32) << (16 - self.n));
        Ok(())
    }
    fn bit(&mut self, id: usize) -> R<bool> {
        let (state, m) = self.ctx[id];
        let q = QE[state];
        self.a -= q;
        let low = self.c >> 16 < q;
        let lps = low ^ (self.a < q);
        if low {
            self.a = q
        } else {
            self.c -= q << 16;
            if self.a >= 32768 {
                return Ok(m);
            }
        }
        self.ctx[id] = if lps {
            (LPS[state], m ^ matches!(state, 0 | 6 | 14))
        } else {
            (MPS[state], m)
        };
        while self.a < 32768 {
            if self.n == 0 {
                self.load()?
            }
            self.n -= 1;
            self.a <<= 1;
            self.c <<= 1
        }
        Ok(m ^ lps)
    }
}
// Return significance context, sign context and predicted sign. The block has
// a one-sample zero border, independent of adjacent subbands.
fn context(v: &[i32], i: usize, s: usize, band: usize) -> (usize, usize, bool) {
    let count = |a: usize, b: usize| usize::from(v[a] != 0) + usize::from(v[b] != 0);
    let mut h = count(i - 1, i + 1);
    let mut b = count(i - s, i + s);
    let d = count(i - s - 1, i - s + 1) + count(i + s - 1, i + s + 1);
    if band == 1 {
        std::mem::swap(&mut h, &mut b)
    }
    let z = if band == 3 {
        match d {
            0 => (h + b).min(2),
            1 => 3 + (h + b).min(2),
            2 => 6 + usize::from(h + b > 0),
            _ => 8,
        }
    } else {
        match (h, b) {
            (0, 0) => d.min(2),
            (0, _) => 2 + b,
            (1, 0) => 5 + usize::from(d != 0),
            (1, _) => 7,
            _ => 8,
        }
    };
    let x = (v[i - 1].signum() + v[i + 1].signum()).signum();
    let y = (v[i - s].signum() + v[i + s].signum()).signum();
    let sc = if x == 0 { y.abs() } else { 3 + x * y };
    (z, 9 + sc as usize, x < 0 || (x == 0 && y < 0))
}
fn block(d: &[u8], w: usize, h: usize, band: usize, planes: usize) -> R<Vec<i32>> {
    let mut mq = Mq::start(d)?;
    let s = w + 2;
    let mut v = vec![0; (h + 2) * s];
    let mut visited = vec![false; v.len()];
    for p in (0..planes).rev() {
        visited.fill(false);
        // Propagate significance, refine magnitudes, then code the remaining positions.
        for pass in 0..3 {
            if p == planes - 1 && pass != 2 {
                continue;
            }
            for row in (1..=h).step_by(4) {
                for x in 1..=w {
                    let mut first = row;
                    let end = (row + 4).min(h + 1);
                    let mut implied = false;
                    if pass == 2
                        && end - row == 4
                        && (row..end).all(|y| {
                            let i = y * s + x;
                            v[i] == 0 && !visited[i] && context(&v, i, s, band).0 == 0
                        })
                    {
                        if !mq.bit(17)? {
                            continue;
                        }
                        first += 2 * usize::from(mq.bit(18)?) + usize::from(mq.bit(18)?);
                        implied = true;
                    }
                    for y in first..end {
                        let i = y * s + x;
                        if visited[i] || (v[i] != 0) != (pass == 1) {
                            continue;
                        }
                        let (z, sign, invert) = context(&v, i, s, band);
                        if pass == 1 {
                            let ctx = if v[i].abs() >> (p + 2) != 0 {
                                16
                            } else {
                                14 + usize::from(z != 0)
                            };
                            if mq.bit(ctx)? {
                                v[i] += v[i].signum() * (1 << p)
                            }
                        } else {
                            if pass == 0 && z == 0 {
                                continue;
                            }
                            if implied || mq.bit(z)? {
                                v[i] = if mq.bit(sign)? ^ invert {
                                    -(1 << p)
                                } else {
                                    1 << p
                                }
                            }
                            implied = false;
                            visited[i] = true
                        }
                    }
                }
            }
        }
    }
    Ok(v)
}

struct Header<'a> {
    d: &'a [u8],
    byte: u8,
    left: u8,
}
impl Header<'_> {
    fn read(&mut self, n: usize) -> R<usize> {
        let mut v = 0;
        for _ in 0..n {
            if self.left == 0 {
                self.left = if self.byte == 255 { 7 } else { 8 };
                self.byte = take(&mut self.d, 1)?[0];
                check(self.left == 8 || self.byte < 128)?;
            }
            self.left -= 1;
            v = 2 * v + usize::from((self.byte >> self.left) & 1);
        }
        Ok(v)
    }
    fn passes(&mut self) -> R<usize> {
        if self.read(1)? == 0 {
            return Ok(1);
        }
        if self.read(1)? == 0 {
            return Ok(2);
        }
        let x = self.read(2)?;
        if x < 3 {
            return Ok(x + 3);
        }
        let y = self.read(5)?;
        if y < 31 {
            return Ok(y + 6);
        }
        Ok(37 + self.read(7)?)
    }
}
fn take<'a>(d: &mut &'a [u8], n: usize) -> R<&'a [u8]> {
    let (v, rest) = d.split_at_checked(n).ok_or("short JPEG 2000")?;
    *d = rest;
    Ok(v)
}
fn word(d: &mut &[u8]) -> R<usize> {
    Ok(u16::from_be_bytes(take(d, 2)?.try_into().unwrap()) as usize)
}
fn segment<'a>(d: &mut &'a [u8], marker: usize) -> R<&'a [u8]> {
    check(word(d)? == marker)?;
    let n = word(d)?.checked_sub(2).ok_or("marker length")?;
    take(d, n)
}
fn lift(v: &mut [i32], tmp: &mut [i32]) {
    let n = v.len();
    if n < 2 {
        return;
    }
    let low = n.div_ceil(2);
    for i in 0..low {
        let a = v[low + i.saturating_sub(1)];
        let b = v[(low + i).min(n - 1)];
        tmp[2 * i] = v[i] - ((a + b + 2) >> 2)
    }
    for i in 0..n / 2 {
        tmp[2 * i + 1] = v[low + i] + ((tmp[2 * i] + tmp[(2 * i + 2).min(2 * (low - 1))]) >> 1)
    }
    v.copy_from_slice(&tmp[..n])
}
fn inverse(buf: &mut [i32], stride: usize, w: usize, h: usize) {
    let mut tmp = vec![0; w.max(h)];
    let mut col = vec![0; h];
    for y in 0..h {
        lift(&mut buf[y * stride..y * stride + w], &mut tmp)
    }
    for x in 0..w {
        for y in 0..h {
            col[y] = buf[y * stride + x]
        }
        lift(&mut col, &mut tmp);
        for y in 0..h {
            buf[y * stride + x] = col[y]
        }
    }
}
pub(super) fn decode(data: &[u8], w: usize, h: usize, bits: usize, signed: bool) -> R<Vec<u8>> {
    let mut d = data
        .strip_suffix(&[0])
        .unwrap_or(data)
        .strip_suffix(&[255, 217])
        .ok_or("JPEG 2000 EOC")?;
    check(word(&mut d)? == 0xff4f && (1..=16).contains(&bits))?;
    let size = segment(&mut d, 0xff51)?;
    check(
        size.len() == 39
            && size[10..18] == [0; 8]
            && size[26..34] == [0; 8]
            && size[34..36] == [0, 1]
            && size[37..] == [1, 1]
            && size[36] as usize == bits - 1 + 128 * usize::from(signed),
    )?;
    for i in [2, 18] {
        check(
            size[i..i + 4] == (w as u32).to_be_bytes()
                && size[i + 4..i + 8] == (h as u32).to_be_bytes(),
        )?
    }
    let cod = segment(&mut d, 0xff52)?;
    check(
        cod.len() == 10
            && cod[..5] == [0, 0, 0, 1, 0]
            && cod[8..] == [0, 1]
            && cod[6] as usize + cod[7] as usize <= 8,
    )?;
    let levels = cod[5] as usize;
    check(levels <= 5)?;
    let q = segment(&mut d, 0xff5c)?;
    check(q.len() == 2 + 3 * levels && q[0] & 31 == 0)?;
    while d.starts_with(&[255, 100]) {
        segment(&mut d, 0xff64)?;
    }
    let tile_len = d.len();
    let tile = segment(&mut d, 0xff90)?;
    check(
        tile.len() == 8
            && tile[..2] == [0, 0]
            && tile[6] == 0
            && tile[7] <= 1
            && tile[2..6] == (tile_len as u32).to_be_bytes()
            && word(&mut d)? == 0xff93,
    )?;
    let mut coeff = vec![0i32; w * h];
    for res in 0..=levels {
        let div = 1 << (levels - res);
        let rw = w.div_ceil(div);
        let rh = h.div_ceil(div);
        let mut header = Header {
            d,
            byte: 0,
            left: 0,
        };
        let mut blocks = vec![];
        let full = header.read(1)? == 1;
        for band in if res == 0 { 0usize..=0 } else { 1..=3 } {
            let (x, bw) = match band {
                0 => (0, rw),
                1 | 3 => (rw.div_ceil(2), rw / 2),
                _ => (0, rw.div_ceil(2)),
            };
            let (y, bh) = match band {
                0 => (0, rh),
                2 | 3 => (rh.div_ceil(2), rh / 2),
                _ => (0, rh.div_ceil(2)),
            };
            if bw == 0 || bh == 0 {
                continue;
            }
            check(bw <= 1 << (cod[6] + 2) && bh <= 1 << (cod[7] + 2))?;
            if !full || header.read(1)? == 0 {
                continue;
            }
            let idx = if res == 0 {
                1
            } else {
                1 + (res - 1) * 3 + band
            };
            let exp = (q[idx] >> 3) as usize;
            check(exp == bits + band.count_ones() as usize && q[idx] & 7 == 0)?;
            let mut planes = exp + (q[0] >> 5) as usize;
            while header.read(1)? == 0 {
                planes = planes.checked_sub(1).ok_or("zero planes")?
            }
            check((2..=21).contains(&planes))?;
            let passes = header.passes()?;
            check(passes == 3 * (planes - 1) - 2)?;
            let mut n = 3 + passes.ilog2() as usize;
            while header.read(1)? == 1 {
                n += 1;
                check(n <= 24)?
            }
            let len = header.read(n)?;
            blocks.push((band, x, y, bw, bh, planes - 1, len))
        }
        d = header.d;
        if header.byte == 255 {
            check(take(&mut d, 1)? == [0])?
        }
        for (band, x, y, bw, bh, planes, len) in blocks {
            let v = block(take(&mut d, len)?, bw, bh, band, planes)?;
            for row in 0..bh {
                let start = (row + 1) * (bw + 2) + 1;
                let dst = (row + y) * w + x;
                coeff[dst..dst + bw].copy_from_slice(&v[start..start + bw])
            }
        }
        if res > 0 {
            inverse(&mut coeff, w, rw, rh)
        }
    }
    check(d.is_empty())?;
    let bias = if signed { 0 } else { 1 << (bits - 1) };
    let mut out = Vec::with_capacity(w * h * bits.div_ceil(8));
    for x in coeff {
        let v = x + bias;
        check((-((1 << (bits - 1)) - bias)..(1 << (bits - 1)) + bias).contains(&v))?;
        out.extend_from_slice(&v.to_le_bytes()[..bits.div_ceil(8)])
    }
    Ok(out)
}
