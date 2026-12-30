use transcode::scientific::{dicom_frame, hdf5_slice, netcdf_slice};
#[test]
fn native_dicom() {
    for d in [
        include_bytes!("arrays/0.dcm").as_slice(),
        include_bytes!("arrays/1.dcm").as_slice(),
    ] {
        assert_eq!(dicom_frame(d, 0, 24).unwrap().samples[0], -29.);
        assert_eq!(dicom_frame(d, 1, 24).unwrap().samples[11], 17.);
        assert!(dicom_frame(d, 2, 24).is_err());
        assert!(dicom_frame(d, 0, 23).is_err());
        for i in 0..d.len() {
            assert!(dicom_frame(&d[..i], 0, 24).is_err())
        }
    }
}
#[test]
fn named_hdf5() {
    for d in [
        include_bytes!("arrays/earliest.h5").as_slice(),
        include_bytes!("arrays/latest.h5").as_slice(),
    ] {
        for name in ["ramp", "blocks"] {
            for i in 0..2 {
                let p = hdf5_slice(d, name, i, 24).unwrap();
                assert_eq!(
                    p.samples,
                    (0..12)
                        .map(|j| (i * 12 + j) as f64 - 12.)
                        .collect::<Vec<_>>()
                )
            }
            assert!(hdf5_slice(d, name, 0, 23).is_err());
            assert!(hdf5_slice(d, name, 2, 24).is_err());
            assert!(hdf5_slice(&d[..d.len() - 1], name, 0, 24).is_err());
        }
        assert!(hdf5_slice(d, "absent", 0, 24).is_err())
    }
}
#[test]
fn netcdf_four() {
    let d = include_bytes!("arrays/four.nc");
    for name in ["image", "packed"] {
        let raw = hdf5_slice(d, name, 0, 24).unwrap();
        assert_eq!(raw.samples[6], -6.);
        let p = netcdf_slice(d, name, 0, 24).unwrap();
        assert!(p.samples[6].is_nan());
        assert_eq!(p.samples[0], -5.);
        assert_eq!(netcdf_slice(d, name, 1, 24).unwrap().samples[11], 6.5);
    }
}

#[test]
fn ome_and_zarr() {
    use transcode::scientific::{ome_level, zarr_slice};
    let attrs = include_str!("arrays/attrs.json");
    let meta = include_str!("arrays/array.json");
    let level = ome_level(attrs, 0, 0).unwrap();
    assert_eq!(level.axes, ["z", "y", "x"]);
    assert_eq!(level.path, "0");
    assert_eq!(level.scale, [2., 0.5, 0.5]);
    assert_eq!(level.translation, [0., 1., 2.]);
    assert!(ome_level(attrs, 0, 1).is_err());
    assert!(ome_level(&attrs.replace("\"0\"", "\"../0\""), 0, 0).is_err());
    let read = |k: &str| {
        Ok(Some(match k {
            "0.0.0" => include_bytes!("arrays/0.0.0.gz").to_vec(),
            "0.0.1" => include_bytes!("arrays/0.0.1.gz").to_vec(),
            "0.1.0" => include_bytes!("arrays/0.1.0.gz").to_vec(),
            "0.1.1" => include_bytes!("arrays/0.1.1.gz").to_vec(),
            _ => panic!("unexpected key"),
        }))
    };
    let p = level.slice(meta, 1, 24, read).unwrap();
    assert_eq!(p.samples, (0..12).map(f64::from).collect::<Vec<_>>());
    assert_eq!(
        zarr_slice(meta, 0, 24, |_| Ok(None)).unwrap().samples,
        [-77.; 12]
    );
    assert!(zarr_slice(meta, 0, 24, |_| Err("store".into())).is_err());
    assert!(zarr_slice(meta, 0, 23, |_| panic!()).is_err());
    assert!(zarr_slice(&meta.replace("gzip", "unsupported"), 0, 24, |_| panic!()).is_err());
    assert!(zarr_slice(meta, 0, 24, |_| Ok(Some(vec![0; 40]))).is_err());
}

