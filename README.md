# transcode

![transcode](assets/social-card.png)

[![CI](https://github.com/webfold-ai/transcode/actions/workflows/ci.yml/badge.svg)](https://github.com/webfold-ai/transcode/actions/workflows/ci.yml)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/webfold-ai/transcode/badge)](https://scorecard.dev/viewer/?uri=github.com/webfold-ai/transcode)
Rust code that decodes and encodes audio, image and video formats (PNG, JPEG, FLAC, AAC, H.264 and others) with no C libraries.

## Status

0.1.0, pre-release. There is no release yet; use it from git. Some formats work in both directions and others are partial or encode-only. The table under "What works today" and [ROADMAP.md](ROADMAP.md) are the authoritative status. Nothing here claims conformance with a specification beyond what the tests check. The only normal dependency is the pinned, dependency-free `wirefold-zstd` crate from [Wirefold](https://github.com/webfold-ai/wirefold/pull/44). It needs no ffmpeg, libpng, libjpeg, zlib or other C libraries at runtime.

## What it does

The library reads and writes the formats in the table below. A command-line program converts WAV audio (sample rate, bit depth, channels) and runs self-tests for individual codec stages. Some integration tests check H.264 and AV1 output against ffmpeg when ffmpeg is installed.

## What works today

Status is taken from [ROADMAP.md](ROADMAP.md) and the source. "Encode" means the crate's own
encoder. Round-trip and external-decoder checks are listed in the Verification section.

| Format | Decode | Encode | Notes |
|---|:--:|:--:|---|
| PNG | Standard PNG depths, Adam7, tRNS | RGB8, RGBA8, indexed | Decoding produces straight RGBA8, including for 16-bit input |
| JPEG | Sequential and progressive Huffman DCT | Baseline and four-scan progressive | 8-bit samples only |
| WebP | Optional VP8/VP8L, first frame | VP8L, optional lossy VP8 and animation | Adaptive prefixes, left prediction and row copies up to 4 Mi pixels, flat fallback |
| FITS and PFM | Primary and IMAGE HDU slices, grayscale PFM | FITS -64 | Explicit scientific module, f64 samples. Integer values above 2^53 can lose precision |
| RIFF WAV | yes | yes | CLI path; 8/16/24/32-bit integer and 32-bit float (ROADMAP.md) |
| FLAC | yes | yes | Standard `.flac` output (ROADMAP.md) |
| SLAC | yes | yes | This crate's own lossless container (ROADMAP.md) |
| MP3 (Layer III) | yes | no | Decode to PCM; no encoder planned (ROADMAP.md) |
| AAC-LC (ADTS) | yes | yes | MDCT, Huffman, closed-form rate control (ROADMAP.md) |
| Opus | partial | no | Ogg demux, OpusHead and TOC parsing. No packet-to-PCM decode yet (ROADMAP.md) |
| H.264 | no | intra and P-skip | Annex-B output. Used by the MP4, MKV and HEIF muxers (`src/h264.rs`) |
| AV1 | no | keyframes | Experimental. Covers synthetic 64x64 keyframes (`src/av1_frame.rs`) |
| MP4, MKV, HEIF, Motion-JPEG AVI | no | muxers | Container writers only (`src/mp4.rs`, `src/mkv.rs`, `src/heif.rs`, `src/mjpeg.rs`) |

Other modules: `preview` renders a decoded RGBA image as a grayscale text preview
(`src/preview.rs`).

## Patents and licensing

transcode is licensed under the Apache License, Version 2.0. The licence covers this code. It does
not license anyone under another party's patents.

Several formats in this crate are covered by patents in some jurisdictions. H.264 and AAC are
licensed through patent pools (Via LA), and royalties can apply to products that ship an encoder or
decoder for them. The MP4, MKV and HEIF writers carry H.264, so the same applies to their output.
MP3's licensing program ended in 2017, and AV1 is offered royalty-free under AOMedia's published
terms. [docs/STANDARDS.md](docs/STANDARDS.md) has the position for every format, with sources and
how each was checked.

Publishing source does not remove the need for a patent licence in a product. If you ship software
that includes these codecs, you are responsible for the licences it needs. All modules in this
repository are published.

## Standards and licensing

Each format above follows a published specification, listed with its standards body in
[docs/STANDARDS.md](docs/STANDARDS.md). The table there gives the licensing and patent position as
understood for each one, with a link to check it.

- **Described as royalty-free by their publishers:** PNG (W3C), FLAC (Xiph), Opus (IETF RFC 6716),
  AV1 (AOMedia royalty-free patent licence), WebP (Google royalty-free patent licence).
- **Patent-pool:** H.264 and AAC (Via LA pools; royalties can apply to products).
- **Patents expired or understood royalty-free:** MP3 (licensing program ended April 2017; other
  jurisdictions not checked) and baseline JPEG.
- **Containers:** the MP4, Matroska and HEIF writers carry H.264 here, so the H.264 position applies
  to their output. The Motion-JPEG AVI writer is not an ISO standard and was not reviewed.

An open standard is not automatically royalty-free. Several rows were checked only against
secondary sources; see the "Source check" column in docs/STANDARDS.md.

This crate is a codec implementation. It is not certified against any conformance suite and is
not a licensed product from any codec vendor.

## Quick start


```sh
cargo build --release
cargo test --locked
```

Some integration tests use ffmpeg as an external decoder, so their output is checked against an
independent implementation. They print `SKIP` and pass when ffmpeg is not installed. CI installs
ffmpeg, so those checks always run there. The H.264 size report is `#[ignore]`d; run it with
`cargo test --release --test h264_bitexact -- --ignored --nocapture report_sizes`.

Minimum supported Rust version: **1.89** (`rust-version` in `Cargo.toml`, checked in CI).

### Library use

```rust
use transcode::{flac, png};

let image = png::decode(&bytes)?;           // image.width, image.height, image.pixels (RGBA8)
let (samples, rate, channels, _bps) = flac::decode(&bytes)?;
let png_bytes = png::encode(width, height, &rgba_pixels, true)?;
```

Decoders return `Result<_, String>`. The design goal is that they never panic on malformed
input; the fuzz targets in `fuzz/` exist to test that goal, and it is not yet proven. The public
modules are listed in `src/lib.rs`.

### Command line

```sh
transcode in.wav out.wav --rate 8000 --bits 16 --channels 1   # resample / depth / channels
transcode --selftest          # resampler, depth and channel-mixing checks
transcode --codec-selftest    # SLAC lossless round-trip
transcode --bench 10          # time each operation on a synthetic signal
```

`src/main.rs` also has flags for individual codec stages (`--from-flac`, `--to-aac`,
`--from-mp3`, `--png-to-mp4`, and others). Most are self-tests for one stage of one codec.

## Verification

- Unit tests in `src/` cover the entropy coders, transforms and container writers.
- Integration tests in `tests/` check AV1 and H.264 output against ffmpeg (`tests/av1_*.rs`,
  `tests/h264_bitexact.rs`).
- `fuzz/` contains one libFuzzer target per decoder that accepts untrusted bytes: PNG, JPEG,
  FLAC, SLAC, MP3, AAC and Opus. They run for 180 seconds per target on pull requests and daily in
  CI. No long-running campaign has been completed yet.
- Clippy correctness and suspicious lints are denied in CI. Style, complexity and perf lints are
  allowed for now; see the `[lints.clippy]` note in `Cargo.toml`.
- `cargo deny` and `cargo audit` run in CI against `Cargo.lock`.

Performance numbers are in [BENCHMARKS.md](BENCHMARKS.md). They come from one machine and mostly
from a synthetic tone. Read that file before quoting any number.

## Scope and non-goals

- It is not a conformance-tested or vendor-licensed codec product.
- Opus decoding and H.264 or AV1 decoding are not supported (see the table).
- AV1 and H.264 encoders are limited, as described in the table.
- Fuzz coverage is short runs only. No long campaign has been done.
- Performance numbers in [BENCHMARKS.md](BENCHMARKS.md) come from one machine and a mostly synthetic signal.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Contributions that add a codec need test vectors,
an external-decoder check where one exists, and a note on patent status for review.

## Publishing

Crates from this repository go to the organization's private registry, never crates.io:
`transcode` declares `publish = ["freighter"]`, where `freighter` is the registry name a
developer or CI Cargo config defines (the registry's address and credential are not repository
content). The release target is in `.caretaker/release-targets.toml`; releases are planned and
applied by caretaker at the release tag, not by a hand `cargo publish`.

## Licence

Apache License, Version 2.0. See [LICENSE](LICENSE).

The licence covers this code only. It grants no rights under any patent that applies to a format
this crate decodes or encodes; see [Patents and licensing](#patents-and-licensing).

## Attribution

Each format follows a published specification. [docs/STANDARDS.md](docs/STANDARDS.md) lists each standard with its publisher. Contributors are listed in [CONTRIBUTORS.md](CONTRIBUTORS.md).

## Security contact

Report vulnerabilities privately. See [SECURITY.md](SECURITY.md). Do not open a public issue. The crate forbids `unsafe` code and uses no native codec libraries.

## Raster boundaries

Use preview::decode_limited with an application pixel cap. The metadata module extracts raw EXIF, XMP and ICC separately. Callers are responsible for treating those bytes as untrusted. Encoders do not implicitly copy them. The scientific module is deliberately separate from preview.

The optional webp-full feature enables the in-tree scalar VP8 codec and VP8L reader. See src/webp/NOTICE.md and LICENSE-MIT in that directory for attribution. It adds no normal Cargo dependencies. Animated WebP export supports full-canvas frames with millisecond durations and a loop count. Still decode returns the first displayed frame. JPEG progressive encoding emits a DC scan and three AC scans. Scientific planes support FITS, MRC2014, classic NetCDF, NIfTI, NRRD, PFM, NPY and single-plane classic TIFF including Deflate, LZW, PackBits, tiles and multiple pages. See the module documentation for limitations.

Run cargo test --locked --all-features and cargo tree --locked --edges normal with and without that feature. The new odd.jpg fixture is a 37 by 23 red/blue gradient exported as a progressive 4:2:0 image. The PNG fixtures are synthetic images with transparency keys or Adam7.

### Compact image output

PNG compares fixed and dynamic Huffman blocks for filtered streams of 64 bytes through 4 MiB. The LZ77 history uses a 32 KiB sliding window. The webp writer compares adaptive VP8L candidates with and without horizontal prediction on inputs up to 4,194,304 pixels. Lossless RGB under transparent alpha is retained. JPEG callers may opt into jpeg::encode_optimized for per-image Huffman tables with identical quantised samples. The original baseline encoder retains its standard tables.

Use scientific::tiff_page for a zero-based classic TIFF directory with one top-left BlackIsZero channel. The libtiff-generated planes.tif fixture covers unsigned PackBits, LZW with integer differencing, tiled Deflate and floating-point predictor 3. Plane::encode_tiff_deflate writes a compressed f64 plane. NPY accepts C and Fortran order, including binary16 input. These APIs enforce sample and layout limits and do not accept arbitrary multidimensional arrays or object deserialisation.

### Selecting scientific planes

Use zero-based indices and pass a sample budget for the entire selected array. The hard ceiling is 25 million samples. These readers return one f64 plane without expanding the other slices.

- `scientific::fits_slice(bytes, hdu, slice, limit)` traverses up to 1,024 HDUs, skipping tables. Select an uncompressed primary image or IMAGE extension. Axis 3 varies fastest among the flattened higher axes. Integer BLANK values become NaN before scaling.
- `scientific::mrc(bytes, limit)?.section(slice)` reads scalar modes 0, 1, 2, 6 and 12 in storage order. Use `grid_xyz` for axis mapping and grid starts. Origin, cell, angles and sampling are separate metadata.
- `scientific::netcdf_slice(bytes, name, slice, limit)` reads numeric CDF-1 and CDF-2 variables, including interleaved records. Leading dimensions flatten in C order. Explicit fill and missing markers are applied before scale and offset. Streaming counts, implicit geographic transforms and packed unsigned conventions are outside this reader.
- `scientific::hdf5_slice(bytes, path, slice, limit)` follows local hard links to raw integer or IEEE float datasets. `netcdf_slice` also accepts this container and applies explicit numeric fill/missing markers followed by scale and offset. Supported layouts include compact, contiguous, single and implicit chunks, multilevel v1 chunk B-trees, paged and unpaged fixed arrays and default extensible arrays with a leading unlimited axis, including direct and secondary blocks (up to 65,536 chunk records). Supported filters include shuffle, Deflate and terminal Fletcher32. The supported subset uses 8-byte lengths and offsets and superblock versions 0, 2 and 3. External storage, sparse allocation, v2 B-trees, dense groups, compound data, plugins and full metadata checksum verification are outside this reader.
- `scientific::dicom_frame(bytes, frame, limit)` reads native Explicit or Implicit VR Little Endian Part 10 monochrome frames with 8, 16 or 32 allocated bits. It sign extends the stored bits and applies linear rescaling. It omits windowing and polarity inversion. Deflated Explicit VR, individually deflated frames, RLE Lossless and unsigned 8-bit JPEG Baseline are supported. Multi-fragment JPEG with multiple frames needs a basic offset table. JPEG-LS supports a single component, 8–16 bits and the default preset, lossless (.80) or unsigned near-lossless (.81). JPEG 2000 lossless (.90) accepts a single tile, component and LRCP layer, default coding style, one code-block per subband and up to five reversible 5/3 decomposition levels. Other wavelet layouts, irreversible JPEG 2000, enhanced functional groups and modality LUTs are unsupported. This is a numeric reader for research fixtures.
- `scientific::zarr_slice(array_json, slice, limit, load)` reads C-order scalar Zarr v2 arrays with raw, gzip, zlib, Zstd or Blosc chunks, and regular v3 arrays with a bytes codec, optional gzip, Zstd or Blosc and optional terminal CRC32C. Blosc 1 decoding handles memcpy, BloscLZ, LZ4/LZ4HC, Zstd and zlib with byte and bit shuffle. Zstd accepts one dictionary-free frame per chunk or Blosc stream. V3 `sharding_indexed` accepts a bytes index at the start or end with optional CRC32C, up to 65,536 inner chunks, 64 MiB per shard and 512 MiB total fetched shard data per slice. Only the last shard is cached. Nested sharding and transpose are unsupported. Pass a callback returning `Result<Option<Vec<u8>>, String>` for relative chunk keys. Missing chunks use the declared fill value. Retrieval errors propagate. The metadata subset excludes escaped strings and v2 filter chains. Use `scientific::ome_level(attrs_json, series, level)` for NGFF 0.4 attributes or 0.5 group metadata with axes ending in y,x, units, dataset path and scale/translation. Pass the corresponding array metadata and a loader scoped to that level to `level.slice`. No URLs or filesystem paths are opened by these APIs.

The fixtures in `tests/arrays` use a synthetic signed ramp from −12 to 11 shaped 2×3×4. h5py 3.16.0 generated both file generations. netCDF4 1.7.6 generated contiguous and compressed copies with an explicit fill marker. pydicom 3.0.2 generated both transfer syntaxes with 12 stored bits. Zarr 3.5.0 wrote a v2 array with padded edge chunks. The larger fixtures use `(i % 73) - 33` over 2×16×32 samples from h5py, Zarr, numcodecs and pydicom. The two-block case uses 65,536 samples. JPEG uses the same ramp shifted by 60 before lossy encoding. The frame-deflate fixture uses raw DEFLATE and an empty basic offset table with the syntax UID set after encapsulation. No runtime decoder depends on these fixture generators.

### Compressed-array test data

The synthetic fixtures in `tests/arrays` use two 16 × 32 planes with values `(i % 73) - 33`. Zarr generated both index placements with big-endian inner chunks and checksummed Zstd. The Blosc fixture uses numcodecs with bitshuffle. DICOM uses pydicom encapsulation of FFmpeg JPEG-LS and OpenJPEG reversible codestreams. Samples are offset by 60 before encoding and multiplied by 471 for the 16-bit variants. The DICOM rescale slope is 2 and the intercept is −5. The h5py large-index fixture uses four 32 × 32 planes with the same modular pattern. Run `cargo test --locked --test arrays` without any fixture-generation tools.
