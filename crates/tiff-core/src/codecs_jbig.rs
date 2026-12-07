//! Pure-Rust ITU-T T.82 (ISO/IEC 11544, JBIG1) bi-level codec for TIFF `Compression = 34661`.

use crate::decode::reverse_bits_bytes;
use crate::error::{CoreResult, TiffCoreError};

const OPT_LRLTWO: u8 = 0x40;
const OPT_VLENGTH: u8 = 0x20;
const OPT_TPBON: u8 = 0x08;

const MARKER_ESC: u8 = 0xff;
const MARKER_STUFF: u8 = 0x00;
const MARKER_SDNORM: u8 = 0x02;
const MARKER_SDRST: u8 = 0x03;
const MARKER_ATMOVE: u8 = 0x04;
const MARKER_NEWLEN: u8 = 0x05;
const MARKER_COMMENT: u8 = 0x06;

const LTP_CX_3LINE: usize = 0x00e5;
const LTP_CX_2LINE: usize = 0x0195;

/// ITU-T T.82 Table 24 QM-coder probability estimation table:
/// `(lsz, nlps, nmps, switch_mps)`.
#[rustfmt::skip]
const QM_TABLE: [(u16, u8, u8, bool); 113] = [
    (0x5a1d, 1, 1, true),   (0x2586, 14, 2, false), (0x1114, 16, 3, false), (0x080b, 18, 4, false),
    (0x03d8, 20, 5, false), (0x01da, 23, 6, false), (0x00e5, 25, 7, false), (0x006f, 28, 8, false),
    (0x0036, 30, 9, false), (0x001a, 33, 10, false),(0x000d, 35, 11, false),(0x0006, 9, 12, false),
    (0x0003, 10, 13, false),(0x0001, 12, 13, false),(0x5a7f, 15, 15, true), (0x3f25, 36, 16, false),
    (0x2cf2, 38, 17, false),(0x207c, 39, 18, false),(0x17b9, 40, 19, false),(0x1182, 42, 20, false),
    (0x0cef, 43, 21, false),(0x09a1, 45, 22, false),(0x072f, 46, 23, false),(0x055c, 48, 24, false),
    (0x0406, 49, 25, false),(0x0303, 51, 26, false),(0x0240, 52, 27, false),(0x01b1, 54, 28, false),
    (0x0144, 56, 29, false),(0x00f5, 57, 30, false),(0x00b7, 59, 31, false),(0x008a, 60, 32, false),
    (0x0068, 62, 33, false),(0x004e, 63, 34, false),(0x003b, 32, 35, false),(0x002c, 33, 9, false),
    (0x5ae1, 37, 37, true), (0x484c, 64, 38, false),(0x3a0d, 65, 39, false),(0x2ef1, 67, 40, false),
    (0x261f, 68, 41, false),(0x1f33, 69, 42, false),(0x19a8, 70, 43, false),(0x1518, 72, 44, false),
    (0x1177, 73, 45, false),(0x0e74, 74, 46, false),(0x0bfb, 75, 47, false),(0x09f8, 77, 48, false),
    (0x0861, 78, 49, false),(0x0706, 79, 50, false),(0x05cd, 48, 51, false),(0x04de, 50, 52, false),
    (0x040f, 50, 53, false),(0x0363, 51, 54, false),(0x02d4, 52, 55, false),(0x025c, 53, 56, false),
    (0x01f8, 54, 57, false),(0x01a4, 55, 58, false),(0x0160, 56, 59, false),(0x0125, 57, 60, false),
    (0x00f6, 58, 61, false),(0x00cb, 59, 62, false),(0x00ab, 61, 63, false),(0x008f, 61, 32, false),
    (0x5b12,  65,  65,  true), (0x4d04,  80,  66, false), (0x412c,  81,  67, false), (0x37d8,  82,  68, false),
    (0x2fe8,  83,  69, false), (0x293c,  84,  70, false), (0x2379,  86,  71, false), (0x1edf,  85,  72, false),
    (0x1aa9,  85,  73, false), (0x174e,  72,  74, false), (0x1424,  72,  75, false), (0x119c,  74,  76, false),
    (0x0f6b,  74,  77, false), (0x0d51,  75,  78, false), (0x0bb6,  77,  79, false), (0x0a40,  77,  48, false),
    (0x5832,  80,  81,  true), (0x4d1c,  87,  82, false), (0x438e,  88,  83, false), (0x3bdd,  89,  84, false),
    (0x34ee,  90,  91, false), (0x2516,  86,  71, false), (0x299a,  92,  85, false), (0x5570,  87,  88,  true),
    (0x4ca9,  93,  89, false), (0x44d9,  94,  90, false), (0x3e22,  95,  96, false), (0x2eae,  96,  86, false),
    (0x32b4,  97,  98, false), (0x56a8,  93,  94,  true), (0x4f46,  99,  95, false), (0x47e5, 100, 101, false),
    (0x3824,  97,  92, false), (0x3c3d, 102, 103, false), (0x2e17,  92,  86, false), (0x5231, 104, 100, false),
    (0x4c0f, 105, 106, false), (0x41cf, 106,  97, false), (0x415e, 106,  97, false), (0x375e,  97,  92, false),
    (0x5627, 104, 105,  true), (0x50e7, 107, 108, false), (0x4639, 108, 102, false), (0x5597, 109, 110, false),
    (0x4b85, 110, 106, false), (0x5a10, 109, 111,  true), (0x504f, 111, 108, false), (0x5522, 112, 110, false),
    (0x59eb, 112, 111,  true),
];

