//! Byte-exact parity tests against the C libtiff oracle.
//!
//! The helper program (source embedded below) is compiled with the
//! system compiler and linked against `/usr/lib/x86_64-linux-gnu/libtiff.so.6`
//! into `/tmp/sariel/libtiff/r2-oracle-test/` — the only scratch location
//! used. Lossless codecs are compared byte-for-byte; JPEG cases (zune-jpeg
//! vs libjpeg IDCT/upsampling) are compared with a small tolerance.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use tiff_core::rgba;
use tiff_core::TiffDocument;

const IMG: &str = "upstream/image-tiff/tests/images";
const LIMG: &str = "upstream/libtiff/test/images";

const ORACLE_SRC: &str = r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include "tiffio.h"
static void die(const char *what) { fprintf(stderr, "oracle: %s failed\n", what); exit(2); }
int main(int argc, char **argv) {
    if (argc < 3) { fprintf(stderr, "usage\n"); return 64; }
    const char *mode = argv[1]; const char *file = argv[2];
    TIFF *tif = TIFFOpen(file, "r");
    if (!tif) die("TIFFOpen");
    if (strcmp(mode, "scanseq") == 0) {
        uint32_t upto = (uint32_t)strtoul(argv[3], NULL, 10);
        uint16_t sample = (uint16_t)strtoul(argv[4], NULL, 10);
        uint64_t sz = TIFFScanlineSize64(tif);
        void *buf = malloc(sz ? sz : 1);
        for (uint32_t r = 0; r <= upto; r++)
            if (TIFFReadScanline(tif, buf, r, sample) < 0) die("ReadScanlineSeq");
        fwrite(buf, 1, sz, stdout);
    } else if (strcmp(mode, "encstrip") == 0 || strcmp(mode, "rawstrip") == 0) {
        uint32_t strip = (uint32_t)strtoul(argv[3], NULL, 10);
        uint64_t alloc = TIFFStripSize64(tif); if (alloc < 1024) alloc = 1024;
        void *buf = malloc(alloc);
        tmsize_t n = (mode[0] == 'e') ? TIFFReadEncodedStrip(tif, strip, buf, (tmsize_t)-1)
                                     : TIFFReadRawStrip(tif, strip, buf, (tmsize_t)-1);
        if (n < 0) die(mode);
        fwrite(buf, 1, (size_t)n, stdout);
    } else if (strcmp(mode, "enctile") == 0 || strcmp(mode, "rawtile") == 0) {
        uint32_t tile = (uint32_t)strtoul(argv[3], NULL, 10);
        uint64_t alloc = TIFFTileSize64(tif);
        uint64_t rawalloc = TIFFGetStrileByteCount(tif, tile);
        if (rawalloc > alloc) alloc = rawalloc;
        if (alloc < 1024) alloc = 1024;
        void *buf = malloc(alloc);
        tmsize_t n = (mode[0] == 'e') ? TIFFReadEncodedTile(tif, tile, buf, (tmsize_t)-1)
                                     : TIFFReadRawTile(tif, tile, buf, (tmsize_t)-1);
        if (n < 0) die(mode);
        fwrite(buf, 1, (size_t)n, stdout);
    } else if (strcmp(mode, "rgba") == 0 || strcmp(mode, "rgba_default") == 0) {
        uint32_t w = 0, h = 0;
        TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w);
        TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &h);
        uint32_t *raster = calloc((size_t)w * h, sizeof(uint32_t));
        int ok = (strcmp(mode, "rgba") == 0)
            ? TIFFReadRGBAImageOriented(tif, w, h, raster, atoi(argv[3]), 0)
            : TIFFReadRGBAImage(tif, w, h, raster, 0);
        if (!ok) die(mode);
        fwrite(raster, sizeof(uint32_t), (size_t)w * h, stdout);
    } else if (strcmp(mode, "rgbastrip") == 0) {
        uint32_t row = (uint32_t)strtoul(argv[3], NULL, 10);
        uint32_t w = 0, h = 0, rps = 0;
        TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w);
        TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &h);
        TIFFGetFieldDefaulted(tif, TIFFTAG_ROWSPERSTRIP, &rps);
        if (rps == 0 || rps > h) rps = h;
        uint32_t rows = (row + rps <= h) ? rps : (h - row);
        uint32_t *raster = calloc((size_t)w * rows, sizeof(uint32_t));
        if (!TIFFReadRGBAStrip(tif, row, raster)) die(mode);
        fwrite(raster, sizeof(uint32_t), (size_t)w * rows, stdout);
    } else if (strcmp(mode, "rgbatile") == 0) {
        uint32_t col = (uint32_t)strtoul(argv[3], NULL, 10);
        uint32_t row = (uint32_t)strtoul(argv[4], NULL, 10);
        uint32_t tw = 0, th = 0;
        TIFFGetFieldDefaulted(tif, TIFFTAG_TILEWIDTH, &tw);
        TIFFGetFieldDefaulted(tif, TIFFTAG_TILELENGTH, &th);
        uint32_t *raster = calloc((size_t)tw * th, sizeof(uint32_t));
        if (!TIFFReadRGBATile(tif, col, row, raster)) die(mode);
        fwrite(raster, sizeof(uint32_t), (size_t)tw * th, stdout);
    } else { return 64; }
    TIFFClose(tif);
    return 0;
}
"#;

