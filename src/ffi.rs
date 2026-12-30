use std::convert::Infallible;
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_uint, c_ulong, c_void};
use std::ptr::{null, null_mut};

use crate::theme::Rgba;
use crate::lang::tr;
use crate::png;

// ---------- Cairo & Pango FFI ----------

pub const CAIRO_FORMAT_ARGB32: c_int = 0;
pub const CAIRO_LINE_CAP_ROUND: c_int = 1;
pub const CAIRO_LINE_JOIN_ROUND: c_int = 1;
pub const CAIRO_FILL_RULE_EVEN_ODD: c_int = 1;
pub const CAIRO_FILTER_BILINEAR: c_int = 4;
pub const CAIRO_FILTER_NEAREST: c_int = 3;
pub const CAIRO_STATUS_SUCCESS: c_int = 0;
pub const CAIRO_STATUS_READ_ERROR: c_int = 10;
pub const CAIRO_OPERATOR_SOURCE: c_int = 1;
const PANGO_WRAP_WORD_CHAR: c_int = 2;

type CairoReadFunc = unsafe extern "C" fn(*mut c_void, *mut u8, c_uint) -> c_int;

#[link(name = "cairo")]
unsafe extern "C" {
    fn cairo_image_surface_create(format: c_int, width: c_int, height: c_int) -> *mut c_void;
    fn cairo_image_surface_create_for_data(
        data: *mut u8,
        format: c_int,
        width: c_int,
        height: c_int,
        stride: c_int,
    ) -> *mut c_void;
    fn cairo_image_surface_create_from_png_stream(read_func: CairoReadFunc, closure: *mut c_void) -> *mut c_void;
    fn cairo_surface_status(surface: *mut c_void) -> c_int;
    fn cairo_surface_flush(surface: *mut c_void);
    fn cairo_surface_mark_dirty(surface: *mut c_void);
    fn cairo_surface_destroy(surface: *mut c_void);
    fn cairo_image_surface_get_data(surface: *mut c_void) -> *mut u8;
    fn cairo_image_surface_get_format(surface: *mut c_void) -> c_int;
    fn cairo_image_surface_get_width(surface: *mut c_void) -> c_int;
    fn cairo_image_surface_get_height(surface: *mut c_void) -> c_int;
    fn cairo_image_surface_get_stride(surface: *mut c_void) -> c_int;

    fn cairo_create(target: *mut c_void) -> *mut c_void;
    fn cairo_destroy(cr: *mut c_void);
    fn cairo_save(cr: *mut c_void);
    fn cairo_restore(cr: *mut c_void);
    fn cairo_set_source_rgba(cr: *mut c_void, r: c_double, g: c_double, b: c_double, a: c_double);
    fn cairo_set_source_surface(cr: *mut c_void, surface: *mut c_void, x: c_double, y: c_double);
    fn cairo_get_source(cr: *mut c_void) -> *mut c_void;
    fn cairo_pattern_set_filter(pattern: *mut c_void, filter: c_int);
    fn cairo_paint(cr: *mut c_void);
    fn cairo_translate(cr: *mut c_void, tx: c_double, ty: c_double);
    fn cairo_scale(cr: *mut c_void, sx: c_double, sy: c_double);
    fn cairo_transform(cr: *mut c_void, matrix: *const [c_double; 6]);
    fn cairo_set_operator(cr: *mut c_void, op: c_int);
    fn cairo_new_path(cr: *mut c_void);
    fn cairo_move_to(cr: *mut c_void, x: c_double, y: c_double);
    fn cairo_line_to(cr: *mut c_void, x: c_double, y: c_double);
    fn cairo_curve_to(
        cr: *mut c_void,
        x1: c_double,
        y1: c_double,
        x2: c_double,
        y2: c_double,
        x3: c_double,
        y3: c_double,
    );
    fn cairo_arc(cr: *mut c_void, xc: c_double, yc: c_double, radius: c_double, a1: c_double, a2: c_double);
    fn cairo_rectangle(cr: *mut c_void, x: c_double, y: c_double, w: c_double, h: c_double);
    fn cairo_close_path(cr: *mut c_void);
    fn cairo_set_line_width(cr: *mut c_void, width: c_double);
    fn cairo_set_line_cap(cr: *mut c_void, cap: c_int);
    fn cairo_set_line_join(cr: *mut c_void, join: c_int);
    fn cairo_set_fill_rule(cr: *mut c_void, rule: c_int);
    fn cairo_stroke(cr: *mut c_void);
    fn cairo_fill(cr: *mut c_void);
    fn cairo_fill_preserve(cr: *mut c_void);
    fn cairo_clip(cr: *mut c_void);
    fn cairo_user_to_device(cr: *mut c_void, x: *mut c_double, y: *mut c_double);
    fn cairo_device_to_user(cr: *mut c_void, x: *mut c_double, y: *mut c_double);
}

#[link(name = "pangocairo-1.0")]
unsafe extern "C" {
    fn pango_cairo_create_layout(cr: *mut c_void) -> *mut c_void;
    fn pango_cairo_show_layout(cr: *mut c_void, layout: *mut c_void);
}

#[link(name = "pango-1.0")]
unsafe extern "C" {
    fn pango_font_description_from_string(str: *const c_char) -> *mut c_void;
    fn pango_font_description_set_absolute_size(desc: *mut c_void, size: c_double);
    fn pango_font_description_free(desc: *mut c_void);
    fn pango_layout_set_font_description(layout: *mut c_void, desc: *const c_void);
    fn pango_layout_set_text(layout: *mut c_void, text: *const c_char, length: c_int);
    fn pango_layout_set_width(layout: *mut c_void, width: c_int);
    fn pango_layout_set_wrap(layout: *mut c_void, wrap: c_int);
    fn pango_layout_set_alignment(layout: *mut c_void, alignment: c_int);
    fn pango_layout_get_pixel_size(layout: *mut c_void, width: *mut c_int, height: *mut c_int);
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_free(mem: *mut c_void);
    fn g_slist_free(list: *mut c_void);
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_unref(obj: *mut c_void);
    fn g_signal_connect_data(
        obj: *mut c_void,
        signal: *const c_char,
        handler: *const c_void,
        data: *mut c_void,
        destroy: *const c_void,
        flags: c_int,
    ) -> c_ulong;
}

/// Why there is no picture.
#[derive(Debug, PartialEq)]
pub enum Reason {
    /// There was nothing at all.
    Empty,
    /// It is something else, or damaged.
    NotPicture,
    /// This.
    Said(String),
}

