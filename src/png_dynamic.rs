//! RFC 1951 dynamic block for bounded raster streams. Tokens use zero distance
//! for literals. Length and distance extra bits follow each canonical code.
use super::{dist_to_sym, length_to_sym, BitWriter};
use crate::entropy::pack;
use crate::entropy::{codes, lengths};
pub(super) fn encode(tokens: &[(u16, u16)]) -> Vec<u8> {
    let mut lf = [0; 286];
    let mut df = [0; 30];
    for &(v, d) in tokens {
        if d == 0 {
            lf[v as usize] += 1
        } else {
            lf[length_to_sym(v as usize).0 as usize] += 1;
            df[dist_to_sym(d as usize).0 as usize] += 1;
        }
    }
    lf[256] = 1;
    let mut ll = lengths(&lf, 15);
    let mut dl = lengths(&df, 15);
    while ll.last() == Some(&0) {
        ll.pop();
    }
    while dl.last() == Some(&0) {
        dl.pop();
    }
    let runs = pack(&[ll.as_slice(), dl.as_slice()].concat());
    let mut cf = [0; 19];
    for &(v, _, _) in &runs {
        cf[v] += 1
    }
    if cf.iter().filter(|&&v| v != 0).count() == 1 {
        cf[0] = 1;
        cf[1] = 1
    }
    let cl = lengths(&cf, 7);
    let cc = codes(&cl);
    let lc = codes(&ll);
    let dc = codes(&dl);
    let order = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let h = (1 + order.iter().rposition(|&v| cl[v] > 0).unwrap()).max(4);
    let mut b = BitWriter::new();
    b.bits(5, 3);
    b.bits((ll.len() - 257) as u32, 5);
    b.bits((dl.len() - 1) as u32, 5);
    b.bits((h - 4) as u32, 4);
    for &i in &order[..h] {
        b.bits(cl[i] as u32, 3)
    }
    for (i, x, n) in runs {
        b.huff(cc[i], cl[i] as u32);
        b.bits(x, n)
    }
    for &(v, d) in tokens {
        if d == 0 {
            b.huff(lc[v as usize], ll[v as usize] as u32)
        } else {
            let (s, n, x) = length_to_sym(v as usize);
            b.huff(lc[s as usize], ll[s as usize] as u32);
            b.bits(x, n as u32);
            let (s, n, x) = dist_to_sym(d as usize);
            b.huff(dc[s as usize], dl[s as usize] as u32);
            b.bits(x, n as u32)
        }
    }
    b.huff(lc[256], ll[256] as u32);
    b.finish()
}

#[test]
fn dynamic_stream_and_rotating_window() {
    let data: Vec<u8> = (0..280_000usize)
        .map(|i| (i.wrapping_mul(i / 65536 + 1) % 7) as u8)
        .collect();
    let stream = super::deflate(&data);
    assert_eq!(stream[0] & 7, 5);
    assert_eq!(super::inflate(&stream, data.len()).unwrap(), data);
}
