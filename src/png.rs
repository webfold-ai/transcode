// ═══════════════════════════════════════════════════════════════════════════
// png.rs — sovereign PNG codec (decode + encode), std-only, zero dependencies
// ═══════════════════════════════════════════════════════════════════════════
// A from-scratch PNG implementation in the same spirit as flac.rs: real
// bitstream work, no external crates. Includes a complete DEFLATE inflate
// (stored / fixed-Huffman / dynamic-Huffman) and a DEFLATE deflate (greedy
// LZ77 with hash chains + fixed Huffman), the zlib wrapper (Adler-32), PNG
// chunk parsing/writing (CRC-32), and all five scanline filters.
//
// Scope: 8-bit channel depth plus packed 1/2/4-bit grayscale/indexed samples, non-interlaced. Decodes color types
// 0 (grayscale), 2 (RGB), 3 (palette), 4 (gray+alpha), 6 (RGBA). Encodes
// 2 (RGB) and 6 (RGBA). Output is canonical 8-bit RGBA in `Image::pixels`.
//
// NOTE ON THE SANGUINE FRAMING: DEFLATE's LZ77 match-finding and Huffman
// coding are data-dependent and are NOT affine recurrences, so the
// "x = B/U closed form" / "loop collapses to O(1)" results in
// proof/Substrate/StationaryPhase/{AffineLoopCollapse,SpinorLoop}.lean give
// no leverage here — confirmed by reading those proofs in full. This is the
// same honest entropy-coding work flac.rs does. The one framework result with
// real bearing (affine prefix scan ≡ left-fold, compose_assoc) would only
// apply to a summed-area-table pass, not to compression.
// ═══════════════════════════════════════════════════════════════════════════

/// A decoded image: 8-bit RGBA, row-major, `width*height*4` bytes.
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// RGBA8, contiguous, length = width*height*4.
    pub pixels: Vec<u8>,
}

// ─────────────────────────────────────────────────────────────────────────
// CRC-32 (PNG chunk CRC, IEEE 802.3 polynomial 0xEDB88320, reflected)
// ─────────────────────────────────────────────────────────────────────────

fn crc32_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
}

fn crc32(data: &[u8]) -> u32 {
    let t = crc32_table();
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = t[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

// ─────────────────────────────────────────────────────────────────────────
// Adler-32 (zlib check value)
// ─────────────────────────────────────────────────────────────────────────

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    // Process in chunks to bound the modulo frequency.
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += byte as u32;
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

// ─────────────────────────────────────────────────────────────────────────
// DEFLATE — bit reader (LSB-first), Huffman, inflate
// ─────────────────────────────────────────────────────────────────────────

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u32,
    nbits: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            pos: 0,
            acc: 0,
            nbits: 0,
        }
    }
    /// Read `n` bits, LSB-first (DEFLATE convention). `n` ≤ 16 in practice.
    fn bits(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        while self.nbits < n {
            if self.pos >= self.data.len() {
                return Err("DEFLATE: unexpected end of stream".into());
            }
            self.acc |= (self.data[self.pos] as u32) << self.nbits;
            self.pos += 1;
            self.nbits += 8;
        }
        let mask = if n >= 32 { u32::MAX } else { (1u32 << n) - 1 };
        let v = self.acc & mask;
        self.acc >>= n;
        self.nbits -= n;
        Ok(v)
    }
    fn align_byte(&mut self) {
        let drop = self.nbits % 8;
        self.acc >>= drop;
        self.nbits -= drop;
    }
    fn read_bytes(&mut self, out: &mut [u8]) -> Result<(), String> {
        // Must be byte-aligned; drain whole bytes from acc first.
        for slot in out.iter_mut() {
            if self.nbits >= 8 {
                *slot = (self.acc & 0xFF) as u8;
                self.acc >>= 8;
                self.nbits -= 8;
            } else if self.pos < self.data.len() {
                *slot = self.data[self.pos];
                self.pos += 1;
            } else {
                return Err("DEFLATE: unexpected end in stored block".into());
            }
        }
        Ok(())
    }
}

/// Canonical Huffman decode table built from a list of code lengths.
/// Uses the simple per-symbol code assignment + linear-by-length decode.
struct Huffman {
    // counts[len] = number of codes of that length; symbols sorted by (len, sym).
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn from_lengths(lengths: &[u8]) -> Huffman {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        // offsets per length into the symbol array
        let mut offsets = [0u16; 16];
        let mut sum = 0u16;
        for len in 1..16 {
            offsets[len] = sum;
            sum += counts[len];
        }
        let mut symbols = vec![0u16; sum as usize];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offsets[l as usize] as usize] = sym as u16;
                offsets[l as usize] += 1;
            }
        }
        Huffman { counts, symbols }
    }

    /// Decode one symbol (RFC 1951 canonical-code walk).
    fn decode(&self, br: &mut BitReader) -> Result<u16, String> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16 {
            code |= br.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err("DEFLATE: invalid Huffman code".into())
    }
}

// Length code base values & extra bits for symbols 257..=285.
const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn fixed_lit_huffman() -> Huffman {
    let mut lengths = vec![0u8; 288];
    for (i, l) in lengths.iter_mut().enumerate() {
        *l = if i < 144 {
            8
        } else if i < 256 {
            9
        } else if i < 280 {
            7
        } else {
            8
        };
    }
    Huffman::from_lengths(&lengths)
}

fn fixed_dist_huffman() -> Huffman {
    Huffman::from_lengths(&[5u8; 30])
}

/// Inflate a raw DEFLATE stream (no zlib header) into `out`.
fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut br = BitReader::new(data);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let bfinal = br.bits(1)?;
        let btype = br.bits(2)?;
        match btype {
            0 => {
                // Stored block.
                br.align_byte();
                let mut hdr = [0u8; 4];
                br.read_bytes(&mut hdr)?;
                let len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
                let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
                if (len as u16) != !nlen {
                    return Err("DEFLATE: stored block LEN/NLEN mismatch".into());
                }
                let start = out.len();
                if len > limit.saturating_sub(start) {
                    return Err("PNG: scanline byte budget exceeded".into());
                }
                out.resize(start + len, 0);
                br.read_bytes(&mut out[start..start + len])?;
            }
            1 | 2 => {
                let (lit, dist) = if btype == 1 {
                    (fixed_lit_huffman(), fixed_dist_huffman())
                } else {
                    read_dynamic_tables(&mut br)?
                };
                inflate_block(&mut br, &lit, &dist, &mut out, limit)?;
            }
            _ => return Err("DEFLATE: reserved block type 3".into()),
        }
        if bfinal == 1 {
            break;
        }
    }
    Ok(out)
}

