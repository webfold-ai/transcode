//! Tiny synthetic fixtures generated independently of this crate.
use transcode::{metadata, png, preview};
const JPEG: &[u8] = include_bytes!("rasters/odd.jpg");
const ADAM: &[u8] = include_bytes!("rasters/png-interlaced.png");
#[test]
fn progressive_odd_dimensions() {
    let img = preview::decode_image(JPEG).unwrap();
    assert_eq!((img.width, img.height), (37, 23));
    assert!(img.pixels[0] > 220 && img.pixels[2] < 30);
    assert!(img.pixels[37 * 22 * 4 + 2] > 220);
    assert!(preview::decode_limited(JPEG, 850).is_err());
    assert!(preview::decode_image(&JPEG[..JPEG.len() - 2]).is_err());
}
#[test]
fn keyed_and_interlaced() {
    for data in [
        include_bytes!("rasters/png-gray-key.png").as_slice(),
        include_bytes!("rasters/png-rgb-key.png").as_slice(),
    ] {
        let img = png::decode(data).unwrap();
        assert!(img.pixels.chunks_exact(4).any(|p| p[3] == 0));
    }
    assert_eq!(ADAM[28], 1);
    let img = png::decode(ADAM).unwrap();
    assert_eq!(
        img.pixels.len(),
        img.width as usize * img.height as usize * 4
    );
    assert!(png::decode_limited(ADAM, 1).is_err());
    let mut bad = ADAM.to_vec();
    bad[29] ^= 1;
    assert!(png::decode(&bad).is_err());
}
#[test]
fn app_segments() {
    let mut data = b"\xff\xd8".to_vec();
    for i in [2u8, 1] {
        data.extend(b"\xff\xe2\0\x11ICC_PROFILE\0");
        data.extend([i, 2, i + 40]);
    }
    data.extend(b"\xff\xe1\0\x0aExif\0\0II\xff\xd9");
    let m = metadata::read(&data).unwrap();
    assert_eq!(m.exif.unwrap(), b"II");
    assert_eq!(m.icc.unwrap(), [41, 42]);
    data[18] = 1;
    assert!(metadata::read(&data).is_err());
}
#[test]
fn bounded_webp_metadata() {
    let mut data = b"RIFF\x0e\0\0\0WEBPXMP \x01\0\0\0x\0".to_vec();
    assert_eq!(metadata::read(&data).unwrap().xmp.unwrap(), b"x");
    data[16] = 255;
    assert!(metadata::read(&data).is_err());
}
#[cfg(feature = "webp-full")]
#[test]
fn webp_with_alpha() {
    let image = png::Image {
        width: 11,
        height: 7,
        pixels: [60, 140, 220, 123].repeat(77),
    };
    let data = transcode::webp::encode_lossy(&image, 85).unwrap();
    let decoded = preview::decode_limited(&data, 77).unwrap();
    assert_eq!((decoded.width, decoded.height), (11, 7));
    assert!(decoded.pixels.chunks_exact(4).all(|p| p[3] == 123));
    assert!(preview::decode_limited(&data, 76).is_err());
    assert!(transcode::webp::encode_lossy(&image, 101).is_err());
}

#[test]
fn four_scan_progressive_matches_baseline() {
    let p: Vec<u8> = (0..37 * 23)
        .flat_map(|i| [(i * 3) as u8, (i * 13) as u8, (i / 5) as u8, 255])
        .collect();
    let b = transcode::jpeg::encode(37, 23, &p, 90).unwrap();
    let a = transcode::jpeg::encode_progressive(37, 23, &p, 90).unwrap();
    assert_eq!(a.windows(2).filter(|x| *x == [255, 218]).count(), 4);
    assert_eq!(
        preview::decode_image(&b).unwrap().pixels,
        preview::decode_image(&a).unwrap().pixels
    );
}
#[cfg(feature = "webp-full")]
#[test]
fn animated_export() {
    use transcode::webp::*;
    let f = |rgba: [u8; 4]| png::Image {
        width: 17,
        height: 13,
        pixels: rgba.repeat(17 * 13),
    };
    let a = f([240, 20, 10, 255]);
    let b = f([0, 0, 230, 100]);
    for q in [None, Some(90)] {
        let bytes = encode_animation(&[(&a, 60), (&b, 80)], 2, q).unwrap();
        let p = decode(&bytes, 221).unwrap();
        assert!(p.pixels.chunks_exact(4).all(|c| c[0] > 200 && c[3] == 255));
        let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(d.num_frames(), 2);
        let mut buf = vec![0; 17 * 13 * 4];
        assert_eq!(d.read_frame(&mut buf).unwrap(), 60);
        assert_eq!(d.read_frame(&mut buf).unwrap(), 80);
        assert!(buf.chunks_exact(4).all(|p| p[3] == 100 && p[2] > 200));
    }
    assert!(encode_animation(&[(&a, 0)], 0, None).is_err());
}