#[derive(Debug, PartialEq)]
pub struct Failure {
    /// The whole story, for a terminal.
    pub text: String,
    pub reason: Reason,
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self { text, reason: Reason::NotPicture }
    }
}

impl From<&str> for Failure {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl Failure {
    pub fn said(text: String) -> Self {
        Self { reason: Reason::Said(text.clone()), text }
    }
}

/// Refuses pictures that Cairo or the memory can't hold.
pub fn check_size(w: u32, h: u32) -> Result<(), Failure> {
    let pixels = w as u64 * h as u64;
    if w > 32767 || h > 32767 || pixels * 4 > i32::MAX as u64 {
        return Err(Failure::said(tr!("The picture is too large: {w}×{h}", "图片太大：{w}×{h}")));
    }
    // The picture, its annotated copy, and what decoding takes. Small ones aren't worth asking.
    let need = pixels * 12;
    if need > 256 << 20 && available_memory().is_some_and(|free| need > free) {
        return Err(Failure::said(tr!("Not enough memory for a picture of {w}×{h}", "内存不够，无法打开 {w}×{h} 的图片")));
    }
    Ok(())
}

pub fn available_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = info.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    Some(line.trim().strip_suffix(" kB")?.parse::<u64>().ok()? * 1024)
}

/// The orientation in EXIF data, which is a small TIFF file.
fn exif_orientation(tiff: &[u8]) -> Option<u32> {
    tiff_number(tiff, 0x112)
}

/// The size the common formats state. It spares starting a decoder that can't be stopped again.
fn stated_size(b: &[u8]) -> Option<(u32, u32)> {
    let le = |at: usize, len: usize| Some(b.get(at..at + len)?.iter().rev().fold(0, |n, &b| n << 8 | b as u32));
    let be = |at: usize| Some((*b.get(at)? as u32) << 8 | *b.get(at + 1)? as u32);
    if b.starts_with(b"\xff\xd8") {
        let mut at = 2;
        // Between markers there is nothing else in the head of an intact file.
        while *b.get(at)? == 0xff {
            match *b.get(at + 1)? {
                0xff => at += 1,
                // The frame header, whose numbers leave out tables.
                0xc0..=0xcf if !matches!(b[at + 1], 0xc4 | 0xc8 | 0xcc) => return Some((be(at + 7)?, be(at + 5)?)),
                0x01 | 0xd0..=0xd7 => at += 2,
                _ => at += 2 + be(at + 2)? as usize,
            }
        }
        return None;
    }
    if b.starts_with(b"GIF8") {
        return Some((le(6, 2)?, le(8, 2)?));
    }
    if b.starts_with(b"BM") {
        // Rows from the top down are stated as a negative height.
        return Some(if le(14, 4)? == 12 { (le(18, 2)?, le(20, 2)?) } else { (le(18, 4)?, (le(22, 4)? as i32).unsigned_abs()) });
    }
    if b.starts_with(b"RIFF") && b.get(8..12)? == b"WEBP" {
        return match b.get(12..16)? {
            b"VP8X" => Some((le(24, 3)? + 1, le(27, 3)? + 1)),
            b"VP8L" => Some(((le(21, 4)? & 0x3fff) + 1, (le(21, 4)? >> 14 & 0x3fff) + 1)),
            _ => Some((le(26, 2)? & 0x3fff, le(28, 2)? & 0x3fff)),
        };
    }
    if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        return Some((tiff_number(b, 0x100)?, tiff_number(b, 0x101)?));
    }
    None
}

fn tiff_number(tiff: &[u8], tag: usize) -> Option<u32> {
    let little = tiff.starts_with(b"II");
    let num = |at: usize, len: usize| {
        let bytes = tiff.get(at..at.checked_add(len)?)?.iter();
        let add = |n, &b| n << 8 | b as usize;
        Some(if little { bytes.rev().fold(0, add) } else { bytes.fold(0, add) })
    };
    let dir = num(4, 4)?;
    (0..num(dir, 2)?)
        .map(|i| dir + 2 + i * 12)
        .find(|&entry| num(entry, 2) == Some(tag))
        // Type 4 is a long number, 3 a short one.
        .and_then(|entry| num(entry + 8, if num(entry + 2, 2)? == 4 { 4 } else { 2 }))
        .map(|n| n as u32)
}

/// Owned Cairo ARGB32 image surface (premultiplied BGRA on little-endian x86_64).
pub struct Surface {
    raw: *mut c_void,
}

// SAFETY: a surface has one owner and Cairo ties none to a thread.
unsafe impl Send for Surface {}

