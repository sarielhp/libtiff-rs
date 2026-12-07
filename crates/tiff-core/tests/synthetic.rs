//! Synthetic-image tests: FillOrder=2, RGBA orientations, Gray32,
//! packed YCbCr subsampling, defaulted tags, custom field registration
//! and codec queries. Expected values are derived by hand from the
//! constructed pixel data (and cross-checked against the C oracle
//! during development).

use std::fs::File;
use std::io::Cursor;

use tiff_core::codec_query::{configured_codecs, is_codec_configured};
use tiff_core::fields::{FieldInfo, TiffDataType, TiffSetGetFieldType};
use tiff_core::{TagValue, TiffDocument};

fn path(rel: &str) -> String {
    format!("{}/../../{rel}", env!("CARGO_MANIFEST_DIR"))
}

fn open(rel: &str) -> TiffDocument<File> {
    TiffDocument::open(File::open(path(rel)).unwrap()).unwrap()
}

#[derive(Default, Clone)]
struct Synth {
    width: u32,
    height: u32,
    bps: Vec<u16>,
    spp: u16,
    photometric: u16,
    compression: u16,
    predictor: Option<u16>,
    fill_order: u16,
    orientation: u16,
    rows_per_strip: u32,
    sample_format: Vec<u16>,
    extra: Vec<u16>,
    subsampling: Option<[u16; 2]>,
    data: Vec<u8>,
}

