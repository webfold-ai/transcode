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

#[test]
fn optimized_jpeg_preserves_samples() {
    for &(w, h) in &[(1, 1), (37, 23), (128, 83)] {
        let p: Vec<_> = (0..w * h)
            .flat_map(|i| [(i % w) as u8, (i / h) as u8, 91, 255])
            .collect();
        for quality in [1, 90, 100] {
            let a = transcode::jpeg::encode(w, h, &p, quality).unwrap();
            let b = transcode::jpeg::encode_optimized(w, h, &p, quality).unwrap();
            assert!(b.len() < a.len());
            assert_eq!(
                transcode::jpeg::decode(&a).unwrap().pixels,
                transcode::jpeg::decode(&b).unwrap().pixels
            );
        }
    }
}

// libtiff fixture. Four pages with identical unsigned sample patterns, scaled
// to float on page 4. Covers row and tile padding and LZW width changes.
#[test]
fn independent_tiff_pages() {
    let data = include_bytes!("rasters/planes.tif");
    for page in 0..4 {
        let p = transcode::scientific::tiff_page(data, page, 1015).unwrap();
        assert_eq!((p.width, p.height), (35, 29));
        for (i, &v) in p.samples.iter().enumerate() {
            let expected = ((i * i + 5 * i) & 65535) as f64;
            assert_eq!(
                v,
                if page == 3 {
                    expected / 4. - 333.
                } else {
                    expected
                }
            );
        }
    }
    assert!(transcode::scientific::tiff_page(data, 4, 1015).is_err());
    assert!(transcode::scientific::tiff_page(data, 2, 1014).is_err());
}
#[test]
fn npy_column_major_half() {
    let h = b"{'shape': (2, 3), 'descr': '<f2', 'fortran_order': True, }\n";
    let mut d = b"\x93NUMPY\x01\0".to_vec();
    d.extend((h.len() as u16).to_le_bytes());
    d.extend(h);
    for x in [0x3c00u16, 0x4400, 0x4000, 0x4500, 0x4200, 0x4600] {
        d.extend(x.to_le_bytes())
    }
    assert_eq!(
        transcode::scientific::npy(&d, 6).unwrap().samples,
        [1., 2., 3., 4., 5., 6.]
    );
}