struct QmDecoder<'a> {
    data: &'a [u8],
    pos: usize,
    a: u32,
    c: u32,
    ct: i32,
    st: [u8; 4096],
    mps: [u8; 4096],
    marker_hit: Option<u8>,
}

impl<'a> QmDecoder<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        let mut d = Self {
            data,
            pos,
            a: 0,
            c: 0,
            ct: 0,
            st: [0; 4096],
            mps: [0; 4096],
            marker_hit: None,
        };
        d.reset();
        d
    }

    fn reset(&mut self) {
        self.st.fill(0);
        self.mps.fill(0);
        self.init_stream();
    }

    fn init_stream(&mut self) {
        self.c = 0;
        self.ct = 0;
        self.a = 0x10000;
        self.marker_hit = None;
        self.byte_in();
        self.c <<= 8;
        self.byte_in();
        self.c <<= 8;
        self.ct = 0;
    }

    fn byte_in(&mut self) {
        if self.pos >= self.data.len() {
            self.ct = 8;
            return;
        }
        let b = self.data[self.pos];
        if b != MARKER_ESC {
            self.pos += 1;
            self.c |= u32::from(b) << 8;
            self.ct = 8;
            return;
        }
        if self.pos + 1 >= self.data.len() {
            self.ct = 8;
            return;
        }
        let next = self.data[self.pos + 1];
        if next == MARKER_STUFF {
            self.pos += 2;
            self.c |= u32::from(MARKER_ESC) << 8;
            self.ct = 8;
        } else {
            // Leave `pos` pointing at the marker segment (`FF <type>`).
            self.marker_hit = Some(next);
            self.ct = 8;
        }
    }

    fn decode(&mut self, cx: usize) -> u8 {
        let idx = self.st[cx] as usize;
        let (lsz_u16, nlps, nmps, swtch) = QM_TABLE[idx];
        let lsz = u32::from(lsz_u16);
        self.a -= lsz;
        let pix;
        if (self.c >> 16) < self.a {
            if self.a >= 0x8000 {
                return self.mps[cx];
            }
            if self.a < lsz {
                pix = 1 - self.mps[cx];
                if swtch {
                    self.mps[cx] = 1 - self.mps[cx];
                }
                self.st[cx] = nlps;
            } else {
                pix = self.mps[cx];
                self.st[cx] = nmps;
            }
        } else {
            self.c -= self.a << 16;
            if self.a < lsz {
                pix = self.mps[cx];
                self.st[cx] = nmps;
            } else {
                pix = 1 - self.mps[cx];
                if swtch {
                    self.mps[cx] = 1 - self.mps[cx];
                }
                self.st[cx] = nlps;
            }
            self.a = lsz;
        }
        while self.a < 0x8000 {
            if self.ct == 0 {
                self.byte_in();
            }
            self.a <<= 1;
            self.c <<= 1;
            self.ct -= 1;
        }
        pix
    }
}

struct QmEncoder {
    out: Vec<u8>,
    a: u32,
    c: u32,
    ct: i32,
    sc: usize,
    buffer: i32,
    st: [u8; 4096],
    mps: [u8; 4096],
}

