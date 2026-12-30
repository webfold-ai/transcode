//! Bounded, opt-in extraction of opaque metadata. Never copy it to a public thumbnail.
const LIMIT: usize = 4 * 1024 * 1024;
#[derive(Default, Debug, PartialEq)]
pub struct Metadata {
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
    pub icc: Option<Vec<u8>>,
}
fn put(dest: &mut Option<Vec<u8>>, src: &[u8]) -> Result<(), String> {
    if dest.is_some() || src.is_empty() || src.len() > LIMIT {
        return Err("invalid or duplicate metadata".into());
    }
    *dest = Some(src.to_vec());
    Ok(())
}
fn take<'a>(d: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
    let (a, b) = d.split_at_checked(n).ok_or("short metadata chunk")?;
    *d = b;
    Ok(a)
}
/// Inspect container headers only. This does not validate compressed image content.
pub fn read(mut data: &[u8]) -> Result<Metadata, String> {
    let mut out = Metadata::default();
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        data = &data[8..];
        loop {
            let n = u32::from_be_bytes(take(&mut data, 4)?.try_into().unwrap()) as usize;
            let block = take(&mut data, n.checked_add(4).ok_or("chunk overflow")?)?;
            if crate::png::crc32(block)
                != u32::from_be_bytes(take(&mut data, 4)?.try_into().unwrap())
            {
                return Err("bad metadata CRC".into());
            }
            let (tag, v) = block.split_at(4);
            match tag {
                b"eXIf" => put(&mut out.exif, v)?,
                b"iTXt" => {
                    if let Some(mut s) = v.strip_prefix(b"XML:com.adobe.xmp\0") {
                        let flags = take(&mut s, 2)?;
                        for _ in 0..2 {
                            let n = s.iter().position(|&a| a == 0).ok_or("missing separator")?;
                            take(&mut s, n + 1)?;
                        }
                        match flags {
                            [0, 0] => put(&mut out.xmp, s)?,
                            [1, 0] => put(&mut out.xmp, &crate::png::zlib_decompress(s, LIMIT)?)?,
                            _ => return Err("invalid XMP compression".into()),
                        }
                    }
                }
                b"iCCP" => {
                    let n = v.iter().position(|&a| a == 0).ok_or("invalid profile")?;
                    if !(1..=79).contains(&n) || v.get(n + 1) != Some(&0) || out.icc.is_some() {
                        return Err("invalid ICC header".into());
                    }
                    put(
                        &mut out.icc,
                        &crate::png::zlib_decompress(&v[n + 2..], LIMIT)?,
                    )?
                }
                b"IEND" => break,
                _ => {}
            }
        }
    } else if data.starts_with(b"\xff\xd8") {
        data = &data[2..];
        let mut parts = Vec::new();
        let mut total = 0;
        loop {
            if take(&mut data, 1)? != [255] {
                return Err("JPEG marker".into());
            }
            while data.first() == Some(&255) {
                data = &data[1..];
            }
            let m = take(&mut data, 1)?[0];
            if matches!(m, 0xda | 0xd9) {
                break;
            }
            if matches!(m, 1 | 0xd0..=0xd7) {
                continue;
            }
            let len = u16::from_be_bytes(take(&mut data, 2)?.try_into().unwrap()) as usize;
            let v = take(&mut data, len.checked_sub(2).ok_or("short APP segment")?)?;
            if m == 0xe1 {
                if let Some(x) = v.strip_prefix(b"Exif\0\0") {
                    put(&mut out.exif, x)?
                }
                if let Some(x) = v.strip_prefix(b"http://ns.adobe.com/xap/1.0/\0") {
                    put(&mut out.xmp, x)?
                }
            } else if m == 0xe2 {
                if let Some(mut x) = v.strip_prefix(b"ICC_PROFILE\0") {
                    let h = take(&mut x, 2)?;
                    let (i, n) = (h[0] as usize, h[1] as usize);
                    if parts.is_empty() {
                        parts.resize(n, None)
                    }
                    total += x.len();
                    if n != parts.len()
                        || i == 0
                        || i > n
                        || x.is_empty()
                        || total > LIMIT
                        || parts[i - 1].replace(x).is_some()
                    {
                        return Err("invalid ICC segments".into());
                    }
                }
            }
        }
        if total > 0 {
            let mut bytes = Vec::with_capacity(total);
            for x in parts {
                bytes.extend_from_slice(x.ok_or("missing ICC segment")?)
            }
            out.icc = Some(bytes)
        }
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        if data.len() - 8 != u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize {
            return Err("RIFF length".into());
        }
        data = &data[12..];
        while !data.is_empty() {
            let tag = take(&mut data, 4)?;
            let n = u32::from_le_bytes(take(&mut data, 4)?.try_into().unwrap()) as usize;
            let v = take(&mut data, n)?;
            take(&mut data, n & 1)?;
            match tag {
                b"EXIF" => put(&mut out.exif, v.strip_prefix(b"Exif\0\0").unwrap_or(v))?,
                b"XMP " => put(&mut out.xmp, v)?,
                b"ICCP" => put(&mut out.icc, v)?,
                _ => {}
            }
        }
    } else {
        return Err("unknown container".into());
    }
    Ok(out)
}
