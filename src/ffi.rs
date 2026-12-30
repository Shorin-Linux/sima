use std::ffi::{CStr, CString, c_char, c_double, c_int, c_uint, c_void};
use std::ptr::{null, null_mut};

use crate::theme::Rgba;
use crate::lang::tr;

// ---------- Cairo & Pango FFI ----------

pub const CAIRO_FORMAT_ARGB32: c_int = 0;
pub const CAIRO_LINE_CAP_ROUND: c_int = 1;
pub const CAIRO_LINE_JOIN_ROUND: c_int = 1;
pub const CAIRO_FILL_RULE_EVEN_ODD: c_int = 1;
pub const CAIRO_FILTER_BILINEAR: c_int = 4;
pub const CAIRO_FILTER_NEAREST: c_int = 3;
pub const CAIRO_STATUS_SUCCESS: c_int = 0;
pub const CAIRO_STATUS_READ_ERROR: c_int = 10;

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
    fn pango_layout_get_pixel_size(layout: *mut c_void, width: *mut c_int, height: *mut c_int);
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_unref(obj: *mut c_void);
}

/// Owned Cairo ARGB32 image surface (premultiplied BGRA on little-endian x86_64).
pub struct Surface {
    raw: *mut c_void,
}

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

    pub fn from_png_bytes(bytes: &[u8]) -> Result<Self, String> {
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
            return Ok(decoded);
        }
        let dst = Self::new(decoded.width(), decoded.height())?;
        dst.context().blit_surface(&decoded, 0.0, 0.0, 1.0, false);
        Ok(dst)
    }

    pub fn to_png_bytes(&self) -> Result<Vec<u8>, String> {
        crate::png::encode(self)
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

pub fn decode_with_gdk_pixbuf(bytes: &[u8]) -> Result<Surface, String> {
    struct Library(*mut c_void);
    impl Drop for Library {
        fn drop(&mut self) {
            unsafe { libc::dlclose(self.0) };
        }
    }
    struct Loader(*mut c_void);
    impl Drop for Loader {
        fn drop(&mut self) {
            unsafe { g_object_unref(self.0) };
        }
    }
    unsafe {
        // GObject types can outlive the loader. Balance every dlopen while
        // keeping registered type callbacks valid for the process lifetime.
        let flags = libc::RTLD_LAZY | libc::RTLD_LOCAL | libc::RTLD_NODELETE;
        let lib = libc::dlopen(c"libgdk_pixbuf-2.0.so.0".as_ptr(), flags);
        if lib.is_null() {
            return Err(tr("Cannot load libgdk_pixbuf-2.0.so.0 for this picture format", "无法加载 libgdk_pixbuf-2.0.so.0 解码该图片格式").into());
        }
        let _library = Library(lib);
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let p = libc::dlsym(lib, concat!($name, "\0").as_ptr().cast());
                if p.is_null() {
                    return Err(tr!("Missing symbol {}", "缺少符号 {}", $name));
                }
                std::mem::transmute::<*mut c_void, $ty>(p)
            }};
        }
        let loader_new: extern "C" fn() -> *mut c_void = sym!("gdk_pixbuf_loader_new", _);
        let loader_write: extern "C" fn(*mut c_void, *const u8, usize, *mut *mut c_void) -> c_int =
            sym!("gdk_pixbuf_loader_write", _);
        let loader_close: extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int =
            sym!("gdk_pixbuf_loader_close", _);
        let loader_get_pixbuf: extern "C" fn(*mut c_void) -> *mut c_void =
            sym!("gdk_pixbuf_loader_get_pixbuf", _);
        let get_width: extern "C" fn(*mut c_void) -> c_int = sym!("gdk_pixbuf_get_width", _);
        let get_height: extern "C" fn(*mut c_void) -> c_int = sym!("gdk_pixbuf_get_height", _);
        let get_stride: extern "C" fn(*mut c_void) -> c_int = sym!("gdk_pixbuf_get_rowstride", _);
        let get_n_channels: extern "C" fn(*mut c_void) -> c_int = sym!("gdk_pixbuf_get_n_channels", _);
        let get_pixels: extern "C" fn(*mut c_void) -> *const u8 = sym!("gdk_pixbuf_get_pixels", _);

        let loader = loader_new();
        if loader.is_null() {
            return Err(tr("Cannot create the picture decoder", "创建图片解码器失败").into());
        }
        let _loader = Loader(loader);
        // No GError details are consumed, so don't allocate one on error.
        let ok1 = loader_write(loader, bytes.as_ptr(), bytes.len(), null_mut());
        let ok2 = loader_close(loader, null_mut());
        let pb = loader_get_pixbuf(loader);
        if ok1 == 0 || ok2 == 0 || pb.is_null() {
            return Err(tr("Cannot decode this picture format", "图片格式解码失败").into());
        }
        let w = get_width(pb).max(1) as u32;
        let h = get_height(pb).max(1) as u32;
        let stride = get_stride(pb) as usize;
        let ch = get_n_channels(pb) as usize;
        let pixels = get_pixels(pb);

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
        Ok(surf)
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

/// Silence unused import if `null` is not needed.
#[allow(dead_code)]
fn _keep_null() -> *const c_void {
    null()
}

#[cfg(test)]
mod tests {
    use super::*;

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