impl QmEncoder {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            a: 0x10000,
            c: 0,
            ct: 11,
            sc: 0,
            buffer: -1,
            st: [0; 4096],
            mps: [0; 4096],
        }
    }

    fn byte_out(&mut self) {
        let mut temp = self.c >> 19;
        if temp > 0xff {
            if self.buffer >= 0 {
                let b = (self.buffer + 1) as u8;
                self.out.push(b);
                if b == 0xff {
                    self.out.push(0x00);
                }
            }
            while self.sc > 0 {
                self.out.push(0x00);
                self.sc -= 1;
            }
            self.buffer = (temp & 0xff) as i32;
        } else if temp == 0xff {
            self.sc += 1;
        } else {
            if self.buffer >= 0 {
                self.out.push(self.buffer as u8);
            }
            while self.sc > 0 {
                self.out.push(0xff);
                self.out.push(0x00);
                self.sc -= 1;
            }
            self.buffer = temp as i32;
        }
        temp &= 0xff;
        self.c &= 0x7ffff;
        let _ = temp;
    }

    fn renorm(&mut self) {
        loop {
            self.a <<= 1;
            self.c <<= 1;
            self.ct -= 1;
            if self.ct == 0 {
                self.byte_out();
                self.ct = 8;
            }
            if self.a >= 0x8000 {
                break;
            }
        }
    }

    fn encode(&mut self, cx: usize, pix: u8) {
        let idx = self.st[cx] as usize;
        let (lsz_u16, nlps, nmps, swtch) = QM_TABLE[idx];
        let lsz = u32::from(lsz_u16);
        self.a -= lsz;
        if pix == self.mps[cx] {
            if self.a < 0x8000 {
                if self.a < lsz {
                    self.c += self.a;
                    self.a = lsz;
                }
                self.st[cx] = nmps;
                self.renorm();
            }
        } else {
            if self.a >= lsz {
                self.c += self.a;
                self.a = lsz;
            }
            if swtch {
                self.mps[cx] = 1 - self.mps[cx];
            }
            self.st[cx] = nlps;
            self.renorm();
        }
    }

    fn flush(&mut self) {
        let temp = (self.a - 1 + self.c) & 0xffff_0000;
        if temp < self.c {
            self.c = temp + 0x8000;
        } else {
            self.c = temp;
        }
        self.c <<= self.ct;
        self.byte_out();
        self.c <<= 8;
        self.byte_out();
        if self.buffer >= 0 {
            self.out.push(self.buffer as u8);
        }
        // Append remaining stacked 0xFF if needed, trimming trailing 0x00 bytes before marker per T.82.
        while self.sc > 0 {
            self.out.push(0xff);
            self.out.push(0x00);
            self.sc -= 1;
        }
        while self.out.last() == Some(&0x00) {
            // Only pop stuffed zero if preceded by something other than raw 0xFF marker protection.
            if self.out.len() >= 2 && self.out[self.out.len() - 2] == 0xff {
                break;
            }
            self.out.pop();
        }
    }
}

fn looks_like_bie(raw: &[u8]) -> bool {
    if raw.len() < 20 {
        return false;
    }
    let dl = raw[0];
    let d = raw[1];
    let p = raw[2];
    let xd = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
    let yd = u32::from_be_bytes([raw[8], raw[9], raw[10], raw[11]]);
    let l0 = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]);
    let mx = raw[16];
    let order = raw[18];
    let opts = raw[19];
    dl <= d && p >= 1 && p <= 8 && xd > 0 && yd > 0 && l0 > 0 && mx <= 127 && order <= 0x0f && opts < 0x80
}

#[inline]
fn get_px(img: &[u8], bpl: usize, w: usize, x: isize, y: isize) -> usize {
    if x < 0 || y < 0 || (x as usize) >= w {
        return 0;
    }
    let idx = (y as usize) * bpl + (x as usize) / 8;
    if idx >= img.len() {
        return 0;
    }
    usize::from((img[idx] >> (7 - ((x as usize) & 7))) & 1)
}

#[inline]
fn set_px(img: &mut [u8], bpl: usize, x: usize, y: usize, val: u8) {
    if val != 0 {
        img[y * bpl + x / 8] |= 1u8 << (7 - (x & 7));
    }
}

/// 3-line lowest-resolution context (10 bits, ITU-T T.82 Fig. 12).
fn context_3line(img: &[u8], bpl: usize, w: usize, x: isize, y: isize, tx: i8, ty: i8) -> usize {
    let r2 = y - 2;
    let r1 = y - 1;
    let at_val = if tx == 0 && ty == 0 {
        get_px(img, bpl, w, x + 2, r1)
    } else {
        get_px(img, bpl, w, x - isize::from(tx), y - isize::from(ty))
    };
    let c9 = get_px(img, bpl, w, x - 1, r2);
    let c8 = get_px(img, bpl, w, x, r2);
    let c7 = get_px(img, bpl, w, x + 1, r2);
    let c6 = get_px(img, bpl, w, x - 2, r1);
    let c5 = get_px(img, bpl, w, x - 1, r1);
    let c4 = get_px(img, bpl, w, x, r1);
    let c3 = get_px(img, bpl, w, x + 1, r1);
    let c1 = get_px(img, bpl, w, x - 2, y);
    let c0 = get_px(img, bpl, w, x - 1, y);
    (c9 << 9)
        | (c8 << 8)
        | (c7 << 7)
        | (c6 << 6)
        | (c5 << 5)
        | (c4 << 4)
        | (c3 << 3)
        | (at_val << 2)
        | (c1 << 1)
        | c0
}

/// 2-line lowest-resolution context (10 bits, ITU-T T.82 Fig. 13 / Fig. 15).
fn context_2line(img: &[u8], bpl: usize, w: usize, x: isize, y: isize, tx: i8, ty: i8) -> usize {
    let r1 = y - 1;
    let at_val = if tx == 0 && ty == 0 {
        get_px(img, bpl, w, x + 2, r1)
    } else {
        get_px(img, bpl, w, x - isize::from(tx), y - isize::from(ty))
    };
    let c9 = get_px(img, bpl, w, x - 3, r1);
    let c8 = get_px(img, bpl, w, x - 2, r1);
    let c7 = get_px(img, bpl, w, x - 1, r1);
    let c6 = get_px(img, bpl, w, x, r1);
    let c5 = get_px(img, bpl, w, x + 1, r1);
    let c3 = get_px(img, bpl, w, x - 4, y);
    let c2 = get_px(img, bpl, w, x - 3, y);
    let c1 = get_px(img, bpl, w, x - 2, y);
    let c0 = get_px(img, bpl, w, x - 1, y);
    (c9 << 9)
        | (c8 << 8)
        | (c7 << 7)
        | (c6 << 6)
        | (c5 << 5)
        | (at_val << 4)
        | (c3 << 3)
        | (c2 << 2)
        | (c1 << 1)
        | c0
}

