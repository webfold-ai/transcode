// Independent fixtures. Fortran-order arange(24).reshape((3,2,2,2), order="F"),
// int16, nibabel 5.5.0 slope/intercept 2,-3. pynrrd 1.1.4 uses t=0, big endian.
use transcode::scientific::{nifti_slice, nrrd_slice, Plane};
const NII: &[u8] = include_bytes!("volume/test.nii.gz");
const NRRD: &[u8] = include_bytes!("volume/gzip.nrrd");
#[test]
fn volumes() {
    let p = nifti_slice(NII, 3, 24).unwrap();
    assert_eq!((p.width, p.height), (3, 2));
    assert_eq!(p.samples, [33., 35., 37., 39., 41., 43.]);
    assert_eq!(
        nrrd_slice(NRRD, 1, 12).unwrap().samples,
        [6., 7., 8., 9., 10., 11.]
    );
    assert!(nifti_slice(NII, 0, 23).is_err());
    assert!(nrrd_slice(NRRD, 0, 11).is_err());
    assert!(nifti_slice(NII, 4, 24).is_err());
    assert!(nrrd_slice(NRRD, usize::MAX, 12).is_err());
}
#[test]
fn invalid_gzip() {
    type Reader = fn(&[u8], usize, usize) -> Result<Plane, String>;
    for (d, f) in [(NII, nifti_slice as Reader), (NRRD, nrrd_slice)] {
        for i in 0..d.len() {
            assert!(f(&d[..i], 0, 24).is_err());
        }
        for i in [d.len() - 8, d.len() - 4] {
            let mut bad = d.to_vec();
            bad[i] ^= 1;
            assert!(f(&bad, 0, 24).is_err());
        }
        let mut bad = d.to_vec();
        bad.insert(d.len() - 8, 0);
        assert!(f(&bad, 0, 24).is_err());
    }
}
#[test]
fn inline_only() {
    let mut d =
        b"NRRD0005\r\ntype: uchar\r\nsizes: 2 1\r\ndimension: 2\r\nencoding: raw\r\n".to_vec();
    assert_eq!(
        nrrd_slice(&[&d[..], b"\r\nAB"].concat(), 0, 2)
            .unwrap()
            .samples,
        [65., 66.]
    );
    for bad in [
        "datafile: other",
        "data file: other",
        "byte skip: 1",
        "sizes: 1 2",
    ] {
        let mut v = d.clone();
        v.extend(format!("{bad}\r\n\r\nAB").bytes());
        assert!(nrrd_slice(&v, 0, 2).is_err());
    }
    d.extend(b"\r\nA");
    assert!(nrrd_slice(&d, 0, 2).is_err());
}
#[test]
fn swapped_header_and_floats() {
    let mut d = vec![0; 352];
    d[..4].copy_from_slice(&348_i32.to_be_bytes());
    d[344..348].copy_from_slice(b"n+1\0");
    for (i, n) in [(40, 2i16), (42, 2), (44, 1), (70, 16), (72, 32)] {
        d[i..i + 2].copy_from_slice(&n.to_be_bytes());
    }
    d[108..112].copy_from_slice(&352_f32.to_be_bytes());
    d[116..120].copy_from_slice(&13_f32.to_be_bytes());
    d.extend(2.5_f32.to_be_bytes());
    d.extend((-1.5_f32).to_be_bytes());
    assert_eq!(nifti_slice(&d, 0, 2).unwrap().samples, [2.5, -1.5]);
    for i in [43, 73, 108, 345] {
        let mut invalid = d.clone();
        invalid[i] ^= 2;
        assert!(nifti_slice(&invalid, 0, 2).is_err());
    }
}
/// NiBabel 5.5.0, qform scanner rotation + left-handed z, separate MNI sform.
#[test]
fn nifti_two_world_coordinates_and_reused_inflate() {
    use transcode::scientific::{nifti, Geometry};
    let d = include_bytes!("volume/spatial.nii.gz");
    let v = nifti(d, 24).unwrap();
    assert_eq!(v.dimensions(), [3, 2, 2, 2]);
    let Geometry::Nifti {
        version,
        units,
        qform: Some(q),
        sform: Some(s),
        time_offset,
        ..
    } = v.geometry()
    else {
        panic!()
    };
    assert_eq!(
        (*version, *units, q.code, s.code, *time_offset),
        (2, 10, 1, 4, 2.)
    );
    assert_eq!(s.point(1., 1., 1.), [15., -5., -4.]);
    for (a, b) in q.point(1., 1., 1.).into_iter().zip([1., 7., 1.]) {
        assert!((a - b).abs() < 1e-8);
    }
    assert_eq!(v.slice(0).unwrap().samples, [-2., 0., 2., 4., 6., 8.]);
    assert_eq!(v.slice(3).unwrap().samples, [34., 36., 38., 40., 42., 44.]);
    assert!(v.slice(4).is_err());
    assert!(nifti(d, 23).is_err());
}
#[test]
fn retain_case_sensitive_space_fields() {
    use transcode::scientific::{nrrd, Geometry};
    let bytes=b"NRRD0005\ntype: uchar\nencoding: raw\ndimension: 3\nsizes: 1 1 2\nspace: RAS\nspace origin: (2,1,0)\nspace directions: (1,0,0) (0,1,0) (0,0,3)\n\nAB";
    let v = nrrd(bytes, 2).unwrap();
    let Geometry::Nrrd(meta) = v.geometry() else {
        panic!()
    };
    assert_eq!(meta["space"], "RAS");
    assert_eq!(meta["space origin"], "(2,1,0)");
    assert_eq!(v.slice(1).unwrap().samples, [66.]);
}
#[test]
fn direction_vectors_in_storage_order() {
    use transcode::scientific::nrrd;
    let data = |dirs: &str| {
        format!("NRRD0005\ntype: uint8\nencoding: raw\ndimension: 4\nsizes: 1 1 1 2\nspace: LPS\nspace origin: (10, -1, 2)\nspace directions: {dirs}\n\nAB")
    };
    let dirs = "(0, 2, 0) (-1,0,0) (0,0,-3) none";
    let space = nrrd(data(dirs).as_bytes(), 2)
        .unwrap()
        .nrrd_space()
        .unwrap();
    assert_eq!(space.point(&[2., 1., 0.5, 99.]).unwrap(), [9., 3., 0.5]);
    assert_eq!(space.directions[3], None);
    assert!(space.point(&[0.; 3]).is_err());
    for s in [
        "(nan,1,2) none none none",
        "(1,2,3) none none",
        "none none none none none",
        "(1,2,3)none none none",
    ] {
        assert!(nrrd(data(s).as_bytes(), 2).unwrap().nrrd_space().is_err());
    }
}
