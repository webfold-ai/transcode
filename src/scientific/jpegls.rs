//! ISO 14495-1, single-component JPEG-LS scans with the default preset.
use super::array::{check, R};
const J: [usize; 32] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 9, 10, 11, 12, 13,
    14, 15,
];
struct Bits<'a> {
    d: &'a [u8],
    b: u8,
    left: usize,
}
impl Bits<'_> {
    fn read(&mut self, n: usize) -> R<i32> {
        let mut v = 0;
        for _ in 0..n {
            if self.left == 0 {
                let (&b, rest) = self.d.split_first().ok_or("short JPEG-LS scan")?;
                self.left = if self.b == 255 {
                    check(b < 128)?;
                    7
                } else {
                    8
                };
                self.b = b;
                self.d = rest;
            }
            self.left -= 1;
            v = v * 2 + ((self.b >> self.left) & 1) as i32;
        }
        Ok(v)
    }
    fn golomb(&mut self, k: usize, limit: usize, qb: usize) -> R<i32> {
        let mut n = 0;
        while self.read(1)? == 0 {
            n += 1;
            check(n <= limit - qb - 1)?
        }
        let v = if n == limit - qb - 1 {
            1 + self.read(qb)?
        } else {
            ((n as i32) << k) + self.read(k)?
        };
        check(v <= 65536)?;
        Ok(v)
    }
}
#[derive(Clone, Copy)]
struct Context {
    a: i32,
    b: i32,
    c: i32,
    n: i32,
}
impl Context {
    fn k(&self, extra: i32) -> R<usize> {
        (0..=16)
            .find(|k| (self.n << k) >= self.a + extra)
            .ok_or("JPEG-LS Golomb parameter".into())
    }
    fn count(&mut self) {
        if self.n == 64 {
            self.a >>= 1;
            self.b >>= 1;
            self.n >>= 1
        }
        self.n += 1
    }
    fn error(&mut self, v: i32, correct: bool, step: i32) -> i32 {
        let mut e = if v & 1 == 0 { v / 2 } else { -((v + 1) / 2) };
        if correct && self.b * 2 <= -self.n {
            e = !e
        }
        self.a += e.abs();
        self.b += e * step;
        self.count();
        if self.b <= -self.n {
            self.b = (self.b + self.n).max(1 - self.n);
            self.c = (self.c - 1).max(-128)
        } else if self.b > 0 {
            self.b = (self.b - self.n).min(0);
            self.c = (self.c + 1).min(127)
        }
        e
    }
}
pub(super) fn decode(
    input: &[u8],
    w: usize,
    h: usize,
    bits: usize,
    near_syntax: bool,
) -> R<Vec<u8>> {
    let d = input.strip_suffix(&[0]).unwrap_or(input);
    let d = d.strip_suffix(&[255, 217]).ok_or("JPEG-LS end")?;
    check(
        (8..=16).contains(&bits)
            && d.len() >= 25
            && d.starts_with(b"\xff\xd8\xff\xf7\0\x0b")
            && d[6] as usize == bits
            && d[7..9] == (h as u16).to_be_bytes()
            && d[9..11] == (w as u16).to_be_bytes()
            && d[11] == 1
            && d[13..20] == [17, 0, 255, 218, 0, 8, 1]
            && d[20] == d[12]
            && d[21] == 0
            && d[23..25] == [0, 0],
    )?;
    let near = d[22] as i32;
    let max = (1i32 << bits) - 1;
    check(near <= max / 2 && (near > 0) == near_syntax)?;
    let step = 2 * near + 1;
    let range = (max + 2 * near) / step + 1;
    let qb = (range - 1).ilog2() as usize + 1;
    let limit = 2 * (bits + bits.max(8));
    let factor = (max.min(4095) + 128) / 256;
    let threshold = |x: i32, lo: i32| if x > max || x < lo { lo } else { x };
    let t1 = threshold(factor + 2 + 3 * near, near + 1);
    let t2 = threshold(4 * factor + 3 + 5 * near, t1);
    let t3 = threshold(17 * factor + 4 + 7 * near, t2);
    let quant = |g: i32| {
        g.signum()
            * [near + 1, t1, t2, t3]
                .iter()
                .filter(|&&x| g.abs() >= x)
                .count() as i32
    };
    let sample = |pred: i32, e: i32| {
        let mut v = pred + e * step;
        if v < -near {
            v += range * step
        } else if v > max + near {
            v -= range * step
        }
        v.clamp(0, max)
    };
    let mut ctx = [Context {
        a: ((range + 32) / 64).max(2),
        b: 0,
        c: 0,
        n: 1,
    }; 367];
    let mut run = 0usize;
    let mut prev = vec![0; w + 2];
    let mut row = prev.clone();
    let mut out = Vec::with_capacity(w * h * bits.div_ceil(8));
    let mut r = Bits {
        d: &d[25..],
        b: 0,
        left: 0,
    };
    for _ in 0..h {
        prev[w + 1] = prev[w];
        row[0] = prev[1];
        let mut x = 1;
        while x <= w {
            let (a, b, c, right) = (row[x - 1], prev[x], prev[x - 1], prev[x + 1]);
            let q = 81 * quant(right - b) + 9 * quant(b - c) + quant(c - a);
            if q != 0 {
                let sign = q.signum();
                let state = &mut ctx[q.unsigned_abs() as usize];
                let median = (a + b - c).clamp(a.min(b), a.max(b));
                let pred = (median + sign * state.c).clamp(0, max);
                let k = state.k(0)?;
                let v = r.golomb(k, limit, qb)?;
                row[x] = sample(pred, sign * state.error(v, k == 0 && near == 0, step));
            } else {
                while x <= w && r.read(1)? == 1 {
                    let n = (1 << J[run]).min(w + 1 - x);
                    row[x..x + n].fill(a);
                    x += n;
                    if n == 1 << J[run] {
                        run = (run + 1).min(31)
                    }
                }
                if x > w {
                    break;
                }
                let n = r.read(J[run])? as usize;
                check(x + n <= w)?;
                row[x..x + n].fill(a);
                x += n;
                let b = prev[x];
                let same = (a - b).abs() <= near;
                let kind = i32::from(same);
                let state = &mut ctx[365 + kind as usize];
                let k = state.k(kind * (state.n >> 1))?;
                let v = r.golomb(k, limit - J[run] - 1, qb)?;
                let mapped = v + kind;
                let magnitude = (mapped + 1) / 2;
                let e = if (mapped & 1 == 1) == (k != 0 || 2 * state.b >= state.n) {
                    -magnitude
                } else {
                    magnitude
                };
                state.a += (v + 1 - kind) / 2;
                state.b += i32::from(e < 0);
                state.count();
                row[x] = if same {
                    sample(a, e)
                } else {
                    sample(b, (b - a).signum() * e)
                };
                run = run.saturating_sub(1);
            }
            x += 1
        }
        for &v in &row[1..=w] {
            out.extend_from_slice(&v.to_le_bytes()[..bits.div_ceil(8)])
        }
        std::mem::swap(&mut prev, &mut row)
    }
    check(
        (r.d.is_empty() || r.b == 255 && r.d == [0]) && (r.b as usize) & ((1 << r.left) - 1) == 0,
    )?;
    Ok(out)
}