impl Surface {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let raw = unsafe { cairo_image_surface_create(CAIRO_FORMAT_ARGB32, width.max(1) as c_int, height.max(1) as c_int) };
        if raw.is_null() || unsafe { cairo_surface_status(raw) } != CAIRO_STATUS_SUCCESS {
            if !raw.is_null() {
                unsafe { cairo_surface_destroy(raw) };
            }
            return Err(tr("Cannot create the Cairo canvas", "创建 Cairo 画布失败").into());
        }
        Ok(Self { raw })
    }

    /// Borrow an external memory buffer (e.g. Wayland SHM) as a Cairo ARGB32 surface.
    /// Safety: `data` must remain valid for at least `stride * height` bytes while the Surface lives.
    pub unsafe fn for_data(data: *mut u8, width: u32, height: u32, stride: u32) -> Option<Self> {
        let raw = unsafe {
            cairo_image_surface_create_for_data(
                data,
                CAIRO_FORMAT_ARGB32,
                width as c_int,
                height as c_int,
                stride as c_int,
            )
        };
        if raw.is_null() || unsafe { cairo_surface_status(raw) } != CAIRO_STATUS_SUCCESS {
            if !raw.is_null() {
                unsafe { cairo_surface_destroy(raw) };
            }
            return None;
        }
        Some(Self { raw })
    }

    pub fn from_png_bytes(bytes: &[u8]) -> Result<Self, Failure> {
        struct SliceReader<'a> {
            data: &'a [u8],
            pos: usize,
        }
        unsafe extern "C" fn read_cb(closure: *mut c_void, out: *mut u8, len: c_uint) -> c_int {
            let r = unsafe { &mut *(closure as *mut SliceReader<'_>) };
            let n = len as usize;
            if r.pos + n > r.data.len() {
                return CAIRO_STATUS_READ_ERROR;
            }
            unsafe { std::ptr::copy_nonoverlapping(r.data.as_ptr().add(r.pos), out, n) };
            r.pos += n;
            CAIRO_STATUS_SUCCESS
        }
        let number = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        if let (Some(w), Some(h)) = (number(16), number(20)) {
            check_size(w, h)?;
        }
        let mut orientation = 1;
        let mut at = 8;
        while let Some(len) = number(at) {
            let end = at + 8 + len as usize;
            if bytes[at + 4..].starts_with(b"eXIf") {
                orientation = bytes.get(at + 8..end).and_then(exif_orientation).unwrap_or(1);
                break;
            }
            at = end + 4;
        }
        let mut reader = SliceReader { data: bytes, pos: 0 };
        let raw = unsafe { cairo_image_surface_create_from_png_stream(read_cb, (&mut reader as *mut SliceReader<'_>).cast()) };
        if raw.is_null() || unsafe { cairo_surface_status(raw) } != CAIRO_STATUS_SUCCESS {
            if !raw.is_null() {
                unsafe { cairo_surface_destroy(raw) };
            }
            return Err(tr("Cannot decode the PNG", "PNG 解码失败").into());
        }
        // Own the decoded surface before any fallible conversion.
        let decoded = Self { raw };
        if unsafe { cairo_image_surface_get_format(raw) } == CAIRO_FORMAT_ARGB32 {
            return Ok(decoded.oriented(orientation)?);
        }
        let dst = Self::new(decoded.width(), decoded.height())?;
        dst.context().blit_surface(&decoded, 0.0, 0.0, 1.0, false);
        drop(decoded);
        Ok(dst.oriented(orientation)?)
    }

    /// Turned and mirrored the way an EXIF orientation says.
    fn oriented(self, orientation: u32) -> Result<Self, String> {
        let (w, h) = (self.width() as f64, self.height() as f64);
        // Where the pixels go: x' = m[0]x + m[2]y + m[4], y' = m[1]x + m[3]y + m[5].
        let m = match orientation {
            2 => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
            3 => [-1.0, 0.0, 0.0, -1.0, w, h],
            4 => [1.0, 0.0, 0.0, -1.0, 0.0, h],
            5 => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
            6 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
            7 => [0.0, -1.0, -1.0, 0.0, h, w],
            8 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
            _ => return Ok(self),
        };
        let (dw, dh) = if orientation > 4 { (h, w) } else { (w, h) };
        let dst = Self::new(dw as u32, dh as u32)?;
        let cr = dst.context();
        unsafe {
            cairo_transform(cr.raw, &m);
            cairo_set_operator(cr.raw, CAIRO_OPERATOR_SOURCE);
        }
        cr.blit_surface(&self, 0.0, 0.0, 1.0, true);
        drop(cr);
        Ok(dst)
    }

    pub fn to_png_bytes(&self) -> Result<Vec<u8>, String> {
        png::encode(self.pixels(), png::Effort::Normal)
    }

    pub fn pixels(&self) -> png::Pixels<'_> {
        png::Pixels { data: self.data(), width: self.width() as usize, height: self.height() as usize, stride: self.stride() }
    }

    pub fn width(&self) -> u32 {
        unsafe { cairo_image_surface_get_width(self.raw).max(0) as u32 }
    }

    pub fn height(&self) -> u32 {
        unsafe { cairo_image_surface_get_height(self.raw).max(0) as u32 }
    }

    pub fn stride(&self) -> usize {
        unsafe { cairo_image_surface_get_stride(self.raw).max(0) as usize }
    }

    pub fn flush(&self) {
        unsafe { cairo_surface_flush(self.raw) };
    }

    pub fn mark_dirty(&self) {
        unsafe { cairo_surface_mark_dirty(self.raw) };
    }

    pub fn data(&self) -> &[u8] {
        self.flush();
        let ptr = unsafe { cairo_image_surface_get_data(self.raw) };
        let len = self.stride() * self.height() as usize;
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        self.flush();
        let ptr = unsafe { cairo_image_surface_get_data(self.raw) };
        let len = self.stride() * self.height() as usize;
        unsafe { std::slice::from_raw_parts_mut(ptr, len) }
    }

    pub fn raw(&self) -> *mut c_void {
        self.raw
    }

    pub fn context(&self) -> Context {
        Context {
            raw: unsafe { cairo_create(self.raw) },
        }
    }

    pub fn clone_surface(&self) -> Self {
        let copy = Self::new(self.width(), self.height()).expect("clone surface");
        let cr = copy.context();
        cr.blit_surface(self, 0.0, 0.0, 1.0, false);
        copy
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe { cairo_surface_destroy(self.raw) };
    }
}

pub struct Context {
    raw: *mut c_void,
}

impl Context {
    pub fn save(&self) {
        unsafe { cairo_save(self.raw) };
    }
    pub fn restore(&self) {
        unsafe { cairo_restore(self.raw) };
    }
    pub fn set_color(&self, c: Rgba) {
        unsafe {
            cairo_set_source_rgba(
                self.raw,
                c.0 as f64 / 255.0,
                c.1 as f64 / 255.0,
                c.2 as f64 / 255.0,
                c.3 as f64 / 255.0,
            );
        }
    }
    pub fn paint(&self) {
        unsafe { cairo_paint(self.raw) };
    }
    pub fn translate(&self, x: f64, y: f64) {
        unsafe { cairo_translate(self.raw, x, y) };
    }
    pub fn scale(&self, sx: f64, sy: f64) {
        unsafe { cairo_scale(self.raw, sx, sy) };
    }
    pub fn new_path(&self) {
        unsafe { cairo_new_path(self.raw) };
    }
    pub fn move_to(&self, x: f64, y: f64) {
        unsafe { cairo_move_to(self.raw, x, y) };
    }
    pub fn line_to(&self, x: f64, y: f64) {
        unsafe { cairo_line_to(self.raw, x, y) };
    }
    pub fn curve_to(&self, x1: f64, y1: f64, x2: f64, y2: f64, x3: f64, y3: f64) {
        unsafe { cairo_curve_to(self.raw, x1, y1, x2, y2, x3, y3) };
    }
    pub fn arc(&self, xc: f64, yc: f64, r: f64, a1: f64, a2: f64) {
        unsafe { cairo_arc(self.raw, xc, yc, r, a1, a2) };
    }
    pub fn rectangle(&self, x: f64, y: f64, w: f64, h: f64) {
        unsafe { cairo_rectangle(self.raw, x, y, w, h) };
    }
    pub fn close_path(&self) {
        unsafe { cairo_close_path(self.raw) };
    }
    pub fn set_line_width(&self, w: f64) {
        unsafe { cairo_set_line_width(self.raw, w) };
    }
    pub fn set_round_caps(&self) {
        unsafe {
            cairo_set_line_cap(self.raw, CAIRO_LINE_CAP_ROUND);
            cairo_set_line_join(self.raw, CAIRO_LINE_JOIN_ROUND);
        }
    }
    pub fn set_even_odd(&self) {
        unsafe { cairo_set_fill_rule(self.raw, CAIRO_FILL_RULE_EVEN_ODD) };
    }
    pub fn clip_rect(&self, x: f64, y: f64, w: f64, h: f64) {
        self.new_path();
        self.rectangle(x, y, w, h);
        unsafe { cairo_clip(self.raw) };
    }
    pub fn stroke(&self) {
        unsafe { cairo_stroke(self.raw) };
    }
    pub fn fill(&self) {
        unsafe { cairo_fill(self.raw) };
    }
    pub fn fill_preserve(&self) {
        unsafe { cairo_fill_preserve(self.raw) };
    }

    pub fn blit_surface(&self, src: &Surface, x: f64, y: f64, zoom: f64, nearest: bool) {
        self.save();
        self.translate(x, y);
        self.scale(zoom, zoom);
        unsafe {
            cairo_set_source_surface(self.raw, src.raw(), 0.0, 0.0);
            let pat = cairo_get_source(self.raw);
            cairo_pattern_set_filter(pat, if nearest { CAIRO_FILTER_NEAREST } else { CAIRO_FILTER_BILINEAR });
            cairo_paint(self.raw);
        }
        self.restore();
    }

    /// Soft drop shadow. Only the visible ring is painted, never the area under the panel.
    pub fn shadow(&self, x: f64, y: f64, w: f64, h: f64, r: f64, spread: f64, alpha: u8) {
        self.save();
        self.set_even_odd();
        self.set_color(Rgba(0, 0, 0, (alpha as u32).div_ceil(SHADOW_STEPS) as u8));
        // Below and above the rounded corners the sides are plain strips. Tracing the
        // whole ring down a tall window takes longer than painting everything else.
        let top = self.device_row(y + r + spread * 0.25 + 2.0, f64::ceil);
        let bottom = self.device_row(y + h - r - 2.0, f64::floor);
        if bottom - top < 64.0 {
            self.shadow_rings(x, y, w, h, r, spread);
        } else {
            let (x0, x1) = (x - spread - 2.0, x + w + spread + 2.0);
            for (y0, y1) in [(y - spread - 2.0, top), (bottom, y + h + spread * 1.25 + 2.0)] {
                self.save();
                self.clip_rect(x0, y0, x1 - x0, y1 - y0);
                self.shadow_rings(x, y, w, h, r, spread);
                self.restore();
            }
            // One side at a time: Cairo sets up a mask as large as everything in one fill.
            for g in shadow_growth(spread) {
                for left in [x - g, x + w - 1.0] {
                    self.new_path();
                    self.rectangle(left, top, g + 1.0, bottom - top);
                    self.fill();
                }
            }
        }
        self.restore();
    }

    fn shadow_rings(&self, x: f64, y: f64, w: f64, h: f64, r: f64, spread: f64) {
        let drop = spread * 0.25;
        for g in shadow_growth(spread) {
            self.new_path();
            self.rounded_rect_subpath(x - g, y - g + drop, w + g * 2.0, h + g * 2.0, r + g);
            self.rounded_rect_subpath(x + 1.0, y + 1.0, w - 2.0, h - 2.0, r);
            self.fill();
        }
    }

    /// Move `y` to the edge of a pixel row, so areas split there meet without a seam.
    fn device_row(&self, y: f64, round: fn(f64) -> f64) -> f64 {
        let (mut dx, mut dy) = (0.0, y);
        unsafe { cairo_user_to_device(self.raw, &mut dx, &mut dy) };
        dy = round(dy);
        unsafe { cairo_device_to_user(self.raw, &mut dx, &mut dy) };
        dy
    }

    pub fn rounded_rect_path(&self, x: f64, y: f64, w: f64, h: f64, r: f64) {
        self.new_path();
        self.rounded_rect_subpath(x, y, w, h, r);
    }

    fn rounded_rect_subpath(&self, x: f64, y: f64, w: f64, h: f64, r: f64) {
        let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
        let pi = std::f64::consts::PI;
        if r <= 0.1 {
            self.rectangle(x, y, w, h);
            return;
        }
        self.move_to(x + r, y);
        self.arc(x + w - r, y + r, r, -pi * 0.5, 0.0);
        self.arc(x + w - r, y + h - r, r, 0.0, pi * 0.5);
        self.arc(x + r, y + h - r, r, pi * 0.5, pi);
        self.arc(x + r, y + r, r, pi, pi * 1.5);
        self.close_path();
    }

    /// Corners that bend gently into the sides, a superellipse. The shape of our windows' own parts.
    pub fn smooth_rect_path(&self, x: f64, y: f64, w: f64, h: f64, r: f64) {
        const SMOOTH: f64 = 0.45;
        const STEPS: u32 = 12;
        let e = (r * (1.0 + SMOOTH)).min(w * 0.5).min(h * 0.5);
        let p = 2f64.ln() / -(1.0 - 0.29289 * r / e).ln();
        self.new_path();
        for (cx, cy, sx, sy, back) in [
            (x + e, y + e, -1.0, -1.0, false),
            (x + w - e, y + e, 1.0, -1.0, true),
            (x + w - e, y + h - e, 1.0, 1.0, false),
            (x + e, y + h - e, -1.0, 1.0, true),
        ] {
            for i in 0..=STEPS {
                let t = (if back { STEPS - i } else { i }) as f64 / STEPS as f64 * std::f64::consts::FRAC_PI_2;
                self.line_to(cx + sx * e * t.cos().max(0.0).powf(2.0 / p), cy + sy * e * t.sin().powf(2.0 / p));
            }
        }
        self.close_path();
    }

    pub fn fill_smooth_rect(&self, (x, y, w, h): (f64, f64, f64, f64), r: f64, color: Rgba) {
        self.smooth_rect_path(x, y, w, h, r);
        self.set_color(color);
        self.fill();
    }

    /// A line of this width just inside the edge.
    pub fn stroke_smooth_rect(&self, (x, y, w, h): (f64, f64, f64, f64), r: f64, width: f64, color: Rgba) {
        let i = width * 0.5;
        self.smooth_rect_path(x + i, y + i, w - width, h - width, r - i);
        self.set_color(color);
        self.set_line_width(width);
        self.stroke();
    }

    pub fn fill_rounded_rect(&self, x: f64, y: f64, w: f64, h: f64, r: f64, color: Rgba) {
        self.rounded_rect_path(x, y, w, h, r);
        self.set_color(color);
        self.fill();
    }

    pub fn stroke_rounded_rect(&self, x: f64, y: f64, w: f64, h: f64, r: f64, width: f64, color: Rgba) {
        self.rounded_rect_path(x, y, w, h, r);
        self.set_color(color);
        self.set_line_width(width);
        self.stroke();
    }

    /// Measure UTF-8 text using Pango (full Fontconfig + HarfBuzz CJK/Latin/Emoji support).
    pub fn measure_text(&self, text: &str, font_family: &str, size_px: f64) -> (f64, f64) {
        let layout = unsafe { pango_cairo_create_layout(self.raw) };
        let desc = make_font_desc(font_family, size_px);
        unsafe {
            pango_layout_set_font_description(layout, desc);
            pango_layout_set_text(layout, text.as_ptr().cast(), text.len() as c_int);
            let (mut w, mut h) = (0, 0);
            pango_layout_get_pixel_size(layout, &mut w, &mut h);
            pango_font_description_free(desc);
            g_object_unref(layout);
            (w as f64, h as f64)
        }
    }

    /// Draw UTF-8 text with top-left at `(x, y)` using native Pango + Cairo.
    pub fn draw_text(&self, text: &str, x: f64, y: f64, font_family: &str, size_px: f64, color: Rgba) {
        let layout = unsafe { pango_cairo_create_layout(self.raw) };
        let desc = make_font_desc(font_family, size_px);
        self.save();
        self.set_color(color);
        self.move_to(x, y);
        unsafe {
            pango_layout_set_font_description(layout, desc);
            pango_layout_set_text(layout, text.as_ptr().cast(), text.len() as c_int);
            pango_cairo_show_layout(self.raw, layout);
            pango_font_description_free(desc);
            g_object_unref(layout);
        }
        self.new_path();
        self.restore();
    }

    /// Text in lines of at most `width`, centred on `(x + width / 2)` if asked to. Returns its height,
    /// and only measures without a colour.
    pub fn paragraph(&self, text: &str, at: (f64, f64), width: f64, center: bool, font: (&str, f64), color: Option<Rgba>) -> f64 {
        let layout = unsafe { pango_cairo_create_layout(self.raw) };
        let desc = make_font_desc(font.0, font.1);
        let (mut w, mut h) = (0, 0);
        unsafe {
            pango_layout_set_font_description(layout, desc);
            pango_layout_set_text(layout, text.as_ptr().cast(), text.len() as c_int);
            pango_layout_set_width(layout, (width * 1024.0) as c_int);
            pango_layout_set_wrap(layout, PANGO_WRAP_WORD_CHAR);
            pango_layout_set_alignment(layout, center as c_int);
            pango_layout_get_pixel_size(layout, &mut w, &mut h);
            if let Some(color) = color {
                self.save();
                self.set_color(color);
                self.move_to(at.0, at.1);
                pango_cairo_show_layout(self.raw, layout);
                self.new_path();
                self.restore();
            }
            pango_font_description_free(desc);
            g_object_unref(layout);
        }
        h as f64
    }

    pub fn draw_text_centered(&self, text: &str, cx: f64, cy: f64, font_family: &str, size_px: f64, color: Rgba) {
        let (w, h) = self.measure_text(text, font_family, size_px);
        self.draw_text(text, cx - w * 0.5, cy - h * 0.5, font_family, size_px, color);
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        unsafe { cairo_destroy(self.raw) };
    }
}

const SHADOW_STEPS: u32 = 10;

/// How far each ring of a shadow reaches out. Closer rings overlap more, so the shade falls off smoothly.
fn shadow_growth(spread: f64) -> impl Iterator<Item = f64> {
    (1..=SHADOW_STEPS).map(move |i| spread * (i as f64 / SHADOW_STEPS as f64).powi(2))
}

fn make_font_desc(family: &str, size_px: f64) -> *mut c_void {
    let fam = CString::new(family).unwrap_or_else(|_| CString::new("Sans").unwrap());
    unsafe {
        let desc = pango_font_description_from_string(fam.as_ptr());
        pango_font_description_set_absolute_size(desc, size_px * 1024.0);
        desc
    }
}

/// Helper to measure text without an existing window context (uses a 1x1 scratch surface).
pub fn measure_text_standalone(text: &str, font_family: &str, size_px: f64) -> (f64, f64) {
    if let Ok(surf) = Surface::new(1, 1) {
        return surf.context().measure_text(text, font_family, size_px);
    }
    (text.chars().count() as f64 * size_px * 0.6, size_px * 1.2)
}

// ---------- Lazy gdk-pixbuf loader (only loaded for JPEG/WebP/BMP, never for PNG/PPM) ----------

/// Dropped with a reference to the object in it.
struct Object(*mut c_void);

impl Drop for Object {
    fn drop(&mut self) {
        unsafe { g_object_unref(self.0) };
    }
}

struct Library(*mut c_void);

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { libc::dlclose(self.0) };
    }
}

