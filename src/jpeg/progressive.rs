//! T.81 Annex G. Keep quantized coefficients between spectral scans. Consume
//! correction bits only for previously nonzero AC terms, including EOB runs.
use super::*;

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    left: u8,
    byte: u8,
}
impl Bits<'_> {
    fn bits(&mut self, n: u8) -> Result<u32, String> {
        let mut v = 0;
        for _ in 0..n {
            if self.left == 0 {
                self.byte = *self.data.get(self.pos).ok_or("truncated scan")?;
                self.pos += 1;
                if self.byte == 255 {
                    if self.data.get(self.pos) != Some(&0) {
                        return Err("short entropy data".into());
                    }
                    self.pos += 1;
                }
                self.left = 8;
            }
            self.left -= 1;
            v = v * 2 + u32::from((self.byte >> self.left) & 1);
        }
        Ok(v)
    }
    fn huff(&mut self, h: &HuffDec) -> Result<u8, String> {
        let mut code = 0;
        for n in 1..=16 {
            code = code * 2 + self.bits(1)? as i32;
            if code >= h.mincode[n] && code <= h.maxcode[n] {
                return h
                    .vals
                    .get((h.valptr[n] + code - h.mincode[n]) as usize)
                    .copied()
                    .ok_or("invalid Huffman index".into());
            }
        }
        Err("invalid Huffman code".into())
    }
    fn correct(&mut self, x: &mut i16, bit: i16) -> Result<(), String> {
        if self.bits(1)? != 0 && (*x & bit) == 0 {
            *x = x
                .checked_add(if *x < 0 { -bit } else { bit })
                .ok_or("coefficient overflow")?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Scans {
    blocks: Vec<Vec<[i16; 64]>>,
    levels: Vec<[u8; 64]>,
    count: usize,
}
struct Band {
    start: usize,
    end: usize,
    high: u8,
    low: u8,
}
impl Band {
    fn ac(
        &self,
        br: &mut Bits<'_>,
        table: &HuffDec,
        b: &mut [i16; 64],
        eob: &mut usize,
    ) -> Result<(), String> {
        let refine = self.high != 0;
        let bit = 1i16 << self.low;
        let mut k = self.start;
        while k <= self.end && *eob == 0 {
            let rs = br.huff(table)?;
            let mut run = rs >> 4;
            let size = rs & 15;
            if size == 0 && run != 15 {
                *eob = (1usize << run) + br.bits(run)? as usize;
                break;
            }
            if size > 10 || (refine && size > 1) {
                return Err("invalid AC length".into());
            }
            let value = if size == 0 {
                run = 16;
                0
            } else {
                i16::try_from(extend(br.bits(size)?, size.into()) << self.low)
                    .map_err(|_| "invalid AC value")?
            };
            while k <= self.end {
                let x = &mut b[ZIGZAG[k]];
                if *x != 0 && refine {
                    br.correct(x, bit)?;
                } else if run > 0 {
                    run -= 1;
                } else {
                    break;
                }
                k += 1;
                if size == 0 && run == 0 {
                    break;
                }
            }
            if run != 0 {
                return Err("invalid zero run".into());
            }
            if size != 0 {
                if k > self.end {
                    return Err("AC beyond band".into());
                }
                b[ZIGZAG[k]] = value;
                k += 1;
            }
        }
        if *eob != 0 {
            if refine {
                for &i in &ZIGZAG[k..=self.end] {
                    if b[i] != 0 {
                        br.correct(&mut b[i], bit)?;
                    }
                }
            }
            *eob -= 1;
        }
        Ok(())
    }
}
impl Scans {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn read(
        &mut self,
        data: &[u8],
        start: usize,
        header: &[u8],
        w: usize,
        h: usize,
        cs: &mut [Component],
        dc: &[Option<HuffDec>],
        ac: &[Option<HuffDec>],
        restart: usize,
    ) -> Result<usize, String> {
        self.count += 1;
        let n = header[0] as usize;
        if self.count > 128
            || n == 0
            || n > cs.len()
            || !matches!(cs.len(), 1 | 3 | 4)
            || header.len() != 4 + 2 * n
        {
            return Err("invalid scan count".into());
        }
        let s = &header[1 + 2 * n..];
        let band = Band {
            start: s[0] as usize,
            end: s[1] as usize,
            high: s[2] >> 4,
            low: s[2] & 15,
        };
        if band.start > band.end
            || band.end > 63
            || (band.start == 0 && band.end != 0)
            || (band.start != 0 && n != 1)
            || band.low > 13
            || (band.high != 0 && band.high != band.low + 1)
        {
            return Err("invalid progressive band".into());
        }
        let hm = cs.iter().map(|c| c.h as usize).max().unwrap();
        let vm = cs.iter().map(|c| c.v as usize).max().unwrap();
        let (mx, my) = (w.div_ceil(hm * 8), h.div_ceil(vm * 8));
        if self.blocks.is_empty() {
            let mut total = 0u64;
            for c in cs.iter_mut() {
                c.bw = mx * c.h as usize * 8;
                c.bh = my * c.v as usize * 8;
                total += (c.bw as u64) * (c.bh as u64);
                if total > 100_000_000 {
                    return Err("progressive coefficient budget".into());
                }
                self.blocks.push(vec![[0; 64]; c.bw * c.bh / 64]);
                self.levels.push([255; 64]);
            }
        }
        let mut ids = vec![];
        for sel in header[1..1 + 2 * n].chunks_exact(2) {
            let i = cs
                .iter()
                .position(|c| c.id == sel[0])
                .ok_or("unknown component")?;
            if ids.contains(&i) || (band.start > 0 && self.levels[i][0] == 255) {
                return Err("invalid component sequence".into());
            }
            for level in &mut self.levels[i][band.start..=band.end] {
                if *level != if band.high == 0 { 255 } else { band.high } {
                    return Err("inconsistent refinement".into());
                }
                *level = band.low;
            }
            ids.push(i);
        }
        let c = &cs[ids[0]];
        let (nx, ny) = if n == 1 {
            (
                (w * c.h as usize).div_ceil(8 * hm),
                (h * c.v as usize).div_ceil(8 * vm),
            )
        } else {
            (mx, my)
        };
        let mut br = Bits {
            data,
            pos: start,
            left: 0,
            byte: 0,
        };
        let mut pred = [0i32; 4];
        let mut eob = 0;
        for m in 0..nx * ny {
            if restart > 0 && m > 0 && m % restart == 0 {
                if eob != 0
                    || data.get(br.pos..br.pos + 2)
                        != Some(&[255, 208 + ((m / restart - 1) % 8) as u8])
                {
                    return Err("bad restart".into());
                }
                br.pos += 2;
                br.left = 0;
                pred = [0; 4];
            }
            for &i in &ids {
                let c = &cs[i];
                let (dx, dy) = if n == 1 {
                    (1, 1)
                } else {
                    (c.h as usize, c.v as usize)
                };
                for by in 0..dy {
                    for bx in 0..dx {
                        let j = (m / nx * dy + by) * (c.bw / 8) + m % nx * dx + bx;
                        let b = self.blocks[i].get_mut(j).ok_or("invalid block")?;
                        if band.start > 0 {
                            band.ac(
                                &mut br,
                                ac.get(c.ta as usize)
                                    .and_then(Option::as_ref)
                                    .ok_or("AC table")?,
                                b,
                                &mut eob,
                            )?;
                        } else if band.high == 0 {
                            let size = br.huff(
                                dc.get(c.td as usize)
                                    .and_then(Option::as_ref)
                                    .ok_or("DC table")?,
                            )?;
                            if size > 11 {
                                return Err("invalid DC length".into());
                            }
                            pred[i] += extend(br.bits(size)?, size.into());
                            b[0] = i16::try_from(i64::from(pred[i]) << band.low)
                                .map_err(|_| "invalid DC value")?;
                        } else {
                            b[0] |= (br.bits(1)? as i16) << band.low;
                        }
                    }
                }
            }
        }
        if eob != 0 || data.get(br.pos) != Some(&255) {
            return Err("invalid end of scan".into());
        }
        Ok(br.pos)
    }
    pub(super) fn finish(
        self,
        cs: &mut [Component],
        q: &[[u16; 64]; 4],
        basis: &[[f32; 8]; 8],
    ) -> Result<(), String> {
        if self.blocks.len() != cs.len() || self.levels.iter().any(|l| l[0] == 255) {
            return Err("missing DC scan".into());
        }
        for (c, blocks) in cs.iter_mut().zip(self.blocks) {
            let table = q
                .get(c.tq as usize)
                .filter(|t| !t.contains(&0))
                .ok_or("invalid quantization table")?;
            c.plane = vec![0; c.bw * c.bh];
            for (j, b) in blocks.iter().enumerate() {
                let a = std::array::from_fn(|k| b[k] as f32 * table[k] as f32);
                let spatial = idct8x8(&a, basis);
                let off = j / (c.bw / 8) * c.bw * 8 + j % (c.bw / 8) * 8;
                for k in 0..64 {
                    c.plane[off + k / 8 * c.bw + k % 8] = clamp_u8(spatial[k] + 128.);
                }
            }
        }
        Ok(())
    }
}
