//! MRC2014 scalar image stacks in file order. Map storage axes explicitly.
use super::{planes::plane, size, Plane};

pub struct Mrc<'a> {
    data: &'a [u8],
    kind: u8,
    bytes: usize,
    le: bool,
    dims: [usize; 3],
    /// Zero-based Cartesian axis for columns, rows and sections respectively.
    pub axes: [usize; 3],
    /// Start coordinates in storage order. Origin and cell are in Cartesian order.
    pub start: [i32; 3],
    pub origin: [f64; 3],
    pub cell: [f64; 3],
    pub angles: [f64; 3],
    pub sampling: [i32; 3],
}
impl Mrc<'_> {
    pub fn dimensions(&self) -> [usize; 3] {
        self.dims
    }
    pub fn section(&self, index: usize) -> Result<Plane, String> {
        let [w, h, d] = self.dims;
        if index >= d {
            return Err("MRC section out of bounds".into());
        }
        let n = w * h * self.bytes;
        plane(
            &self.data[index * n..(index + 1) * n],
            w,
            h,
            self.kind,
            self.bytes,
            self.le,
            w * h,
        )
    }
    /// Convert a file-relative grid coordinate to XYZ indices, including starts.
    /// Origin and unit cell metadata are independent, without guessing a convention.
    pub fn grid_xyz(&self, coords: [i32; 3]) -> [i64; 3] {
        let mut out = [0; 3];
        for (i, &c) in coords.iter().enumerate() {
            out[self.axes[i]] = i64::from(c) + i64::from(self.start[i]);
        }
        out
    }
}
/// Modes 0, 1, 2, 6 and 12. The limit covers every section together.
pub fn mrc(d: &[u8], limit: usize) -> Result<Mrc<'_>, String> {
    if d.len() < 1024 || &d[208..212] != b"MAP " {
        return Err("MRC header".into());
    }
    let le = match &d[212..214] {
        [68, 65 | 68] => true,
        [17, 17] => false,
        _ => return Err("MRC machine stamp".into()),
    };
    let int = |i: usize| {
        let a = d[4 * i..4 * i + 4].try_into().unwrap();
        if le {
            i32::from_le_bytes(a)
        } else {
            i32::from_be_bytes(a)
        }
    };
    let float = |i| f32::from_bits(int(i) as u32) as f64;
    let (kind, bytes) = match int(3) {
        0 => (b'i', 1),
        1 => (b'i', 2),
        2 => (b'f', 4),
        6 => (b'u', 2),
        12 => (b'f', 2),
        _ => return Err("unsupported MRC mode".into()),
    };
    let dims = [int(0), int(1), int(2)];
    if dims.iter().any(|&n| n <= 0) {
        return Err("MRC dimensions".into());
    }
    let dims = dims.map(|n| n as usize);
    let count = size(size(dims[0], dims[1], limit)?, dims[2], limit)?;
    let axes = [int(16), int(17), int(18)];
    let mut sorted = axes;
    sorted.sort_unstable();
    if sorted != [1, 2, 3] {
        return Err("MRC axis mapping".into());
    }
    let ext = usize::try_from(int(23)).map_err(|_| "MRC extension size")?;
    let data = d
        .get(1024 + ext..)
        .filter(|v| v.len() == count * bytes)
        .ok_or("MRC size")?;
    let cell = [float(10), float(11), float(12)];
    let angles = [float(13), float(14), float(15)];
    let origin = [float(49), float(50), float(51)];
    if cell
        .iter()
        .chain(&angles)
        .chain(&origin)
        .any(|v| !v.is_finite())
    {
        return Err("MRC invalid geometry".into());
    }
    Ok(Mrc {
        data,
        kind,
        bytes,
        le,
        dims,
        axes: axes.map(|n| n as usize - 1),
        start: [int(4), int(5), int(6)],
        sampling: [int(7), int(8), int(9)],
        cell,
        angles,
        origin,
    })
}