impl Library {
    fn gdk_pixbuf() -> Result<Self, String> {
        // GObject types can outlive the loader. Balance every dlopen while
        // keeping registered type callbacks valid for the process lifetime.
        let flags = libc::RTLD_LAZY | libc::RTLD_LOCAL | libc::RTLD_NODELETE;
        let lib = unsafe { libc::dlopen(c"libgdk_pixbuf-2.0.so.0".as_ptr(), flags) };
        if lib.is_null() {
            return Err(tr("Cannot load libgdk_pixbuf-2.0.so.0 for this picture format", "无法加载 libgdk_pixbuf-2.0.so.0 解码该图片格式").into());
        }
        Ok(Self(lib))
    }
}

macro_rules! sym {
    ($lib:ident, $name:literal, $ty:ty) => {{
        let p = libc::dlsym($lib.0, concat!($name, "\0").as_ptr().cast());
        if p.is_null() {
            return Err(tr!("Missing symbol {}", "缺少符号 {}", $name).into());
        }
        std::mem::transmute::<*mut c_void, $ty>(p)
    }};
}

/// Takes the reason and never returns.
pub type Refuse<'a> = &'a dyn Fn(Failure) -> Infallible;

/// `refuse` is called with the reason, and never returns, when the size turns out to be too
/// large: there is no other way to stop a decoder, and some abort the program on such sizes.
pub fn decode_with_gdk_pixbuf(bytes: &[u8], refuse: Refuse) -> Result<Surface, Failure> {
    extern "C" fn size_prepared(_: *mut c_void, w: c_int, h: c_int, refuse: *mut c_void) {
        if let Err(e) = check_size(w.max(0) as u32, h.max(0) as u32) {
            unsafe { (*refuse.cast::<Refuse>())(e) };
        }
    }
    if let Some((w, h)) = stated_size(bytes) {
        check_size(w, h)?;
    }
    unsafe {
        let lib = Library::gdk_pixbuf()?;
        let loader_new: extern "C" fn() -> *mut c_void = sym!(lib, "gdk_pixbuf_loader_new", _);
        let loader_write: extern "C" fn(*mut c_void, *const u8, usize, *mut *mut c_void) -> c_int =
            sym!(lib, "gdk_pixbuf_loader_write", _);
        let loader_close: extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int =
            sym!(lib, "gdk_pixbuf_loader_close", _);
        let loader_get_pixbuf: extern "C" fn(*mut c_void) -> *mut c_void =
            sym!(lib, "gdk_pixbuf_loader_get_pixbuf", _);
        let get_width: extern "C" fn(*mut c_void) -> c_int = sym!(lib, "gdk_pixbuf_get_width", _);
        let get_height: extern "C" fn(*mut c_void) -> c_int = sym!(lib, "gdk_pixbuf_get_height", _);
        let get_stride: extern "C" fn(*mut c_void) -> c_int = sym!(lib, "gdk_pixbuf_get_rowstride", _);
        let get_n_channels: extern "C" fn(*mut c_void) -> c_int = sym!(lib, "gdk_pixbuf_get_n_channels", _);
        let get_pixels: extern "C" fn(*mut c_void) -> *const u8 = sym!(lib, "gdk_pixbuf_get_pixels", _);
        let get_option: extern "C" fn(*mut c_void, *const c_char) -> *const c_char = sym!(lib, "gdk_pixbuf_get_option", _);

        let loader = loader_new();
        if loader.is_null() {
            return Err(tr("Cannot create the picture decoder", "创建图片解码器失败").into());
        }
        let _loader = Object(loader);
        g_signal_connect_data(loader, c"size-prepared".as_ptr(), size_prepared as *const c_void, (&raw const refuse).cast_mut().cast(), null(), 0);
        // No GError details are consumed, so don't allocate one on error.
        let ok1 = loader_write(loader, bytes.as_ptr(), bytes.len(), null_mut());
        let ok2 = loader_close(loader, null_mut());
        let pb = loader_get_pixbuf(loader);
        if ok1 == 0 || ok2 == 0 || pb.is_null() {
            let mut failure = Failure::from(tr("Cannot decode this picture format", "图片格式解码失败"));
            // Decoders limit themselves to the memory there is, but don't tell that from a damaged file.
            if available_memory().is_some_and(|free| free < (bytes.len() as u64 * 60).max(512 << 20)) {
                failure.reason = Reason::Said(tr("There is not enough memory, or it is not a picture", "内存不够，或者不是图片").into());
            }
            return Err(failure);
        }
        let w = get_width(pb).max(1) as u32;
        let h = get_height(pb).max(1) as u32;
        let stride = get_stride(pb) as usize;
        let ch = get_n_channels(pb) as usize;
        let pixels = get_pixels(pb);

        check_size(w, h)?;
        let turn = get_option(pb, c"orientation".as_ptr());
        let turn = if turn.is_null() { 1 } else { CStr::from_ptr(turn).to_str().ok().and_then(|s| s.parse().ok()).unwrap_or(1) };

        let mut surf = Surface::new(w, h)?;
        let dst_stride = surf.stride();
        let dst = surf.data_mut();
        for y in 0..h as usize {
            let srow = std::slice::from_raw_parts(pixels.add(y * stride), w as usize * ch);
            let drow = &mut dst[y * dst_stride..y * dst_stride + w as usize * 4];
            for x in 0..w as usize {
                let r = srow[x * ch];
                let g = srow[x * ch + 1];
                let b = srow[x * ch + 2];
                let a = if ch >= 4 { srow[x * ch + 3] } else { 255 };
                let a16 = a as u16;
                // Cairo ARGB32 on little-endian = premultiplied [B, G, R, A]
                drow[x * 4] = ((b as u16 * a16 + 127) / 255) as u8;
                drow[x * 4 + 1] = ((g as u16 * a16 + 127) / 255) as u8;
                drow[x * 4 + 2] = ((r as u16 * a16 + 127) / 255) as u8;
                drow[x * 4 + 3] = a;
            }
        }
        surf.mark_dirty();
        drop(_loader);
        Ok(surf.oriented(turn)?)
    }
}

