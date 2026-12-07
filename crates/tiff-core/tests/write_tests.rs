use std::io::Cursor;

use tiff_core::error::OpenOptions;
use tiff_core::fields::{FieldInfo, TiffDataType, TiffSetGetFieldType};
use tiff_core::tags::TagValue;
use tiff_core::TiffDocument;

fn make_rgb_pattern(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            out.push(((x * 7 + y * 3) & 0xff) as u8);
            out.push(((y * 11 + x * 2) & 0xff) as u8);
            out.push((((x ^ y) * 5) & 0xff) as u8);
        }
    }
    out
}

#[test]
fn roundtrip_scanlines_codecs_and_endianness() {
    let w = 23u32;
    let h = 17u32;
    let pixels = make_rgb_pattern(w, h);

    for mode in ["wl", "wb", "w8", "w8b"] {
        for (comp, pred) in [
            (1u16, 1u16),
            (32773, 1),
            (5, 1),
            (5, 2),
            (8, 1),
            (8, 2),
            (32946, 1),
            (50000, 1),
        ] {
            let mut cursor = Cursor::new(Vec::<u8>::new());
            let mut doc = TiffDocument::open_write(&mut cursor, mode).unwrap();
            doc.set_field(256, TagValue::U32(w)).unwrap();
            doc.set_field(257, TagValue::U32(h)).unwrap();
            doc.set_field(258, TagValue::U16(8)).unwrap();
            doc.set_field(277, TagValue::U16(3)).unwrap();
            doc.set_field(262, TagValue::U16(2)).unwrap();
            doc.set_field(284, TagValue::U16(1)).unwrap();
            doc.set_field(278, TagValue::U32(5)).unwrap();
            doc.set_field(259, TagValue::U16(comp)).unwrap();
            if pred > 1 {
                doc.set_field(317, TagValue::U16(pred)).unwrap();
            }
            doc.set_field(270, TagValue::Ascii("rust-write-test".into())).unwrap();

            let row_bytes = (w * 3) as usize;
            for y in 0..h {
                let row = &pixels[y as usize * row_bytes..(y as usize + 1) * row_bytes];
                doc.write_scanline(row, y, 0).unwrap();
            }
            doc.finish_write().unwrap();

            let bytes = cursor.into_inner();
            let mut rdoc = TiffDocument::open(Cursor::new(bytes)).unwrap();
            assert_eq!(rdoc.dimensions(), (w, h));
            assert_eq!(rdoc.is_big_endian(), mode.contains('b'));
            assert_eq!(rdoc.is_big_tiff(), mode.contains('8'));
            assert_eq!(
                rdoc.get_field(270).unwrap().as_ascii(),
                Some("rust-write-test")
            );
            let mut got_row = vec![0u8; row_bytes];
            for y in 0..h {
                rdoc.read_scanline(&mut got_row, y, 0).unwrap();
                let exp = &pixels[y as usize * row_bytes..(y as usize + 1) * row_bytes];
                assert_eq!(got_row.as_slice(), exp, "mode={mode} comp={comp} pred={pred} y={y}");
            }
        }
    }
}

