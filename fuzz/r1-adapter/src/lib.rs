use std::io::{Cursor, Read, Seek};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use tiff::decoder::{ChunkType, Decoder, DecodingResult, Limits};
use tiff::tags::Tag;
use tiff::TiffError;

#[repr(C)]
pub struct R1RustResult {
    pub status: i32,
    pub width: u32,
    pub height: u32,
    pub bits_per_sample: u32,
    pub samples_per_pixel: u32,
    pub compression: u32,
    pub photometric: u32,
    pub planar_config: u32,
    pub sample_format: u32,
    pub predictor: u32,
    pub is_tiled: u32,
    pub total_ifds: u32,
    pub pixel_len: u64,
    pub pixel_data: *mut u8,
}

impl R1RustResult {
    fn zeroed() -> Self {
        R1RustResult {
            status: 0,
            width: 0,
            height: 0,
            bits_per_sample: 0,
            samples_per_pixel: 0,
            compression: 0,
            photometric: 0,
            planar_config: 0,
            sample_format: 0,
            predictor: 0,
            is_tiled: 0,
            total_ifds: 0,
            pixel_len: 0,
            pixel_data: ptr::null_mut(),
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Tags {
    width: u32,
    height: u32,
    bits_per_sample: u32,
    samples_per_pixel: u32,
    compression: u32,
    photometric: u32,
    planar_config: u32,
    sample_format: u32,
    predictor: u32,
    is_tiled: u32,
}

struct Inner {
    status: i32,
    tags: Tags,
    total_ifds: u32,
    pixels: Vec<u8>,
}

fn status_for(err: &TiffError) -> i32 {
    match err {
        TiffError::UnsupportedError(_) => 1,
        _ => 2,
    }
}

fn tag_or<R: Read + Seek>(
    decoder: &mut Decoder<R>,
    tag: Tag,
    default: u32,
) -> Result<u32, TiffError> {
    Ok(decoder.find_tag_unsigned::<u32>(tag)?.unwrap_or(default))
}

fn tag_first<R: Read + Seek>(
    decoder: &mut Decoder<R>,
    tag: Tag,
    default: u32,
) -> Result<u32, TiffError> {
    match decoder.find_tag_unsigned_vec::<u32>(tag)? {
        Some(values) if !values.is_empty() => Ok(values[0]),
        _ => Ok(default),
    }
}

fn read_tags<R: Read + Seek>(decoder: &mut Decoder<R>) -> Result<Tags, TiffError> {
    let width = tag_or(decoder, Tag::ImageWidth, 0)?;
    let height = tag_or(decoder, Tag::ImageLength, 0)?;
    let bits_per_sample = tag_first(decoder, Tag::BitsPerSample, 1)?;
    let samples_per_pixel = tag_or(decoder, Tag::SamplesPerPixel, 1)?;
    let compression = tag_or(decoder, Tag::Compression, 1)?;
    let photometric = tag_or(decoder, Tag::PhotometricInterpretation, 1)?;
    let planar_config = tag_or(decoder, Tag::PlanarConfiguration, 1)?;
    let sample_format = tag_first(decoder, Tag::SampleFormat, 1)?;
    let predictor = tag_or(decoder, Tag::Predictor, 1)?;
    let is_tiled = match decoder.get_chunk_type() {
        ChunkType::Tile => 1,
        ChunkType::Strip => 0,
    };
    Ok(Tags {
        width,
        height,
        bits_per_sample,
        samples_per_pixel,
        compression,
        photometric,
        planar_config,
        sample_format,
        predictor,
        is_tiled,
    })
}

fn make_limits() -> Limits {
    let mut limits = Limits::default();
    limits.decoding_buffer_size = 16 * 1024 * 1024;
    limits.intermediate_buffer_size = 16 * 1024 * 1024;
    limits.ifd_value_size = 4 * 1024 * 1024;
    limits
}

fn err_inner(status: i32, tags: Tags) -> Inner {
    Inner {
        status,
        tags,
        total_ifds: 1,
        pixels: Vec::new(),
    }
}

fn run_inner(slice: &[u8]) -> Inner {
    let decoder = match Decoder::new(Cursor::new(slice)) {
        Ok(decoder) => decoder.with_limits(make_limits()),
        Err(err) => return err_inner(status_for(&err), Tags::default()),
    };
    run_with_decoder(decoder)
}

fn run_with_decoder(mut decoder: Decoder<Cursor<&[u8]>>) -> Inner {
    let tags = match read_tags(&mut decoder) {
        Ok(tags) => tags,
        Err(err) => return err_inner(status_for(&err), Tags::default()),
    };
    let mut result = DecodingResult::U8(Vec::new());
    let layout = match decoder.read_image_to_buffer(&mut result) {
        Ok(layout) => layout,
        Err(err) => return err_inner(status_for(&err), tags),
    };
    let bytes = result.as_buffer(0).as_bytes().to_vec();
    if bytes.len() < layout.complete_len {
        return err_inner(2, tags);
    }
    let total_ifds = probe_next_ifds(&mut decoder);
    Inner {
        status: 0,
        tags,
        total_ifds,
        pixels: bytes,
    }
}

fn probe_next_ifds(decoder: &mut Decoder<Cursor<&[u8]>>) -> u32 {
    let mut total_ifds: u32 = 1;
    while total_ifds < 16 {
        if !decoder.more_images() {
            break;
        }
        match decoder.next_image() {
            Ok(()) => total_ifds += 1,
            Err(_) => break,
        }
    }
    total_ifds
}

#[no_mangle]
pub extern "C" fn r1_rust_decode(data: *const u8, len: usize, out: *mut R1RustResult) -> i32 {
    if out.is_null() {
        return -1;
    }
    unsafe {
        ptr::write(out, R1RustResult::zeroed());
    }
    let caught = catch_unwind(AssertUnwindSafe(|| {
        let slice: &[u8] = if len == 0 || data.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(data, len) }
        };
        run_inner(slice)
    }));
    match caught {
        Err(_) => {
            unsafe {
                (*out).status = -1;
            }
            -1
        }
        Ok(inner) => fill_out(out, inner),
    }
}

fn fill_out(out: *mut R1RustResult, inner: Inner) -> i32 {
    let status = inner.status;
    unsafe {
        (*out).status = inner.status;
        (*out).width = inner.tags.width;
        (*out).height = inner.tags.height;
        (*out).bits_per_sample = inner.tags.bits_per_sample;
        (*out).samples_per_pixel = inner.tags.samples_per_pixel;
        (*out).compression = inner.tags.compression;
        (*out).photometric = inner.tags.photometric;
        (*out).planar_config = inner.tags.planar_config;
        (*out).sample_format = inner.tags.sample_format;
        (*out).predictor = inner.tags.predictor;
        (*out).is_tiled = inner.tags.is_tiled;
        (*out).total_ifds = inner.total_ifds;
        (*out).pixel_len = 0;
        (*out).pixel_data = ptr::null_mut();
    }
    if status == 0 && !inner.pixels.is_empty() {
        leak_pixels(out, inner.pixels);
    }
    status
}

fn leak_pixels(out: *mut R1RustResult, pixels: Vec<u8>) {
    let mut pixels = pixels;
    let pixel_len = pixels.len() as u64;
    let pixel_data = pixels.as_mut_ptr();
    std::mem::forget(pixels);
    unsafe {
        (*out).pixel_len = pixel_len;
        (*out).pixel_data = pixel_data;
    }
}

#[no_mangle]
pub extern "C" fn r1_rust_free(out: *mut R1RustResult) {
    if out.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        let pixel_data = (*out).pixel_data;
        let pixel_len = (*out).pixel_len as usize;
        if !pixel_data.is_null() && pixel_len > 0 {
            drop(Vec::from_raw_parts(pixel_data, pixel_len, pixel_len));
        }
        (*out).pixel_data = ptr::null_mut();
        (*out).pixel_len = 0;
    }));
}