fn read_dynamic_tables(br: &mut BitReader) -> Result<(Huffman, Huffman), String> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let hlit = br.bits(5)? as usize + 257;
    let hdist = br.bits(5)? as usize + 1;
    let hclen = br.bits(4)? as usize + 4;
    let mut cl_lengths = [0u8; 19];
    for i in 0..hclen {
        cl_lengths[ORDER[i]] = br.bits(3)? as u8;
    }
    let cl_huff = Huffman::from_lengths(&cl_lengths);

    let mut lengths: Vec<u8> = Vec::with_capacity(hlit + hdist);
    while lengths.len() < hlit + hdist {
        let sym = cl_huff.decode(br)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths.last().ok_or("DEFLATE: repeat with no prev")?;
                let rep = br.bits(2)? + 3;
                for _ in 0..rep {
                    lengths.push(prev);
                }
            }
            17 => {
                let rep = br.bits(3)? + 3;
                for _ in 0..rep {
                    lengths.push(0);
                }
            }
            18 => {
                let rep = br.bits(7)? + 11;
                for _ in 0..rep {
                    lengths.push(0);
                }
            }
            _ => return Err("DEFLATE: bad code-length symbol".into()),
        }
    }
    if lengths.len() != hlit + hdist {
        return Err("DEFLATE: code-length overflow".into());
    }
    let lit = Huffman::from_lengths(&lengths[..hlit]);
    let dist = Huffman::from_lengths(&lengths[hlit..]);
    Ok((lit, dist))
}

