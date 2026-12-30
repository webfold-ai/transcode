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
    assert!(zarr_slice(&meta.replace("gzip", "blosc"), 0, 24, |_| panic!()).is_err());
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