fn oracle_bin() -> Option<PathBuf> {
    static BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
    BIN.get_or_init(|| {
        let dir = Path::new("/tmp/sariel/libtiff/r2-oracle-test");
        std::fs::create_dir_all(dir).ok()?;
        let src = dir.join("oracle.c");
        std::fs::write(&src, ORACLE_SRC).ok()?;
        let bin = dir.join("oracle");
        let status = Command::new("cc")
            .args(["-O1", "-o"])
            .arg(&bin)
            .arg(&src)
            .arg("-ltiff")
            .env_remove("LD_PRELOAD")
            .status()
            .ok()?;
        if status.success() { Some(bin) } else { None }
    })
    .clone()
}

fn run_oracle(args: &[&str]) -> Option<Vec<u8>> {
    let bin = oracle_bin()?;
    let out = Command::new(bin)
        .args(args)
        .env_remove("LD_PRELOAD")
        .output()
        .ok()?;
    if out.status.success() {
        Some(out.stdout)
    } else {
        None
    }
}

fn path(rel: &str) -> String {
    format!("{}/../../{rel}", env!("CARGO_MANIFEST_DIR"))
}

fn open(rel: &str) -> TiffDocument<File> {
    TiffDocument::open(File::open(path(rel)).unwrap()).unwrap()
}

fn first_diff(a: &[u8], b: &[u8]) -> Option<usize> {
    a.iter().zip(b.iter()).position(|(x, y)| x != y)
}

fn assert_exact(name: &str, ours: &[u8], oracle_args: &[&str]) {
    match run_oracle(oracle_args) {
        Some(theirs) => assert_eq!(
            ours,
            theirs.as_slice(),
            "{name}: mismatch (first_diff={:?}, ours_len={}, oracle_len={})",
            first_diff(ours, &theirs),
            ours.len(),
            theirs.len()
        ),
        None => eprintln!("SKIP {name}: C oracle unavailable/failed"),
    }
}

fn assert_exact_u32(name: &str, ours: &[u32], oracle_args: &[&str]) {
    let bytes: Vec<u8> = ours.iter().flat_map(|v| v.to_le_bytes()).collect();
    assert_exact(name, &bytes, oracle_args);
}

fn assert_close(name: &str, ours: &[u8], oracle_args: &[&str], max_diff: i32, max_frac: f64) {
    match run_oracle(oracle_args) {
        Some(theirs) => {
            assert_eq!(ours.len(), theirs.len(), "{name}: length mismatch");
            let mut ndiff = 0usize;
            let mut worst = 0i32;
            for (a, b) in ours.iter().zip(theirs.iter()) {
                let d = (*a as i32 - *b as i32).abs();
                if d > 0 {
                    ndiff += 1;
                }
                worst = worst.max(d);
            }
            let frac = ndiff as f64 / ours.len().max(1) as f64;
            assert!(
                worst <= max_diff && frac <= max_frac,
                "{name}: worst={worst} (allowed {max_diff}), differing={frac:.3} (allowed {max_frac})"
            );
        }
        None => eprintln!("SKIP {name}: C oracle unavailable/failed"),
    }
}

