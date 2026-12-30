//! Streaming PNG writer on the zlib that Cairo already loads.
//! Cairo's own writer is locked to slow settings: a noisy 4K image took seconds to copy.

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};

use crate::lang::tr;

/// How to weigh time against size.
#[derive(Clone, Copy, PartialEq)]
pub enum Effort {
    /// Within about a tenth of Cairo's file size at a quarter of its time.
    Normal,
    /// Somebody waits for the window to close.
    Hasty,
}

/// What there is to encode, as Cairo keeps it.
#[derive(Clone, Copy)]
pub struct Pixels<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub stride: usize,
}

const Z_FINISH: c_int = 4;
const Z_STREAM_END: c_int = 1;

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *mut c_void,
    zfree: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

#[link(name = "z")]
unsafe extern "C" {
    fn zlibVersion() -> *const c_char;
    fn deflateInit_(s: *mut ZStream, level: c_int, version: *const c_char, size: c_int) -> c_int;
    fn deflate(s: *mut ZStream, flush: c_int) -> c_int;
    fn deflateEnd(s: *mut ZStream) -> c_int;
    fn crc32(crc: c_ulong, buf: *const u8, len: c_uint) -> c_ulong;
}

/// Compresses rows as they arrive and emits one IDAT chunk per full buffer.
struct Idat<'a> {
    z: Box<ZStream>,
    buf: Vec<u8>,
    out: &'a mut Vec<u8>,
}

impl<'a> Idat<'a> {
    fn new(out: &'a mut Vec<u8>, level: c_int) -> Result<Self, String> {
        // SAFETY: all-zero is zlib's documented "use defaults" state. The stream is boxed
        // because zlib keeps a pointer back to it.
        let mut z: Box<ZStream> = Box::new(unsafe { std::mem::zeroed() });
        let size = std::mem::size_of::<ZStream>() as c_int;
        if unsafe { deflateInit_(&mut *z, level, zlibVersion(), size) } != 0 {
            return Err(tr("Cannot start the PNG encoder", "PNG 编码器初始化失败").into());
        }
        Ok(Self { z, buf: vec![0; 128 * 1024], out })
    }

    fn write(&mut self, data: &[u8], flush: c_int) -> Result<(), String> {
        self.z.next_in = data.as_ptr();
        self.z.avail_in = data.len() as c_uint;
        loop {
            let used = self.z.total_out as usize % self.buf.len();
            // SAFETY: `used` is below the buffer length and zlib honours avail_out.
            self.z.next_out = unsafe { self.buf.as_mut_ptr().add(used) };
            self.z.avail_out = (self.buf.len() - used) as c_uint;
            let status = unsafe { deflate(&mut *self.z, flush) };
            // Z_BUF_ERROR (-5) only means that nothing was left to do.
            if status < 0 && status != -5 {
                return Err(tr("Cannot encode the PNG", "PNG 编码失败").into());
            }
            let full = self.z.avail_out == 0;
            let filled = self.buf.len() - self.z.avail_out as usize;
            let done = status == Z_STREAM_END;
            if full || (done && filled > 0) {
                chunk(self.out, b"IDAT", &self.buf[..filled]);
            }
            if done || (flush != Z_FINISH && self.z.avail_in == 0 && !full) {
                return Ok(());
            }
        }
    }
}

impl Drop for Idat<'_> {
    fn drop(&mut self) {
        unsafe { deflateEnd(&mut *self.z) };
    }
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = unsafe { crc32(0, out[start..].as_ptr(), (out.len() - start) as c_uint) };
    out.extend_from_slice(&(crc as u32).to_be_bytes());
}

fn load_row(src: &[u8], dst: &mut [u8], alpha: bool) {
    if !alpha {
        for (d, s) in dst.chunks_exact_mut(3).zip(src.chunks_exact(4)) {
            d.copy_from_slice(&[s[2], s[1], s[0]]);
        }
        return;
    }
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let a = s[3] as u32;
        // Cairo stores premultiplied colour, PNG wants it straight.
        let f = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
        d.copy_from_slice(&[f(s[2]), f(s[1]), f(s[0]), s[3]]);
    }
}