fn inflate_block(
    br: &mut BitReader,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
    limit: usize,
) -> Result<(), String> {
    loop {
        let sym = lit.decode(br)?;
        if sym == 256 {
            return Ok(());
        } else if sym < 256 {
            if out.len() == limit {
                return Err("PNG: scanline byte budget exceeded".into());
            }
            out.push(sym as u8);
        } else {
            let li = (sym - 257) as usize;
            if li >= 29 {
                return Err("DEFLATE: bad length symbol".into());
            }
            let length = LEN_BASE[li] as usize + br.bits(LEN_EXTRA[li] as u32)? as usize;
            let dsym = dist.decode(br)? as usize;
            if dsym >= 30 {
                return Err("DEFLATE: bad distance symbol".into());
            }
            let distance = DIST_BASE[dsym] as usize + br.bits(DIST_EXTRA[dsym] as u32)? as usize;
            if distance > out.len() {
                return Err("DEFLATE: distance exceeds output".into());
            }
            if length > limit.saturating_sub(out.len()) {
                return Err("PNG: scanline byte budget exceeded".into());
            }
            let start = out.len() - distance;
            for i in 0..length {
                let b = out[start + i];
                out.push(b);
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────
// DEFLATE — deflate (greedy LZ77 + fixed Huffman)
// ─────────────────────────────────────────────────────────────────────────

struct BitWriter {
    buf: Vec<u8>,
    acc: u32,
    nbits: u32,
}

impl BitWriter {
    fn new() -> Self {
        BitWriter {
            buf: Vec::new(),
            acc: 0,
            nbits: 0,
        }
    }
    /// Write `n` bits LSB-first.
    fn bits(&mut self, val: u32, n: u32) {
        self.acc |= (val & (if n == 32 { u32::MAX } else { (1 << n) - 1 })) << self.nbits;
        self.nbits += n;
        while self.nbits >= 8 {
            self.buf.push((self.acc & 0xFF) as u8);
            self.acc >>= 8;
            self.nbits -= 8;
        }
    }
    /// Write a Huffman code value MSB-first (codes are emitted high-bit-first
    /// even though the bit container is LSB-first).
    fn huff(&mut self, code: u32, len: u32) {
        // reverse the low `len` bits of `code`, then emit LSB-first.
        let mut rev = 0u32;
        for i in 0..len {
            rev |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.bits(rev, len);
    }
    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            self.buf.push((self.acc & 0xFF) as u8);
        }
        self.buf
    }
}

// Fixed-Huffman literal/length code emission (RFC 1951 §3.2.6).
fn emit_fixed_litlen(bw: &mut BitWriter, sym: u16) {
    match sym {
        0..=143 => bw.huff(0x30 + sym as u32, 8),
        144..=255 => bw.huff(0x190 + (sym as u32 - 144), 9),
        256..=279 => bw.huff(sym as u32 - 256, 7),
        280..=287 => bw.huff(0xC0 + (sym as u32 - 280), 8),
        _ => unreachable!(),
    }
}

fn length_to_sym(len: usize) -> (u16, u8, u32) {
    // returns (litlen symbol 257.., extra_bits, extra_value)
    for i in (0..29).rev() {
        let base = LEN_BASE[i] as usize;
        if len >= base {
            return (257 + i as u16, LEN_EXTRA[i], (len - base) as u32);
        }
    }
    (257, 0, 0)
}

fn dist_to_sym(dist: usize) -> (u16, u8, u32) {
    for i in (0..30).rev() {
        let base = DIST_BASE[i] as usize;
        if dist >= base {
            return (i as u16, DIST_EXTRA[i], (dist - base) as u32);
        }
    }
    (0, 0, 0)
}

const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const WINDOW: usize = 32768;
const HASH_BITS: usize = 15;
const HASH_SIZE: usize = 1 << HASH_BITS;

fn hash3(d: &[u8], i: usize) -> usize {
    let h = (d[i] as usize) << 10 ^ (d[i + 1] as usize) << 5 ^ (d[i + 2] as usize);
    h & (HASH_SIZE - 1)
}

/// Greedy LZ77 + single fixed-Huffman block. Produces valid DEFLATE that any
/// conformant decoder (zlib, browsers) accepts.
fn deflate(data: &[u8]) -> Vec<u8> {
    let mut bw = BitWriter::new();
    // single final fixed-Huffman block: BFINAL=1, BTYPE=01
    bw.bits(1, 1);
    bw.bits(1, 2);

    let n = data.len();
    let mut head = vec![-1i32; HASH_SIZE];
    let mut prev = vec![-1i32; n.max(1)];

    let mut i = 0usize;
    while i < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        if i + MIN_MATCH <= n {
            let h = hash3(data, i);
            let mut cand = head[h];
            let mut chain = 128; // bounded chain length for speed
            let max_len = (n - i).min(MAX_MATCH);
            while cand >= 0 && chain > 0 {
                let c = cand as usize;
                let dist = i - c;
                if dist > WINDOW {
                    break;
                }
                // count match length
                let mut l = 0usize;
                while l < max_len && data[c + l] == data[i + l] {
                    l += 1;
                }
                if l > best_len {
                    best_len = l;
                    best_dist = dist;
                    if l >= max_len {
                        break;
                    }
                }
                cand = prev[c];
                chain -= 1;
            }
        }

        if best_len >= MIN_MATCH {
            // emit <length, distance>
            let (lsym, lextra, lval) = length_to_sym(best_len);
            emit_fixed_litlen(&mut bw, lsym);
            if lextra > 0 {
                bw.bits(lval, lextra as u32);
            }
            let (dsym, dextra, dval) = dist_to_sym(best_dist);
            bw.huff(dsym as u32, 5); // fixed distance codes are 5-bit
            if dextra > 0 {
                bw.bits(dval, dextra as u32);
            }
            // insert hashes for the matched span
            let end = i + best_len;
            while i < end {
                if i + MIN_MATCH <= n {
                    let h = hash3(data, i);
                    prev[i] = head[h];
                    head[h] = i as i32;
                }
                i += 1;
            }
        } else {
            emit_fixed_litlen(&mut bw, data[i] as u16);
            if i + MIN_MATCH <= n {
                let h = hash3(data, i);
                prev[i] = head[h];
                head[h] = i as i32;
            }
            i += 1;
        }
    }
    emit_fixed_litlen(&mut bw, 256); // end of block
    bw.finish()
}

/// zlib-wrap a DEFLATE stream (2-byte header + Adler-32 trailer).
fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(0x78); // CMF: CM=8, CINFO=7 (32K window)
    out.push(0x01); // FLG: no dict, check bits make (0x78<<8|0x01)=30721 % 31 == 0
    out.extend_from_slice(&deflate(data));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Un-zlib: strip 2-byte header + 4-byte Adler trailer, inflate, verify check.
fn zlib_decompress(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if data.len() < 6 {
        return Err("zlib: stream too short".into());
    }
    let cmf = data[0];
    if cmf & 0x0F != 8 {
        return Err("zlib: not DEFLATE".into());
    }
    if (data[1] & 0x20) != 0 {
        return Err("zlib: preset dictionary not supported".into());
    }
    let body = &data[2..data.len() - 4];
    let out = inflate(body, limit)?;
    let want = u32::from_be_bytes([
        data[data.len() - 4],
        data[data.len() - 3],
        data[data.len() - 2],
        data[data.len() - 1],
    ]);
    if adler32(&out) != want {
        return Err("zlib: Adler-32 mismatch".into());
    }
    Ok(out)
}

// ─────────────────────────────────────────────────────────────────────────
// PNG scanline filters (RFC 2083 §6)
// ─────────────────────────────────────────────────────────────────────────

#[inline]
fn paeth(a: i32, b: i32, c: i32) -> i32 {
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Reverse a filter on one scanline in place. `bpp` = bytes per pixel.
fn unfilter(filter: u8, line: &mut [u8], prev: &[u8], bpp: usize) -> Result<(), String> {
    let len = line.len();
    match filter {
        0 => {}
        1 => {
            for i in bpp..len {
                line[i] = line[i].wrapping_add(line[i - bpp]);
            }
        }
        2 => {
            for i in 0..len {
                line[i] = line[i].wrapping_add(prev.get(i).copied().unwrap_or(0));
            }
        }
        3 => {
            for i in 0..len {
                let a = if i >= bpp { line[i - bpp] as u32 } else { 0 };
                let b = prev.get(i).copied().unwrap_or(0) as u32;
                line[i] = line[i].wrapping_add(((a + b) / 2) as u8);
            }
        }
        4 => {
            for i in 0..len {
                let a = if i >= bpp { line[i - bpp] as i32 } else { 0 };
                let b = prev.get(i).copied().unwrap_or(0) as i32;
                let c = if i >= bpp {
                    prev.get(i - bpp).copied().unwrap_or(0) as i32
                } else {
                    0
                };
                line[i] = line[i].wrapping_add(paeth(a, b, c) as u8);
            }
        }
        _ => return Err(format!("PNG: unknown filter type {filter}")),
    }
    Ok(())
}

/// Apply a single filter type to a raw scanline, writing the filtered output.
fn filter_line(filter: u8, raw: &[u8], prev: &[u8], bpp: usize, out: &mut Vec<u8>) {
    out.push(filter);
    let len = raw.len();
    match filter {
        0 => out.extend_from_slice(raw),
        1 => {
            for i in 0..len {
                let a = if i >= bpp { raw[i - bpp] } else { 0 };
                out.push(raw[i].wrapping_sub(a));
            }
        }
        2 => {
            for i in 0..len {
                out.push(raw[i].wrapping_sub(prev[i]));
            }
        }
        3 => {
            for i in 0..len {
                let a = if i >= bpp { raw[i - bpp] as u32 } else { 0 };
                let b = prev[i] as u32;
                out.push(raw[i].wrapping_sub(((a + b) / 2) as u8));
            }
        }
        4 => {
            for i in 0..len {
                let a = if i >= bpp { raw[i - bpp] as i32 } else { 0 };
                let b = prev[i] as i32;
                let c = if i >= bpp { prev[i - bpp] as i32 } else { 0 };
                out.push(raw[i].wrapping_sub(paeth(a, b, c) as u8));
            }
        }
        _ => unreachable!(),
    }
}

// ─────────────────────────────────────────────────────────────────────────
// PNG decode
// ─────────────────────────────────────────────────────────────────────────

const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Decode a PNG byte stream into 8-bit RGBA. Supports color types 0/2/3/4/6,
/// 8-bit depth, or packed 1/2/4-bit grayscale and indexed color; non-interlaced.
pub fn decode(data: &[u8]) -> Result<Image, String> {
    decode_inner(data, u64::MAX, false, false)
}

/// Decode a still PNG with explicit input and pixel budgets, before inflation.
/// Non-interlaced or Adam7: 8/16-bit samples or packed 1/2/4-bit grayscale/indexed color.
/// Sixteen-bit channels are projected to their high byte in canonical RGBA8.
pub fn decode_bounded(
    data: &[u8],
    max_input_bytes: usize,
    max_pixels: u64,
) -> Result<Image, String> {
    if data.len() > max_input_bytes || max_pixels == 0 {
        return Err("PNG: input budget exceeded".into());
    }
    decode_inner(data, max_pixels.min(25_000_000), true, false)
}

/// Bounded branding projection matches the established grayscale I;16 -> RGB
/// saturation convention. Other channels use their high byte. Color-key alpha
/// is preserved at full source precision, not discarded during conversion.
pub(crate) fn decode_bounded_for_branding(
    data: &[u8],
    max_input_bytes: usize,
    max_pixels: u64,
) -> Result<Image, String> {
    if data.len() > max_input_bytes || max_pixels == 0 {
        return Err("PNG: input budget exceeded".into());
    }
    decode_inner(data, max_pixels.min(25_000_000), true, true)
}

fn decode_inner(
    data: &[u8],
    max_pixels: u64,
    still_only: bool,
    saturate_gray16: bool,
) -> Result<Image, String> {
    if data.len() < 8 || data[..8] != SIGNATURE {
        return Err("PNG: bad signature".into());
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut idat: Vec<u8> = Vec::new();
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut seen_header = false;
    let mut seen_end = false;

    while pos + 8 <= data.len() {
        let len = be32(&data[pos..]) as usize;
        let ctype = &data[pos + 4..pos + 8];
        let body_start = pos + 8;
        if body_start + len + 4 > data.len() {
            return Err("PNG: chunk overruns file".into());
        }
        let body = &data[body_start..body_start + len];
        // CRC is over type + body
        let want_crc = be32(&data[body_start + len..]);
        if crc32(&data[pos + 4..body_start + len]) != want_crc {
            return Err("PNG: chunk CRC mismatch".into());
        }
        match ctype {
            b"IHDR" => {
                if len != 13 || (still_only && (seen_header || pos != 8)) {
                    return Err("PNG: bad IHDR length".into());
                }
                seen_header = true;
                width = be32(&body[0..]);
                height = be32(&body[4..]);
                bit_depth = body[8];
                color_type = body[9];
                interlace = body[12];
            }
            b"PLTE" => {
                for c in body.chunks(3) {
                    if c.len() == 3 {
                        palette.push([c[0], c[1], c[2]]);
                    }
                }
            }
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => {
                seen_end = len == 0 && body_start + len + 4 == data.len();
                break;
            }
            b"acTL" if still_only => return Err("PNG: animated input unsupported".into()),
            _ => {} // skip ancillary chunks
        }
        pos = body_start + len + 4;
    }

    if still_only && (!seen_header || !seen_end) {
        return Err("PNG: incomplete still image".into());
    }
    if u64::from(width) * u64::from(height) > max_pixels {
        return Err("PNG: pixel budget exceeded".into());
    }
    let packed = matches!(bit_depth, 1 | 2 | 4) && matches!(color_type, 0 | 3);
    // Wider samples are admitted only by the explicit bounded entrypoint.
    let wide = still_only && bit_depth == 16 && matches!(color_type, 0 | 2 | 4 | 6);
    if bit_depth != 8 && !packed && !wide {
        return Err(format!(
            "PNG: unsupported bit depth {bit_depth} for color type {color_type}"
        ));
    }
    if interlace > 1 || (interlace == 1 && !still_only) {
        return Err("PNG: interlace unsupported by this decode entrypoint".into());
    }
    if width == 0 || height == 0 {
        return Err("PNG: zero dimension".into());
    }

    let channels = match color_type {
        0 => 1usize, // grayscale
        2 => 3,      // RGB
        3 => 1,      // palette index
        4 => 2,      // gray + alpha
        6 => 4,      // RGBA
        _ => return Err(format!("PNG: unsupported color type {color_type}")),
    };
    let bits_per_pixel = channels * usize::from(bit_depth);
    // Filtering uses the byte distance, rounded up, not the packed pixel count.
    let bpp = bits_per_pixel.div_ceil(8);
    let w = width as usize;
    let h = height as usize;
    let layout = raster_passes(w, h, bits_per_pixel, interlace == 1)?;
    let expected = layout
        .iter()
        .try_fold(0usize, |n, p| n.checked_add(p.bytes))
        .ok_or("PNG: total scanline length overflow")?;
    let rgba_len = w
        .checked_mul(h)
        .and_then(|n| n.checked_mul(4))
        .ok_or("PNG: raster length overflow")?;
    let mut raw = zlib_decompress(&idat, expected)?;
    if raw.len() != expected {
        return Err(format!(
            "PNG: decompressed size {} != expected {}",
            raw.len(),
            expected
        ));
    }
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(rgba_len)
        .map_err(|_| "PNG: raster allocation refused")?;
    pixels.resize(rgba_len, 0);
    let projection = PixelProjection {
        bit_depth,
        color_type,
        bpp,
        packed,
        wide,
        saturate_gray16,
        palette: &palette,
        trns: &trns,
    };
    let mut raw_offset = 0;
    for pass in layout {
        let pass_raw = &mut raw[raw_offset..raw_offset + pass.bytes];
        raw_offset += pass.bytes;
        // Adam7 filter history is local to each pass, including its first row.
        for y in 0..pass.height {
            let offset = y * (pass.stride + 1);
            let (before, current) = pass_raw.split_at_mut(offset);
            let filter = current[0];
            let previous = if y == 0 {
                &[][..]
            } else {
                &before[offset - pass.stride..offset]
            };
            let row = &mut current[1..pass.stride + 1];
            unfilter(filter, row, previous, bpp)?;
            let dst_y = pass.y0 + y * pass.dy;
            for x in 0..pass.width {
                let dst_x = pass.x0 + x * pass.dx;
                let offset = (dst_y * w + dst_x) * 4;
                projection.pixel(row, x, &mut pixels[offset..offset + 4])?;
            }
        }
    }
    Ok(Image {
        width,
        height,
        pixels,
    })
}

/// Geometry of one scanline pass. No allocation proportional to image area
/// is used here: an ordinary image has one pass, Adam7 has at most seven.
#[derive(Clone, Copy, Debug)]
struct RasterPass {
    x0: usize,
    y0: usize,
    dx: usize,
    dy: usize,
    width: usize,
    height: usize,
    stride: usize,
    bytes: usize,
}

fn raster_passes(
    w: usize,
    h: usize,
    bits_per_pixel: usize,
    adam7: bool,
) -> Result<Vec<RasterPass>, String> {
    const ADAM7: [(usize, usize, usize, usize); 7] = [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ];
    let specs: &[(usize, usize, usize, usize)] = if adam7 { &ADAM7 } else { &[(0, 0, 1, 1)] };
    let mut passes = Vec::with_capacity(specs.len());
    for &(x0, y0, dx, dy) in specs {
        let width = w.saturating_sub(x0).div_ceil(dx);
        let height = h.saturating_sub(y0).div_ceil(dy);
        if width == 0 || height == 0 {
            continue;
        }
        let stride = width
            .checked_mul(bits_per_pixel)
            .ok_or("PNG: pass stride overflow")?
            .div_ceil(8);
        let bytes = stride
            .checked_add(1)
            .and_then(|n| n.checked_mul(height))
            .ok_or("PNG: pass length overflow")?;
        passes.push(RasterPass {
            x0,
            y0,
            dx,
            dy,
            width,
            height,
            stride,
            bytes,
        });
    }
    Ok(passes)
}
struct PixelProjection<'a> {
    bit_depth: u8,
    color_type: u8,
    bpp: usize,
    packed: bool,
    wide: bool,
    saturate_gray16: bool,
    palette: &'a [[u8; 3]],
    trns: &'a [u8],
}
impl PixelProjection<'_> {
    fn pixel(&self, row: &[u8], x: usize, dst: &mut [u8]) -> Result<(), String> {
        let Self {
            bit_depth,
            color_type,
            bpp,
            saturate_gray16,
            palette,
            trns,
            ..
        } = *self;
        if self.packed {
            let shift = 8 - usize::from(bit_depth) - (x * usize::from(bit_depth)) % 8;
            let byte = row[(x * usize::from(bit_depth)) / 8];
            let mask = (1u8 << bit_depth) - 1;
            let sample = (byte >> shift) & mask;
            if color_type == 0 {
                let gray = (u16::from(sample) * 255 / u16::from(mask)) as u8;
                let alpha = if trns.len() == 2
                    && u16::from(sample) == u16::from_be_bytes([trns[0], trns[1]])
                {
                    0
                } else {
                    255
                };
                dst.copy_from_slice(&[gray, gray, gray, alpha]);
            } else {
                let index = usize::from(sample);
                let rgb = palette
                    .get(index)
                    .ok_or("PNG: palette index out of range")?;
                dst.copy_from_slice(&[rgb[0], rgb[1], rgb[2], *trns.get(index).unwrap_or(&255)]);
            }
            return Ok(());
        }
        let src = &row[(x) * bpp..][..bpp];
        if self.wide {
            let sample = |c: usize| u16::from_be_bytes([src[c * 2], src[c * 2 + 1]]);
            let key = |c: usize| u16::from_be_bytes([trns[c * 2], trns[c * 2 + 1]]);
            let hi = |c: usize| (sample(c) >> 8) as u8;
            match color_type {
                0 => {
                    let g = if saturate_gray16 {
                        sample(0).min(255) as u8
                    } else {
                        hi(0)
                    };
                    let a = if trns.len() == 2 && key(0) == sample(0) {
                        0
                    } else {
                        255
                    };
                    dst.copy_from_slice(&[g, g, g, a]);
                }
                2 => {
                    let a = if trns.len() == 6 && (0..3).all(|c| key(c) == sample(c)) {
                        0
                    } else {
                        255
                    };
                    dst.copy_from_slice(&[hi(0), hi(1), hi(2), a]);
                }
                4 => {
                    let g = hi(0);
                    dst.copy_from_slice(&[g, g, g, hi(1)]);
                }
                6 => dst.copy_from_slice(&[hi(0), hi(1), hi(2), hi(3)]),
                _ => unreachable!(),
            }
            return Ok(());
        }
        match color_type {
            0 => {
                dst[0] = src[0];
                dst[1] = src[0];
                dst[2] = src[0];
                dst[3] = if trns.len() == 2
                    && u16::from(src[0]) == u16::from_be_bytes([trns[0], trns[1]])
                {
                    0
                } else {
                    255
                };
            }
            2 => {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
                dst[3] = if trns.len() == 6
                    && (0..3).all(|c| {
                        u16::from(src[c]) == u16::from_be_bytes([trns[c * 2], trns[c * 2 + 1]])
                    }) {
                    0
                } else {
                    255
                };
            }
            3 => {
                let idx = src[0] as usize;
                let rgb = *palette.get(idx).ok_or("PNG: palette index out of range")?;
                dst[0] = rgb[0];
                dst[1] = rgb[1];
                dst[2] = rgb[2];
                dst[3] = *trns.get(idx).unwrap_or(&255);
            }
            4 => {
                dst[0] = src[0];
                dst[1] = src[0];
                dst[2] = src[0];
                dst[3] = src[1];
            }
            6 => {
                dst.copy_from_slice(src);
            }
            _ => unreachable!(),
        }

        Ok(())
    }
}
// ─────────────────────────────────────────────────────────────────────────
// PNG encode
// ─────────────────────────────────────────────────────────────────────────

fn write_chunk(out: &mut Vec<u8>, ctype: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(ctype);
    out.extend_from_slice(body);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encode an 8-bit image. `alpha=true` → color type 6 (RGBA), else type 2 (RGB).
/// `pixels` is RGBA8 (the canonical `Image` layout); the alpha channel is
/// dropped when `alpha=false`.
pub fn encode(width: u32, height: u32, pixels: &[u8], alpha: bool) -> Result<Vec<u8>, String> {
    let w = width as usize;
    let h = height as usize;
    if pixels.len() < w * h * 4 {
        return Err("PNG: pixel buffer too small for dimensions".into());
    }
    let (color_type, bpp) = if alpha { (6u8, 4usize) } else { (2u8, 3usize) };
    let stride = w * bpp;

    // Build raw (unfiltered) scanlines from RGBA input.
    let mut raw = vec![0u8; stride * h];
    for p in 0..w * h {
        let s = &pixels[p * 4..p * 4 + 4];
        let d = &mut raw[p * bpp..p * bpp + bpp];
        d[0] = s[0];
        d[1] = s[1];
        d[2] = s[2];
        if alpha {
            d[3] = s[3];
        }
    }

    // Filter each scanline, choosing the type that minimises the sum of
    // absolute signed residuals (the standard minimum-sum-of-absolute heuristic).
    let mut filtered: Vec<u8> = Vec::with_capacity((stride + 1) * h);
    let mut prev = vec![0u8; stride];
    for y in 0..h {
        let line = &raw[y * stride..(y + 1) * stride];
        let mut best: Option<(i64, Vec<u8>)> = None;
        for f in 0..5u8 {
            let mut candidate = Vec::with_capacity(stride + 1);
            filter_line(f, line, &prev, bpp, &mut candidate);
            let cost: i64 = candidate[1..]
                .iter()
                .map(|&b| (b as i8) as i64)
                .map(|v| v.abs())
                .sum();
            if best.as_ref().map(|(c, _)| cost < *c).unwrap_or(true) {
                best = Some((cost, candidate));
            }
        }
        filtered.extend_from_slice(&best.unwrap().1);
        prev.copy_from_slice(line);
    }

    let compressed = zlib_compress(&filtered);

    let mut out = Vec::new();
    out.extend_from_slice(&SIGNATURE);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(color_type);
    ihdr.push(0); // compression
    ihdr.push(0); // filter method
    ihdr.push(0); // interlace
    write_chunk(&mut out, b"IHDR", &ihdr);
    write_chunk(&mut out, b"IDAT", &compressed);
    write_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

// ═══════════════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adler_known() {
        // zlib adler32(b"abc") == 0x024d0127
        assert_eq!(adler32(b"abc"), 0x024d_0127);
    }

    #[test]
    fn crc_known() {
        // PNG IEND chunk CRC of type "IEND" with empty body == 0xAE426082
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn deflate_roundtrips_itself() {
        let inputs: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"a".to_vec(),
            b"hello hello hello hello world".to_vec(),
            (0..5000u32).map(|i| (i % 251) as u8).collect(),
            vec![0u8; 4096],
        ];
        for inp in inputs {
            let comp = deflate(&inp);
            let back = inflate(&comp, inp.len()).expect("inflate our own deflate");
            assert_eq!(back, inp, "self roundtrip failed for len {}", inp.len());
        }
    }

    #[test]
    fn zlib_roundtrips_itself() {
        let data: Vec<u8> = (0..20000u32)
            .map(|i| ((i * 7 + i / 13) % 256) as u8)
            .collect();
        let z = zlib_compress(&data);
        let back = zlib_decompress(&z, data.len()).expect("zlib roundtrip");
        assert_eq!(back, data);
    }

    #[test]
    fn png_roundtrips_rgba() {
        let w = 17u32;
        let h = 11u32;
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                px[i] = (x * 13) as u8;
                px[i + 1] = (y * 7) as u8;
                px[i + 2] = (x ^ y) as u8;
                px[i + 3] = if (x + y) % 2 == 0 { 255 } else { 128 };
            }
        }
        let png = encode(w, h, &px, true).expect("encode");
        let img = decode(&png).expect("decode");
        assert_eq!(img.width, w);
        assert_eq!(img.height, h);
        assert_eq!(img.pixels, px);
    }

    #[test]
    fn png_roundtrips_rgb() {
        let w = 8u32;
        let h = 8u32;
        let mut px = vec![0u8; (w * h * 4) as usize];
        for p in 0..(w * h) as usize {
            px[p * 4] = (p * 3) as u8;
            px[p * 4 + 1] = (p * 5) as u8;
            px[p * 4 + 2] = (p * 11) as u8;
            px[p * 4 + 3] = 255;
        }
        let png = encode(w, h, &px, false).expect("encode rgb");
        let img = decode(&png).expect("decode rgb");
        // RGB encode drops alpha → decode fills 255; compare RGB only.
        for p in 0..(w * h) as usize {
            assert_eq!(&img.pixels[p * 4..p * 4 + 3], &px[p * 4..p * 4 + 3]);
            assert_eq!(img.pixels[p * 4 + 3], 255);
        }
    }
}

