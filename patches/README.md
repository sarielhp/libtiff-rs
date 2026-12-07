# Upstreamable Vendor Patches

These three small unified diffs capture the only modifications made to crates.io crates under `vendor/` (`image-tiff 0.11.3` in `vendor/image-tiff` is unmodified upstream):

- `fax-0.2.7.patch`: prevents backwards pass-mode run transitions (`a1_i32 < a0 as i32`) in Group 3/4 decode and replaces `a0 + a1 == 0` with `a0 == 0 && a1 == 0` to avoid `u16` overflow in `Encoder`.
- `image-webp-0.2.5.patch`: turns `HuffmanTree` secondary-table overflow `assert!` panics (`> 4096`) into `Err(DecodingError::HuffmanError)` on crafted lossless WebP bitstreams.
- `zune-jpeg-0.5.15.patch`: fixes interleaved subsampled `upsampler_scratch_size` / grayscale `mcu_height` sizing bugs and adds `JpegDecoder::decode_raw_ycbcr_tiff_packed` for un-upsampled TIFF YCbCr block extraction.