/// Whether gdk-pixbuf can write this format.
pub fn can_write(format: &str) -> bool {
    #[repr(C)]
    struct List {
        data: *mut c_void,
        next: *mut List,
    }
    let look = || unsafe {
        let lib = Library::gdk_pixbuf()?;
        let get_formats: extern "C" fn() -> *mut List = sym!(lib, "gdk_pixbuf_get_formats", _);
        let get_name: extern "C" fn(*mut c_void) -> *mut c_char = sym!(lib, "gdk_pixbuf_format_get_name", _);
        let is_writable: extern "C" fn(*mut c_void) -> c_int = sym!(lib, "gdk_pixbuf_format_is_writable", _);
        let formats = get_formats();
        let mut found = false;
        let mut at = formats;
        while !at.is_null() && !found {
            let name = get_name((*at).data);
            found = CStr::from_ptr(name).to_bytes() == format.as_bytes() && is_writable((*at).data) != 0;
            g_free(name.cast());
            at = (*at).next;
        }
        g_slist_free(formats.cast());
        Ok::<bool, String>(found)
    };
    look().unwrap_or(false)
}

/// Encodes to a format of gdk-pixbuf's. JPEG has no transparency, so it gets a white ground.
pub fn encode_with_gdk_pixbuf(surf: &Surface, format: &CStr) -> Result<Vec<u8>, String> {
    let (w, h) = (surf.width() as usize, surf.height() as usize);
    let jpeg = format == c"jpeg";
    let channels = if jpeg { 3 } else { 4 };
    let mut pixels = vec![0u8; w * h * channels];
    for (dst, src) in pixels.chunks_exact_mut(w * channels).zip(surf.data().chunks_exact(surf.stride())) {
        for (d, s) in dst.chunks_exact_mut(channels).zip(src.chunks_exact(4)) {
            let a = s[3] as u32;
            // Cairo stores premultiplied colour: white shows through, or it is made straight.
            let f = |c: u8| match a {
                255 => c,
                _ if jpeg => (c as u32 + 255 - a).min(255) as u8,
                0 => 0,
                _ => ((c as u32 * 255 + a / 2) / a).min(255) as u8,
            };
            d[..3].copy_from_slice(&[f(s[2]), f(s[1]), f(s[0])]);
            if !jpeg {
                d[3] = s[3];
            }
        }
    }
    type New = extern "C" fn(*const u8, c_int, c_int, c_int, c_int, c_int, c_int, *const c_void, *const c_void) -> *mut c_void;
    type Save = extern "C" fn(
        *mut c_void,
        *mut *mut c_void,
        *mut usize,
        *const c_char,
        *const *const c_char,
        *const *const c_char,
        *mut *mut c_void,
    ) -> c_int;
    unsafe {
        let lib = Library::gdk_pixbuf()?;
        let new_from_data: New = sym!(lib, "gdk_pixbuf_new_from_data", _);
        let save: Save = sym!(lib, "gdk_pixbuf_save_to_bufferv", _);
        let has_alpha = !jpeg as c_int;
        let pb = new_from_data(pixels.as_ptr(), 0, has_alpha, 8, w as c_int, h as c_int, (w * channels) as c_int, null(), null());
        let failed = || tr("Cannot encode this picture format", "图片编码失败").to_string();
        if pb.is_null() {
            return Err(failed());
        }
        let _pb = Object(pb);
        let (mut buf, mut len) = (null_mut(), 0);
        let keys = [if jpeg { c"quality".as_ptr() } else { null() }, null()];
        let values = [c"92".as_ptr(), null()];
        if save(pb, &mut buf, &mut len, format.as_ptr(), keys.as_ptr(), values.as_ptr(), null_mut()) == 0 {
            return Err(failed());
        }
        let bytes = std::slice::from_raw_parts(buf.cast::<u8>(), len).to_vec();
        g_free(buf);
        Ok(bytes)
    }
}