#[cfg(test)]
mod bounded_still_tests {
    use super::*;

    #[test]
    fn bounded_scanlines_and_pixel_admission() {
        let raw = vec![17u8; 1024];
        let stream = zlib_compress(&raw);
        assert_eq!(zlib_decompress(&stream, raw.len()).unwrap(), raw);
        assert!(zlib_decompress(&stream, raw.len() - 1).is_err());
        let image = encode(2, 2, &[100; 16], true).unwrap();
        assert_eq!(
            decode_bounded(&image, image.len(), 4).unwrap().pixels,
            [100; 16]
        );
        assert!(decode_bounded(&image, image.len(), 3).is_err());
        assert!(decode_bounded(&image, image.len() - 1, 4).is_err());
    }

    #[test]
    fn color_key_redrawn_as_alpha() {
        let mut bytes = SIGNATURE.to_vec();
        let mut header = Vec::new();
        header.extend_from_slice(&2u32.to_be_bytes());
        header.extend_from_slice(&1u32.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        write_chunk(&mut bytes, &[b'I', b'H', b'D', b'R'], &header);
        write_chunk(
            &mut bytes,
            &[b't', b'R', b'N', b'S'],
            &[0, 10, 0, 20, 0, 30],
        );
        write_chunk(
            &mut bytes,
            &[b'I', b'D', b'A', b'T'],
            &zlib_compress(&[0, 10, 20, 30, 11, 20, 30]),
        );
        write_chunk(&mut bytes, &[b'I', b'E', b'N', b'D'], &[]);
        let im = decode_bounded(&bytes, bytes.len(), 2).unwrap();
        assert_eq!(im.pixels, [10, 20, 30, 0, 11, 20, 30, 255]);
    }
}

#[cfg(test)]
mod packed_sample_tests {
    use super::*;