#[test]
fn roundtrip_16bit_float_and_tiles_and_multipage() {
    let mut cursor = Cursor::new(Vec::<u8>::new());
    let mut doc = TiffDocument::open_write(&mut cursor, "wb").unwrap();

    // Directory 0: 16-bit RGB LZW Predictor=2 tiled BigEndian
    let w0 = 30u32;
    let h0 = 20u32;
    let tw = 16u32;
    let th = 16u32;
    doc.set_field(256, TagValue::U32(w0)).unwrap();
    doc.set_field(257, TagValue::U32(h0)).unwrap();
    doc.set_field(322, TagValue::U32(tw)).unwrap();
    doc.set_field(323, TagValue::U32(th)).unwrap();
    doc.set_field(258, TagValue::U16(16)).unwrap();
    doc.set_field(277, TagValue::U16(3)).unwrap();
    doc.set_field(262, TagValue::U16(2)).unwrap();
    doc.set_field(284, TagValue::U16(1)).unwrap();
    doc.set_field(259, TagValue::U16(5)).unwrap();
    doc.set_field(317, TagValue::U16(2)).unwrap();
    doc.set_field(339, TagValue::U16(1)).unwrap();

    let tile_bytes = doc.tile_size() as usize;
    assert_eq!(tile_bytes, (tw * th * 3 * 2) as usize);
    let ntiles = doc.number_of_tiles();
    assert_eq!(ntiles, 4);
    let mut tiles_data = Vec::new();
    for t in 0..ntiles {
        let mut buf = vec![0u8; tile_bytes];
        for (i, chunk) in buf.chunks_exact_mut(2).enumerate() {
            let val = ((t as usize * 1000 + i * 13) & 0xffff) as u16;
            chunk.copy_from_slice(&val.to_ne_bytes());
        }
        doc.write_encoded_tile(t, &buf).unwrap();
        tiles_data.push(buf);
    }
    doc.write_directory().unwrap();

    // Directory 1: f32 grayscale Deflate Predictor=3 stripped
    let w1 = 11u32;
    let h1 = 7u32;
    doc.set_field(256, TagValue::U32(w1)).unwrap();
    doc.set_field(257, TagValue::U32(h1)).unwrap();
    doc.set_field(258, TagValue::U16(32)).unwrap();
    doc.set_field(277, TagValue::U16(1)).unwrap();
    doc.set_field(262, TagValue::U16(1)).unwrap();
    doc.set_field(259, TagValue::U16(8)).unwrap();
    doc.set_field(317, TagValue::U16(3)).unwrap();
    doc.set_field(339, TagValue::U16(3)).unwrap();
    doc.set_field(278, TagValue::U32(4)).unwrap();

    let mut f32_img = Vec::with_capacity((w1 * h1 * 4) as usize);
    for i in 0..(w1 * h1) {
        let v = (i as f32) * 0.125 - 1.5;
        f32_img.extend_from_slice(&v.to_ne_bytes());
    }
    let row_b = (w1 * 4) as usize;
    for y in 0..h1 {
        doc.write_scanline(&f32_img[y as usize * row_b..(y as usize + 1) * row_b], y, 0)
            .unwrap();
    }
    doc.finish_write().unwrap();

    let bytes = cursor.into_inner();
    let mut rdoc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    assert_eq!(rdoc.number_of_directories().unwrap(), 2);
    assert!(rdoc.is_tiled());
    let mut got_tile = vec![0u8; tile_bytes];
    for t in 0..ntiles {
        rdoc.read_encoded_tile(t, &mut got_tile).unwrap();
        assert_eq!(got_tile, tiles_data[t as usize], "tile {t}");
    }
    assert!(rdoc.read_directory().unwrap());
    assert_eq!(rdoc.dimensions(), (w1, h1));
    let mut got_row = vec![0u8; row_b];
    for y in 0..h1 {
        rdoc.read_scanline(&mut got_row, y, 0).unwrap();
        assert_eq!(
            got_row.as_slice(),
            &f32_img[y as usize * row_b..(y as usize + 1) * row_b]
        );
    }
}

#[test]
fn roundtrip_bilevel_fax4_and_colormap() {
    let w = 16u32;
    let h = 8u32;
    let mut cursor = Cursor::new(Vec::<u8>::new());
    let mut doc = TiffDocument::open_write(&mut cursor, "wl").unwrap();
    doc.set_field(256, TagValue::U32(w)).unwrap();
    doc.set_field(257, TagValue::U32(h)).unwrap();
    doc.set_field(258, TagValue::U16(1)).unwrap();
    doc.set_field(277, TagValue::U16(1)).unwrap();
    doc.set_field(262, TagValue::U16(0)).unwrap(); // WhiteIsZero
    doc.set_field(259, TagValue::U16(4)).unwrap(); // CCITT G4
    doc.set_field(278, TagValue::U32(h)).unwrap();
    let strip = [0xAAu8, 0x55, 0xFF, 0x00, 0xF0, 0x0F, 0xC3, 0x3C, 0x18, 0xE7, 0x7E, 0x81, 0x42, 0x24, 0x12, 0x48];
    doc.write_encoded_strip(0, &strip).unwrap();
    doc.write_directory().unwrap();

    // Directory 1: Palette w/ ColorMap & ExtraSamples & FillOrder=2
    let r: Vec<u16> = (0..16).map(|i| i * 4096).collect();
    let g: Vec<u16> = (0..16).map(|i| 65535 - i * 4096).collect();
    let b: Vec<u16> = (0..16).map(|i| i * 2048).collect();
    doc.set_field(256, TagValue::U32(8)).unwrap();
    doc.set_field(257, TagValue::U32(4)).unwrap();
    doc.set_field(258, TagValue::U16(4)).unwrap();
    doc.set_field(277, TagValue::U16(1)).unwrap();
    doc.set_field(262, TagValue::U16(3)).unwrap(); // Palette
    doc.set_field(320, TagValue::ThreeU16(r.clone(), g.clone(), b.clone()))
        .unwrap();
    doc.set_field(259, TagValue::U16(1)).unwrap();
    doc.set_field(266, TagValue::U16(2)).unwrap(); // FillOrder=2
    doc.set_field(278, TagValue::U32(4)).unwrap();
    let pal = vec![0x12u8; 4 * 4];
    doc.write_encoded_strip(0, &pal).unwrap();
    doc.finish_write().unwrap();

    let bytes = cursor.into_inner();
    let mut rdoc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    let mut got = vec![0u8; 16];
    rdoc.read_encoded_strip(0, &mut got).unwrap();
    assert_eq!(got, strip);

    assert!(rdoc.read_directory().unwrap());
    let mut got_pal = vec![0u8; 16];
    rdoc.read_encoded_strip(0, &mut got_pal).unwrap();
    assert_eq!(got_pal, pal);
    assert_eq!(rdoc.get_field(320).unwrap(), TagValue::ThreeU16(r, g, b));
}