/// Decode a TIFF `Compression = 34661` (`ISO JBIG`) strip.
pub fn decode_jbig(
    raw_in: &[u8],
    expected_width: u32,
    expected_height: u32,
    fill_order: u16,
) -> CoreResult<Vec<u8>> {
    let mut raw = raw_in.to_vec();
    if fill_order == 1 {
        if !looks_like_bie(&raw) {
            reverse_bits_bytes(&mut raw);
        }
    } else if !looks_like_bie(&raw) {
        reverse_bits_bytes(&mut raw);
    }
    if raw.len() < 20 || !looks_like_bie(&raw) {
        return Err(TiffCoreError::Decode(
            "JBIG: invalid or truncated 20-byte BIE header".to_string(),
        ));
    }

    let dl = raw[0];
    let d = raw[1];
    let p = raw[2];
    if dl != 0 || d != 0 || p != 1 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "JBIG: only single-layer 1-plane TIFF BIE supported (got DL={dl}, D={d}, P={p})"
        )));
    }
    let xd = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let mut yd = u32::from_be_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
    let l0 = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
    let opts = raw[19];
    let two_line = (opts & OPT_LRLTWO) != 0;
    let tpbon = (opts & OPT_TPBON) != 0;
    let ltp_cx = if two_line { LTP_CX_2LINE } else { LTP_CX_3LINE };

    if xd == 0 || yd == 0 || l0 == 0 {
        return Err(TiffCoreError::InvalidGeometry(
            "JBIG: zero image or stripe dimension",
        ));
    }
    let bpl = xd.div_ceil(8);
    let total_bytes = bpl
        .checked_mul(yd)
        .ok_or(TiffCoreError::InvalidGeometry("JBIG: image byte size overflow"))?;
    let max_bpl = (expected_width as usize).div_ceil(8).max(1);
    let exp_total = max_bpl
        .checked_mul((expected_height as usize).max(1))
        .ok_or(TiffCoreError::InvalidGeometry("JBIG: expected size overflow"))?;
    if total_bytes > exp_total.saturating_mul(4).max(1024 * 1024) {
        return Err(TiffCoreError::LimitsExceeded(format!(
            "JBIG BIE dimensions {xd}x{yd} exceed expected {expected_width}x{expected_height}"
        )));
    }
    let max_rows = yd;
    let mut out = vec![0u8; total_bytes];

    let mut qm = QmDecoder::new(&raw, 20);
    let mut tx: i8 = 0;
    let mut ty: i8 = 0;
    let mut typical = false;
    let mut y = 0usize;

    while y < yd {
        let stripe_end = (y + l0).min(yd);
        while y < stripe_end {
            if tpbon && qm.decode(ltp_cx) == 0 {
                typical = !typical;
            }
            if tpbon && typical {
                if y > 0 {
                    let prev_start = (y - 1) * bpl;
                    let cur_start = y * bpl;
                    out.copy_within(prev_start..prev_start + bpl, cur_start);
                }
            } else {
                for x in 0..xd {
                    let cx = if two_line {
                        context_2line(&out, bpl, xd, x as isize, y as isize, tx, ty)
                    } else {
                        context_3line(&out, bpl, xd, x as isize, y as isize, tx, ty)
                    };
                    let pix = qm.decode(cx);
                    set_px(&mut out, bpl, x, y, pix);
                }
            }
            y += 1;
            // Handle inline ATMOVE/NEWLEN/COMMENT markers queued during stripe decoding.
            while let Some(m) = qm.marker_hit {
                match m {
                    MARKER_ATMOVE if qm.pos + 6 <= raw.len() => {
                        let new_tx = raw[qm.pos + 4] as i8;
                        let new_ty = raw[qm.pos + 5] as i8;
                        tx = new_tx;
                        ty = new_ty;
                        qm.pos += 6;
                        qm.marker_hit = None;
                    }
                    MARKER_NEWLEN if qm.pos + 6 <= raw.len() => {
                        let new_yd = u32::from_be_bytes([
                            raw[qm.pos + 2],
                            raw[qm.pos + 3],
                            raw[qm.pos + 4],
                            raw[qm.pos + 5],
                        ]) as usize;
                        if new_yd > max_rows {
                            return Err(TiffCoreError::Decode(
                                "JBIG: NEWLEN exceeds initial BIE height".to_string(),
                            ));
                        }
                        yd = new_yd;
                        qm.pos += 6;
                        qm.marker_hit = None;
                    }
                    MARKER_COMMENT if qm.pos + 6 <= raw.len() => {
                        let clen = u32::from_be_bytes([
                            raw[qm.pos + 2],
                            raw[qm.pos + 3],
                            raw[qm.pos + 4],
                            raw[qm.pos + 5],
                        ]) as usize;
                        qm.pos = qm.pos.saturating_add(6).saturating_add(clen).min(raw.len());
                        qm.marker_hit = None;
                    }
                    _ => break,
                }
            }
        }
        // End of stripe marker (`FF 02` SDNORM or `FF 03` SDRST).
        while qm.pos + 1 < raw.len() && raw[qm.pos] == MARKER_ESC && raw[qm.pos + 1] == MARKER_STUFF {
            qm.pos += 2;
        }
        if qm.pos + 1 < raw.len() && raw[qm.pos] == MARKER_ESC {
            let m = raw[qm.pos + 1];
            qm.pos += 2;
            match m {
                MARKER_SDNORM => qm.init_stream(),
                MARKER_SDRST => {
                    typical = false;
                    qm.reset();
                }
                MARKER_NEWLEN if qm.pos + 4 <= raw.len() => {
                    let new_yd = u32::from_be_bytes([
                        raw[qm.pos],
                        raw[qm.pos + 1],
                        raw[qm.pos + 2],
                        raw[qm.pos + 3],
                    ]) as usize;
                    if new_yd > max_rows {
                        return Err(TiffCoreError::Decode(
                            "JBIG: NEWLEN exceeds initial BIE height".to_string(),
                        ));
                    }
                    yd = new_yd;
                    qm.pos += 4;
                    qm.init_stream();
                }
                _ => qm.init_stream(),
            }
        }
        let _ = OPT_VLENGTH;
    }

    let out_bpl = (expected_width as usize).div_ceil(8);
    let out_h = expected_height as usize;
    if xd == expected_width as usize && out_h == yd {
        return Ok(out);
    }
    let mut resized = vec![0u8; out_bpl * out_h];
    let copy_rows = out_h.min(yd);
    let copy_cols = out_bpl.min(bpl);
    for r in 0..copy_rows {
        resized[r * out_bpl..r * out_bpl + copy_cols]
            .copy_from_slice(&out[r * bpl..r * bpl + copy_cols]);
    }
    Ok(resized)
}