    // Two rows deliberately use an odd width, so low bits are row padding,
    // not pixels in the next row. Independent manually authored sample rows.
    fn fixture(
        depth: u8,
        kind: u8,
        width: u32,
        raw: &[u8],
        palette: &[u8],
        trns: &[u8],
    ) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        let mut header = Vec::new();
        header.extend_from_slice(&width.to_be_bytes());
        header.extend_from_slice(&2u32.to_be_bytes());
        header.extend_from_slice(&[depth, kind, 0, 0, 0]);
        write_chunk(&mut out, b"IHDR", &header);
        if !palette.is_empty() {
            write_chunk(&mut out, b"PLTE", palette);
        }
        if !trns.is_empty() {
            write_chunk(&mut out, b"tRNS", trns);
        }
        write_chunk(&mut out, b"IDAT", &zlib_compress(raw));
        write_chunk(&mut out, b"IEND", &[]);
        out
    }
    #[test]
    fn bilevel_rows_and_transparency() {
        let data = fixture(1, 0, 3, &[0, 0b1010_0000, 0, 0b0100_0000], &[], &[0, 0]);
        let im = decode_bounded(&data, data.len(), 6).unwrap();
        assert_eq!(
            im.pixels
                .chunks_exact(4)
                .map(|p| (p[0], p[3]))
                .collect::<Vec<_>>(),
            [(255, 255), (0, 0), (255, 255), (0, 0), (255, 255), (0, 0)]
        );
    }
    #[test]
    fn packed_palette_and_grayscale_scale() {
        let palette = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let data = fixture(
            2,
            3,
            3,
            &[0, 0b0001_1000, 0, 0b1110_0100],
            &palette,
            &[255, 128, 0],
        );
        let im = decode_bounded(&data, data.len(), 6).unwrap();
        assert_eq!(
            im.pixels,
            [
                255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0, 255, 255, 255, 255, 0, 0, 255, 0, 0,
                255, 0, 128
            ]
        );
        let gray = fixture(4, 0, 3, &[0, 0x05, 0xf0, 0, 0x81, 0x30], &[], &[]);
        let im = decode_bounded(&gray, gray.len(), 6).unwrap();
        assert_eq!(
            im.pixels.chunks_exact(4).map(|p| p[0]).collect::<Vec<_>>(),
            [0, 85, 255, 136, 17, 51]
        );
    }
}

