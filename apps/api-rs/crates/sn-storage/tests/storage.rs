use bytes::Bytes;
use exif::{Field, In, Rational, Tag, Value, experimental::Writer};
use image::{ImageEncoder, ImageFormat, codecs::jpeg::JpegEncoder};
use sn_storage::{
    Error, LocalStorage, build_object_key,
    image_proc::{Fit, OutputFormat, ProcessOptions, Variant, inspect_image, process_image},
    sanitize_dir,
};
use std::io::Cursor;

#[test]
fn object_keys_preserve_names_and_reject_nonrelative_components() {
    for path in [
        "../other",
        "a/../b",
        "/absolute",
        "folder//child",
        "a\\b",
        "a\0b",
        "a/%2e%2e",
        "C:/dir",
    ] {
        assert!(sanitize_dir(path).is_err(), "{path}");
    }
    for name in ["../file", "a/b", "/file", "file\0", ".", "..", "COM1.txt"] {
        assert!(build_object_key("", name).is_err());
    }
    let key = build_object_key("a/b", "照片 1.jpg").unwrap();
    let leaf = key
        .strip_prefix("a/b/")
        .unwrap()
        .strip_suffix("-照片 1.jpg")
        .unwrap();
    assert_eq!(uuid::Uuid::parse_str(leaf).unwrap().get_version_num(), 7);
}
#[cfg(unix)]
#[tokio::test]
async fn local_operations_reject_symlinks_and_leave_outside_file_intact() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let protected = outside.path().join("sample");
    std::fs::write(&protected, b"outside").unwrap();
    symlink(outside.path(), root.path().join("linked")).unwrap();
    symlink(&protected, root.path().join("leaf")).unwrap();
    let storage = LocalStorage::new(root.path());
    for key in ["linked/sample", "leaf"] {
        assert!(
            storage
                .put_object(key, Bytes::from_static(b"new"), "text/plain")
                .await
                .is_err()
        );
        assert!(storage.get_object(key).await.is_err());
        assert!(storage.delete_object(key).await.is_err());
    }
    assert_eq!(std::fs::read(protected).unwrap(), b"outside");
    storage
        .put_object("safe/deep/file", Bytes::from_static(b"one"), "text/plain")
        .await
        .unwrap();
    assert!(matches!(
        storage
            .put_object("safe/deep/file", Bytes::from_static(b"two"), "text/plain")
            .await,
        Err(Error::Exists)
    ));
    assert_eq!(
        storage
            .head_object("safe/deep/file")
            .await
            .unwrap()
            .unwrap()
            .size,
        3
    );
    storage.delete_object("safe/deep/file").await.unwrap();
    assert!(
        storage
            .head_object("safe/deep/file")
            .await
            .unwrap()
            .is_none()
    );
}

fn jpeg(exif: Vec<u8>) -> Bytes {
    let mut data = Vec::new();
    let mut encoder = JpegEncoder::new(&mut data);
    encoder.set_exif_metadata(exif).unwrap();
    encoder
        .encode(&[180; 12 * 6 * 3], 12, 6, image::ExtendedColorType::Rgb8)
        .unwrap();
    data.into()
}
fn tags() -> Vec<u8> {
    let ascii = |s: &str| Value::Ascii(vec![s.as_bytes().to_vec()]);
    let angle = |degrees: u32| {
        Value::Rational(vec![
            Rational {
                num: degrees,
                denom: 1,
            },
            Rational { num: 30, denom: 1 },
            Rational { num: 0, denom: 1 },
        ])
    };
    let fields = [
        (Tag::Make, ascii("Camera")),
        (Tag::Model, ascii("Model A")),
        (Tag::Software, ascii("Editor")),
        (Tag::DateTime, ascii("2026:10:21 12:00:00")),
        (Tag::DateTimeOriginal, ascii("2026:10:20 12:00:00")),
        (Tag::GPSLatitude, angle(30)),
        (Tag::GPSLatitudeRef, ascii("S")),
        (Tag::GPSLongitude, angle(120)),
        (Tag::GPSLongitudeRef, ascii("E")),
        (Tag::Orientation, Value::Short(vec![6])),
    ]
    .map(|(tag, value)| Field {
        tag,
        value,
        ifd_num: In::PRIMARY,
    });
    let mut writer = Writer::new();
    for field in &fields {
        writer.push_field(field);
    }
    let mut cursor = Cursor::new(Vec::new());
    writer.write(&mut cursor, true).unwrap();
    cursor.into_inner()
}
#[tokio::test]
async fn exif_gps_rotation_quality_and_fit() {
    let source = jpeg(tags());
    let info = inspect_image(source.clone()).await.unwrap().unwrap();
    assert_eq!((info.width, info.height), (12, 6));
    let exif = info.exif.unwrap();
    assert_eq!(exif.make.as_deref(), Some("Camera"));
    assert_eq!(exif.model.as_deref(), Some("Model A"));
    assert_eq!(exif.software.as_deref(), Some("Editor"));
    assert_eq!(
        exif.date_time_original.as_deref(),
        Some("2026:10:20 12:00:00")
    );
    assert!(exif.date_time.is_some());
    let gps = exif.gps.unwrap();
    assert_eq!((gps.lat, gps.lng), (-30.5, 120.5));
    let variant = |fit, format| Variant {
        width: Some(8),
        height: Some(8),
        fit: Some(fit),
        format: Some(format),
        quality: Some(92),
    };
    let images = process_image(
        source.clone(),
        ProcessOptions {
            variants: vec![
                variant(Fit::Contain, OutputFormat::Png),
                variant(Fit::Cover, OutputFormat::Jpeg),
                variant(Fit::Fill, OutputFormat::Webp),
            ],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    for (image, (expected, format)) in images.into_iter().zip([
        ((4, 8), ImageFormat::Png),
        ((8, 8), ImageFormat::Jpeg),
        ((8, 8), ImageFormat::WebP),
    ]) {
        assert_eq!((image.width, image.height), expected);
        assert_eq!(image::guess_format(&image.bytes).unwrap(), format);
    }
    let images = process_image(
        source.clone(),
        ProcessOptions {
            auto_rotate: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!((images[0].width, images[0].height), (12, 6));
    for options in [
        ProcessOptions {
            quality: 0,
            ..Default::default()
        },
        ProcessOptions {
            width: Some(u32::MAX),
            ..Default::default()
        },
        ProcessOptions {
            widths: vec![10; 9],
            ..Default::default()
        },
    ] {
        assert!(process_image(source.clone(), options).await.is_err());
    }
}
#[tokio::test]
async fn metadata_degrades_safely_for_nonimages_and_incomplete_exif() {
    assert!(
        inspect_image(Bytes::from_static(b"hello"))
            .await
            .unwrap()
            .is_none()
    );
    let info = inspect_image(jpeg(b"invalid exif".to_vec()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((info.width, info.height), (12, 6));
    assert!(info.exif.is_none());
}
