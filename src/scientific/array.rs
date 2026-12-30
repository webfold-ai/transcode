use super::{planes::plane, size, Plane};
pub(super) type R<T> = Result<T, String>;
pub(super) fn check(ok: bool) -> R<()> {
    if ok {
        Ok(())
    } else {
        Err("invalid or unsupported scientific array".into())
    }
}
#[derive(Clone, Copy)]
pub(super) struct Scalar {
    pub kind: u8,
    pub bytes: usize,
    pub le: bool,
}
impl Scalar {
    pub fn read(self, d: &[u8], w: usize, h: usize) -> R<Plane> {
        plane(d, w, h, self.kind, self.bytes, self.le, w * h)
    }
}
pub(super) fn product(d: &[usize], limit: usize) -> R<usize> {
    let mut n = 1;
    for &x in d {
        check(x > 0 && x <= limit / n)?;
        n *= x
    }
    Ok(n)
}
pub(super) struct Array {
    pub shape: Vec<usize>,
    pub ty: Scalar,
    pub total: usize,
    pub w: usize,
    pub h: usize,
    pub index: usize,
}
impl Array {
    pub fn new(shape: Vec<usize>, ty: Scalar, index: usize, limit: usize) -> R<Self> {
        let k = shape.len();
        check((2..=16).contains(&k))?;
        let total = product(&shape, limit.min(25_000_000))?;
        let (w, h) = (shape[k - 1], shape[k - 2]);
        check(index < total / size(w, h, limit)?)?;
        check(matches!(
            (ty.kind, ty.bytes),
            (b'u' | b'i', 1 | 2 | 4 | 8) | (b'f', 2 | 4 | 8)
        ))?;
        Ok(Self {
            shape,
            ty,
            total,
            w,
            h,
            index,
        })
    }
    pub fn contiguous(&self, data: &[u8]) -> R<Plane> {
        let stride = self.w * self.h * self.ty.bytes;
        check(data.len() == self.total * self.ty.bytes)?;
        self.ty.read(
            &data[stride * self.index..stride * (self.index + 1)],
            self.w,
            self.h,
        )
    }
    /// Read only chunks touching one plane. Each decoded block is released before the next.
    pub fn chunks(
        &self,
        chunk: &[usize],
        fill: f64,
        mut get: impl FnMut(&[usize], usize, usize) -> R<Option<Vec<u8>>>,
    ) -> R<Plane> {
        let rank = self.shape.len();
        check(chunk.len() == rank)?;
        let block = product(chunk, 8_388_608)?;
        let mut key = vec![0; rank];
        let mut pos = self.index;
        let mut offset = 0;
        let mut step = 1;
        for i in (0..rank - 2).rev() {
            let n = pos % self.shape[i];
            pos /= self.shape[i];
            key[i] = n / chunk[i];
            offset += n % chunk[i] * step;
            step *= chunk[i];
        }
        let (cw, ch) = (chunk[rank - 1], chunk[rank - 2]);
        let tiles = self.w.div_ceil(cw) * self.h.div_ceil(ch);
        check(tiles <= 65536 && block <= 50_000_000 / tiles)?;
        let mut out = Plane {
            width: self.w,
            height: self.h,
            samples: vec![fill; self.w * self.h],
        };
        for y in (0..self.h).step_by(ch) {
            key[rank - 2] = y / ch;
            for x in (0..self.w).step_by(cw) {
                key[rank - 1] = x / cw;
                let mut ordinal = 0;
                for (i, &v) in key.iter().enumerate() {
                    ordinal = ordinal * self.shape[i].div_ceil(chunk[i]) + v
                }
                let bytes = block * self.ty.bytes;
                if let Some(d) = get(&key, ordinal, bytes)? {
                    check(d.len() == bytes)?;
                    let row = cw * self.ty.bytes;
                    let first = offset * ch * row;
                    let tile = self.ty.read(&d[first..first + ch * row], cw, ch)?;
                    let n = cw.min(self.w - x);
                    for j in 0..ch.min(self.h - y) {
                        let at = (y + j) * self.w + x;
                        out.samples[at..at + n].copy_from_slice(&tile.samples[j * cw..j * cw + n])
                    }
                }
            }
        }
        Ok(out)
    }
}
