//! Classic NetCDF CDF-1 and CDF-2. No HDF5 filters, links or plugin loading.
use super::{planes::plane, size, Plane};
type R<T> = Result<T, String>;
fn require(ok: bool) -> R<()> {
    if ok {
        Ok(())
    } else {
        Err("invalid or unsupported NetCDF layout".into())
    }
}
fn ty(t: usize) -> R<(u8, usize)> {
    Ok(match t {
        1 => (b'i', 1),
        2 => (b'c', 1),
        3 => (b'i', 2),
        4 => (b'i', 4),
        5 => (b'f', 4),
        6 => (b'f', 8),
        _ => return Err("NetCDF type".into()),
    })
}
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let v = self.data[self.pos..]
            .get(..n)
            .ok_or("short NetCDF header")?;
        self.pos += n;
        Ok(v)
    }
    fn int(&mut self) -> R<usize> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()) as usize)
    }
    fn padded(&mut self, n: usize) -> R<&'a [u8]> {
        let bytes = self.take(n)?;
        self.take((4 - n % 4) % 4)?;
        Ok(bytes)
    }
    fn name(&mut self) -> R<&'a str> {
        let n = self.int()?;
        require((1..=1024).contains(&n))?;
        std::str::from_utf8(self.padded(n)?).map_err(|_| "NetCDF name".into())
    }
    fn list(&mut self, tag: usize) -> R<usize> {
        let t = self.int()?;
        let n = self.int()?;
        require((t == tag || t == 0 && n == 0) && n <= 4096)?;
        Ok(n)
    }
    fn attrs(&mut self, wanted: bool) -> R<[Option<f64>; 4]> {
        let mut attrs = [None; 4];
        for _ in 0..self.list(12)? {
            let name = self.name()?;
            let (kind, width) = ty(self.int()?)?;
            let count = self.int()?;
            let bytes = self.padded(count.checked_mul(width).ok_or("attribute overflow")?)?;
            if wanted {
                let index = match name {
                    "scale_factor" => 0,
                    "add_offset" => 1,
                    "_FillValue" => 2,
                    "missing_value" => 3,
                    "_Unsigned" if bytes.eq_ignore_ascii_case(b"true") => {
                        return Err("unsigned convention not supported".into())
                    }
                    _ => continue,
                };
                require(count == 1 && attrs[index].is_none())?;
                let v = plane(bytes, 1, 1, kind, width, false, 1)?.samples[0];
                require(index >= 2 || v.is_finite())?;
                attrs[index] = Some(v);
            }
        }
        Ok(attrs)
    }
}
/// Select a named numeric variable and flatten its leading indices in C order.
/// The limit is for all samples in that variable. Apply explicit missing/fill
/// markers before scale_factor and add_offset. No implicit CF coordinate mapping.
pub fn netcdf_slice(data: &[u8], name: &str, index: usize, limit: usize) -> R<Plane> {
    if data.starts_with(b"\x89HDF\r\n\x1a\n") {
        return super::hdf::read(data, name, index, limit, true);
    }
    let mut r = Cursor {
        data: &data[..data.len().min(4 * 1024 * 1024)],
        pos: 0,
    };
    let version = r.take(4)?;
    require(matches!(version, b"CDF\x01" | b"CDF\x02"))?;
    let records = r.int()?;
    require(records < u32::MAX as usize)?;
    let mut dims = Vec::new();
    for _ in 0..r.list(10)? {
        r.name()?;
        let n = r.int()?;
        require(n != 0 || !dims.contains(&0))?;
        dims.push(n)
    }
    r.attrs(false)?;
    let (mut record_count, mut stride, mut first_record, mut end_fixed) = (0, 0usize, None, 0usize);
    let mut selected = None;
    let mut min_offset = usize::MAX;
    for _ in 0..r.list(11)? {
        let wanted = r.name()? == name;
        let rank = r.int()?;
        require(rank <= 32)?;
        let mut shape = Vec::with_capacity(rank);
        let mut record = false;
        let mut count = 1usize;
        for j in 0..rank {
            let n = *dims.get(r.int()?).ok_or("invalid dimension id")?;
            if n == 0 {
                require(j == 0)?;
                record = true;
                shape.push(records)
            } else {
                count = count.checked_mul(n).ok_or("NetCDF sample count")?;
                shape.push(n)
            }
        }
        let attrs = r.attrs(wanted)?;
        let (kind, width) = ty(r.int()?)?;
        let vsize = r.int()?;
        let begin = if version[3] == 1 {
            r.int()?
        } else {
            usize::try_from(u64::from_be_bytes(r.take(8)?.try_into().unwrap()))
                .map_err(|_| "NetCDF offset overflow")?
        };
        require(begin % 4 == 0)?;
        min_offset = min_offset.min(begin);
        let bytes = count.checked_mul(width).ok_or("NetCDF size")?;
        let padded = bytes.checked_add(3).ok_or("NetCDF padding")? & !3;
        require(vsize == padded || record && vsize == bytes)?;
        if record {
            let start = *first_record.get_or_insert(begin);
            require(start.checked_add(stride) == Some(begin))?;
            stride = stride.checked_add(padded).ok_or("NetCDF record size")?;
            record_count += 1;
        } else {
            let end = begin.checked_add(bytes).ok_or("NetCDF offset")?;
            require(end <= data.len())?;
            end_fixed = end_fixed.max(end)
        }
        if wanted {
            require(
                selected.is_none()
                    && kind != b'c'
                    && rank >= 2
                    && shape[rank - 2] > 0
                    && shape[rank - 1] > 0,
            )?;
            let total = if record {
                count.checked_mul(records).ok_or("NetCDF records")?
            } else {
                count
            };
            require(total > 0 && total <= limit.min(25_000_000))?;
            selected = Some((
                shape[rank - 1],
                shape[rank - 2],
                total,
                begin,
                kind,
                width,
                bytes,
                attrs,
                record,
                rank,
            ));
        }
    }
    let (w, h, total, begin, kind, width, bytes, attrs, record, rank) =
        selected.ok_or("missing NetCDF variable")?;
    require(min_offset >= r.pos && first_record.is_none_or(|p| p >= end_fixed))?;
    let n = size(w, h, limit)?;
    require(index < total / n)?;
    let (scale, offset) = (attrs[0].unwrap_or(1.), attrs[1].unwrap_or(0.));
    let payload = data.get(begin..).ok_or("NetCDF variable offset")?;
    let mut result = if record {
        if record_count == 1 {
            stride = bytes
        }
        let last = (records - 1)
            .checked_mul(stride)
            .and_then(|v| v.checked_add(bytes))
            .ok_or("NetCDF record overflow")?;
        require(last <= payload.len())?;
        if rank == 2 && stride != bytes {
            let mut rows = Vec::with_capacity(n * width);
            for i in 0..records {
                rows.extend_from_slice(&payload[i * stride..i * stride + bytes])
            }
            plane(&rows, w, h, kind, width, false, limit)?
        } else {
            let k = index * n * width;
            let pos = k / bytes * stride + k % bytes;
            plane(
                &payload[pos..pos + n * width],
                w,
                h,
                kind,
                width,
                false,
                limit,
            )?
        }
    } else {
        let pos = index * n * width;
        plane(
            &payload[pos..pos + n * width],
            w,
            h,
            kind,
            width,
            false,
            limit,
        )?
    };
    for x in &mut result.samples {
        *x = if attrs[2..].contains(&Some(*x)) {
            f64::NAN
        } else {
            *x * scale + offset
        }
    }
    Ok(result)
}