fn build(s: &Synth) -> Vec<u8> {
    let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new();
    let longs = |entries: &mut Vec<(u16, u16, u32, Vec<u8>)>, tag: u16, v: u32| {
        entries.push((tag, 4, 1, v.to_le_bytes().to_vec()));
    };
    let shorts = |entries: &mut Vec<(u16, u16, u32, Vec<u8>)>, tag: u16, vs: &[u16]| {
        let mut b = Vec::new();
        for v in vs {
            b.extend_from_slice(&v.to_le_bytes());
        }
        entries.push((tag, 3, vs.len() as u32, b));
    };
    let sp1 = |entries: &mut Vec<(u16, u16, u32, Vec<u8>)>, tag: u16, v: u16| {
        shorts(entries, tag, &[v])
    };
    longs(&mut entries, 256, s.width);
    longs(&mut entries, 257, s.height);
    shorts(
        &mut entries,
        258,
        if s.bps.is_empty() { &[8] } else { &s.bps },
    );
    sp1(&mut entries, 259, s.compression);
    sp1(&mut entries, 262, s.photometric);
    longs(&mut entries, 273, 0); // patched to data offset below
    if s.fill_order != 0 && s.fill_order != 1 {
        sp1(&mut entries, 266, s.fill_order);
    }
    if s.orientation != 0 && s.orientation != 1 {
        sp1(&mut entries, 274, s.orientation);
    }
    sp1(&mut entries, 277, s.spp);
    longs(&mut entries, 278, s.rows_per_strip);
    longs(&mut entries, 279, s.data.len() as u32);
    sp1(&mut entries, 284, 1);
    if let Some(p) = s.predictor {
        sp1(&mut entries, 317, p);
    }
    if !s.extra.is_empty() {
        shorts(&mut entries, 338, &s.extra);
    }
    if !s.sample_format.is_empty() {
        shorts(&mut entries, 339, &s.sample_format);
    }
    if let Some(ss) = s.subsampling {
        shorts(&mut entries, 530, &ss);
    }
    entries.sort_by_key(|e| e.0);
    let n = entries.len();
    let ifd_end = 8 + 2 + 12 * n + 4;
    let mut ext_offsets = Vec::new();
    let mut ext_blobs: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut cursor = ifd_end as u32;
    for e in &entries {
        if e.3.len() > 4 {
            if cursor % 2 == 1 {
                cursor += 1;
            }
            ext_offsets.push(cursor);
            ext_blobs.push((cursor, e.3.clone()));
            cursor += e.3.len() as u32;
        } else {
            ext_offsets.push(0);
        }
    }
    if cursor % 2 == 1 {
        cursor += 1;
    }
    let data_offset = cursor;
    for e in entries.iter_mut() {
        if e.0 == 273 {
            e.3 = data_offset.to_le_bytes().to_vec();
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&(n as u16).to_le_bytes());
    for (i, e) in entries.iter().enumerate() {
        out.extend_from_slice(&e.0.to_le_bytes());
        out.extend_from_slice(&e.1.to_le_bytes());
        out.extend_from_slice(&e.2.to_le_bytes());
        if e.3.len() <= 4 {
            let mut b = [0u8; 4];
            b[..e.3.len()].copy_from_slice(&e.3);
            out.extend_from_slice(&b);
        } else {
            out.extend_from_slice(&ext_offsets[i].to_le_bytes());
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut pos = ifd_end as u32;
    for (off, bytes) in ext_blobs {
        while pos < off {
            out.push(0);
            pos += 1;
        }
        out.extend_from_slice(&bytes);
        pos += bytes.len() as u32;
    }
    while (out.len() as u32) < data_offset {
        out.push(0);
    }
    out.extend_from_slice(&s.data);
    out
}

fn rev_bits(data: &[u8]) -> Vec<u8> {
    data.iter().map(|b| b.reverse_bits()).collect()
}

fn pack(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16) | 0xff00_0000
}

#[test]
fn fillorder2_uncompressed() {
    // 8x3, 1-bit: stored bytes are the bit-reversal of the MSB-first rows.
    let expected: Vec<u8> = vec![0b1010_0000, 0b1100_0000, 0b0111_1000];
    let s = Synth {
        width: 8,
        height: 3,
        bps: vec![1],
        spp: 1,
        photometric: 1,
        compression: 1,
        fill_order: 2,
        rows_per_strip: 3,
        data: rev_bits(&expected),
        ..Default::default()
    };
    let bytes = build(&s);
    let mut doc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    let mut out = vec![0u8; 1];
    for (r, want) in expected.iter().enumerate() {
        doc.read_scanline(&mut out, r as u32, 0).unwrap();
        assert_eq!(out[0], *want, "row {r}");
    }
}

#[test]
fn fillorder2_fax4_and_fax3_bitrev() {
    // Fax4: bit-reversing the stored strip + FillOrder=2 must decode to
    // the same scanlines as the original file.
    {
        let rel = "upstream/image-tiff/tests/images/fax4.tiff";
        let mut orig = open(rel);
        let mut raw = vec![0u8; 40000];
        let n = orig.read_raw_strip(0, &mut raw).unwrap();
        raw.truncate(n);
        let mut expected = vec![0u8; orig.scanline_size_64() as usize];
        orig.read_scanline(&mut expected, 100, 0).unwrap();

        let s = Synth {
            width: 1080,
            height: 671,
            bps: vec![1],
            spp: 1,
            photometric: 1,
            compression: 4,
            fill_order: 2,
            rows_per_strip: 671,
            data: rev_bits(&raw),
            ..Default::default()
        };
        let mut doc = TiffDocument::open(Cursor::new(build(&s))).unwrap();
        let mut row = vec![0u8; doc.scanline_size_64() as usize];
        doc.read_scanline(&mut row, 100, 0).unwrap();
        assert_eq!(row, expected);
    }
    // Fax3: same construction from the libtiff Fax3 test image.
    {
        let rel = "upstream/libtiff/test/images/testfax3_bug_513.tiff";
        let mut orig = open(rel);
        let mut raw = vec![0u8; 1000];
        let n = orig.read_raw_strip(0, &mut raw).unwrap();
        raw.truncate(n);

        let s = Synth {
            width: 32,
            height: 2,
            bps: vec![1],
            spp: 1,
            photometric: 0,
            compression: 3,
            fill_order: 2,
            rows_per_strip: 2,
            data: rev_bits(&raw),
            ..Default::default()
        };
        let mut doc = TiffDocument::open(Cursor::new(build(&s))).unwrap();
        let mut row = vec![0u8; 4];
        for r in 0..2u32 {
            doc.read_scanline(&mut row, r, 0).unwrap();
            let mut want = vec![0u8; 4];
            orig.read_scanline(&mut want, r, 0).unwrap();
            assert_eq!(row, want, "fax3 fill2 row {r}");
        }
    }
}

#[test]
fn orientation_transforms() {
    // File-order pixels: row0 R G B / row1 Y C M.
    let pixels: Vec<u8> = vec![
        255, 0, 0, 0, 255, 0, 0, 0, 255, //
        255, 255, 0, 0, 255, 255, 255, 0, 255,
    ];
    let (r, g, b) = (pack(255, 0, 0), pack(0, 255, 0), pack(0, 0, 255));
    let (y, c, m) = (pack(255, 255, 0), pack(0, 255, 255), pack(255, 0, 255));
    let build_with = |orientation: u16| {
        build(&Synth {
            width: 3,
            height: 2,
            bps: vec![8, 8, 8],
            spp: 3,
            photometric: 2,
            compression: 1,
            orientation,
            rows_per_strip: 2,
            data: pixels.clone(),
            ..Default::default()
        })
    };
    let rgba = |bytes: &[u8], req: u16| {
        let mut doc = TiffDocument::open(Cursor::new(bytes.to_vec())).unwrap();
        doc.read_rgba_image_oriented(3, 2, req, false).unwrap()
    };
    // File orientation 1 (TopLeft)
    let file1 = build_with(1);
    assert_eq!(rgba(&file1, 1), vec![r, g, b, y, c, m]);
    assert_eq!(rgba(&file1, 4), vec![y, c, m, r, g, b]); // flip vertically
    assert_eq!(rgba(&file1, 2), vec![b, g, r, m, c, y]); // flip horizontally
    assert_eq!(rgba(&file1, 3), vec![m, c, y, b, g, r]); // both
    // File orientation 4 (BotLeft): requested BotLeft is the identity.
    let file4 = build_with(4);
    assert_eq!(rgba(&file4, 4), vec![r, g, b, y, c, m]);
    assert_eq!(rgba(&file4, 1), vec![y, c, m, r, g, b]);
    // All 64 combinations are permutations of the same six pixels.
    let mut want_sorted = vec![r, g, b, y, c, m];
    want_sorted.sort_unstable();
    for fo in 1..=8u16 {
        let bytes = build_with(fo);
        for req in 1..=8u16 {
            let mut got = rgba(&bytes, req);
            got.sort_unstable();
            assert_eq!(got, want_sorted, "file={fo} req={req}");
        }
    }
}

#[test]
fn gray32_black_and_white_rgba() {
    let vals: Vec<u32> = vec![0, 0x4000_0000, 0x8000_0000, 0xFFFF_FFFF];
    let mut data = Vec::new();
    for v in &vals {
        data.extend_from_slice(&v.to_le_bytes());
    }
    for (photo, want) in [
        (1u16, vec![0xff00_0000, 0xff3f_3f3f, 0xff7f_7f7f, 0xffff_ffff]),
        (0u16, vec![0xffff_ffff, 0xffc0_c0c0, 0xff80_8080, 0xff00_0000]),
    ] {
        let bytes = build(&Synth {
            width: 4,
            height: 1,
            bps: vec![32],
            spp: 1,
            photometric: photo,
            compression: 1,
            rows_per_strip: 1,
            data: data.clone(),
            ..Default::default()
        });
        let mut doc = TiffDocument::open(Cursor::new(bytes)).unwrap();
        assert!(doc.rgba_image_ok().is_ok());
        let got = doc.read_rgba_image_oriented(4, 1, 1, false).unwrap();
        assert_eq!(got, want, "photometric={photo}");
    }
}

#[test]
fn ycbcr_packed_subsampling_22() {
    // 4x4, subsampling (2,2): per block: 4 Y samples (row-major) + Cb + Cr.
    let packed: Vec<u8> = vec![
        10, 20, 30, 40, 100, 200, //
        50, 60, 70, 80, 110, 210, //
        90, 100, 110, 120, 120, 220, //
        130, 140, 150, 160, 130, 230,
    ];
    let bytes = build(&Synth {
        width: 4,
        height: 4,
        bps: vec![8, 8, 8],
        spp: 3,
        photometric: 6,
        compression: 1,
        rows_per_strip: 4,
        subsampling: Some([2, 2]),
        data: packed.clone(),
        ..Default::default()
    });
    let mut doc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    assert_eq!(doc.scanline_size_64(), 6);
    let mut out = vec![0u8; 64];
    let n = doc.read_encoded_strip(0, &mut out).unwrap();
    assert_eq!(&out[..n], &packed[..]);
    let mut row = vec![0u8; 6];
    doc.read_scanline(&mut row, 0, 0).unwrap();
    assert_eq!(row, packed[..6]);
    // First pixels: Y=10/20 with Cb=100, Cr=200 (BT.601 tables).
    let rgba = doc.read_rgba_image_oriented(4, 4, 1, false).unwrap();
    assert_eq!(rgba[0], 0xff00_006f);
    assert_eq!(rgba[1], 0xff00_0079);
}

fn f32_vec(v: &TagValue) -> Vec<f32> {
    match v {
        TagValue::F32Slice(xs) => xs.clone(),
        TagValue::F32Pair(a, b) => vec![*a, *b],
        TagValue::F32Six(xs) => xs.to_vec(),
        TagValue::F32(x) => vec![*x],
        _ => panic!("not an f32 tag value: {v:?}"),
    }
}

#[test]
fn defaulted_tags_custom_fields_and_codecs() {
    // RowsPerStrip default on a tiled image (tag absent): u32::MAX.
    let tiled = open("upstream/image-tiff/tests/images/tiled-gray-i1.tif");
    assert_eq!(
        tiled.get_field_defaulted(278),
        Some(TagValue::U32(u32::MAX))
    );
    // ExtraSamples default on an image without the tag: empty slice.
    let rgb = open("upstream/image-tiff/tests/images/rgb-3c-8b.tiff");
    assert_eq!(
        rgb.get_field_defaulted(338),
        Some(TagValue::U16Slice(Vec::new()))
    );
    // Predictor default: None codec -> None; LZW codec -> Some(1) when absent.
    assert_eq!(rgb.get_field_defaulted(317), None);
    let lzw = open("upstream/image-tiff/tests/images/issue_69_lzw.tiff");
    assert_eq!(lzw.get_field_defaulted(317), Some(TagValue::U16(1)));
    // YCbCrCoefficients / ReferenceBlackWhite defaults.
    let coeffs = rgb.get_field_defaulted(529).expect("529 default");
    let c = f32_vec(&coeffs);
    assert_eq!(c.len(), 3);
    assert!((c[0] - 0.299).abs() < 1e-6 && (c[1] - 0.587).abs() < 1e-6 && (c[2] - 0.114).abs() < 1e-6);
    // (ReferenceBlackWhite may be stored in some files; the RGB corpus
    // file does not store it, so the RGB defaults apply.)
    if !rgb.has_tag(532) {
        let rbw = f32_vec(&rgb.get_field_defaulted(532).expect("532 default"));
        assert_eq!(rbw, vec![0.0, 255.0, 0.0, 255.0, 0.0, 255.0]);
    }
    // Custom field registration + tag extender.
    let mut doc = open("upstream/image-tiff/tests/images/rgb-3c-8b.tiff");
    let custom = FieldInfo::new(
        65000,
        1,
        1,
        TiffDataType::Short,
        TiffSetGetFieldType::Uint16,
        false,
        true,
        "CustomTestTag",
    );
    doc.merge_field_info(&[custom]);
    assert!(doc.field_registry().field_with_tag(65000).is_some());
    assert!(doc.field_registry().field_with_name("CustomTestTag").is_some());
    doc.set_tag_extender(|reg| {
        reg.merge_field_info(&[FieldInfo::new(
            65001,
            1,
            1,
            TiffDataType::Long,
            TiffSetGetFieldType::Uint32,
            false,
            true,
            "ExtenderTag",
        )]);
    });
    assert!(doc.field_registry().field_with_name("ExtenderTag").is_some());
    // Codec configuration: all 20 codecs enabled, OJPEG (6) disabled.
    for scheme in [
        1u16, 2, 3, 4, 5, 7, 8, 32766, 32771, 32773, 32809, 32909, 32946, 34661, 34676, 34677,
        34887, 34925, 50000, 50001,
    ] {
        assert!(is_codec_configured(scheme), "scheme {scheme}");
    }
    assert!(!is_codec_configured(6), "OJPEG must be disabled");
    let mut schemes: Vec<u16> = configured_codecs().iter().map(|c| c.scheme).collect();
    schemes.sort_unstable();
    assert_eq!(
        schemes,
        vec![
            1, 2, 3, 4, 5, 7, 8, 32766, 32771, 32773, 32809, 32909, 32946, 34661, 34676, 34677,
            34887, 34925, 50000, 50001
        ]
    );
}

#[test]
fn geometry_on_documents() {
    let rgb = open("upstream/image-tiff/tests/images/rgb-3c-8b.tiff");
    assert_eq!(rgb.scanline_size_64(), 471);
    assert_eq!(rgb.strip_size_64(), 8007);
    assert_eq!(rgb.number_of_strips(), 9);
    assert_eq!(rgb.compute_strip(17, 0), 1);
    assert_eq!(rgb.compute_strip(150, 0), 8);
    assert_eq!(rgb.geometry().default_strip_size(0), 17);
    assert_eq!(rgb.geometry().default_tile_size(0, 0), (256, 256));
    assert_eq!(rgb.geometry().default_tile_size(17, 33), (32, 48));

    let tiled = open("upstream/image-tiff/tests/images/tiled-gray-i1.tif");
    assert_eq!(tiled.tile_size_64(), 32);
    assert_eq!(tiled.number_of_tiles(), 12);
    assert_eq!(tiled.compute_tile(16, 16, 0, 0), 4);
    assert!(tiled.check_tile(36, 50, 0, 0));
    assert!(!tiled.check_tile(37, 0, 0, 0));
    assert_eq!(tiled.get_strile_offset(0), 230);
    assert_eq!(tiled.get_strile_byte_count(0), 32);
}