fn scanline(doc: &mut TiffDocument<File>, row: u32, sample: u16) -> Vec<u8> {
    let mut out = vec![0u8; doc.scanline_size_64() as usize];
    doc.read_scanline(&mut out, row, sample).unwrap();
    out
}

#[test]
fn lossless_strips_scanlines_and_rgba_exact() {
    // rgb-3c-8b (uncompressed strips, short last strip)
    {
        let f = format!("{IMG}/rgb-3c-8b.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        for r in [0u32, 1, 17, 150] {
            let out = scanline(&mut doc, r, 0);
            assert_exact(&format!("rgb8 scan{r}"), &out, &["scanseq", &p, &r.to_string(), "0"]);
        }
        for s in [0u32, 4, 8] {
            let mut out = vec![0u8; 20000];
            let n = doc.read_encoded_strip(s, &mut out).unwrap();
            assert_exact(&format!("rgb8 encstrip{s}"), &out[..n], &["encstrip", &p, &s.to_string()]);
        }
        let mut raw = vec![0u8; 20000];
        let n = doc.read_raw_strip(0, &mut raw).unwrap();
        assert_exact("rgb8 raw0", &raw[..n], &["rawstrip", &p, "0"]);
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("rgb8 rgba", &v, &["rgba_default", &p]);
        let v = rgba::read_rgba_image_oriented(&mut doc, w, h, 1, false).unwrap();
        assert_exact_u32("rgb8 rgba orient1", &v, &["rgba", &p, "1"]);
        let v = doc.read_rgba_strip(0).unwrap();
        assert_exact_u32("rgb8 rgba strip0", &v, &["rgbastrip", &p, "0"]);
    }
    // minisblack 16-bit (endian swap must match) + miniswhite 1-bit (no inversion)
    {
        let f = format!("{IMG}/minisblack-1c-16b.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        let out = scanline(&mut doc, 5, 0);
        assert_exact("mb16 scan5", &out, &["scanseq", &p, "5", "0"]);
        let mut sout = vec![0u8; 20000];
        let n = doc.read_encoded_strip(5, &mut sout).unwrap();
        assert_exact("mb16 encstrip5", &sout[..n], &["encstrip", &p, "5"]);
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("mb16 rgba", &v, &["rgba_default", &p]);
    }
    {
        let f = format!("{IMG}/miniswhite-1c-1b.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        for r in [0u32, 100] {
            let out = scanline(&mut doc, r, 0);
            assert_exact(&format!("mw1 scan{r}"), &out, &["scanseq", &p, &r.to_string(), "0"]);
        }
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("mw1 rgba", &v, &["rgba_default", &p]);
    }
    // palette 8/4/1 bit
    for name in ["palette-1c-8b.tiff", "palette-1c-4b.tiff", "palette-1c-1b.tiff"] {
        let f = format!("{IMG}/{name}");
        let p = path(&f);
        let mut doc = open(&f);
        let out = scanline(&mut doc, 3, 0);
        assert_exact(&format!("{name} scan3"), &out, &["scanseq", &p, "3", "0"]);
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32(&format!("{name} rgba"), &v, &["rgba_default", &p]);
    }
    // extra samples preserved (RGB + unspecified 4th sample; RGB + assoc alpha)
    {
        let f = format!("{IMG}/extra_bits_rgb_8b.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        let out = scanline(&mut doc, 0, 0);
        assert_exact("extra_rgb scan0", &out, &["scanseq", &p, "0", "0"]);
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("extra_rgb rgba", &v, &["rgba_default", &p]);
    }
    {
        let f = format!("{LIMG}/32bpp-None.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        let out = scanline(&mut doc, 2, 0);
        assert_exact("32bpp scan2", &out, &["scanseq", &p, "2", "0"]);
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("32bpp rgba", &v, &["rgba_default", &p]);
    }
    // CMYK 8-bit conversion
    {
        let f = format!("{IMG}/cmyk-3c-8b.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        let out = scanline(&mut doc, 0, 0);
        assert_exact("cmyk8 scan0", &out, &["scanseq", &p, "0", "0"]);
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("cmyk8 rgba", &v, &["rgba_default", &p]);
    }
    // LZW / PackBits / Deflate strip files
    for (f, rows) in [
        (format!("{IMG}/issue_69_lzw.tiff"), vec![0u32, 44]),
        (format!("{IMG}/issue_69_packbits.tiff"), vec![0u32, 44]),
        (format!("{LIMG}/deflate-last-strip-extra-data.tiff"), vec![0u32, 499]),
        (format!("{IMG}/quad-lzw-compat.tiff"), vec![0u32, 100, 383]),
    ] {
        let p = path(&f);
        let mut doc = open(&f);
        for r in rows {
            let out = scanline(&mut doc, r, 0);
            assert_exact(
                &format!("{f} scan{r}"),
                &out,
                &["scanseq", &p, &r.to_string(), "0"],
            );
        }
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32(&format!("{f} rgba"), &v, &["rgba_default", &p]);
    }
    // planar-separate RGB (LZW) + planar grey+alpha (PackBits)
    {
        let f = format!("{IMG}/planar-rgb-u8.tif");
        let p = path(&f);
        let mut doc = open(&f);
        for s in 0..3u16 {
            let out = scanline(&mut doc, 10, s);
            assert_exact(
                &format!("planar scan10 s{s}"),
                &out,
                &["scanseq", &p, "10", &s.to_string()],
            );
        }
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("planar rgba", &v, &["rgba_default", &p]);
    }
    {
        let f = format!("{IMG}/minisblack-2c-8b-alpha.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        for s in 0..2u16 {
            let out = scanline(&mut doc, 7, s);
            assert_exact(
                &format!("grayalpha scan7 s{s}"),
                &out,
                &["scanseq", &p, "7", &s.to_string()],
            );
        }
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("grayalpha rgba", &v, &["rgba_default", &p]);
    }
    // predictor 3 (floating point), zstd, missing RowsPerStrip
    for (f, row) in [
        (format!("{IMG}/predictor-3-gray-f32.tif"), 0u32),
        (format!("{IMG}/predictor-3-rgb-f32.tif"), 0u32),
        (format!("{IMG}/int16_zstd.tif"), 3u32),
        (format!("{IMG}/no_rows_per_strip.tiff"), 511u32),
        (format!("{LIMG}/test_float64_predictor2_be_lzw.tif"), 0u32),
        (format!("{IMG}/random-fp16-pred3.tiff"), 0u32),
    ] {
        let p = path(&f);
        let mut doc = open(&f);
        let out = scanline(&mut doc, row, 0);
        assert_exact(
            &format!("{f} scan{row}"),
            &out,
            &["scanseq", &p, &row.to_string(), "0"],
        );
    }
}

#[test]
fn tiled_and_fax_exact() {
    // tiled RGB: interior + edge tiles full padded buffer, raw tile, RGBA
    {
        let f = format!("{IMG}/tiled-rgb-u8.tif");
        let p = path(&f);
        let mut doc = open(&f);
        let mut tout = vec![0u8; doc.tile_size_64() as usize];
        for t in [0u32, 5, 191] {
            let n = doc.read_encoded_tile(t, &mut tout).unwrap();
            assert_exact(
                &format!("tiled-rgb enctile{t}"),
                &tout[..n],
                &["enctile", &p, &t.to_string()],
            );
        }
        let mut rout = vec![0u8; 100000];
        let n = doc.read_raw_tile(0, &mut rout).unwrap();
        assert_exact("tiled-rgb rawtile0", &rout[..n], &["rawtile", &p, "0"]);
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("tiled-rgb rgba", &v, &["rgba_default", &p]);
        let v = doc.read_rgba_tile(0).unwrap();
        assert_exact_u32("tiled-rgb rgba tile0", &v, &["rgbatile", &p, "0", "0"]);
    }
    // rectangular tiles + oversize single tile + 1-bit tiles
    for (f, tiles) in [
        (format!("{IMG}/tiled-rect-rgb-u8.tif"), vec![0u32, 47]),
        (format!("{IMG}/tiled-oversize-gray-i8.tif"), vec![0u32]),
        (format!("{IMG}/tiled-gray-i1.tif"), vec![0u32, 11]),
        (format!("{IMG}/tiled-cmyk-i8.tif"), vec![0u32]),
    ] {
        let p = path(&f);
        let mut doc = open(&f);
        let mut tout = vec![0u8; doc.tile_size_64() as usize];
        for t in tiles {
            let n = doc.read_encoded_tile(t, &mut tout).unwrap();
            assert_exact(
                &format!("{f} enctile{t}"),
                &tout[..n],
                &["enctile", &p, &t.to_string()],
            );
        }
    }
    // WebP lossless tile (exact)
    {
        let f = "upstream/image-tiff/tests/geotiff/usda_naip_256_webp_z3.tif";
        let p = path(f);
        let mut doc = open(f);
        let mut tout = vec![0u8; doc.tile_size_64() as usize];
        let n = doc.read_encoded_tile(0, &mut tout).unwrap();
        assert_exact("webp enctile0", &tout[..n], &["enctile", &p, "0"]);
    }
    // Fax4 (image-tiff corpus) sequential rows + RGBA
    {
        let f = format!("{IMG}/fax4.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        for r in [0u32, 100, 670] {
            let out = scanline(&mut doc, r, 0);
            assert_exact(
                &format!("fax4 scanseq{r}"),
                &out,
                &["scanseq", &p, &r.to_string(), "0"],
            );
        }
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        assert_exact_u32("fax4 rgba", &v, &["rgba_default", &p]);
    }
    // Fax3 1D
    {
        let f = format!("{LIMG}/testfax3_bug_513.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        for r in [0u32, 1] {
            let out = scanline(&mut doc, r, 0);
            assert_exact(
                &format!("fax3 scanseq{r}"),
                &out,
                &["scanseq", &p, &r.to_string(), "0"],
            );
        }
    }
    // libtiff testfax4: width 2453 leaves undefined padding bits in the
    // final byte of each row in C — compare with those bits masked.
    {
        let f = format!("{LIMG}/testfax4.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        for r in [0u32, 1000, 3368] {
            let mut out = scanline(&mut doc, r, 0);
            let rb = out.len();
            out[rb - 1] &= 0xf8;
            match run_oracle(&["scanseq", &p, &r.to_string(), "0"]) {
                Some(mut theirs) => {
                    theirs[rb - 1] &= 0xf8;
                    assert_eq!(out, theirs, "testfax4 scan{r} (padding bits masked)");
                }
                None => eprintln!("SKIP testfax4 scan{r}: oracle unavailable"),
            }
        }
    }
}

#[test]
fn jpeg_tolerance() {
    // zune-jpeg (image-tiff) vs libjpeg: sample values differ by a few
    // counts. Compare with tolerance instead of byte equality.
    {
        let f = format!("{IMG}/tiled-jpeg-rgb-u8.tif");
        let p = path(&f);
        let mut doc = open(&f);
        let mut tout = vec![0u8; doc.tile_size_64() as usize];
        let n = doc.read_encoded_tile(0, &mut tout).unwrap();
        assert_close("jpeg-rgb enctile0", &tout[..n], &["enctile", &p, "0"], 4, 0.05);
    }
    {
        let f = format!("{IMG}/quad-tile.jpg.tiff");
        let p = path(&f);
        let mut doc = open(&f);
        let mut tout = vec![0u8; doc.tile_size_64() as usize];
        let n = doc.read_encoded_tile(0, &mut tout).unwrap();
        // Packed chroma comes from zune's upsampled planes vs libjpeg's
        // subsampled planes, so chroma bytes can differ more than the
        // luma (IDCT) rounding differences seen in the RGB JPEG case.
        assert_close("quad-tile enctile0 (packed YCbCr)", &tout[..n], &["enctile", &p, "0"], 32, 0.20);
    }
    {
        let f = format!("{IMG}/tiled-jpeg-ycbcr.tif");
        let p = path(&f);
        let mut doc = open(&f);
        let (w, h) = doc.dimensions();
        let v = doc.read_rgba_image(w, h, false).unwrap();
        let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        assert_close("jpeg-ycbcr rgba", &bytes, &["rgba_default", &p], 8, 0.25);
    }
}