#[cfg(test)]
mod wide_sample_tests {
    use super::*;

    fn fixture(kind: u8, samples: &[u16], trns: &[u16], filter: u8) -> Vec<u8> {
        let channels = match kind {
            0 => 1,
            2 => 3,
            4 => 2,
            6 => 4,
            _ => unreachable!(),
        };
        let width = samples.len() / channels;
        let mut out = SIGNATURE.to_vec();
        let mut header = Vec::new();
        header.extend_from_slice(&(width as u32).to_be_bytes());
        header.extend_from_slice(&1u32.to_be_bytes());
        header.extend_from_slice(&[16, kind, 0, 0, 0]);
        write_chunk(&mut out, b"IHDR", &header);
        if !trns.is_empty() {
            let bytes: Vec<u8> = trns.iter().flat_map(|v| v.to_be_bytes()).collect();
            write_chunk(&mut out, b"tRNS", &bytes);
        }
        let row: Vec<u8> = samples.iter().flat_map(|v| v.to_be_bytes()).collect();
        let mut encoded = vec![filter];
        // First-row Up is identity because its previous row is zero.
        assert!(matches!(filter, 0 | 2));
        encoded.extend_from_slice(&row);
        write_chunk(&mut out, b"IDAT", &zlib_compress(&encoded));
        write_chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn canonical_and_branding_gray16_are_explicitly_distinct() {
        let data = fixture(0, &[100, 512, 65535], &[], 2);
        assert_eq!(
            decode_bounded(&data, data.len(), 3).unwrap().pixels,
            [0, 0, 0, 255, 2, 2, 2, 255, 255, 255, 255, 255]
        );
        assert_eq!(
            decode_bounded_for_branding(&data, data.len(), 3)
                .unwrap()
                .pixels,
            [100, 100, 100, 255, 255, 255, 255, 255, 255, 255, 255, 255]
        );
        assert!(decode_bounded(&data, data.len(), 2).is_err());
        assert!(decode(&data).is_err()); // default route stays narrow
    }

    #[test]
    fn rgb_gray_alpha_rgba_high_bytes_and_exact_full_precision_keys() {
        let rgb = fixture(
            2,
            &[100, 512, 65535, 101, 512, 65535],
            &[100, 512, 65535],
            0,
        );
        assert_eq!(
            decode_bounded(&rgb, rgb.len(), 2).unwrap().pixels,
            [0, 2, 255, 0, 0, 2, 255, 255]
        );
        let ga = fixture(4, &[100, 32768, 512, 65535], &[], 0);
        assert_eq!(
            decode_bounded_for_branding(&ga, ga.len(), 2)
                .unwrap()
                .pixels,
            [0, 0, 0, 128, 2, 2, 2, 255]
        );
        let rgba = fixture(6, &[100, 512, 65535, 32768, 1023, 32768, 256, 1234], &[], 0);
        assert_eq!(
            decode_bounded(&rgba, rgba.len(), 2).unwrap().pixels,
            [0, 2, 255, 128, 3, 128, 1, 4]
        );
    }
}

#[cfg(test)]
mod adam7_tests {
    use super::*;