/// Encode 1-bit MSB-first pixels into an ISO JBIG (`Compression = 34661`) BIE stream.
pub fn encode_jbig(
    raw: &[u8],
    width: u32,
    height: u32,
    bps: u16,
    fill_order: u16,
) -> CoreResult<Vec<u8>> {
    if bps != 1 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_jbig: bits_per_sample must be 1, got {bps}"
        )));
    }
    if width == 0 || height == 0 {
        return Err(TiffCoreError::InvalidGeometry(
            "encode_jbig: dimensions must be non-zero",
        ));
    }
    let w = width as usize;
    let h = height as usize;
    let bpl = w.div_ceil(8);
    let need = bpl
        .checked_mul(h)
        .ok_or(TiffCoreError::InvalidGeometry("encode_jbig: byte size overflow"))?;
    if raw.len() != need {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_jbig: raw length {} does not match {need}",
            raw.len()
        )));
    }

    let l0 = height.min(128);
    let mut bie = Vec::with_capacity(20 + need / 2);
    bie.extend_from_slice(&[0u8, 0, 1, 0]);
    bie.extend_from_slice(&width.to_be_bytes());
    bie.extend_from_slice(&height.to_be_bytes());
    bie.extend_from_slice(&l0.to_be_bytes());
    bie.extend_from_slice(&[8u8, 0, 0x03, OPT_TPBON]);

    let mut enc = QmEncoder::new();
    let mut prev_typical = false;
    let l0_usize = l0 as usize;

    for y in 0..h {
        let is_typical = if y == 0 {
            raw[..bpl].iter().all(|&b| b == 0)
        } else {
            raw[y * bpl..(y + 1) * bpl] == raw[(y - 1) * bpl..y * bpl]
        };
        let sl = u8::from(is_typical == prev_typical);
        enc.encode(LTP_CX_3LINE, sl);
        prev_typical = is_typical;
        if !is_typical {
            for x in 0..w {
                let cx = context_3line(raw, bpl, w, x as isize, y as isize, 0, 0);
                let pix = get_px(raw, bpl, w, x as isize, y as isize) as u8;
                enc.encode(cx, pix);
            }
        }
        if (y + 1) % l0_usize == 0 || y + 1 == h {
            enc.flush();
            bie.extend_from_slice(&enc.out);
            bie.push(MARKER_ESC);
            bie.push(MARKER_SDNORM);
            enc.out.clear();
            enc.a = 0x10000;
            enc.c = 0;
            enc.ct = 11;
            enc.sc = 0;
            enc.buffer = -1;
        }
    }

    if fill_order == 1 {
        reverse_bits_bytes(&mut bie);
    }
    Ok(bie)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_jbig_single_and_multistripe_both_fillorders() {
        let w = 67u32;
        let h = 140u32; // forces multiple stripes (`L0 = 128`)
        let bpl = w.div_ceil(8) as usize;
        let mut raw = vec![0u8; bpl * (h as usize)];
        for y in 0..h as usize {
            for x in 0..bpl {
                raw[y * bpl + x] = if (y / 4) % 3 == 0 {
                    0x00 // repeated white/same-row runs test TPBON
                } else {
                    ((x as u8).wrapping_mul(31)).wrapping_add((y as u8).wrapping_mul(13))
                };
            }
            // zero unused tail bits in row
            let rem = (w % 8) as usize;
            if rem != 0 {
                let mask = 0xffu8 << (8 - rem);
                raw[y * bpl + bpl - 1] &= mask;
            }
        }

        for fill in [1u16, 2u16] {
            let enc = encode_jbig(&raw, w, h, 1, fill).unwrap();
            let dec = decode_jbig(&enc, w, h, fill).unwrap();
            assert_eq!(dec, raw, "JBIG roundtrip failed for fill_order={fill}");
        }
    }

    #[test]
    fn micro_vectors_match_libjbig() {
        let all0: &[u8] = &[
            0x00,0x00,0x01,0x00, 0x00,0x00,0x00,0x08, 0x00,0x00,0x00,0x04, 0x00,0x00,0x00,0x04,
            0x00,0x00,0x03,0x00, 0x50,0xff,0x02,
        ];
        assert_eq!(decode_jbig(all0, 8, 4, 2).unwrap(), vec![0x00; 4], "all0");

        let all1: &[u8] = &[
            0x00,0x00,0x01,0x00, 0x00,0x00,0x00,0x08, 0x00,0x00,0x00,0x04, 0x00,0x00,0x00,0x04,
            0x00,0x00,0x03,0x00, 0xea,0xa2,0xd0,0xff,0x02,
        ];
        assert_eq!(decode_jbig(all1, 8, 4, 2).unwrap(), vec![0xff; 4], "all1");

        let pat55_h1: &[u8] = &[
            0x00,0x00,0x01,0x00, 0x00,0x00,0x00,0x08, 0x00,0x00,0x00,0x01, 0x00,0x00,0x00,0x01,
            0x00,0x00,0x03,0x00, 0x38,0xff,0x02,
        ];
        assert_eq!(decode_jbig(pat55_h1, 8, 1, 2).unwrap(), vec![0x55], "0x55_h1");

        let pat55_notp: &[u8] = &[
            0x00,0x00,0x01,0x00, 0x00,0x00,0x00,0x08, 0x00,0x00,0x00,0x04, 0x00,0x00,0x00,0x04,
            0x00,0x00,0x03,0x00, 0x3c,0xff,0x00,0x40,0xff,0x02,
        ];
        assert_eq!(decode_jbig(pat55_notp, 8, 4, 2).unwrap(), vec![0x55; 4], "0x55_notp");

        let pat55_tp: &[u8] = &[
            0x00,0x00,0x01,0x00, 0x00,0x00,0x00,0x08, 0x00,0x00,0x00,0x04, 0x00,0x00,0x00,0x04,
            0x00,0x00,0x03,0x08, 0xd1,0x40,0xff,0x02,
        ];
        assert_eq!(decode_jbig(pat55_tp, 8, 4, 2).unwrap(), vec![0x55; 4], "0x55_tp");

        let mut img256 = [0u8; 32];
        for (i, b) in img256.iter_mut().enumerate() {
            *b = ((i * 73 + 19) ^ (i * 11)) as u8;
        }
        #[rustfmt::skip]
        let bie256: &[u8] = &[
            0x00,0x00,0x01,0x00, 0x00,0x00,0x01,0x00, 0x00,0x00,0x00,0x01, 0x00,0x00,0x00,0x01,
            0x00,0x00,0x03,0x00,
            0x8a,0xa7,0x2a,0x9c,0x74,0x1d,0xa0,0x03,0xca,0x64,0xdb,0xc7,0x09,0xed,0x34,0x46,
            0x44,0x9e,0xeb,0x85,0x50,0x32,0x56,0x34,0x0f,0xd1,0xef,0x56,0x42,0x55,0x9d,0x68,
            0x40,0xff,0x02,
        ];
        assert_eq!(decode_jbig(bie256, 256, 1, 2).unwrap(), img256, "dec256");
    }

    #[test]
    fn decodes_system_libjbig_lrl2_tpbon_vector() {
        let mut expected = vec![0u8; 64];
        for y in 0..8usize {
            for x in 0..8usize {
                expected[y * 8 + x] = if !(2..6).contains(&y) {
                    0x55
                } else {
                    ((x * 29 + y * 17) ^ 0xa3) as u8
                };
            }
        }
        let h1_notp: &[u8] = &[
            0x00,0x00,0x01,0x00,0x00,0x00,0x00,0x40,0x00,0x00,0x00,0x01,0x00,0x00,0x00,0x01,
            0x00,0x00,0x02,0x40,0xaa,0xce,0x61,0x54,0x54,0x31,0xb1,0xbb,0xf4,0xff,0x02,
        ];
        assert_eq!(decode_jbig(h1_notp, 64, 1, 2).unwrap(), &[0x81,0x9c,0xff,0xda,0x35,0x10,0x73,0x4e], "h1_notp");
        let h2_notp: &[u8] = &[
            0x00,0x00,0x01,0x00,0x00,0x00,0x00,0x40,0x00,0x00,0x00,0x02,0x00,0x00,0x00,0x02,
            0x00,0x00,0x02,0x40,0x3a,0xf2,0xbf,0xc2,0x56,0xa0,0xe9,0x20,0xdd,0xbc,0xff,0x02,
        ];
        let exp_h2 = [0x55,0x55,0x55,0x55,0x55,0x55,0x55,0x55,0x81,0x9c,0xff,0xda,0x35,0x10,0x73,0x4e];
        let h2_rand: &[u8] = &[
            0x00,0x00,0x01,0x00,0x00,0x00,0x00,0x40,0x00,0x00,0x00,0x02,0x00,0x00,0x00,0x02,
            0x00,0x00,0x02,0x40,0x8c,0x84,0xef,0x8c,0x69,0xf2,0xe8,0xa8,0xd1,0xfa,0xc4,0x86,
            0x80,0x59,0xb3,0xc6,0x51,0x80,0xff,0x02,
        ];
        let mut exp_rand = [0u8; 16];
        for (i, b) in exp_rand.iter_mut().enumerate() { *b = ((i * 73 + 19) ^ (i * 31)) as u8; }
        assert_eq!(decode_jbig(h2_rand, 64, 2, 2).unwrap(), &exp_rand, "h2_rand");
        assert_eq!(decode_jbig(h2_notp, 64, 2, 2).unwrap(), &exp_h2, "h2_notp");

        #[rustfmt::skip]
        let bie_lrl2: &[u8] = &[
            0x00,0x00,0x01,0x00,0x00,0x00,0x00,0x40,0x00,0x00,0x00,0x08,0x00,0x00,0x00,0x08,
            0x00,0x00,0x02,0x48,0xd0,0xd8,0x0a,0xf5,0x84,0xad,0x41,0xd2,0x41,0xbb,0x77,0xfc,
            0x4f,0x22,0x18,0xc7,0x3b,0x68,0x81,0xcf,0x82,0xda,0xfc,0xae,0xbf,0x39,0x6c,0x0d,
            0x9e,0xb5,0x2a,0xac,0xcb,0x2e,0x11,0x45,0xc3,0x9b,0xe6,0xf9,0x2e,0x10,0xbf,0x3c,
            0xff,0x02,
        ];
        assert_eq!(decode_jbig(bie_lrl2, 64, 8, 2).unwrap(), expected);
    }

    #[test]
    fn decodes_system_libjbig_vector_and_rejects_corrupt() {
        // Exact BIE vector emitted by system libjbig (`jb2.c`, 128x64, L0=16, TPBON).
        #[rustfmt::skip]
        let bie: &[u8] = &[
            0x00,0x00,0x01,0x00,0x00,0x00,0x00,0x80,0x00,0x00,0x00,0x40,0x00,0x00,0x00,0x10,
            0x08,0x00,0x03,0x08,0xd0,0x24,0xd5,0x00,0x99,0x5b,0x46,0xb3,0x60,0xd5,0xb2,0x2e,
            0x1a,0x1c,0x0d,0xe4,0x12,0x35,0x76,0x73,0xbe,0x5d,0x6f,0x5f,0x28,0x51,0xc0,0x80,
            0x19,0x5c,0x08,0x4a,0xbe,0xcb,0x09,0xa4,0x4f,0xa5,0xee,0x9e,0x23,0x22,0x39,0x91,
            0x94,0x28,0x82,0x9b,0x03,0xa0,0xa9,0x77,0xf2,0xcb,0x25,0xf9,0x40,0xcd,0x14,0x47,
            0xa6,0x7e,0x6a,0xdf,0xda,0x91,0x7d,0xe7,0x2c,0xd5,0x46,0x0e,0x48,0x9f,0xa3,0xb8,
            0x33,0x7d,0x47,0xcf,0xb3,0x05,0x93,0x07,0x34,0x27,0xfd,0x60,0x52,0x7c,0xd7,0xc4,
            0x00,0x4f,0xd1,0x14,0x28,0x66,0x46,0xfd,0xcd,0xe2,0x0c,0x0f,0x69,0xd6,0x32,0xc6,
            0xa5,0x2e,0x23,0xad,0x9e,0xfe,0x00,0x3b,0x1e,0x87,0xc3,0x02,0xb4,0xa1,0x7c,0x40,
            0xff,0x02,0x64,0x86,0x0e,0xbf,0x9d,0xec,0x03,0x42,0x9c,0xb4,0xe8,0x75,0x36,0x11,
            0x89,0xb9,0x02,0x3e,0x78,0xef,0xcc,0x58,0x54,0x0a,0x05,0x5a,0xae,0x95,0xbc,0x50,
            0x80,0x56,0xeb,0x52,0x27,0x6e,0x85,0xcf,0xe8,0xcb,0x51,0xe7,0x4f,0x1e,0x05,0xde,
            0xf0,0x5d,0xb5,0x12,0x2f,0x80,0x1b,0x14,0xa6,0xd5,0x3d,0x30,0x27,0x59,0x9d,0x89,
            0xf3,0x1f,0x0c,0xf9,0x77,0xf6,0xa0,0xa3,0x31,0x04,0xbb,0xb1,0x38,0x0a,0xe0,0xd1,
            0xa6,0x97,0xc1,0x57,0xcc,0xd5,0xa7,0xca,0x3d,0x3f,0x73,0x23,0xe2,0x32,0x74,0xa9,
            0x5e,0x3e,0x4b,0x03,0x65,0xa1,0x3e,0xa1,0xdb,0xdf,0x22,0xbb,0xc9,0x0a,0xa6,0x11,
            0x9f,0xd1,0x47,0xc8,0xff,0x02,0x6e,0x4a,0x3f,0x54,0x31,0x44,0xa3,0x83,0xf5,0x49,
            0x88,0x3f,0x31,0x0d,0xbd,0x18,0x15,0x30,0xb9,0x2f,0xad,0x51,0x5b,0xea,0x07,0xaf,
            0x26,0xc1,0xb3,0x1d,0xf3,0x6b,0x51,0x3d,0x7f,0x1d,0xa8,0x18,0x20,0x42,0x70,0x22,
            0x1f,0xbc,0x8d,0xe5,0xf7,0x5e,0xfa,0xf8,0x0b,0xfd,0xe6,0xd2,0xdb,0x5e,0x59,0xcc,
            0xeb,0x4b,0x21,0x66,0x83,0x22,0x8c,0x2e,0xab,0xa4,0x9a,0x02,0x0d,0xbf,0x58,0x20,
            0x5a,0xd3,0x8e,0x55,0x4e,0xdf,0xe5,0x55,0x33,0x8b,0x41,0xf5,0xd5,0xc0,0x94,0x91,
            0x04,0x62,0x82,0x2c,0xab,0x9e,0x3b,0xdc,0x4d,0x49,0xec,0x60,0x5a,0x98,0xca,0xed,
            0x0b,0x6d,0xfb,0x54,0x2c,0xe9,0xa0,0xff,0x02,0xa7,0x0e,0x40,0x13,0x35,0xf4,0xe3,
            0x8b,0x83,0x0f,0x29,0xde,0x79,0x1c,0x1c,0x32,0xf8,0x39,0x3f,0x97,0xa9,0xa2,0xbe,
            0x6a,0x3c,0x59,0xfb,0x66,0x46,0x62,0x19,0x24,0x46,0xae,0x78,0x70,0x7b,0xd8,0xe1,
            0x9f,0xb2,0x37,0x44,0xba,0xae,0xa6,0x6e,0xa6,0x8d,0x35,0xcd,0x04,0xcc,0x57,0x15,
            0x81,0xd9,0xe3,0xd9,0x2e,0x21,0x47,0x28,0x49,0x08,0x66,0x2c,0x0b,0xcf,0x8b,0xf9,
            0xc2,0xa8,0xd9,0x7c,0xa5,0xa8,0x77,0xaf,0xa3,0xf2,0x7f,0x72,0x60,0x42,0x50,0xdc,
            0xd4,0xae,0x81,0xe9,0xaa,0xa6,0xc3,0x6a,0x92,0xe1,0x18,0xad,0x77,0xc2,0x5e,0x5c,
            0xc7,0xff,0x02,
        ];
        let mut expected = vec![0u8; 64 * 16];
        for y in 0..64 {
            for x in 0..16 {
                expected[y * 16 + x] = if (y & 4) != 0 {
                    ((x + y) * 37) as u8
                } else {
                    0x55
                };
            }
        }
        let got = decode_jbig(bie, 128, 64, 2).unwrap();
        assert_eq!(got, expected);
        assert!(decode_jbig(&[0u8; 10], 16, 16, 1).is_err());
    }

    #[test]
    fn rejects_oversized_bie_and_growing_newlen() {
        let giant_hdr: &[u8] = &[
            0x00, 0x00, 0x01, 0x00,
            0x00, 0x10, 0x00, 0x00, // XD = 1048576
            0x00, 0x10, 0x00, 0x00, // YD = 1048576 (~128 GiB)
            0x00, 0x10, 0x00, 0x00, // L0
            0x00, 0x00, 0x03, 0x00,
            0x50, 0xff, 0x02,
        ];
        assert!(decode_jbig(giant_hdr, 16, 16, 2).is_err());

        let bad_newlen: &[u8] = &[
            0x00, 0x00, 0x01, 0x00,
            0x00, 0x00, 0x00, 0x08,
            0x00, 0x00, 0x00, 0x04, // YD = 4
            0x00, 0x00, 0x00, 0x04,
            0x00, 0x00, 0x03, 0x00,
            0x50, 0xff, 0x05, 0x00, 0x00, 0x00, 0x10, // NEWLEN = 16 > 4
            0xff, 0x02,
        ];
        assert!(decode_jbig(bad_newlen, 8, 16, 2).is_err());
    }
}
