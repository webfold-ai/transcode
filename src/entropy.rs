//! Canonical prefix lengths shared by raster encoders. Raise the minimum
//! weight on deep trees to meet the format limit without truncating codes.
use std::{cmp::Reverse, collections::BinaryHeap};
pub(crate) fn lengths(freq: &[u32], limit: u8) -> Vec<u8> {
    let n = freq.len();
    let mut floor = 1u64;
    loop {
        let mut heap = BinaryHeap::new();
        for (i, &v) in freq.iter().enumerate() {
            if v != 0 {
                heap.push(Reverse(((v as u64).max(floor), i)))
            }
        }
        let mut depth = vec![0; n];
        if heap.len() < 2 {
            depth[heap.pop().map_or(0, |Reverse((_, i))| i)] = 1;
            return depth;
        }
        debug_assert!(heap.len() <= 1usize << limit);
        let mut nodes = Vec::with_capacity(heap.len());
        while heap.len() > 1 {
            let Reverse((a, x)) = heap.pop().unwrap();
            let Reverse((b, y)) = heap.pop().unwrap();
            heap.push(Reverse((a + b, n + nodes.len())));
            nodes.push((x, y));
            depth.push(0)
        }
        for (i, (x, y)) in nodes.into_iter().enumerate().rev() {
            depth[x] = depth[n + i] + 1;
            depth[y] = depth[x]
        }
        depth.truncate(n);
        if depth.iter().all(|&d| d <= limit) {
            return depth;
        }
        floor *= 2;
    }
}
pub(crate) fn codes(lens: &[u8]) -> Vec<u32> {
    let mut next = [0; 17];
    for &n in lens {
        if n != 0 {
            next[n as usize] += 1
        }
    }
    let mut v = 0;
    for p in &mut next[1..] {
        let c = *p;
        *p = v;
        v = (v + c) * 2;
    }
    lens.iter()
        .map(|&n| {
            let p = &mut next[n as usize];
            let c = *p;
            *p += 1;
            c
        })
        .collect()
}

pub(crate) fn pack(mut a: &[u8]) -> Vec<(usize, u32, u32)> {
    let mut out = Vec::new();
    while let Some(&v) = a.first() {
        let mut n = a.iter().take_while(|&&w| w == v).count();
        a = &a[n..];
        if v == 0 {
            while n >= 11 {
                let k = n.min(138);
                out.push((18, (k - 11) as u32, 7));
                n -= k
            }
            if n >= 3 {
                out.push((17, (n - 3) as u32, 3));
                n = 0
            }
        } else {
            out.push((v as usize, 0, 0));
            n -= 1;
            while n >= 3 {
                let k = n.min(6);
                out.push((16, (k - 3) as u32, 2));
                n -= k
            }
        }
        for _ in 0..n {
            out.push((v as usize, 0, 0))
        }
    }
    out
}