    #[test]
    fn passes_cover_each_pixel_once_and_exact_scanline_sizes() {
        for w in 1..32 {
            for h in 1..32 {
                let passes = raster_passes(w, h, 8, true).unwrap();
                let mut occupancy = vec![0u8; w * h];
                let mut count = 0;
                for p in passes {
                    assert_eq!(p.bytes, (p.stride + 1) * p.height);
                    for y in 0..p.height {
                        for x in 0..p.width {
                            occupancy[(p.y0 + y * p.dy) * w + p.x0 + x * p.dx] += 1;
                            count += 1;
                        }
                    }
                }
                assert_eq!(count, w * h);
                assert!(occupancy.iter().all(|&n| n == 1));
            }
        }
        // Explicit odd 9x7 pass lengths, including one-bit row padding.
        let dimensions: Vec<_> = raster_passes(9, 7, 1, true)
            .unwrap()
            .iter()
            .map(|p| (p.width, p.height, p.stride, p.bytes))
            .collect();
        assert_eq!(
            dimensions,
            [
                (2, 1, 1, 2),
                (1, 1, 1, 2),
                (3, 1, 1, 2),
                (2, 2, 1, 4),
                (5, 2, 1, 4),
                (4, 4, 1, 8),
                (9, 3, 2, 9)
            ]
        );
    }
}

#[cfg(test)]
mod adam7_external_fixture_tests {
    use super::*;
    // Independent ImageMagick Adam7 output; non-pixel ancillary chunks removed.
    const RGBA: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 13, 0, 0, 0, 11, 8,
        6, 0, 0, 1, 211, 181, 55, 247, 0, 0, 0, 121, 73, 68, 65, 84, 40, 207, 189, 204, 43, 10,
        196, 48, 20, 133, 225, 255, 66, 161, 162, 48, 144, 138, 168, 170, 48, 34, 34, 48, 16, 81,
        10, 181, 17, 93, 65, 233, 146, 186, 160, 187, 192, 17, 67, 68, 152, 80, 136, 137, 248, 196,
        125, 156, 35, 62, 42, 27, 220, 3, 7, 23, 112, 73, 138, 154, 202, 141, 63, 53, 44, 144, 50,
        89, 163, 186, 60, 12, 188, 9, 240, 83, 12, 226, 147, 218, 23, 184, 154, 252, 233, 106, 158,
        142, 65, 62, 81, 77, 189, 114, 198, 194, 191, 14, 7, 39, 126, 215, 105, 4, 211, 34, 183,
        153, 22, 221, 66, 182, 53, 100, 1, 243, 5, 61, 140, 27, 192, 88, 235, 153, 182, 0, 0, 0, 0,
        73, 69, 78, 68, 174, 66, 96, 130,
    ];
    // Independent ImageMagick Adam7 output; non-pixel ancillary chunks removed.
    const BINARY: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 13, 0, 0, 0, 11, 1,
        0, 0, 0, 1, 251, 206, 10, 90, 0, 0, 0, 18, 73, 68, 65, 84, 8, 215, 99, 96, 192, 10, 254,
        32, 193, 85, 43, 144, 17, 0, 173, 193, 12, 131, 80, 125, 149, 248, 0, 0, 0, 0, 73, 69, 78,
        68, 174, 66, 96, 130,
    ];
    // Independent ImageMagick Adam7 output; non-pixel ancillary chunks removed.
    const RGBA16: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 13, 0, 0, 0, 11, 16,
        6, 0, 0, 1, 131, 37, 235, 180, 0, 0, 1, 88, 73, 68, 65, 84, 56, 203, 141, 144, 177, 110,
        130, 80, 20, 134, 63, 194, 213, 11, 4, 35, 169, 109, 138, 9, 137, 29, 180, 77, 28, 26, 155,
        116, 176, 155, 35, 118, 234, 192, 216, 161, 143, 192, 218, 183, 176, 125, 2, 6, 6, 31, 129,
        199, 184, 113, 234, 232, 200, 208, 7, 112, 112, 232, 0, 52, 128, 128, 222, 229, 207, 249,
        207, 127, 207, 255, 159, 3, 249, 251, 216, 195, 100, 117, 191, 17, 240, 189, 159, 172, 220,
        45, 192, 100, 53, 222, 176, 8, 97, 24, 141, 252, 175, 55, 120, 220, 191, 252, 84, 20, 119,
        171, 241, 70, 131, 117, 56, 140, 236, 96, 17, 130, 19, 141, 252, 226, 199, 83, 8, 78, 116,
        237, 227, 46, 65, 42, 51, 246, 183, 112, 27, 122, 191, 159, 46, 60, 56, 139, 103, 1, 235,
        208, 137, 236, 0, 192, 137, 6, 62, 192, 48, 178, 131, 188, 49, 8, 10, 34, 19, 216, 190, 6,
        211, 68, 170, 254, 220, 93, 130, 161, 204, 56, 67, 171, 134, 102, 60, 94, 130, 44, 241, 2,
        94, 255, 173, 12, 101, 229, 104, 198, 0, 82, 89, 135, 10, 31, 101, 188, 161, 172, 67, 37,
        99, 151, 176, 204, 75, 101, 198, 154, 237, 129, 158, 138, 93, 91, 196, 162, 46, 162, 10,
        152, 38, 134, 234, 207, 179, 73, 205, 40, 75, 181, 128, 89, 98, 40, 89, 16, 113, 85, 120,
        202, 231, 31, 218, 39, 214, 177, 18, 73, 182, 56, 149, 19, 8, 152, 37, 242, 204, 14, 101,
        212, 224, 234, 93, 79, 245, 27, 219, 3, 145, 138, 93, 134, 189, 11, 241, 84, 63, 240, 64,
        111, 208, 85, 118, 23, 105, 47, 71, 177, 203, 235, 99, 55, 138, 57, 128, 94, 231, 213, 137,
        190, 122, 179, 114, 163, 203, 80, 175, 235, 212, 249, 96, 245, 141, 142, 77, 134, 122, 221,
        80, 53, 235, 186, 46, 209, 104, 212, 112, 138, 75, 79, 218, 170, 251, 3, 207, 127, 232,
        156, 83, 66, 80, 190, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    #[test]
    fn independent_odd_adam7_rgba_and_binary_rasters() {
        let im = decode_bounded(RGBA, RGBA.len(), 13 * 11).unwrap();
        assert_eq!((im.width, im.height), (13, 11));
        for y in 0..11usize {
            for x in 0..13usize {
                let px = &im.pixels[(y * 13 + x) * 4..][..4];
                assert_eq!(
                    px,
                    [
                        (40 + x * 7) as u8,
                        (50 + y * 9) as u8,
                        180,
                        ((x * 17 + y * 11) % 256) as u8
                    ]
                );
            }
        }
        let binary = decode_bounded(BINARY, BINARY.len(), 13 * 11).unwrap();
        for y in 0..11usize {
            for x in 0..13usize {
                let g = if (x + y) % 2 == 0 { 0 } else { 255 };
                assert_eq!(&binary.pixels[(y * 13 + x) * 4..][..4], &[g, g, g, 255]);
            }
        }
        assert!(decode(RGBA).is_err()); // default route stays narrow
        assert!(decode_bounded(RGBA, RGBA.len(), 13 * 11 - 1).is_err());
    }
    #[test]
    fn independent_16bit_adam7_projection() {
        let im = decode_bounded(RGBA16, RGBA16.len(), 13 * 11).unwrap();
        assert_eq!((im.width, im.height), (13, 11));
        for y in 0..11usize {
            for x in 0..13usize {
                assert_eq!(
                    &im.pixels[(y * 13 + x) * 4..][..4],
                    &[
                        (x * 3100 >> 8) as u8,
                        (y * 4700 >> 8) as u8,
                        ((x + y) * 1000 >> 8) as u8,
                        (((x * 1234 + y * 789) % 65536) >> 8) as u8
                    ]
                );
            }
        }
    }
}
