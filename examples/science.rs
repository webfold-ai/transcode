//! cargo run --release --example science
use std::{hint::black_box, time::Instant};
use transcode::scientific::{npy, Plane};
fn main() {
    let n = 1024 * 1024;
    let input = Plane {
        width: 1024,
        height: 1024,
        samples: (0..n).map(|i| i as f64 - 300.).collect(),
    };
    let data = input.encode_npy().unwrap();
    assert_eq!(npy(&data, n).unwrap(), input);
    for _ in 0..5 {
        let t = Instant::now();
        for _ in 0..32 {
            black_box(npy(black_box(&data), n).unwrap());
        }
        println!(
            "f64 NPY {:.1} Msamples/s",
            32. * n as f64 / 1e6 / t.elapsed().as_secs_f64()
        );
    }
}
