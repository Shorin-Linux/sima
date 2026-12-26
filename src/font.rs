use std::fs::File;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use memmap2::Mmap;
use tiny_skia::PixmapMut;

use crate::theme::Rgba;

pub struct FontFace {
    /// Memory-mapped font file so untouched CJK glyph pages never consume Private_Dirty RAM.
    mmap: Option<Mmap>,
}

impl FontFace {
    pub fn load_system() -> Self {
        let candidates = [
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        ];
        for p in candidates {
            if let Some(m) = try_mmap_font(p) {
                return Self { mmap: Some(m) };
            }
        }
        if let Ok(out) = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", "sans-serif"])
            .output()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !path.is_empty()
                && let Some(m) = try_mmap_font(&path)
            {
                return Self { mmap: Some(m) };
            }
        }
        Self { mmap: None }
    }

    fn font_ref(&self) -> Option<FontRef<'_>> {
        let bytes = self.mmap.as_deref()?;
        FontRef::try_from_slice(bytes).ok()
    }

    pub fn measure(&self, text: &str, size: f32) -> (f32, f32) {
        let Some(font) = self.font_ref() else {
            return (text.chars().count() as f32 * size * 0.6, size * 1.2);
        };
        let sf = font.as_scaled(PxScale::from(size));
        let line_h = (sf.ascent() - sf.descent() + sf.line_gap()).max(size);
        let mut max_w: f32 = 0.0;
        let mut lines = 0usize;
        for line in text.split('\n') {
            lines += 1;
            let mut w = 0.0;
            let mut prev = None;
            for ch in line.chars() {
                let id = sf.glyph_id(ch);
                if let Some(p) = prev {
                    w += sf.kern(p, id);
                }
                w += sf.h_advance(id);
                prev = Some(id);
            }
            max_w = max_w.max(w);
        }
        (max_w, line_h * lines.max(1) as f32)
    }

    /// Draw UTF-8 text (supports multi-line `\n`) with top-left at `(x, y)`.
    pub fn draw(&self, pix: &mut PixmapMut<'_>, text: &str, x: f32, y: f32, size: f32, color: Rgba) {
        let Some(font) = self.font_ref() else {
            return;
        };
        let sf = font.as_scaled(PxScale::from(size));
        let ascent = sf.ascent();
        let line_h = (sf.ascent() - sf.descent() + sf.line_gap()).max(size);
        let (pw, ph) = (pix.width() as i32, pix.height() as i32);
        let data = pix.data_mut();

        for (li, line) in text.split('\n').enumerate() {
            let mut cx = x;
            let baseline = y + ascent + li as f32 * line_h;
            let mut prev = None;
            for ch in line.chars() {
                let id = sf.glyph_id(ch);
                if let Some(p) = prev {
                    cx += sf.kern(p, id);
                }
                let glyph = id.with_scale_and_position(PxScale::from(size), ab_glyph::point(cx, baseline));
                if let Some(out) = font.outline_glyph(glyph) {
                    let bb = out.px_bounds();
                    let gx0 = bb.min.x.floor() as i32;
                    let gy0 = bb.min.y.floor() as i32;
                    out.draw(|px, py, cov| {
                        let tx = gx0 + px as i32;
                        let ty = gy0 + py as i32;
                        if tx < 0 || ty < 0 || tx >= pw || ty >= ph {
                            return;
                        }
                        let a = (cov * (color.3 as f32 / 255.0)).clamp(0.0, 1.0);
                        if a <= 0.002 {
                            return;
                        }
                        let idx = ((ty * pw + tx) * 4) as usize;
                        let inv = 1.0 - a;
                        let sr = color.0 as f32 * a;
                        let sg = color.1 as f32 * a;
                        let sb = color.2 as f32 * a;
                        let sa = 255.0 * a;
                        data[idx] = (sr + data[idx] as f32 * inv).round().min(255.0) as u8;
                        data[idx + 1] = (sg + data[idx + 1] as f32 * inv).round().min(255.0) as u8;
                        data[idx + 2] = (sb + data[idx + 2] as f32 * inv).round().min(255.0) as u8;
                        data[idx + 3] = (sa + data[idx + 3] as f32 * inv).round().min(255.0) as u8;
                    });
                }
                cx += sf.h_advance(id);
                prev = Some(id);
            }
        }
    }

    pub fn draw_centered(&self, pix: &mut PixmapMut<'_>, text: &str, cx: f32, cy: f32, size: f32, color: Rgba) {
        let (w, h) = self.measure(text, size);
        self.draw(pix, text, cx - w * 0.5, cy - h * 0.5, size, color);
    }
}

fn try_mmap_font(path: &str) -> Option<Mmap> {
    let file = File::open(path).ok()?;
    // SAFETY: system font files under /usr/share/fonts are immutable read-only assets.
    let mmap = unsafe { Mmap::map(&file).ok()? };
    FontRef::try_from_slice(&mmap).ok()?;
    Some(mmap)
}