#[test]
fn append_update_and_unlink_directory() {
    let mut cursor = Cursor::new(Vec::<u8>::new());
    {
        let mut doc = TiffDocument::open_write(&mut cursor, "wl").unwrap();
        doc.set_field(256, TagValue::U32(4)).unwrap();
        doc.set_field(257, TagValue::U32(2)).unwrap();
        doc.set_field(258, TagValue::U16(8)).unwrap();
        doc.set_field(277, TagValue::U16(1)).unwrap();
        doc.set_field(262, TagValue::U16(1)).unwrap();
        doc.set_field(259, TagValue::U16(1)).unwrap();
        doc.set_field(278, TagValue::U32(2)).unwrap();
        doc.set_field(270, TagValue::Ascii("page-0".into())).unwrap();
        doc.write_encoded_strip(0, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        doc.finish_write().unwrap();
    }

    // Append second and third directory via "a"
    let mut buf = cursor.into_inner();
    {
        let mut cur = Cursor::new(Vec::new());
        cur.get_mut().extend_from_slice(&buf);
        let mut adoc = TiffDocument::open_append_with_options(&mut cur, "a", OpenOptions::default()).unwrap();
        for (idx, label) in [(1u8, "page-1"), (2u8, "page-2")] {
            adoc.set_field(256, TagValue::U32(4)).unwrap();
            adoc.set_field(257, TagValue::U32(2)).unwrap();
            adoc.set_field(258, TagValue::U16(8)).unwrap();
            adoc.set_field(277, TagValue::U16(1)).unwrap();
            adoc.set_field(262, TagValue::U16(1)).unwrap();
            adoc.set_field(259, TagValue::U16(1)).unwrap();
            adoc.set_field(278, TagValue::U32(2)).unwrap();
            adoc.set_field(270, TagValue::Ascii(label.into())).unwrap();
            adoc.write_encoded_strip(0, &[idx; 8]).unwrap();
            adoc.write_directory().unwrap();
        }
        adoc.finish_write().unwrap();
        buf = cur.into_inner();
    }

    // Update page 0 tag via "r+" and unlink 1-based directory 2 ("page-1")
    {
        let mut cur = Cursor::new(Vec::new());
        cur.get_mut().extend_from_slice(&buf);
        let mut udoc = TiffDocument::open_update_with_options(&mut cur, "r+", OpenOptions::default()).unwrap();
        assert_eq!(udoc.number_of_directories().unwrap(), 3);
        udoc.set_field(270, TagValue::Ascii("page-0-updated".into())).unwrap();
        udoc.rewrite_directory().unwrap();
        udoc.unlink_directory(2).unwrap();
        assert_eq!(udoc.number_of_directories().unwrap(), 2);
        udoc.finish_write().unwrap();
        buf = cur.into_inner();
    }

    let mut rdoc = TiffDocument::open(Cursor::new(buf)).unwrap();
    assert_eq!(rdoc.number_of_directories().unwrap(), 2);
    assert_eq!(rdoc.get_field(270).unwrap().as_ascii(), Some("page-0-updated"));
    assert!(rdoc.read_directory().unwrap());
    assert_eq!(rdoc.get_field(270).unwrap().as_ascii(), Some("page-2"));
}

#[test]
fn defer_force_striles_raw_append_and_custom_dir() {
    let custom_fields = [FieldInfo::new(
        256,
        -1,
        -1,
        TiffDataType::Ascii,
        TiffSetGetFieldType::Ascii,
        false,
        true,
        "CustomWidthAscii",
    )];

    let mut cursor = Cursor::new(Vec::<u8>::new());
    let custom_off;
    {
        let mut doc = TiffDocument::open_write_with_options(&mut cursor, "w+", OpenOptions::default()).unwrap();
        doc.set_field(256, TagValue::U32(4)).unwrap();
        doc.set_field(257, TagValue::U32(2)).unwrap();
        doc.set_field(258, TagValue::U16(8)).unwrap();
        doc.set_field(277, TagValue::U16(1)).unwrap();
        doc.set_field(259, TagValue::U16(1)).unwrap();
        doc.set_field(278, TagValue::U32(2)).unwrap();
        doc.defer_strile_array_writing().unwrap();
        doc.write_check(0, "test").unwrap();
        // Raw append to strip 0 in two chunks at EOF
        assert_eq!(doc.write_raw_strip(0, &[10, 20, 30, 40]).unwrap(), 4);
        assert_eq!(doc.write_raw_strip(0, &[50, 60, 70, 80]).unwrap(), 4);
        doc.force_strile_array_writing().unwrap();

        doc.create_custom_directory(&custom_fields).unwrap();
        assert_eq!(doc.current_directory(), u32::MAX);
        doc.set_field(256, TagValue::Ascii("*Custom1".into())).unwrap();
        custom_off = doc.write_custom_directory().unwrap();
        assert_ne!(custom_off, 0);
        doc.finish_write().unwrap();
    }

    let bytes = cursor.into_inner();
    let mut rdoc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    let mut strip = vec![0u8; 8];
    rdoc.read_raw_strip(0, &mut strip).unwrap();
    assert_eq!(strip, vec![10, 20, 30, 40, 50, 60, 70, 80]);

    rdoc.read_custom_directory(custom_off, &custom_fields).unwrap();
    assert_eq!(rdoc.current_directory(), 0);
    assert_eq!(rdoc.get_field(256).unwrap().as_ascii(), Some("*Custom1"));
}

#[test]
fn write_scanline_handles_geometry_change_mid_strip_without_panic() {
    let mut cursor = Cursor::new(Vec::<u8>::new());
    {
        let mut doc = TiffDocument::open_write(&mut cursor, "w").unwrap();
        doc.set_field(256, TagValue::U32(2)).unwrap();
        doc.set_field(257, TagValue::U32(4)).unwrap();
        doc.set_field(258, TagValue::U16(8)).unwrap();
        doc.set_field(277, TagValue::U16(1)).unwrap();
        doc.set_field(259, TagValue::U16(1)).unwrap();
        doc.set_field(262, TagValue::U16(1)).unwrap();
        doc.set_field(278, TagValue::U32(4)).unwrap();
        doc.write_scanline(&[10u8, 20u8], 0, 0).unwrap();

        // Grow width and change samples per pixel mid-strip before row 1.
        doc.set_field(256, TagValue::U32(15)).unwrap();
        doc.set_field(277, TagValue::U16(3)).unwrap();
        doc.set_field(262, TagValue::U16(2)).unwrap();
        let row = vec![0x5Au8; 45];
        doc.write_scanline(&row, 1, 0).unwrap();
        doc.write_scanline(&row, 2, 0).unwrap();
        doc.write_scanline(&row, 3, 0).unwrap();
        doc.finish_write().unwrap();
    }

    let bytes = cursor.into_inner();
    let rdoc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    assert_eq!(rdoc.info().width, 15);
    assert_eq!(rdoc.info().height, 4);
}

#[test]
fn set_directory_rw_skips_uncommitted_empty_new_directory() {
    let mut cursor = Cursor::new(Vec::<u8>::new());
    {
        let mut doc = TiffDocument::open_write(&mut cursor, "w").unwrap();
        doc.set_field(256, TagValue::U32(4)).unwrap();
        doc.set_field(257, TagValue::U32(2)).unwrap();
        doc.set_field(258, TagValue::U16(8)).unwrap();
        doc.set_field(277, TagValue::U16(1)).unwrap();
        doc.set_field(259, TagValue::U16(1)).unwrap();
        doc.set_field(278, TagValue::U32(2)).unwrap();
        doc.write_encoded_strip(0, &[1u8; 8]).unwrap();
        doc.write_directory().unwrap();

        // Populate metadata on uncommitted dir 1 without writing pixels or WriteDirectory.
        doc.set_field(256, TagValue::U32(12)).unwrap();
        doc.set_field(257, TagValue::U32(12)).unwrap();
        doc.set_directory_rw(0).unwrap();
        doc.rewrite_directory().unwrap();
        doc.finish_write().unwrap();
    }

    let bytes = cursor.into_inner();
    let mut rdoc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    assert_eq!(rdoc.number_of_directories().unwrap(), 1);
    assert_eq!(rdoc.info().width, 4);
}

#[test]
fn checkpoint_mid_strip_preserves_buffered_rows() {
    let mut cursor = Cursor::new(Vec::<u8>::new());
    {
        let mut doc = TiffDocument::open_write(&mut cursor, "w").unwrap();
        doc.set_field(256, TagValue::U32(8)).unwrap();
        doc.set_field(257, TagValue::U32(6)).unwrap();
        doc.set_field(258, TagValue::U16(8)).unwrap();
        doc.set_field(277, TagValue::U16(1)).unwrap();
        doc.set_field(262, TagValue::U16(1)).unwrap();
        doc.set_field(259, TagValue::U16(5)).unwrap(); // LZW
        doc.set_field(278, TagValue::U32(4)).unwrap();

        for y in 0..5u32 {
            let row = vec![(y as u8) + 10; 8];
            doc.write_scanline(&row, y, 0).unwrap();
            if y == 4 {
                doc.checkpoint_directory().unwrap();
            }
        }
        doc.write_scanline(&[15u8; 8], 5, 0).unwrap();
        doc.write_directory().unwrap();
        doc.finish_write().unwrap();
    }

    let bytes = cursor.into_inner();
    let mut rdoc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    let mut row = vec![0u8; 8];
    for y in 0..6u32 {
        rdoc.read_scanline(&mut row, y, 0).unwrap();
        assert_eq!(row, vec![(y as u8) + 10; 8], "row {y} mismatch");
    }
}

#[test]
fn fax3_fillbits_scanline_roundtrip() {
    let mut cursor = Cursor::new(Vec::<u8>::new());
    let expected: Vec<Vec<u8>> = (0..5u8).map(|r| vec![0xA0 ^ (r * 0x11), 0x55 ^ r]).collect();
    {
        let mut doc = TiffDocument::open_write(&mut cursor, "w").unwrap();
        doc.set_field(256, TagValue::U32(13)).unwrap();
        doc.set_field(257, TagValue::U32(5)).unwrap();
        doc.set_field(258, TagValue::U16(1)).unwrap();
        doc.set_field(277, TagValue::U16(1)).unwrap();
        doc.set_field(262, TagValue::U16(0)).unwrap();
        doc.set_field(259, TagValue::U16(3)).unwrap();
        doc.set_field(292, TagValue::U32(4)).unwrap(); // GROUP3OPT_FILLBITS
        doc.set_field(278, TagValue::U32(5)).unwrap();
        for (y, row) in expected.iter().enumerate() {
            doc.write_scanline(row, y as u32, 0).unwrap();
        }
        doc.finish_write().unwrap();
    }
    let bytes = cursor.into_inner();
    let mut rdoc = TiffDocument::open(Cursor::new(bytes)).unwrap();
    let mut got = vec![0u8; 2];
    for (y, exp) in expected.iter().enumerate() {
        rdoc.read_scanline(&mut got, y as u32, 0).unwrap();
        // Low 3 bits of byte 1 are unused padding for width=13.
        assert_eq!(got[0], exp[0], "byte 0 mismatch row {y}");
        assert_eq!(got[1] & 0xF8, exp[1] & 0xF8, "byte 1 mismatch row {y}");
    }
}
