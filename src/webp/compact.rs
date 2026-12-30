//! VP8L prefix codes and two-dimensional copies. Use two passes over the
//! input rather than holding four symbol streams in memory.
use super::BitWriter;
use crate::entropy::{codes, lengths, pack};
fn simple(b: &mut BitWriter, v: u32) {
    b.put(1, 2);
    b.put(u32::from(v > 1), 1);
    b.put(v, if v > 1 { 8 } else { 1 })
}
struct Book {
    length: Vec<u8>,
    code: Vec<u32>,
}
impl Book {
    fn new(b: &mut BitWriter, freq: &[u32]) -> Self {
        let mut length = lengths(freq, 15);
        let code = codes(&length);
        if length.iter().filter(|&&v| v != 0).count() == 1 {
            let k = length.iter().position(|&v| v != 0).unwrap();
            debug_assert!(k < 256);
            simple(b, k as u32);
            length[k] = 0
        } else {
            let runs = pack(&length);
            let mut f = [0; 19];
            for &(s, _, _) in &runs {
                f[s] += 1
            }
            if f.iter().filter(|&&x| x != 0).count() == 1 {
                f[0] = 1;
                f[1] = 1
            }
            let l = lengths(&f, 7);
            let c = codes(&l);
            let order = [
                17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
            ];
            let n = (1 + order.iter().rposition(|&i| l[i] != 0).unwrap()).max(4);
            b.put(0, 1);
            b.put((n - 4) as u32, 4);
            for &i in &order[..n] {
                b.put(l[i] as u32, 3)
            }
            b.put(0, 1);
            for (i, v, bits) in runs {
                b.put(c[i].reverse_bits() >> (32 - l[i]), l[i] as u32);
                b.put(v, bits)
            }
        }
        Self { length, code }
    }
    fn write(&self, b: &mut BitWriter, i: usize) {
        let n = self.length[i] as u32;
        if n != 0 {
            b.put(self.code[i].reverse_bits() >> (32 - n), n)
        }
    }
}
// Distance prefix 0 copies from above, prefix 1 from the preceding pixel.
fn visit(p: &[u8], w: usize, mut emit: impl FnMut(usize, usize, u32, u32)) {
    let mut i = 0;
    while i < p.len() {
        let mut best = 0;
        let mut dir = 0;
        for (k, d) in [w * 4, 4].into_iter().enumerate() {
            if i < d {
                continue;
            }
            let mut n = 0;
            while n < 4096
                && i + 4 * n < p.len()
                && p[i + 4 * n..i + 4 * n + 4] == p[i + 4 * n - d..i + 4 * n - d + 4]
            {
                n += 1
            }
            if n > best {
                best = n;
                dir = k
            }
        }
        if best >= 3 {
            let v = (best - 1) as u32;
            let bits = v.ilog2().saturating_sub(1);
            let s = 2 * bits + (v >> bits);
            emit(0, 256 + s as usize, v & ((1 << bits) - 1), bits);
            emit(4, dir, 0, 0);
            i += 4 * best
        } else {
            for (k, j) in [1, 0, 2, 3].into_iter().enumerate() {
                emit(k, p[i + j] as usize, 0, 0)
            }
            i += 4
        }
    }
}
fn candidate(w: u32, h: u32, p: &[u8], predict: bool) -> Vec<u8> {
    let mut b = BitWriter::default();
    b.put(47, 8);
    b.put(w - 1, 14);
    b.put(h - 1, 14);
    b.put(1, 4);
    if predict {
        // Predictor transform mode 1 (left). The subimage is constant.
        b.put(1, 1);
        b.put(0, 2);
        b.put(5, 3);
        b.put(0, 1);
        for v in [1, 0, 0, 255, 0] {
            simple(&mut b, v)
        }
    }
    b.put(0, 3);
    let mut f = [
        vec![0; 280],
        vec![0; 256],
        vec![0; 256],
        vec![0; 256],
        vec![0; 40],
    ];
    visit(p, w as usize, |k, i, _, _| f[k][i] += 1);
    let books = f.map(|freq| Book::new(&mut b, &freq));
    visit(p, w as usize, |k, i, v, n| {
        books[k].write(&mut b, i);
        b.put(v, n)
    });
    b.finish()
}
pub(super) fn encode(w: u32, h: u32, p: &[u8]) -> Vec<u8> {
    let raw = candidate(w, h, p, false);
    if raw.len() <= 32 {
        return raw;
    }
    let mut delta = p.to_vec();
    let stride = 4 * w as usize;
    for (i, v) in delta.iter_mut().enumerate() {
        let prev = if i < 4 {
            if i == 3 {
                255
            } else {
                0
            }
        } else if i % stride < 4 {
            p[i - stride]
        } else {
            p[i - 4]
        };
        *v = v.wrapping_sub(prev)
    }
    let pred = candidate(w, h, &delta, true);
    if pred.len() < raw.len() {
        pred
    } else {
        raw
    }
}
#[test]
fn compact_roundtrips() {
    use std::io::Cursor;
    for &(w, h) in &[(1, 1), (1, 4111), (257, 67), (512, 512)] {
        let p: Vec<_> = (0..w * h)
            .flat_map(|i| [(i % w) as u8, (i / w) as u8, 55, (i % 7) as u8])
            .collect();
        let d = super::encode(w, h, &p).unwrap();
        let mut a = image_webp::WebPDecoder::new(Cursor::new(&d)).unwrap();
        let mut actual = vec![0; p.len()];
        a.read_image(&mut actual).unwrap();
        assert_eq!(actual, p);
        if w > 1 {
            assert!(d.len() < p.len() / 8)
        }
    }
}
