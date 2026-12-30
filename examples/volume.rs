//! 128×128×16 i16 NIfTI-1 gzip ramp, sample = x+y+z. One process per mode.
//! cargo run --release --example volume -- reuse 2
use std::{hint::black_box, time::Instant};
use transcode::scientific::{nifti, nifti_slice};
const DATA: &[u8] = include_bytes!("../tests/volume/ramp.nii.gz");
const N: usize = 128 * 128 * 16;
fn run(reuse: bool) -> u64 {
    let reader = reuse.then(|| nifti(DATA, N).unwrap());
    let mut sum = 0;
    for z in 0..16 {
        let p = if let Some(v) = &reader {
            v.slice(z).unwrap()
        } else {
            nifti_slice(DATA, z, N).unwrap()
        };
        for (i, &v) in black_box(&p.samples).iter().enumerate() {
            assert_eq!(v, (i % 128 + i / 128 + z) as f64);
            sum += v as u64;
        }
    }
    sum
}
fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap();
    assert!(matches!(mode.as_str(), "reuse" | "reopen"));
    let n = args.next().unwrap().parse::<usize>().unwrap();
    assert!(matches!(n, 1 | 2 | 4));
    let reuse = mode == "reuse";
    let expected = run(reuse);
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..n {
            s.spawn(|| {
                for _ in 0..(12 / n) {
                    assert_eq!(run(reuse), expected);
                }
            });
        }
    });
    let seconds = t.elapsed().as_secs_f64();
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status
        .lines()
        .find(|l| l.starts_with("VmHWM"))
        .unwrap_or("RSS unavailable");
    println!(
        "VOLUME {mode} threads={n} Msamples/s={:.3} {peak} sum={expected}",
        12. * N as f64 / seconds / 1e6
    );
}