#[test]
fn unsupported_or_malformed_layouts() {
    let mut d = include_bytes!("arrays/0.dcm").to_vec();
    let uid = b"1.2.840.10008.1.2.1";
    let i = d.windows(uid.len()).position(|v| v == uid).unwrap();
    d[i + uid.len() - 1] = b'2';
    assert!(dicom_frame(&d, 0, 24).is_err());
    for bytes in [
        include_bytes!("arrays/earliest.h5").as_slice(),
        include_bytes!("arrays/latest.h5").as_slice(),
        include_bytes!("arrays/four.nc").as_slice(),
    ] {
        // Exercise field boundaries, offsets and chunk indices under a small budget.
        let mut d = bytes.to_vec();
        for i in (0..d.len()).step_by(7) {
            d[i] ^= 255;
            let _ = netcdf_slice(&d, if d.len() > 10000 { "packed" } else { "blocks" }, 1, 24);
            d[i] ^= 255;
        }
    }
    let meta = include_str!("arrays/array.json");
    for i in 0..meta.len() {
        assert!(transcode::scientific::zarr_slice(&meta[..i], 0, 24, |_| Ok(None)).is_err());
    }
}
fn expected(i: usize) -> Vec<f64> {
    (0..512)
        .map(|x| ((i * 512 + x) % 73) as f64 - 33.)
        .collect()
}
#[test]
fn compressed_dicom() {
    for d in [
        include_bytes!("arrays/frames.dcm").as_slice(),
        include_bytes!("arrays/rle.dcm").as_slice(),
        include_bytes!("arrays/deflated.dcm").as_slice(),
    ] {
        for i in 0..2 {
            assert_eq!(
                dicom_frame(d, i, 1024).unwrap().samples,
                expected(i)
                    .into_iter()
                    .map(|v| 2. * v - 5.)
                    .collect::<Vec<_>>()
            )
        }
        assert!(dicom_frame(d, 1, 1023).is_err());
        assert!(dicom_frame(&d[..d.len() - 8], 0, 1024).is_err());
    }
    let d = include_bytes!("arrays/jpeg.dcm");
    let p = dicom_frame(d, 1, 1024).unwrap();
    for (j, x) in p.samples[..8].iter().enumerate() {
        assert!((x - (51. + 2. * j as f64)).abs() <= 2.)
    }
    let mut invalid = *d;
    let k = d
        .windows(8)
        .position(|x| x == [254, 255, 0, 224, 8, 0, 0, 0])
        .unwrap();
    invalid[k + 12] = 1;
    assert!(dicom_frame(&invalid, 1, 1024).is_err());
}
#[test]
fn blosc_and_v3() {
    use transcode::scientific::zarr_slice;
    let m = r#"{"shape":[2,16,32],"chunks":[2,16,32],"zarr_format":2,"compressor":{"id":"blosc"},"dtype":"<i2","filters":null,"order":"C","fill_value":0}"#;
    for d in [
        include_bytes!("arrays/lz41.blosc").as_slice(),
        include_bytes!("arrays/lz42.blosc"),
        include_bytes!("arrays/bz.blosc"),
        include_bytes!("arrays/lz4hc1.blosc"),
        include_bytes!("arrays/zlib1.blosc"),
        include_bytes!("arrays/blosclz0.blosc"),
    ] {
        assert_eq!(
            zarr_slice(m, 1, 1024, |_| Ok(Some(d.to_vec())))
                .unwrap()
                .samples,
            expected(1)
        );
        let mut bad = d.to_vec();
        bad[16] = 255;
        assert!(zarr_slice(m, 0, 1024, |_| Ok(Some(bad.clone()))).is_err())
    }
    let multi = m.replace("2,16,32", "128,16,32");
    let d = include_bytes!("arrays/multi.blosc");
    assert_eq!(
        zarr_slice(&multi, 127, 65536, |_| Ok(Some(d.to_vec())))
            .unwrap()
            .samples,
        expected(127)
    );
    let mut bad = *d;
    bad.copy_within(16..20, 20);
    assert!(zarr_slice(&multi, 0, 65536, |_| Ok(Some(bad.to_vec()))).is_err());
    let v = include_str!("arrays/v3.json");
    let mut d = *include_bytes!("arrays/v3.bin");
    assert_eq!(
        zarr_slice(v, 0, 1024, |k| {
            assert_eq!(k, "c/0/0/0");
            Ok(Some(d.to_vec()))
        })
        .unwrap()
        .samples,
        expected(0)
    );
    d[53] ^= 1;
    assert!(zarr_slice(v, 1, 1024, |_| Ok(Some(d.to_vec()))).is_err());
    assert!(zarr_slice(&v.replace("bytes", "transpose"), 1, 1024, |_| panic!()).is_err())
}
#[test]
fn hdf5_layouts() {
    let modern = include_bytes!("arrays/modern.h5").as_slice();
    let legacy = include_bytes!("arrays/legacy.h5").as_slice();
    for (d, names) in [
        (legacy, &["single", "many", "growing"][..]),
        (modern, &["single", "many", "growing", "small", "paged"][..]),
    ] {
        for name in names {
            for i in 0..2 {
                let p = hdf5_slice(d, name, i, 1024)
                    .unwrap_or_else(|e| panic!("{name} ({}) {e}", d.len()));
                assert_eq!(p.samples, expected(i));
            }
        }
    }
    let mut bad = modern.to_vec();
    bad[2186] ^= 1;
    assert!(hdf5_slice(&bad, "many", 0, 1024).is_err());
    bad[1429] = 0;
    assert!(hdf5_slice(&bad, "growing", 0, 1024).is_err());
}
#[test]
fn sharded_zstd() {
    use transcode::scientific::zarr_slice;
    for (meta, data) in [
        (
            include_str!("arrays/start.json"),
            include_bytes!("arrays/start.bin").as_slice(),
        ),
        (
            include_str!("arrays/end.json"),
            include_bytes!("arrays/end.bin").as_slice(),
        ),
    ] {
        for i in 0..2 {
            let mut calls = 0;
            let p = zarr_slice(meta, i, 1024, |key| {
                assert_eq!(key, "c/0/0/0");
                calls += 1;
                Ok(Some(data.to_vec()))
            })
            .unwrap();
            assert_eq!(calls, 1);
            assert_eq!(p.samples, expected(i));
        }
        let mut bad = data.to_vec();
        let k = if meta.contains("start") {
            0
        } else {
            bad.len() - 1
        };
        bad[k] ^= 1;
        assert!(zarr_slice(meta, 0, 1024, |_| Ok(Some(bad.clone()))).is_err());
        assert!(zarr_slice(meta, 0, 1024, |_| Ok(Some(vec![0; 83]))).is_err())
    }
}
#[test]
fn large_chunk_indexes() {
    let d = include_bytes!("arrays/big.h5").as_slice();
    for name in ["fixed", "growing"] {
        for i in 0..4 {
            let p = hdf5_slice(d, name, i, 4096).unwrap_or_else(|e| panic!("{name} {e}"));
            assert_eq!(
                p.samples,
                (0..1024)
                    .map(|x| ((i * 1024 + x) % 73) as f64 - 33.)
                    .collect::<Vec<_>>()
            );
        }
    }
    for (name, signature, index) in [("fixed", b"FADB", 14), ("growing", b"EASB", 14)] {
        let mut bad = d.to_vec();
        let p = d.windows(4).position(|x| x == signature).unwrap();
        bad[p + index] ^= 128;
        assert!(hdf5_slice(&bad, name, 0, 4096).is_err());
    }
}
#[test]
fn predictive_lossless() {
    for (d, factor) in [
        (include_bytes!("arrays/ls.dcm").as_slice(), 1.),
        (include_bytes!("arrays/ls16.dcm").as_slice(), 471.),
    ] {
        for i in 0..2 {
            let p = dicom_frame(d, i, 1024).unwrap();
            assert_eq!(
                p.samples,
                expected(i)
                    .into_iter()
                    .map(|x| (x + 60.) * factor * 2. - 5.)
                    .collect::<Vec<_>>()
            )
        }
        assert!(dicom_frame(&d[..d.len() - 10], 1, 1024).is_err())
    }
}
#[test]
fn wavelet_lossless() {
    for (d, factor) in [
        (include_bytes!("arrays/j2k.dcm").as_slice(), 1.),
        (include_bytes!("arrays/j2k16.dcm").as_slice(), 471.),
        (include_bytes!("arrays/wave.dcm").as_slice(), 1.),
    ] {
        for i in 0..2 {
            let p = dicom_frame(d, i, 1024).unwrap_or_else(|e| panic!("{} {i} {e}", d.len()));
            for (a, b) in p.samples.iter().zip(expected(i)) {
                assert_eq!(*a, (b + 60.) * factor * 2. - 5., "{} {i}", d.len())
            }
        }
        assert!(dicom_frame(&d[..d.len() - 10], 1, 1024).is_err())
    }
}

#[test]
fn near_lossless_bound() {
    let d = include_bytes!("arrays/lsnear.dcm");
    for i in 0..2 {
        let p = dicom_frame(d, i, 1024).unwrap();
        assert_eq!(p.samples.len(), 512);
        // FFmpeg NEAR=1, followed by the fixture's rescale slope of two.
        for (x, y) in p.samples.iter().zip(expected(i)) {
            assert!((*x - ((y + 60.) * 2. - 5.)).abs() <= 2.);
        }
    }
    let mut bad = d.to_vec();
    let pos = bad
        .windows(22)
        .position(|s| s == b"1.2.840.10008.1.2.4.81")
        .unwrap();
    bad[pos + 21] = b'0';
    assert!(dicom_frame(&bad, 0, 1024).is_err());
}