// ---------- libxkbcommon FFI ----------

#[link(name = "xkbcommon")]
unsafe extern "C" {
    fn xkb_context_new(flags: c_int) -> *mut c_void;
    fn xkb_context_unref(ctx: *mut c_void);
    fn xkb_keymap_new_from_string(
        ctx: *mut c_void,
        string: *const c_char,
        format: c_int,
        flags: c_int,
    ) -> *mut c_void;
    fn xkb_keymap_unref(keymap: *mut c_void);
    fn xkb_keymap_key_repeats(keymap: *mut c_void, key: u32) -> c_int;
    fn xkb_state_new(keymap: *mut c_void) -> *mut c_void;
    fn xkb_state_unref(state: *mut c_void);
    fn xkb_state_update_mask(
        state: *mut c_void,
        depressed_mods: u32,
        latched_mods: u32,
        locked_mods: u32,
        depressed_layout: u32,
        latched_layout: u32,
        locked_layout: u32,
    ) -> c_int;
    fn xkb_state_key_get_one_sym(state: *mut c_void, key: u32) -> u32;
    fn xkb_state_key_get_utf8(state: *mut c_void, key: u32, buf: *mut c_char, size: usize) -> c_int;
    fn xkb_state_mod_name_is_active(state: *mut c_void, name: *const c_char, ty: c_int) -> c_int;
}

