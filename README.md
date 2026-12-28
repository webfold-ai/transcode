# transcode

![transcode](assets/social-card.png)

[![CI](https://github.com/webfold-ai/transcode/actions/workflows/ci.yml/badge.svg)](https://github.com/webfold-ai/transcode/actions/workflows/ci.yml)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/webfold-ai/transcode/badge)](https://scorecard.dev/viewer/?uri=github.com/webfold-ai/transcode)
Rust code that decodes and encodes audio, image and video formats (PNG, JPEG, FLAC, AAC, H.264 and others), written from scratch with no C libraries.

## Status

0.1.0, pre-release. There is no release yet; use it from git. Some formats work in both directions and others are partial or encode-only. The table under "What works today" and [ROADMAP.md](ROADMAP.md) are the authoritative status. Nothing here claims conformance with a specification beyond what the tests check. The library uses only `std` by default: no ffmpeg, libpng, libjpeg, zlib or other C libraries at runtime. The optional `webp-decode` and `jpeg-progressive` features enable independently verified pure-Rust decoder paths. Default codecs continue to have no runtime dependencies.

## What it does

The library reads and writes the formats in the table below. A command-line program converts WAV audio (sample rate, bit depth, channels) and runs self-tests for individual codec stages. Some integration tests check H.264 and AV1 output against ffmpeg when ffmpeg is installed.

## What works today

Status is taken from [ROADMAP.md](ROADMAP.md) and the source. "Encode" means the crate's own
encoder. Round-trip and external-decoder checks are listed in the Verification section.

| Format | Decode | Encode | Notes |
|---|:--:|:--:|---|
| PNG | RGBA8 | RGBA8 | 8-bit or packed 1/2/4-bit grayscale/indexed, non-interlaced; bounded entrypoint also admits 16-bit and Adam7 (`src/png.rs`) |
| JPEG | Sequential; progressive opt-in | Baseline | `jpeg-progressive` enables explicit bounded 8-bit, 1/3-component progressive decoding; default sequential decoder remains unchanged (`src/jpeg.rs`) |
| WebP | Still VP8/VP8L, opt-in | Lossless (VP8L) | Enable `webp-decode` and call `webp::decode_bounded`; existing native encoder output is not compact (`src/webp.rs`) |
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

For untrusted still WebP bytes, explicitly opt in to `webp::decode_bounded(bytes, max_input_bytes, max_pixels)`. The canonical RGBA8 raster carries no metadata and preserves alpha; callers must re-encode pixels to strip file metadata. Encoded input is capped at 25 MiB and decoded pixels at 25 million before materialization (caller limits may be lower). The still decoder refuses animation. A separate bounded first-frame policy is available for branding. The decoder internal workspace is not a hard RSS bound; production services must enforce their own isolation and resource budgets. The default dependency graph remains unchanged. Native PNG and JPEG also expose explicit bounded decode entrypoints. PNG inflation uses exact scanline output bounds and in-place unfiltering. The bounded PNG entrypoint projects 16-bit channels to high-byte RGBA8 and supports Adam7 using seven exact bounded scanline passes, independent per-pass filter history and a single output raster. The branding adapter separately uses saturating 16-bit grayscale conversion for compatibility; source-precision color-key alpha is preserved in both.

The opt-in `image_sanitize::sanitize_still` and local `sanitize_still` example redraw image pixels into the original PNG/JPEG/WebP format, with no URL, no upscale, 2 MiB source, 25 million pixels, and 512-pixel maximum side. Resizing uses premultiplied-alpha area averaging; WebP uses the pinned Rust lossless predictor rather than the default literal stream. This accepts only the stated native subset (progressive JPEG requires a separate feature; APNG remains unqualified); not a replacement for a fully featured image library or a production upload service. Same-format and alpha behavior are separate from byte size and compression quality. Decoder workspace isolation remains an application responsibility. For the explicit first-frame branding policy, call `image_sanitize::sanitize_first_frame`: animated WebP canvas and every frame header are checked (2 MiB source, 25M canvas pixels, at most 128 frames and 1024 top-level chunks, aggregate declared frame area at most four times the pixel cap). Only the qualified first frame payload is decoded by the existing bounded still codec and placed into a fresh RGB/transparent-black canvas. No later frame is decoded and no metadata is retained; disposal is irrelevant to first-frame output. The still-only entrypoint continues to refuse animation. APNG remains outside the local sanitizer subset. The optional progressive JPEG path uses pinned zune-jpeg/zune-core with strict decoding, no unsafe/SIMD features, dimension and scan limits. It is invoked by the sanitizer only after the native codec identifies and refuses a progressive frame, never after unrelated decode errors.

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

## Local branding invocation (opt-in)

Build the separate process with:

```sh
cargo build --release --locked --features webp-decode,jpeg-progressive --bin transcode-branding-sanitize
```

Invoke a fixed, release-pinned binary with argv `logo` (2 MiB source) or
`avatar` (512 KiB source). Send the original image bytes to stdin and close
it; do not provide URLs, file locations, credentials, MIME guesses, or shell
strings. It returns the same-format sanitized still image as binary stdout,
at most 2 MiB, only on exit 0. Exit 2 is input/format/limit refusal, 64 is
incorrect invocation, and other nonzero exits are process/I/O failure. Refusal
returns no image payload and does not include the original bytes or metadata.
No output is usable unless process exit is successful and the caller verifies
the binary framing, expected MIME, and output limit. The existing caller's
authentication, membership, private storage, source admission and request body
limits remain separate, unchanged responsibilities.

The caller must also impose an external execution deadline, process memory
limit, bounded concurrency and stdout size, and use a no-network sandbox.
The native codec's byte, pixel and scan/frame admission checks are not a
hard process RSS guarantee. Do not automatically retry a rejected or failed
decode through a broader decoder. The binary is source-qualified locally;
it is not a deployment or a claim of complete third-party decoder parity.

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
- Animated WebP playback (first-frame only), lossy WebP encoding, Opus decoding and H.264 or AV1 decoding are not supported (see the table).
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

Report vulnerabilities privately. See [SECURITY.md](SECURITY.md). Do not open a public issue. The crate forbids `unsafe` code and has no runtime dependencies.
