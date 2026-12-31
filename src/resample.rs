//! Offline mono speech conversion.
use std::f64::consts::PI;
/// Convert 48 kHz PCM to 16 kHz with a centred 193-tap Blackman low pass.
/// The cutoff is 7.5 kHz. Boundary samples use constant extension.
/// The output contains floor(input.len()/3) samples, aligned to input index zero.
#[must_use]
pub fn mono_48_to_16(input: &[f32]) -> Vec<f32> {
    static FILTER: std::sync::OnceLock<[f64; 193]> = std::sync::OnceLock::new();
    let h = FILTER.get_or_init(|| {
        let mut h: [f64; 193] = std::array::from_fn(|i| {
            let t = (i as f64 - 96.) * PI;
            let win = 0.42 + 0.5 * (t / 96.).cos() + 0.08 * (t / 48.).cos();
            win * if i == 96 {
                0.3125
            } else {
                (t * 0.3125).sin() / t
            }
        });
        let sum = h.iter().sum::<f64>();
        for v in &mut h {
            *v /= sum;
        }
        h
    });
    (0..input.len() / 3)
        .map(|j| {
            let c = j * 3;
            let sum = if c >= 96 && c + 96 < input.len() {
                input[c - 96..=c + 96]
                    .iter()
                    .zip(h)
                    .map(|(&x, &a)| f64::from(x) * a)
                    .sum::<f64>()
            } else {
                h.iter()
                    .enumerate()
                    .map(|(i, a)| {
                        f64::from(input[(c + i).saturating_sub(96).min(input.len() - 1)]) * a
                    })
                    .sum()
            };
            sum as f32
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edges() {
        for n in 0..201 {
            assert_eq!(mono_48_to_16(&vec![0.5; n]), vec![0.5; n / 3]);
        }
    }
    #[test]
    fn rejects_aliases() {
        for f in [1000., 12000., 15000.] {
            let x: Vec<_> = (0..4800)
                .map(|i| (2. * PI * f * f64::from(i) / 48000.).sin() as f32)
                .collect();
            let y = mono_48_to_16(&x);
            let power = y[32..1568].iter().map(|x| x * x).sum::<f32>() / 1536.;
            if f == 1000. {
                assert!((power - 0.5).abs() < 0.0001)
            } else {
                assert!(power < 1e-9)
            }
        }
    }
}
