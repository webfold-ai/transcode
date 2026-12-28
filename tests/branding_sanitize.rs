#![cfg(all(feature = "webp-decode", feature = "jpeg-progressive"))]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn run(mode: &str, input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_transcode-branding-sanitize"))
        .arg(mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn successful_binary_transport_returns_only_redrawn_same_format() {
    let pixels = [12, 34, 56, 100, 70, 80, 90, 255];
    let input = transcode::png::encode(2, 1, &pixels, true).unwrap();
    let out = run("logo", &input);
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    assert_eq!(
        transcode::png::decode_bounded(&out.stdout, out.stdout.len(), 2)
            .unwrap()
            .pixels,
        pixels
    );
    let out = run("avatar", &input);
    assert!(out.status.success());
    assert_eq!(
        transcode::png::decode_bounded(&out.stdout, out.stdout.len(), 2)
            .unwrap()
            .pixels,
        pixels
    );
}

#[test]
fn successful_jpeg_and_still_webp_binary_transport() {
    let rgba = [
        90, 130, 180, 255, 90, 130, 180, 255, 90, 130, 180, 255, 90, 130, 180, 255,
    ];
    let jpeg = transcode::jpeg::encode(2, 2, &rgba, 90).unwrap();
    let out = run("avatar", &jpeg);
    assert!(out.status.success());
    assert!(out.stdout.starts_with(b"\xff\xd8\xff"));
    let decoded = transcode::jpeg::decode_bounded(&out.stdout, out.stdout.len(), 4).unwrap();
    assert_eq!((decoded.width, decoded.height), (2, 2));
    let rgba = [
        90, 130, 180, 128, 10, 20, 30, 255, 40, 60, 80, 0, 100, 120, 140, 200,
    ];
    let webp = transcode::webp::encode(2, 2, &rgba).unwrap();
    let out = run("avatar", &webp);
    assert!(out.status.success());
    let decoded = transcode::webp::decode_bounded(&out.stdout, out.stdout.len(), 4).unwrap();
    assert_eq!(decoded.pixels, rgba);
}

#[test]
fn ordinary_invalid_input_and_byte_budget_refuse_without_payload() {
    for input in [b"not an image".to_vec(), vec![0; 512 * 1024 + 1]] {
        let out = run("avatar", &input);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert!(out.stderr.is_empty());
    }
    let out = run("unknown", b"");
    assert_eq!(out.status.code(), Some(64));
    assert!(out.stdout.is_empty());
}

#[test]
fn actual_bridge_returns_one_webp_frame() {
    // Independent valid two-frame 2x2 red/blue WebP animation.
    let input = [
        82, 73, 70, 70, 132, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88, 10, 0, 0, 0, 2, 0, 0, 0, 1,
        0, 0, 1, 0, 0, 65, 78, 73, 77, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 65, 78, 77, 70, 40, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 2, 86, 80, 56, 76, 15, 0, 0, 0, 47, 1, 64,
        0, 0, 7, 16, 253, 143, 254, 7, 34, 162, 255, 1, 0, 65, 78, 77, 70, 40, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 0, 86, 80, 56, 76, 15, 0, 0, 0, 47, 1, 64, 0, 0, 7, 16,
        209, 255, 254, 7, 34, 162, 255, 1, 0,
    ];
    let out = run("logo", &input);
    assert!(out.status.success());
    let image = transcode::webp::decode_bounded(&out.stdout, out.stdout.len(), 4).unwrap();
    assert_eq!((image.width, image.height), (2, 2));
    assert!(image.pixels.chunks_exact(4).all(|p| p == [255, 0, 0, 255]));
}