pub struct Xkb {
    ctx: *mut c_void,
    keymap: *mut c_void,
    state: *mut c_void,
}

impl Xkb {
    pub fn new() -> Self {
        Self {
            ctx: unsafe { xkb_context_new(0) },
            keymap: null_mut(),
            state: null_mut(),
        }
    }

    pub fn load_keymap_fd(&mut self, fd: i32, size: u32) {
        unsafe {
            let ptr = libc::mmap(null_mut(), size as usize, libc::PROT_READ, libc::MAP_PRIVATE, fd, 0);
            if ptr == libc::MAP_FAILED {
                return;
            }
            if !self.state.is_null() {
                xkb_state_unref(self.state);
                self.state = null_mut();
            }
            if !self.keymap.is_null() {
                xkb_keymap_unref(self.keymap);
                self.keymap = null_mut();
            }
            // XKB_KEYMAP_FORMAT_TEXT_V1 = 1
            self.keymap = xkb_keymap_new_from_string(self.ctx, ptr.cast(), 1, 0);
            libc::munmap(ptr, size as usize);
            if !self.keymap.is_null() {
                self.state = xkb_state_new(self.keymap);
            }
        }
    }

    pub fn update_mods(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if !self.state.is_null() {
            unsafe {
                xkb_state_update_mask(self.state, depressed, latched, locked, 0, 0, group);
            }
        }
    }

    pub fn key_sym(&self, wl_key: u32) -> u32 {
        if self.state.is_null() {
            return 0;
        }
        unsafe { xkb_state_key_get_one_sym(self.state, wl_key + 8) }
    }

    /// Whether holding this key repeats it. Modifiers don't.
    pub fn repeats(&self, wl_key: u32) -> bool {
        !self.keymap.is_null() && unsafe { xkb_keymap_key_repeats(self.keymap, wl_key + 8) == 1 }
    }

