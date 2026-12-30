//! HDF5 fixed numeric datasets. No plugin loading, references or external links.
use super::{array::*, Plane};
use std::collections::BTreeMap;
fn part(d: &[u8], i: usize, n: usize) -> R<&[u8]> {
    d.get(i..)
        .and_then(|s| s.get(..n))
        .ok_or_else(|| "short HDF5 field".into())
}
fn num(d: &[u8], i: usize, n: usize) -> R<usize> {
    check((1..=8).contains(&n))?;
    let mut b = [0; 8];
    b[..n].copy_from_slice(part(d, i, n)?);
    usize::try_from(u64::from_le_bytes(b)).map_err(|_| "HDF5 address overflow".into())
}
fn addr(d: &[u8], i: usize) -> R<usize> {
    num(d, i, 8)
}
fn tail(d: &[u8], i: usize) -> R<&[u8]> {
    d.get(i..).ok_or_else(|| "HDF5 offset".into())
}

type Messages<'a> = Vec<(u8, &'a [u8])>;
fn object(d: &[u8], offset: usize) -> R<Messages<'_>> {
    let obj = tail(d, offset)?;
    let modern = obj.starts_with(b"OHDR");
    let (mut buf, extra) = if modern {
        check(num(obj, 4, 1)? == 2)?;
        let flags = num(obj, 5, 1)?;
        let p = 6 + 16 * usize::from(flags & 32 != 0) + 4 * usize::from(flags & 16 != 0);
        let n = 1 << (flags & 3);
        (
            part(obj, p + n, num(obj, p, n)?)?,
            2 * usize::from(flags & 4 != 0),
        )
    } else {
        check(obj.first() == Some(&1))?;
        (part(obj, 16, num(obj, 8, 4)?)?, 0)
    };
    let mut pending = vec![];
    let mut messages = vec![];
    let mut budget = 4_194_304;
    loop {
        check(buf.len() <= budget)?;
        budget -= buf.len();
        let header = if modern { 4 + extra } else { 8 };
        while buf.len() >= header {
            check(messages.len() < 4096)?;
            let i = if modern { 1 } else { 2 };
            let id = num(buf, 0, i)?;
            let n = num(buf, i, 2)?;
            check(id <= 255 && buf[i + 2] & 2 == 0)?;
            let payload = part(buf, header, n)?;
            buf = &buf[header + n..];
            if id == 16 {
                let b = part(d, addr(payload, 0)?, addr(payload, 8)?)?;
                pending.push(if modern {
                    check(b.len() >= 8 && b.starts_with(b"OCHK"))?;
                    &b[4..b.len() - 4]
                } else {
                    b
                });
            }
            messages.push((id as u8, payload));
        }
        if let Some(b) = pending.pop() {
            buf = b
        } else {
            return Ok(messages);
        }
    }
}
fn one<'a>(v: &[(u8, &'a [u8])], id: u8) -> R<&'a [u8]> {
    let mut it = v.iter().filter(|(k, _)| *k == id);
    let data = it.next().ok_or("missing HDF5 message")?.1;
    check(it.next().is_none())?;
    Ok(data)
}
fn lookup(d: &[u8], v: &Messages<'_>, name: &str) -> R<usize> {
    let mut result = None;
    for &(id, b) in v {
        if id == 6 {
            check(num(b, 0, 1)? == 1)?;
            let flags = num(b, 1, 1)?;
            let mut p = 2;
            if flags & 8 != 0 {
                check(num(b, p, 1)? == 0)?;
                p += 1
            }
            p += 8 * usize::from(flags & 4 != 0) + usize::from(flags & 16 != 0);
            let n = 1 << (flags & 3);
            let len = num(b, p, n)?;
            p += n;
            if part(b, p, len)? == name.as_bytes() {
                check(result.replace(addr(b, p + len)?).is_none())?
            }
        } else if id == 17 {
            let t = tail(d, addr(b, 0)?)?;
            let heap = tail(d, addr(b, 8)?)?;
            check(t.starts_with(b"TREE\0\0") && heap.starts_with(b"HEAP"))?;
            let data = part(d, addr(heap, 24)?, addr(heap, 8)?)?;
            let n = num(t, 6, 2)?;
            check(n <= 256)?;
            for i in 0..n {
                let s = tail(d, addr(t, 32 + 16 * i)?)?;
                check(s.starts_with(b"SNOD\x01"))?;
                let k = num(s, 6, 2)?;
                check(k <= 256)?;
                for j in 0..k {
                    let p = 8 + 40 * j;
                    let key = tail(data, addr(s, p)?)?;
                    if key
                        .strip_prefix(name.as_bytes())
                        .is_some_and(|r| r.first() == Some(&0))
                    {
                        check(result.replace(addr(s, p + 8)?).is_none())?
                    }
                }
            }
        }
    }
    result.ok_or_else(|| "missing HDF5 hard link".into())
}
fn scalar(b: &[u8]) -> R<Scalar> {
    let bytes = num(b, 4, 4)?;
    let flags = num(b, 1, 3)?;
    check([1, 2, 4, 8].contains(&bytes) && num(b, 8, 2)? == 0 && num(b, 10, 2)? == bytes * 8)?;
    let kind = match b[0] & 15 {
        0 if flags & !9 == 0 => {
            if flags & 8 != 0 {
                b'i'
            } else {
                b'u'
            }
        }
        1 if (bytes == 4
            && flags & !1 == 0x1f20
            && part(b, 12, 8)? == [23, 8, 0, 23, 127, 0, 0, 0])
            || (bytes == 8
                && flags & !1 == 0x3f20
                && part(b, 12, 8)? == [52, 11, 0, 52, 255, 3, 0, 0]) =>
        {
            b'f'
        }
        _ => return Err("unsupported HDF5 numeric type".into()),
    };
    Ok(Scalar {
        kind,
        bytes,
        le: flags & 1 == 0,
    })
}
fn attributes(v: &Messages<'_>) -> R<[Option<f64>; 4]> {
    let mut attrs = [None; 4];
    for &(_, b) in v.iter().filter(|(id, _)| *id == 12) {
        let ver = num(b, 0, 1)?;
        check((1..=3).contains(&ver))?;
        let n = num(b, 2, 2)?;
        let t = num(b, 4, 2)?;
        let s = num(b, 6, 2)?;
        let mut p = if ver == 3 { 9 } else { 8 };
        let key = part(b, p, n)?
            .strip_suffix(&[0])
            .ok_or("HDF5 attribute name")?;
        let i = match key {
            b"scale_factor" => 0,
            b"add_offset" => 1,
            b"_FillValue" => 2,
            b"missing_value" => 3,
            b"_Unsigned" => return Err("packed unsigned NetCDF".into()),
            _ => continue,
        };
        check(attrs[i].is_none() && b[1] == 0)?;
        let pad = |len: usize| {
            if ver == 1 {
                len.next_multiple_of(8)
            } else {
                len
            }
        };
        p += pad(n);
        let ty = scalar(part(b, p, t)?)?;
        p += pad(t);
        let space = part(b, p, s)?;
        p += pad(s);
        let rank = num(space, 1, 1)?;
        check(rank == 0 || rank == 1 && addr(space, if space[0] == 1 { 8 } else { 4 })? == 1)?;
        let val = ty.read(part(b, p, ty.bytes)?, 1, 1)?.samples[0];
        check(i >= 2 || val.is_finite())?;
        attrs[i] = Some(val);
    }
    Ok(attrs)
}
fn filters(f: &[u8], width: usize) -> R<Vec<usize>> {
    let old = num(f, 0, 1)? == 1;
    check(old || f[0] == 2)?;
    let count = num(f, 1, 1)?;
    check(count <= 3)?;
    let mut ids = vec![];
    let mut p = if old { 8 } else { 2 };
    for _ in 0..count {
        let id = num(f, p, 2)?;
        let name = if old { num(f, p + 2, 2)? } else { 0 };
        p += if old { 8 } else { 6 };
        check(
            num(f, p - 2, 2)? == usize::from(id != 3)
                && matches!(id, 1..=3)
                && !ids.contains(&id)
                && !ids.contains(&3),
        )?;
        p += name;
        if id == 3 {
            ids.push(id);
            continue;
        }
        let value = num(f, p, 4)?;
        check(id != 2 || value == width)?;
        p += if old { 8 } else { 4 };
        ids.push(id);
    }
    Ok(ids)
}
fn fletcher(buf: &mut Vec<u8>) -> R<()> {
    let n = buf.len().checked_sub(4).ok_or("short Fletcher32")?;
    let (mut a, mut b) = (0xffffu32, 0xffffu32);
    for pair in buf[..n].chunks(2) {
        a += u16::from_le_bytes([pair[0], pair.get(1).copied().unwrap_or(0)]) as u32;
        a = (a & 65535) + (a >> 16);
        b += a;
        b = (b & 65535) + (b >> 16);
    }
    check(buf[n..n + 2] == (a as u16).to_be_bytes() && buf[n + 2..] == (b as u16).to_be_bytes())?;
    buf.truncate(n);
    Ok(())
}
fn record(r: &[u8], filtered: bool, size: usize) -> R<(usize, usize)> {
    let stride = r.len();
    let len = if filtered {
        check((13..=20).contains(&stride) && num(r, stride - 4, 4)? == 0)?;
        num(r, 8, stride - 12)?
    } else {
        check(stride == 8)?;
        size
    };
    Ok((addr(r, 0)?, len))
}
fn blocks(d: &[u8], layout: &[u8], a: &Array, ids: &[usize], first_grows: bool) -> R<Plane> {
    let rank = a.shape.len();
    let mut chunks = Vec::new();
    let mut records = BTreeMap::new();
    if layout[0] == 3 {
        check(num(layout, 2, 1)? == rank + 1)?;
        for i in 0..rank {
            chunks.push(num(layout, 11 + 4 * i, 4)?)
        }
        check(num(layout, 11 + 4 * rank, 4)? == a.ty.bytes)?;
        product(&chunks, 8_388_608)?;
        let mut pending = vec![(addr(layout, 3)?, None)];
        let mut visited = std::collections::BTreeSet::new();
        while let Some((at, expected)) = pending.pop() {
            check(visited.insert(at) && visited.len() <= 65536)?;
            let tree = tail(d, at)?;
            check(tree.starts_with(b"TREE\x01"))?;
            let level = num(tree, 5, 1)?;
            check(level <= 16 && expected.is_none_or(|v| level == v))?;
            let count = num(tree, 6, 2)?;
            check(count > 0 && count + pending.len() + visited.len() + records.len() <= 131072)?;
            for j in 0..count {
                let pos = 24 + j * (24 + rank * 8);
                if level != 0 {
                    pending.push((addr(tree, pos + 16 + rank * 8)?, Some(level - 1)));
                    continue;
                }
                let mut ordinal = 0;
                for (i, &step) in chunks.iter().enumerate() {
                    let x = addr(tree, pos + 8 + 8 * i)?;
                    check(x < a.shape[i] && x % step == 0)?;
                    ordinal = ordinal * a.shape[i].div_ceil(step) + x / step;
                }
                check(addr(tree, pos + 8 + 8 * rank)? == 0 && num(tree, pos + 4, 4)? == 0)?;
                check(
                    records
                        .insert(
                            ordinal,
                            (addr(tree, pos + 16 + 8 * rank)?, num(tree, pos, 4)?),
                        )
                        .is_none(),
                )?;
            }
        }
    } else {
        let flags = num(layout, 2, 1)?;
        check(
            matches!(layout[0], 4 | 5) && matches!(flags, 0 | 2) && num(layout, 3, 1)? == rank + 1,
        )?;
        let width = num(layout, 4, 1)?;
        check(matches!(width, 1 | 2 | 4 | 8))?;
        for i in 0..rank {
            chunks.push(num(layout, 5 + width * i, width)?)
        }
        check(num(layout, 5 + rank * width, width)? == a.ty.bytes)?;
        let size = product(&chunks, 8_388_608)? * a.ty.bytes;
        let p = 5 + width * (rank + 1);
        let kind = num(layout, p, 1)?;
        let filtered = !ids.is_empty();
        check(flags == 0 || (kind == 1 && filtered))?;
        let nblocks: usize = a
            .shape
            .iter()
            .zip(&chunks)
            .map(|(x, c)| x.div_ceil(*c))
            .product();
        match kind {
            1 => {
                check(nblocks == 1 && filtered == (flags == 2))?;
                let data = if filtered {
                    check(num(layout, p + 9, 4)? == 0)?;
                    (addr(layout, p + 13)?, addr(layout, p + 1)?)
                } else {
                    (addr(layout, p + 1)?, size)
                };
                records.insert(0, data);
            }
            2 => {
                check(!filtered)?;
                let start = addr(layout, p + 1)?;
                return a.chunks(&chunks, 0., |_, i, size| {
                    let pos = i
                        .checked_mul(size)
                        .and_then(|x| x.checked_add(start))
                        .ok_or("HDF5 offset")?;
                    Ok(Some(part(d, pos, size)?.to_vec()))
                });
            }
            4 => {
                // Leading unlimited dimension, default index geometry, inline, direct and secondary blocks.
                check(
                    first_grows
                        && part(layout, p + 1, 5)? == [32, 4, 4, 16, 10]
                        && nblocks <= 65536,
                )?;
                let offset = addr(layout, p + 6)?;
                let h = tail(d, offset)?;
                check(
                    h.starts_with(b"EAHD\0")
                        && num(h, 5, 1)? == usize::from(filtered)
                        && part(h, 7, 5)? == [32, 4, 16, 4, 10]
                        && addr(h, 44)? == nblocks,
                )?;
                let stride = num(h, 6, 1)?;
                let items = tail(d, addr(h, 60)?)?;
                check(
                    items.starts_with(b"EAIB\0")
                        && num(items, 5, 1)? == h[5] as usize
                        && addr(items, 6)? == offset,
                )?;
                for i in 0..nblocks.min(4) {
                    records.insert(
                        i,
                        record(part(items, 14 + i * stride, stride)?, filtered, size)?,
                    );
                }
                let mut base = 4;
                let ptr = 14 + 4 * stride;
                // Each tier doubles total capacity, alternating between wider
                // blocks and more blocks. The first six pointers are direct.
                for tier in 0usize..=12 {
                    if base >= nblocks {
                        break;
                    }
                    let start = (16 << tier) - 16;
                    let capacity = 16 << tier.div_ceil(2);
                    let count = 1 << (tier / 2);
                    let direct = [0, 1, 2, 4];
                    let (list, first) = if tier < 4 {
                        (tail(items, ptr)?, direct[tier])
                    } else {
                        let sb = tail(d, addr(items, ptr + 8 * (tier + 2))?)?;
                        check(
                            sb.starts_with(b"EASB\0")
                                && num(sb, 5, 1)? == h[5] as usize
                                && addr(sb, 6)? == offset
                                && num(sb, 14, 4)? == start,
                        )?;
                        (tail(sb, 18)?, 0)
                    };
                    for j in first..first + count {
                        if base >= nblocks {
                            break;
                        }
                        let data = tail(d, addr(list, j * 8)?)?;
                        check(
                            data.starts_with(b"EADB\0")
                                && num(data, 5, 1)? == h[5] as usize
                                && addr(data, 6)? == offset
                                && num(data, 14, 4)? == start + j * capacity,
                        )?;
                        for i in 0..capacity.min(nblocks - base) {
                            records.insert(
                                base + i,
                                record(part(data, 18 + i * stride, stride)?, filtered, size)?,
                            );
                        }
                        base += capacity
                    }
                }
            }
            3 => {
                let offset = addr(layout, p + 2)?;
                let h = tail(d, offset)?;
                check(h.starts_with(b"FAHD\0"))?;
                let n = addr(h, 8)?;
                let stride = num(h, 6, 1)?;
                check(n == nblocks && n <= 65536 && num(h, 5, 1)? == usize::from(filtered))?;
                let page = 1usize
                    .checked_shl(num(h, 7, 1)? as u32)
                    .ok_or("index page")?;
                let items = tail(d, addr(h, 16)?)?;
                check(
                    items.starts_with(b"FADB\0")
                        && num(items, 5, 1)? == h[5] as usize
                        && addr(items, 6)? == offset,
                )?;
                let pages = n.div_ceil(page);
                let bitmap = if pages > 1 {
                    part(items, 14, pages.div_ceil(8))?
                } else {
                    &[]
                };
                for i in 0..n {
                    let p = i / page;
                    // A paged data block has a header checksum and one checksum per page.
                    let extra = if pages > 1 {
                        check(bitmap[p / 8] & (128 >> (p % 8)) != 0)?;
                        bitmap.len() + 4 * (1 + p)
                    } else {
                        0
                    };
                    let r = part(items, 14 + extra + i * stride, stride)?;
                    records.insert(i, record(r, filtered, size)?);
                }
            }
            _ => return Err("unsupported chunk index".into()),
        }
    }
    a.chunks(&chunks, 0., |_, i, size| {
        let &(at, len) = records.get(&i).ok_or("absent HDF5 block")?;
        check(len <= size * 2 + 1024)?;
        let mut buf = part(d, at, len)?.to_vec();
        for &id in ids.iter().rev() {
            if id == 3 {
                fletcher(&mut buf)?
            } else if id == 1 {
                buf = crate::png::zlib_decompress(&buf, size)?
            } else {
                check(buf.len() == size)?;
                let count = size / a.ty.bytes;
                let mut out = vec![0; size];
                for (i, v) in buf.into_iter().enumerate() {
                    out[i % count * a.ty.bytes + i / count] = v
                }
                buf = out;
            }
        }
        Ok(Some(buf))
    })
}
/// Read a numeric HDF5 dataset by hard-link path. The limit covers the full dataset.
/// Returned values are raw samples, without NetCDF conventions.
pub fn hdf5_slice(d: &[u8], path: &str, index: usize, limit: usize) -> R<Plane> {
    read(d, path, index, limit, false)
}
pub(super) fn read(d: &[u8], path: &str, index: usize, limit: usize, netcdf: bool) -> R<Plane> {
    check(d.starts_with(b"\x89HDF\r\n\x1a\n") && path.len() <= 4096)?;
    let (root, eof) = match num(d, 8, 1)? {
        0 => {
            check(part(d, 13, 2)? == [8, 8] && addr(d, 24)? == 0)?;
            (addr(d, 64)?, addr(d, 40)?)
        }
        2 | 3 => {
            check(part(d, 9, 2)? == [8, 8] && addr(d, 12)? == 0)?;
            (addr(d, 36)?, addr(d, 28)?)
        }
        _ => return Err("unsupported HDF5 superblock".into()),
    };
    let d = part(d, 0, eof)?;
    let mut v = object(d, root)?;
    for (i, key) in path
        .strip_prefix('/')
        .unwrap_or(path)
        .split('/')
        .enumerate()
    {
        check(i < 16 && !matches!(key, "" | "." | ".."))?;
        v = object(d, lookup(d, &v, key)?)?
    }
    check(!v.iter().any(|(id, _)| matches!(id, 7 | 20)))?;
    let space = one(&v, 1)?;
    let rank = num(space, 1, 1)?;
    check((2..=16).contains(&rank) && (space[0] == 1 || space[0] == 2 && num(space, 3, 1)? == 1))?;
    let p = if space[0] == 1 { 8 } else { 4 };
    let shape = (0..rank)
        .map(|i| addr(space, p + 8 * i))
        .collect::<R<Vec<_>>>()?;
    let a = Array::new(shape, scalar(one(&v, 3)?)?, index, limit)?;
    let layout = one(&v, 8)?;
    let ids = if v.iter().any(|(id, _)| *id == 11) {
        filters(one(&v, 11)?, a.ty.bytes)?
    } else {
        vec![]
    };
    let mut plane = match num(layout, 1, 1)? {
        1 if layout[0] == 3 && ids.is_empty() => {
            a.contiguous(part(d, addr(layout, 2)?, addr(layout, 10)?)?)?
        }
        0 if layout[0] == 3 && ids.is_empty() => {
            a.contiguous(part(layout, 4, num(layout, 2, 2)?)?)?
        }
        2 => {
            let first_grows = num(space, 2, 1)? & 1 == 1
                && part(space, p + 8 * rank, 8)? == [255; 8]
                && part(space, p + 8 * (rank + 1), 8 * (rank - 1))?
                    == part(space, p + 8, 8 * (rank - 1))?;
            blocks(d, layout, &a, &ids, first_grows)?
        }
        _ => return Err("unsupported HDF5 layout".into()),
    };
    if netcdf {
        let [scale, offset, fill, missing] = attributes(&v)?;
        for x in &mut plane.samples {
            *x = if fill == Some(*x) || missing == Some(*x) {
                f64::NAN
            } else {
                *x * scale.unwrap_or(1.) + offset.unwrap_or(0.)
            }
        }
    }
    Ok(plane)
}
