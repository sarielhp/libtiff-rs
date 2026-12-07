use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;

use tiff_core::{
    read_rgba_image, read_rgba_image_oriented, read_rgba_strip, read_rgba_tile, rgba_image_ok,
    TagValue, TiffDocument,
};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn open_doc(rel: &str) -> TiffDocument<BufReader<File>> {
    let path = root().join(rel);
    let file = File::open(&path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    TiffDocument::open(BufReader::new(file))
        .unwrap_or_else(|e| panic!("decode {}: {e}", path.display()))
}

#[test]
fn directory_navigation_two_ifds_and_exif_gps() {
    let mut doc = open_doc("upstream/libtiff/test/images/test_two_ifds.tif");
    assert_eq!(doc.current_directory(), 0);
    assert!(!doc.is_last_directory());
    assert_eq!(doc.number_of_directories().unwrap(), 2);
    assert!(doc.read_directory().unwrap());
    assert_eq!(doc.current_directory(), 1);
    assert!(doc.is_last_directory());
    assert!(!doc.read_directory().unwrap());

    doc.set_directory(0).unwrap();
    assert_eq!(doc.current_directory(), 0);

    let mut exif_doc = open_doc("upstream/libtiff/test/images/custom_dir_EXIF_GPS.tiff");
    let exif_off = exif_doc.exif_directory_offset().expect("EXIFIFD offset");
    exif_doc.read_exif_directory(exif_off).unwrap();
    assert_eq!(exif_doc.current_dir_offset(), exif_off);
    assert!(exif_doc.get_field(36864).is_some() || exif_doc.get_tag_list_count() > 0);
}

#[test]
fn subifd_chain_accessible() {
    let mut doc = open_doc("upstream/libtiff/test/images/tiff_with_subifd_chain.tif");
    let subs = doc.sub_directory_offsets();
    assert!(!subs.is_empty());
    doc.set_sub_directory(subs[0]).unwrap();
    assert_eq!(doc.current_dir_offset(), subs[0]);
}

#[test]
fn tag_defaults_and_colormap_split() {
    let doc = open_doc("upstream/libtiff/test/images/palette-1c-8b.tiff");
    let Some(TagValue::ThreeU16(r, g, b)) = doc.get_field(320) else {
        panic!("expected ThreeU16 ColorMap");
    };
    assert_eq!(r.len(), 256);
    assert_eq!(g.len(), 256);
    assert_eq!(b.len(), 256);

    let fax = open_doc("upstream/libtiff/test/images/testfax4.tiff");
    assert!(fax.get_field_defaulted(317).is_none());

    let lzw = open_doc("upstream/libtiff/test/images/lzw-single-strip.tiff");
    assert_eq!(lzw.get_field_defaulted(317), Some(TagValue::U16(1)));
}

#[test]
fn raw_and_encoded_strips_and_scanlines() {
    let mut doc = open_doc("upstream/libtiff/test/images/minisblack-1c-8b.tiff");
    let raw_len = doc.raw_strip_size_64(0) as usize;
    assert!(raw_len > 0);
    let mut raw = vec![0u8; raw_len];
    assert_eq!(doc.read_raw_strip(0, &mut raw).unwrap(), raw_len);

    let strip_len = doc.strip_size() as usize;
    let mut enc = vec![0u8; strip_len];
    let got = doc.read_encoded_strip(0, &mut enc).unwrap();
    assert_eq!(got, strip_len);

    let sl_len = doc.scanline_size() as usize;
    let mut row0 = vec![0u8; sl_len];
    doc.read_scanline(&mut row0, 0, 0).unwrap();
    assert_eq!(&row0[..], &enc[..sl_len]);
}

#[test]
fn white_is_zero_not_inverted_in_scanlines() {
    let mut doc = open_doc("upstream/libtiff/test/images/miniswhite-1c-1b.tiff");
    assert_eq!(doc.get_field_defaulted(262), Some(TagValue::U16(0)));
    let sl = doc.scanline_size() as usize;
    let mut row = vec![0u8; sl];
    doc.read_scanline(&mut row, 0, 0).unwrap();

    let mut enc = vec![0u8; doc.strip_size() as usize];
    doc.read_encoded_strip(0, &mut enc).unwrap();
    assert_eq!(&row[..], &enc[..sl]);

    // Compare against RGBA output (which converts Photometric=0 to white=255 for pixel 0).
    let (w, h) = doc.dimensions();
    let rgba = read_rgba_image(&mut doc, w, h, true).unwrap();
    let top_left_px = rgba[((h - 1) * w) as usize].to_le_bytes();
    let expected_bit0_is_zero = (row[0] & 0x80) == 0;
    assert_eq!(top_left_px[0] == 255, expected_bit0_is_zero);
}

#[test]
fn extra_samples_preserved_in_scanlines_and_strips() {
    let mut doc = open_doc("upstream/image-tiff/tests/images/extra_bits_rgb_8b.tiff");
    assert_eq!(doc.geometry().samples_per_pixel, 4);
    assert_eq!(doc.strip_size(), 256);
    let mut buf = vec![0u8; 256];
    assert_eq!(doc.read_encoded_strip(0, &mut buf).unwrap(), 256);
    let mut row = vec![0u8; doc.scanline_size() as usize];
    assert_eq!(row.len(), 32);
    doc.read_scanline(&mut row, 0, 0).unwrap();
    assert_eq!(&row[..], &buf[..32]);
}

#[test]
fn fax3_fax4_and_old_style_lzw_compat() {
    for path in [
        "upstream/libtiff/test/images/testfax3_bug_513.tiff",
        "upstream/libtiff/test/images/testfax3_bug54_1dnoEOL.tif",
        "upstream/libtiff/test/images/testfax4.tiff",
        "upstream/libtiff/test/images/quad-lzw-compat.tiff",
        "upstream/libtiff/test/images/webp_lossless_rgba_alpha_fully_opaque.tif",
    ] {
        let mut doc = open_doc(path);
        let (w, h) = doc.dimensions();
        assert!(rgba_image_ok(&doc).is_ok(), "{path} should pass rgba_image_ok");
        let rgba = read_rgba_image(&mut doc, w, h, true)
            .unwrap_or_else(|e| panic!("rgba failed for {path}: {e}"));
        assert_eq!(rgba.len(), (w * h) as usize);
    }
}

#[test]
fn tiled_and_planar_and_predictors() {
    let mut tiled = open_doc("upstream/image-tiff/tests/images/tiled-cmyk-i8.tif");
    assert!(tiled.is_tiled());
    let tsz = tiled.tile_size() as usize;
    let mut tbuf = vec![0u8; tsz];
    assert_eq!(tiled.read_tile(&mut tbuf, 0, 0, 0, 0).unwrap(), tsz);
    let rgba_t = read_rgba_tile(&mut tiled, 0).unwrap();
    assert!(!rgba_t.is_empty());

    let mut planar = open_doc("upstream/image-tiff/tests/images/cmyk-4c-8b.tiff");
    let sl = planar.scanline_size() as usize;
    let mut row = vec![0u8; sl];
    planar.read_scanline(&mut row, 0, 0).unwrap();

    let mut fp = open_doc("upstream/libtiff/test/images/test_float64_predictor2_le_lzw.tif");
    let mut fp_row = vec![0u8; fp.scanline_size() as usize];
    fp.read_scanline(&mut fp_row, 0, 0).unwrap();
}

#[test]
fn rgba_strip_and_orientations() {
    let mut doc = open_doc("upstream/libtiff/test/images/rgb-3c-8b.tiff");
    let (w, h) = doc.dimensions();
    let strip_px = read_rgba_strip(&mut doc, 0).unwrap();
    assert!(!strip_px.is_empty());
    let o1 = read_rgba_image_oriented(&mut doc, w, h, 1, true).unwrap();
    let o4 = read_rgba_image_oriented(&mut doc, w, h, 4, true).unwrap();
    assert_eq!(o1.len(), (w * h) as usize);
    assert_eq!(o4.len(), (w * h) as usize);
    assert_eq!(o1[0], o4[((h - 1) * w) as usize]);
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Byte-for-byte parity with the C libtiff oracle (`/usr/lib/.../libtiff.so.6`
/// via a small C helper): FNV-1a hashes and lengths of scanline, encoded
/// strip/tile, raw strip and RGBA outputs.  Op codes: 0=scanline(row,sample),
/// 1=encodedstrip, 2=encodedtile, 3=rawstrip, 4=rgbatile, 5=rgba(w,h,orient,stop).
#[test]
fn c_oracle_parity_hashes() {
    const CASES: &[(&str, u8, u32, u32, u32, u32, u64, usize)] = &[
        ("upstream/libtiff/test/images/minisblack-1c-8b.tiff", 0, 0, 0, 0, 0, 0x5f6108a7c16ec901, 157),
        ("upstream/libtiff/test/images/minisblack-1c-8b.tiff", 1, 0, 0, 0, 0, 0xbe5fd0d883890188, 8164),
        ("upstream/libtiff/test/images/minisblack-1c-8b.tiff", 5, 157, 151, 4, 1, 0x46e493c7c423ab65, 94828),
        ("upstream/libtiff/test/images/minisblack-1c-8b.tiff", 5, 157, 151, 1, 1, 0xe073832c0f632a3d, 94828),
        ("upstream/libtiff/test/images/rgb-3c-8b.tiff", 0, 0, 0, 0, 0, 0xa222ea94cf912ecf, 471),
        ("upstream/libtiff/test/images/rgb-3c-8b.tiff", 1, 0, 0, 0, 0, 0xe2d87de334d4239c, 8007),
        ("upstream/libtiff/test/images/rgb-3c-8b.tiff", 5, 157, 151, 4, 1, 0x688d8384ed4957d2, 94828),
        ("upstream/libtiff/test/images/rgb-3c-8b.tiff", 5, 157, 151, 2, 1, 0xee8c51008c37513a, 94828),
        ("upstream/image-tiff/tests/images/palette-1c-8b.tiff", 0, 0, 0, 0, 0, 0xae1f45d53ffa2559, 157),
        ("upstream/image-tiff/tests/images/palette-1c-8b.tiff", 5, 157, 151, 4, 1, 0x1346d4fc0fc270ca, 94828),
        ("upstream/image-tiff/tests/images/miniswhite-1c-1b.tiff", 0, 0, 0, 0, 0, 0xcd286e2541f2e79b, 20),
        ("upstream/image-tiff/tests/images/miniswhite-1c-1b.tiff", 5, 157, 151, 4, 1, 0xc70e0c142e1d9bc9, 94828),
        ("upstream/image-tiff/tests/images/extra_bits_rgb_8b.tiff", 1, 0, 0, 0, 0, 0xe59aaed2560a0125, 256),
        ("upstream/image-tiff/tests/images/extra_bits_rgb_8b.tiff", 0, 0, 0, 0, 0, 0x457e7bcf3e0a8ee5, 32),
        ("upstream/image-tiff/tests/images/extra_bits_rgb_8b.tiff", 5, 8, 8, 4, 1, 0xe59aaed2560a0125, 256),
        ("upstream/image-tiff/tests/images/tiled-rgb-u8.tif", 2, 0, 0, 0, 0, 0x99b1384250f4ff07, 3072),
        ("upstream/image-tiff/tests/images/tiled-rgb-u8.tif", 2, 191, 0, 0, 0, 0xed968b9fad422c74, 3072),
        ("upstream/image-tiff/tests/images/tiled-rgb-u8.tif", 4, 0, 0, 0, 0, 0x4e4f23dcb62277e9, 4096),
        ("upstream/image-tiff/tests/images/tiled-rgb-u8.tif", 5, 374, 499, 4, 1, 0xb0d3632092ec9c49, 746504),
        ("upstream/image-tiff/tests/images/planar-rgb-u8.tif", 0, 0, 2, 0, 0, 0xadef18973ceb040a, 374),
        ("upstream/image-tiff/tests/images/planar-rgb-u8.tif", 1, 48, 0, 0, 0, 0x4f93fb5d35395b77, 7854),
        ("upstream/image-tiff/tests/images/planar-rgb-u8.tif", 5, 374, 499, 4, 1, 0xb0d3632092ec9c49, 746504),
        ("upstream/image-tiff/tests/images/imagemagick_group4.tiff", 0, 0, 0, 0, 0, 0xf14b84b8290b8965, 80),
        ("upstream/image-tiff/tests/images/imagemagick_group4.tiff", 1, 0, 0, 0, 0, 0x918d94dfeac88c47, 16000),
        ("upstream/libtiff/test/images/testfax3_bug54_1dnoEOL.tif", 0, 0, 0, 0, 0, 0xadf383e262937205, 216),
        ("upstream/image-tiff/tests/images/quad-lzw-compat.tiff", 1, 0, 0, 0, 0, 0x282e145144b17b25, 7680),
        ("upstream/libtiff/test/images/webp_lossless_rgba_alpha_fully_opaque.tif", 1, 0, 0, 0, 0, 0xa476bccfcd9bb45b, 1600),
        ("upstream/libtiff/test/images/webp_lossless_rgba_alpha_fully_opaque.tif", 5, 20, 20, 4, 1, 0xb857b063a29c9973, 1600),
        ("upstream/image-tiff/tests/images/cmyk-3c-8b.tiff", 1, 0, 0, 0, 0, 0xbb7a3e6951fb3864, 8164),
        ("upstream/image-tiff/tests/images/cmyk-3c-8b.tiff", 3, 0, 0, 0, 0, 0xbb7a3e6951fb3864, 8164),
        ("upstream/image-tiff/tests/images/cmyk-3c-8b.tiff", 3, 11, 0, 0, 0, 0x17cc3ccf505ec69d, 5024),
        ("upstream/image-tiff/tests/images/predictor-3-rgb-f32.tif", 0, 0, 0, 0, 0, 0x1f113c905f4c8165, 2400),
        ("upstream/libtiff/test/images/test_float64_predictor2_be_lzw.tif", 0, 0, 0, 0, 0, 0x7e56bbe0dcc2ffe5, 160),
        ("upstream/image-tiff/tests/images/no_rows_per_strip.tiff", 1, 0, 0, 0, 0, 0xa5401fd86d054b98, 7680),
        ("upstream/image-tiff/tests/images/no_rows_per_strip.tiff", 3, 0, 0, 0, 0, 0xa5401fd86d054b98, 7680),
        ("upstream/image-tiff/tests/images/cmyk-4c-8b.tiff", 5, 157, 151, 4, 1, 0x297462d7afde433a, 94828),
        ("upstream/image-tiff/tests/images/cmyk-4c-8b.tiff", 1, 0, 0, 0, 0, 0x2b7b3e39a4e9e58f, 118535),
    ];
    for &(file, op, a, b, c, d, hash, len) in CASES {
        let mut doc = open_doc(file);
        let bytes: Vec<u8> = match op {
            0 => {
                let n = doc.scanline_size() as usize;
                let mut buf = vec![0u8; n];
                doc.read_scanline(&mut buf, a, b as u16).unwrap();
                buf
            }
            1 => {
                let n = (doc.strip_size_64() as usize).max(1);
                let mut buf = vec![0u8; n];
                let got = doc.read_encoded_strip(a, &mut buf).unwrap();
                buf.truncate(got);
                buf
            }
            2 => {
                let n = doc.tile_size() as usize;
                let mut buf = vec![0xAAu8; n];
                let got = doc.read_encoded_tile(a, &mut buf).unwrap();
                buf.truncate(got);
                buf
            }
            3 => {
                let n = doc.get_strile_byte_count(a) as usize;
                let mut buf = vec![0u8; n];
                let got = doc.read_raw_strip(a, &mut buf).unwrap();
                buf.truncate(got);
                buf
            }
            4 => read_rgba_tile(&mut doc, a)
                .unwrap()
                .iter()
                .flat_map(|p| p.to_le_bytes())
                .collect(),
            5 => read_rgba_image_oriented(&mut doc, a, b, c as u16, d != 0)
                .unwrap()
                .iter()
                .flat_map(|p| p.to_le_bytes())
                .collect(),
            _ => unreachable!(),
        };
        assert_eq!(bytes.len(), len, "{file} op{op} length");
        assert_eq!(fnv1a64(&bytes), hash, "{file} op{op} hash");
    }
}

/// Build a minimal classic TIFF (single strip, 1-bit, one sample) in memory.
fn build_minimal_tiff(fill_order: u16, compression: u16, strip: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
        (256, 4, 1, width.to_le_bytes().to_vec()),
        (257, 4, 1, height.to_le_bytes().to_vec()),
        (258, 3, 1, 1u16.to_le_bytes().to_vec()),
        (259, 3, 1, compression.to_le_bytes().to_vec()),
        (262, 3, 1, 1u16.to_le_bytes().to_vec()),
        (266, 3, 1, fill_order.to_le_bytes().to_vec()),
        (273, 4, 1, 0u32.to_le_bytes().to_vec()), // patched below
        (277, 3, 1, 1u16.to_le_bytes().to_vec()),
        (278, 4, 1, height.to_le_bytes().to_vec()),
        (279, 4, 1, (strip.len() as u32).to_le_bytes().to_vec()),
        (284, 3, 1, 1u16.to_le_bytes().to_vec()),
    ];
    entries.sort_by_key(|e| e.0);
    let n = entries.len() as u16;
    let strip_offset = (8 + 2 + 12 * entries.len() + 4) as u32;
    for e in entries.iter_mut() {
        if e.0 == 273 {
            e.3 = strip_offset.to_le_bytes().to_vec();
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&n.to_le_bytes());
    for (tag, ty, count, value) in &entries {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        let mut field = [0u8; 4];
        field[..value.len()].copy_from_slice(value);
        out.extend_from_slice(&field);
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(out.len(), strip_offset as usize);
    out.extend_from_slice(strip);
    out
}

#[test]
fn fillorder_lsb2msb_bit_reversal() {
    use std::io::Cursor;
    // Logical scanlines (MSB-first packing): row0 B2 41, row1 01 80.
    let logical: [u8; 4] = [0xB2, 0x41, 0x01, 0x80];
    let lsb_stored: Vec<u8> = logical.iter().map(|b| b.reverse_bits()).collect();

    // Uncompressed, FillOrder=2: stored bytes are LSB-first; the decoder
    // bit-reverses them back to MSB-first scanlines (C oracle behaviour).
    let data = build_minimal_tiff(2, 1, &lsb_stored, 16, 2);
    let mut doc = TiffDocument::open(Cursor::new(data)).unwrap();
    let mut row = vec![0u8; 2];
    doc.read_scanline(&mut row, 0, 0).unwrap();
    assert_eq!(row, [0xB2, 0x41]);
    doc.read_scanline(&mut row, 1, 0).unwrap();
    assert_eq!(row, [0x01, 0x80]);
    let mut enc = vec![0u8; 4];
    assert_eq!(doc.read_encoded_strip(0, &mut enc).unwrap(), 4);
    assert_eq!(enc, logical);

    // Control: FillOrder=1 with MSB-stored bytes reads the same pixels.
    let data = build_minimal_tiff(1, 1, &logical, 16, 2);
    let mut doc = TiffDocument::open(Cursor::new(data)).unwrap();
    doc.read_scanline(&mut row, 0, 0).unwrap();
    assert_eq!(row, [0xB2, 0x41]);

    // PackBits, FillOrder=2: the compressed stream bytes are bit-reversed
    // (literal run of the 4 logical bytes, each byte reversed).
    let mut pb_stream = vec![3u8]; // PackBits literal header: 4 bytes follow
    pb_stream.extend_from_slice(&logical);
    let pb_stored: Vec<u8> = pb_stream.iter().map(|b| b.reverse_bits()).collect();
    let data = build_minimal_tiff(2, 32773, &pb_stored, 16, 2);
    let mut doc = TiffDocument::open(Cursor::new(data)).unwrap();
    let mut enc = vec![0u8; 4];
    assert_eq!(doc.read_encoded_strip(0, &mut enc).unwrap(), 4);
    assert_eq!(enc, logical);
}

#[test]
fn directory_ops_extended() {
    use std::io::Cursor;
    use tiff_core::OpenOptions;

    // open_with_options + last_directory + registry accessors.
    let bytes = std::fs::read(root().join("upstream/libtiff/test/images/test_two_ifds.tif")).unwrap();
    let mut doc = TiffDocument::open_with_options(Cursor::new(bytes), OpenOptions::default()).unwrap();
    assert_eq!(doc.last_directory().unwrap(), 1);
    assert_eq!(doc.current_directory(), 1);
    assert!(doc.is_last_directory());
    assert!(doc.field_registry().field_with_tag(256).is_some());
    assert!(!doc.is_big_tiff());
    let known_fields = doc.field_registry().fields().to_vec();
    doc.field_registry_mut().merge_field_info(&known_fields);

    // GPS and custom directories on the EXIF/GPS fixture.
    let mut doc = open_doc("upstream/libtiff/test/images/custom_dir_EXIF_GPS.tiff");
    let gps_off = doc.gps_directory_offset().expect("GPSIFD offset");
    let exif_off = doc.exif_directory_offset().expect("EXIFIFD offset");
    doc.read_gps_directory(gps_off).unwrap();
    assert_eq!(doc.current_dir_offset(), gps_off);
    doc.read_custom_directory(exif_off, &[]).unwrap();
    assert_eq!(doc.current_dir_offset(), exif_off);
    assert!(doc.get_tag_list_count() > 0 || doc.get_field(36864).is_some());

    // Big-endian flag on a BE file; byte-swapped follows host endianness.
    let be = open_doc("upstream/image-tiff/tests/images/quad-lzw-compat.tiff");
    assert!(be.is_big_endian());
    assert_eq!(be.is_byte_swapped(), cfg!(target_endian = "little"));

    // BigTIFF detection.
    let bt = open_doc("upstream/image-tiff/tests/images/bigtiff/BigTIFF.tif");
    assert!(bt.is_big_tiff());
    let bt_be = open_doc("upstream/image-tiff/tests/images/bigtiff/BigTIFFMotorola.tif");
    assert!(bt_be.is_big_tiff() && bt_be.is_big_endian());
}

#[test]
fn planar_separate_and_edge_tile_padding() {
    let mut planar = open_doc("upstream/image-tiff/tests/images/planar-rgb-u8.tif");
    assert_eq!(planar.geometry().planar_config, 2);
    let (w, h) = planar.dimensions();
    let rps = planar.get_field_defaulted(278).and_then(|v| v.as_u32()).unwrap();
    let strips_per_plane = h.div_ceil(rps);
    // Scanline for sample 2 must equal encoded strip (2 * strips_per_plane).
    let mut via_scanline = vec![0u8; planar.scanline_size() as usize];
    planar.read_scanline(&mut via_scanline, 0, 2).unwrap();
    let mut via_strip = vec![0u8; planar.strip_size() as usize];
    let got = planar
        .read_encoded_strip(2 * strips_per_plane, &mut via_strip)
        .unwrap();
    assert!(got >= via_scanline.len());
    assert_eq!(&via_strip[..via_scanline.len()], &via_scanline[..]);
    assert_eq!(planar.scanline_size() as usize, w as usize); // one byte per pixel, planar

    // Edge tiles are returned as the full padded tile buffer.
    let mut tiled = open_doc("upstream/image-tiff/tests/images/tiled-rgb-u8.tif");
    let tsz = tiled.tile_size() as usize;
    assert_eq!(tsz, 3072);
    let mut last = vec![0u8; tsz];
    assert_eq!(tiled.read_encoded_tile(191, &mut last).unwrap(), tsz);
    let raw0 = tiled.get_strile_byte_count(0) as usize;
    let mut raw = vec![0u8; raw0];
    assert_eq!(tiled.read_raw_tile(0, &mut raw).unwrap(), raw0);
    let mut obuf = vec![0u8; tsz];
    assert!(tiled.read_tile(&mut obuf, 374, 0, 0, 0).is_err());
}

#[test]
fn jpeg_color_mode_rgb_upsamples_ycbcr_tile() {
    let mut doc = open_doc("upstream/libtiff/test/images/quad-tile.jpg.tiff");
    assert_eq!(doc.tile_size(), 24576);
    doc.set_jpeg_color_mode(1);
    assert_eq!(doc.jpeg_color_mode(), 1);
    let tsz = doc.tile_size() as usize;
    assert_eq!(tsz, 49152);
    let mut rgb_tile = vec![0u8; tsz];
    let got = doc.read_encoded_tile(0, &mut rgb_tile).unwrap();
    assert_eq!(got, 49152);

    // Compare first pixel RGB against RGBA output (bottom-left/top-left orientation).
    let (w, h) = doc.dimensions();
    let rgba = doc.read_rgba_image_oriented(w, h, 1, false).unwrap();
    assert_eq!(rgba.len(), (w as usize) * (h as usize));
    let top_left = rgba[0];
    assert_eq!(rgb_tile[0], (top_left & 0xff) as u8);
    assert_eq!(rgb_tile[1], ((top_left >> 8) & 0xff) as u8);
    assert_eq!(rgb_tile[2], ((top_left >> 16) & 0xff) as u8);
}

#[test]
fn giant_strip_byte_count_rejected_without_oom() {
    // Minimal little-endian TIFF (16x16 LZW) whose StripByteCounts claims 4 GiB.
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II*\x00");
    tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
    let entries: &[(u16, u16, u32, u32)] = &[
        (256, 4, 1, 16),          // ImageWidth
        (257, 4, 1, 16),          // ImageLength
        (258, 3, 1, 8),           // BitsPerSample
        (259, 3, 1, 5),           // Compression = LZW
        (262, 3, 1, 1),           // Photometric = MinIsBlack
        (273, 4, 1, 200),         // StripOffsets
        (278, 4, 1, 16),          // RowsPerStrip
        (279, 4, 1, 0xffff_f601), // StripByteCounts (~4 GiB)
    ];
    tiff.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for &(tag, ty, cnt, val) in entries {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&ty.to_le_bytes());
        tiff.extend_from_slice(&cnt.to_le_bytes());
        tiff.extend_from_slice(&val.to_le_bytes());
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.resize(256, 0);

    let mut doc = tiff_core::TiffDocument::open(std::io::Cursor::new(tiff)).unwrap();
    let mut row = vec![0u8; doc.scanline_size() as usize];
    assert!(doc.read_scanline(&mut row, 0, 0).is_err());
}

#[test]
fn chop_single_strip_rejects_huge_virtual_height_without_oom() {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II*\x00");
    tiff.extend_from_slice(&8u32.to_le_bytes());
    let entries: &[(u16, u16, u32, u32)] = &[
        (256, 4, 1, 7795),        // ImageWidth
        (257, 4, 1, 0xe1e1_0c32), // huge ImageLength (~3.79B)
        (258, 3, 1, 8),           // BitsPerSample
        (259, 3, 1, 1),           // Compression = None
        (262, 3, 1, 0),           // Photometric = MinIsWhite
        (273, 4, 1, 200),         // StripOffsets
        (279, 4, 1, 76042),       // StripByteCounts
    ];
    tiff.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for &(tag, ty, cnt, val) in entries {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&ty.to_le_bytes());
        tiff.extend_from_slice(&cnt.to_le_bytes());
        tiff.extend_from_slice(&val.to_le_bytes());
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.resize(256, 0);

    let doc = tiff_core::TiffDocument::open(std::io::Cursor::new(tiff)).unwrap();
    assert_eq!(doc.number_of_strips(), 1);
}

#[test]
fn parallel_rgba_matches_sequential_across_codecs() {
    use tiff_core::rgba::read_rgba_raster_oriented;
    use tiff_core::{
        read_rgba_image_oriented, OpenOptions, TagValue, TiffDocument,
    };

    let build_and_compare = |width: u32, height: u32, spp: u16, comp: u16, pred: u16, tiled: bool| {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut w = TiffDocument::open_write(&mut cursor, "w").unwrap();
            w.set_field(256, TagValue::U32(width)).unwrap();
            w.set_field(257, TagValue::U32(height)).unwrap();
            w.set_field(258, TagValue::U16(8)).unwrap();
            w.set_field(277, TagValue::U16(spp)).unwrap();
            w.set_field(259, TagValue::U16(comp)).unwrap();
            w.set_field(262, TagValue::U16(if spp == 1 { 1 } else { 2 })).unwrap();
            w.set_field(284, TagValue::U16(1)).unwrap();
            if pred != 1 {
                w.set_field(317, TagValue::U16(pred)).unwrap();
            }
            if tiled {
                w.set_field(322, TagValue::U32(64)).unwrap();
                w.set_field(323, TagValue::U32(64)).unwrap();
                let tile_sz = 64 * 64 * spp as usize;
                let ntx = width.div_ceil(64);
                let nty = height.div_ceil(64);
                for ty in 0..nty {
                    for tx in 0..ntx {
                        let mut tile = vec![0u8; tile_sz];
                        for y in 0..64 {
                            for x in 0..64 {
                                let base = (y * 64 + x) * spp as usize;
                                for c in 0..spp as usize {
                                    tile[base + c] = ((tx * 17 + x as u32 * 3 + ty * 31 + y as u32 + c as u32 * 53) & 0xff) as u8;
                                }
                            }
                        }
                        w.write_encoded_tile(ty * ntx + tx, &tile).unwrap();
                    }
                }
            } else {
                w.set_field(278, TagValue::U32(16)).unwrap();
                for y in 0..height {
                    let mut row = vec![0u8; (width * spp as u32) as usize];
                    for x in 0..width {
                        for c in 0..spp as usize {
                            row[(x * spp as u32) as usize + c] = ((x * 5 + y * 9 + c as u32 * 41) & 0xff) as u8;
                        }
                    }
                    w.write_scanline(&row, y, 0).unwrap();
                }
            }
            w.write_directory().unwrap();
        }
        let bytes = cursor.into_inner();
        let mut d1 = TiffDocument::open_with_options(
            std::io::Cursor::new(bytes.clone()),
            OpenOptions::new().with_max_threads(1),
        )
        .unwrap();
        let mut d4 = TiffDocument::open_with_options(
            std::io::Cursor::new(bytes),
            OpenOptions::new().with_max_threads(4),
        )
        .unwrap();
        assert_eq!(
            read_rgba_image_oriented(&mut d1, width, height, 4, true).unwrap(),
            read_rgba_image_oriented(&mut d4, width, height, 4, true).unwrap()
        );
        let mut r1 = vec![0u32; 128 * 96];
        let mut r4 = vec![0u32; 128 * 96];
        read_rgba_raster_oriented(&mut d1, &mut r1, 128, 96, 19, 33, 1, true).unwrap();
        read_rgba_raster_oriented(&mut d4, &mut r4, 128, 96, 19, 33, 1, true).unwrap();
        assert_eq!(r1, r4);
    };

    build_and_compare(320, 256, 3, 5, 2, false);     // LZW Predictor=2 striped
    build_and_compare(320, 256, 1, 8, 1, false);     // Deflate gray8 striped
    build_and_compare(256, 256, 4, 50000, 2, true);  // ZSTD Predictor=2 tiled RGBA
}