    pub fn key_utf8(&self, wl_key: u32) -> String {
        if self.state.is_null() {
            return String::new();
        }
        let mut buf = [0u8; 32];
        let n = unsafe { xkb_state_key_get_utf8(self.state, wl_key + 8, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            return String::new();
        }
        CStr::from_bytes_until_nul(&buf)
            .ok()
            .and_then(|s| s.to_str().ok())
            .unwrap_or("")
            .to_string()
    }

    pub fn mod_active(&self, name: &CStr) -> bool {
        if self.state.is_null() {
            return false;
        }
        // XKB_STATE_MODS_EFFECTIVE = 8
        unsafe { xkb_state_mod_name_is_active(self.state, name.as_ptr(), 8) == 1 }
    }

    pub fn ctrl(&self) -> bool {
        self.mod_active(c"Control")
    }
    pub fn shift(&self) -> bool {
        self.mod_active(c"Shift")
    }
    pub fn alt(&self) -> bool {
        self.mod_active(c"Mod1")
    }
}

impl Drop for Xkb {
    fn drop(&mut self) {
        unsafe {
            if !self.state.is_null() {
                xkb_state_unref(self.state);
            }
            if !self.keymap.is_null() {
                xkb_keymap_unref(self.keymap);
            }
            if !self.ctx.is_null() {
                xkb_context_unref(self.ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_pictures_like_their_orientation_says() {
        // Pixels 1 2 3 above 4 5 6, each its own colour.
        for (orientation, w, expected) in [
            (1, 3, [1, 2, 3, 4, 5, 6]),
            (2, 3, [3, 2, 1, 6, 5, 4]),
            (3, 3, [6, 5, 4, 3, 2, 1]),
            (4, 3, [4, 5, 6, 1, 2, 3]),
            (5, 2, [1, 4, 2, 5, 3, 6]),
            (6, 2, [4, 1, 5, 2, 6, 3]),
            (7, 2, [6, 3, 5, 2, 4, 1]),
            (8, 2, [3, 6, 2, 5, 1, 4]),
        ] {
            let mut s = Surface::new(3, 2).unwrap();
            for (i, p) in s.data_mut().chunks_exact_mut(4).enumerate() {
                p.copy_from_slice(&[i as u8 + 1, 0, 0, 255]);
            }
            s.mark_dirty();
            let turned = s.oriented(orientation).unwrap();
            let got: Vec<u8> = turned.data().chunks_exact(4).map(|p| p[0]).collect();
            assert_eq!((turned.width(), got.as_slice()), (w, &expected[..]), "orientation {orientation}");
        }
    }

    #[test]
    fn reads_the_orientation_from_exif() {
        let big = b"MM\0*\0\0\0\x08\0\x02\x01\x0f\0\x02\0\0\0\x01\0\0\0\0\x01\x12\0\x03\0\0\0\x01\0\x06\0\0";
        assert_eq!(exif_orientation(big), Some(6));
        let little = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x08\0\0\0";
        assert_eq!(exif_orientation(little), Some(8));
        for len in 0..big.len() - 3 {
            assert_eq!(exif_orientation(&big[..len]), None);
        }
        assert_eq!(exif_orientation(b"II*\0\xff\xff\xff\xff"), None);
    }

    #[test]
    fn reads_the_size_that_a_file_states() {
        let bytes = |parts: &[&[u8]]| parts.concat();
        let jpeg = bytes(&[b"\xff\xd8\xff\xe0\0\x04\xff\xc0\xff\xff\xc2\0\x0b\x08\x01\x02\x03\x04"]);
        assert_eq!(stated_size(&jpeg), Some((0x304, 0x102)));
        let off = bytes(&[b"\xff\xd8\xff\xe0\0\x03\0", &jpeg[8..]]);
        assert_eq!(stated_size(&off), Some((0x304, 0x102)));
        let off = bytes(&[b"\xff\xd8\xff\xe0\0\x02\0", &jpeg[8..]]);
        assert_eq!(stated_size(&off), None);
        assert_eq!(stated_size(b"GIF89a\x01\x02\x03\x04"), Some((0x201, 0x403)));
        let bmp = bytes(&[b"BM", &[0; 12], &40u32.to_le_bytes(), &300u32.to_le_bytes(), &(-200i32).to_le_bytes()]);
        assert_eq!(stated_size(&bmp), Some((300, 200)));
        let webp = |kind: &[u8], rest: &[u8]| bytes(&[b"RIFF\0\0\0\0WEBP", kind, &[0; 4], rest]);
        assert_eq!(stated_size(&webp(b"VP8X", &[0, 0, 0, 0, 99, 0, 0, 49, 0, 0])), Some((100, 50)));
        assert_eq!(stated_size(&webp(b"VP8L", &[0x2f, 99, 0x40, 0x0c, 0])), Some((100, 50)));
        assert_eq!(stated_size(&webp(b"VP8 ", &[0, 0, 0, 0x9d, 1, 0x2a, 100, 0, 50, 0])), Some((100, 50)));
        let tiff = b"II*\0\x08\0\0\0\x02\0\x00\x01\x03\0\x01\0\0\0\x08\0\0\0\x01\x01\x04\0\x01\0\0\0\x01\0\x01\0";
        assert_eq!(stated_size(tiff), Some((8, 65537)));
        for file in [&jpeg, &bmp, &tiff.to_vec()] {
            for len in 0..file.len() - 2 {
                assert_eq!(stated_size(&file[..len]).filter(|_| len < 10), None);
            }
        }
        assert_eq!(stated_size(b"<svg/>"), None);
    }

    #[test]
    fn refuses_what_cairo_cannot_hold() {
        assert!(check_size(1, 1).is_ok() && check_size(10000, 20).is_ok() && check_size(32767, 100).is_ok());
        assert!(check_size(32768, 1).is_err() && check_size(1, 40000).is_err() && check_size(30000, 30000).is_err());
        assert!(check_size(u32::MAX, u32::MAX).is_err());
    }

    #[test]
    fn split_shadow_matches_whole_rings() {
        for (scale, x, y) in [(1.0, 24.0, 18.0), (1.0, 24.37, 18.61), (1.3, 30.2, 21.7)] {
            let paint = |whole: bool| {
                let s = Surface::new(420, 400).unwrap();
                let cr = s.context();
                cr.set_color(Rgba(240, 240, 240, 255));
                cr.paint();
                cr.scale(scale, scale);
                let (w, h) = (250.4, 230.3);
                if whole {
                    cr.set_even_odd();
                    cr.set_color(Rgba(0, 0, 0, 90u32.div_ceil(SHADOW_STEPS) as u8));
                    cr.shadow_rings(x, y, w, h, 1.0, 16.0);
                } else {
                    cr.shadow(x, y, w, h, 1.0, 16.0, 90);
                }
                drop(cr);
                s.flush();
                s.data().to_vec()
            };
            let (a, b) = (paint(true), paint(false));
            let worst = a.iter().zip(&b).map(|(p, q)| p.abs_diff(*q)).max().unwrap();
            assert!(worst <= 2, "scale {scale}: off by {worst}");
        }
    }
}