/// Whichever of left, up and upper-left is closest to `left + up - upper-left`.
fn predict(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (a as i16, b as i16, c as i16);
    let (pa, pb, pc) = ((ib - ic).abs(), (ia - ic).abs(), (ia + ib - 2 * ic).abs());
    if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
}

fn cost(row: &[u8]) -> u32 {
    row.iter().map(|&b| (b as i8).unsigned_abs() as u32).sum()
}

pub fn encode(pixels: Pixels, effort: Effort) -> Result<Vec<u8>, String> {
    let Pixels { data, width: w, height: h, stride } = pixels;
    let rows = || data.chunks_exact(stride).take(h).map(|r| &r[..w * 4]);
    let alpha = rows().any(|r| r.chunks_exact(4).any(|p| p[3] != 255));
    let bpp = if alpha { 4 } else { 3 };

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut head = [0u8; 13];
    head[..4].copy_from_slice(&(w as u32).to_be_bytes());
    head[4..8].copy_from_slice(&(h as u32).to_be_bytes());
    head[8] = 8;
    head[9] = if alpha { 6 } else { 2 };
    chunk(&mut out, b"IHDR", &head);

    let mut cur = vec![0u8; w * bpp];
    let mut prev = vec![0u8; w * bpp];
    // Filtered rows start with their filter type: 0 = None, 1 = Sub, 2 = Up, 4 = Paeth.
    let mut none = vec![0u8; w * bpp + 1];
    let mut sub = vec![1u8; w * bpp + 1];
    let mut up = vec![2u8; w * bpp + 1];
    let mut paeth = vec![4u8; w * bpp + 1];
    let mut idat = Idat::new(&mut out, if effort == Effort::Hasty { 1 } else { 4 })?;
    for row in rows() {
        load_row(row, &mut cur, alpha);
        sub[1..=bpp].copy_from_slice(&cur[..bpp]);
        for (d, (&a, &b)) in sub[bpp + 1..].iter_mut().zip(cur[bpp..].iter().zip(&cur)) {
            *d = a.wrapping_sub(b);
        }
        if effort == Effort::Hasty {
            // The fastest, and about as small as the others at this level.
            idat.write(&sub, 0)?;
            continue;
        }
        for (d, (&a, &b)) in up[1..].iter_mut().zip(cur.iter().zip(&prev)) {
            *d = a.wrapping_sub(b);
        }
        none[1..].copy_from_slice(&cur);
        paeth[1..=bpp].copy_from_slice(&up[1..=bpp]);
        let near = cur[bpp..].iter().zip(&cur).zip(prev[bpp..].iter().zip(&prev));
        for (d, ((&x, &a), (&b, &c))) in paeth[bpp + 1..].iter_mut().zip(near) {
            *d = x.wrapping_sub(predict(a, b, c));
        }
        let best = [&up, &sub, &paeth, &none].into_iter().min_by_key(|r| cost(&r[1..])).unwrap();
        idat.write(best, 0)?;
        std::mem::swap(&mut cur, &mut prev);
    }
    idat.write(&[], Z_FINISH)?;
    drop(idat);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi::Surface;

    #[test]
    fn decodes_to_the_same_pixels_across_many_chunks() {
        for alpha in [false, true] {
            let mut src = Surface::new(431, 517).unwrap();
            let mut z = 1u32;
            for p in src.data_mut().chunks_exact_mut(4) {
                z ^= z << 13;
                z ^= z >> 17;
                z ^= z << 5;
                let a = if alpha { (z >> 24) as u8 } else { 255 };
                // Premultiplied channels never exceed alpha.
                let c = |v: u32| (v as u8).min(a);
                p.copy_from_slice(&[c(z), c(z >> 8), c(z >> 16), a]);
            }
            src.mark_dirty();
            for effort in [Effort::Normal, Effort::Hasty] {
                let png = encode(src.pixels(), effort).unwrap();
                assert!(png.windows(4).filter(|w| w == b"IDAT").count() > 1);
                assert!(Surface::from_png_bytes(&png).unwrap().data() == src.data());
            }
        }
    }

    #[test]
    fn flat_images_stay_small() {
        let src = Surface::new(2000, 1500).unwrap();
        assert!(encode(src.pixels(), Effort::Normal).unwrap().len() < 80_000);
    }
}
