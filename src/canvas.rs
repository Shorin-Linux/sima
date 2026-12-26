use image::RgbaImage;
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapMut, Rect, Stroke, Transform,
};

use crate::font::FontFace;
use crate::theme::Rgba;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Crop,
    Brush,
    Highlighter,
    Arrow,
    Rect,
    Ellipse,
    Line,
    Mosaic,
    Blur,
    Marker,
    Text,
}

impl Tool {
    pub const ALL: [Tool; 12] = [
        Tool::Select,
        Tool::Crop,
        Tool::Brush,
        Tool::Highlighter,
        Tool::Arrow,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Line,
        Tool::Mosaic,
        Tool::Blur,
        Tool::Marker,
        Tool::Text,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "选择 (1)",
            Tool::Crop => "裁剪 (2)",
            Tool::Brush => "画笔 (3)",
            Tool::Highlighter => "荧光笔 (4)",
            Tool::Arrow => "箭头 (5)",
            Tool::Rect => "矩形 (6)",
            Tool::Ellipse => "椭圆 (7)",
            Tool::Line => "直线 (8)",
            Tool::Mosaic => "马赛克 (9)",
            Tool::Blur => "模糊 (B)",
            Tool::Marker => "序号 (0)",
            Tool::Text => "文字 (T)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl CropRect {
    pub fn full(w: u32, h: u32) -> Self {
        Self { x: 0, y: 0, w, h }
    }

    pub fn from_pts(a: Pt, b: Pt, max_w: u32, max_h: u32) -> Option<Self> {
        let x0 = a.x.min(b.x).clamp(0.0, max_w as f32).round() as u32;
        let y0 = a.y.min(b.y).clamp(0.0, max_h as f32).round() as u32;
        let x1 = a.x.max(b.x).clamp(0.0, max_w as f32).round() as u32;
        let y1 = a.y.max(b.y).clamp(0.0, max_h as f32).round() as u32;
        let w = x1.saturating_sub(x0);
        let h = y1.saturating_sub(y0);
        if w >= 8 && h >= 8 {
            Some(Self { x: x0, y: y0, w, h })
        } else {
            None
        }
    }
}

#[derive(Clone, Debug)]
pub enum Annotation {
    Brush {
        points: Vec<Pt>,
        color: Rgba,
        width: f32,
    },
    Highlighter {
        points: Vec<Pt>,
        color: Rgba,
        width: f32,
    },
    Arrow {
        start: Pt,
        end: Pt,
        color: Rgba,
        width: f32,
    },
    Rect {
        start: Pt,
        end: Pt,
        color: Rgba,
        width: f32,
        filled: bool,
    },
    Ellipse {
        start: Pt,
        end: Pt,
        color: Rgba,
        width: f32,
        filled: bool,
    },
    Line {
        start: Pt,
        end: Pt,
        color: Rgba,
        width: f32,
    },
    Mosaic {
        start: Pt,
        end: Pt,
        block: u32,
    },
    Blur {
        start: Pt,
        end: Pt,
        radius: u32,
    },
    Marker {
        pos: Pt,
        number: u32,
        color: Rgba,
        radius: f32,
    },
    Text {
        pos: Pt,
        text: String,
        color: Rgba,
        size: f32,
        with_bg: bool,
    },
}

impl Annotation {
    pub fn bounds(&self, font: &FontFace) -> (f32, f32, f32, f32) {
        match self {
            Annotation::Brush { points, width, .. } | Annotation::Highlighter { points, width, .. } => {
                if points.is_empty() {
                    return (0.0, 0.0, 0.0, 0.0);
                }
                let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for p in points {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                let pad = (*width * 0.6).max(6.0);
                (min_x - pad, min_y - pad, max_x + pad, max_y + pad)
            }
            Annotation::Arrow { start, end, width, .. }
            | Annotation::Line { start, end, width, .. }
            | Annotation::Rect { start, end, width, .. }
            | Annotation::Ellipse { start, end, width, .. } => {
                let pad = (*width).max(8.0);
                (
                    start.x.min(end.x) - pad,
                    start.y.min(end.y) - pad,
                    start.x.max(end.x) + pad,
                    start.y.max(end.y) + pad,
                )
            }
            Annotation::Mosaic { start, end, .. } | Annotation::Blur { start, end, .. } => (
                start.x.min(end.x),
                start.y.min(end.y),
                start.x.max(end.x),
                start.y.max(end.y),
            ),
            Annotation::Marker { pos, radius, .. } => (
                pos.x - radius,
                pos.y - radius,
                pos.x + radius,
                pos.y + radius,
            ),
            Annotation::Text { pos, text, size, .. } => {
                let (w, h) = font.measure(if text.is_empty() { " " } else { text }, *size);
                (pos.x - 6.0, pos.y - 4.0, pos.x + w.max(24.0) + 6.0, pos.y + h + 4.0)
            }
        }
    }

    pub fn hit_test(&self, p: Pt, font: &FontFace) -> bool {
        let (x0, y0, x1, y1) = self.bounds(font);
        if p.x < x0 || p.x > x1 || p.y < y0 || p.y > y1 {
            return false;
        }
        match self {
            Annotation::Arrow { start, end, width, .. } | Annotation::Line { start, end, width, .. } => {
                dist_to_segment(p, *start, *end) <= (*width * 1.5).max(10.0)
            }
            Annotation::Brush { points, width, .. } | Annotation::Highlighter { points, width, .. } => {
                let tol = (*width * 1.4).max(10.0);
                points.windows(2).any(|w| dist_to_segment(p, w[0], w[1]) <= tol)
                    || points.first().is_some_and(|&q| ((p.x - q.x).hypot(p.y - q.y)) <= tol)
            }
            Annotation::Marker { pos, radius, .. } => (p.x - pos.x).hypot(p.y - pos.y) <= *radius + 4.0,
            _ => true,
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match self {
            Annotation::Brush { points, .. } | Annotation::Highlighter { points, .. } => {
                for p in points {
                    p.x += dx;
                    p.y += dy;
                }
            }
            Annotation::Arrow { start, end, .. }
            | Annotation::Rect { start, end, .. }
            | Annotation::Ellipse { start, end, .. }
            | Annotation::Line { start, end, .. }
            | Annotation::Mosaic { start, end, .. }
            | Annotation::Blur { start, end, .. } => {
                start.x += dx;
                start.y += dy;
                end.x += dx;
                end.y += dy;
            }
            Annotation::Marker { pos, .. } | Annotation::Text { pos, .. } => {
                pos.x += dx;
                pos.y += dy;
            }
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    annotations: Vec<Annotation>,
    crop: CropRect,
    next_marker: u32,
}

const MAX_HISTORY: usize = 100;

pub const PRESET_COLORS: [Rgba; 7] = [
    Rgba(239, 68, 68, 255),   // Red
    Rgba(249, 115, 22, 255),  // Orange
    Rgba(234, 179, 8, 255),   // Yellow
    Rgba(34, 197, 94, 255),   // Green
    Rgba(59, 130, 246, 255),  // Blue
    Rgba(248, 250, 252, 255), // White
    Rgba(24, 24, 27, 255),    // Black
];

pub struct Canvas {
    /// Original full-resolution pre-multiplied pixmap (never mutated).
    pub base_pix: Pixmap,
    pub crop: CropRect,
    pub annotations: Vec<Annotation>,
    pub active: Option<Annotation>,
    pub pending_crop: Option<(Pt, Pt)>,
    pub selected: Option<usize>,
    pub tool: Tool,
    pub color: Rgba,
    pub stroke_width: f32,
    pub font_size: f32,
    pub filled: bool,
    pub next_marker: u32,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    pub dirty_version: u64,
}

impl Canvas {
    pub fn new(base: RgbaImage, initial_tool: Tool) -> Self {
        let (w, h) = base.dimensions();
        let base_pix = rgba_to_pixmap(&base);
        drop(base);
        Self {
            base_pix,
            crop: CropRect::full(w, h),
            annotations: Vec::new(),
            active: None,
            pending_crop: None,
            selected: None,
            tool: initial_tool,
            color: PRESET_COLORS[0],
            stroke_width: 4.0,
            font_size: 24.0,
            filled: false,
            next_marker: 1,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty_version: 1,
        }
    }

    pub fn img_size(&self) -> (u32, u32) {
        (self.crop.w, self.crop.h)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn push_undo(&mut self) {
        if self.undo.len() >= MAX_HISTORY {
            self.undo.remove(0);
        }
        self.undo.push(Snapshot {
            annotations: self.annotations.clone(),
            crop: self.crop,
            next_marker: self.next_marker,
        });
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        self.redo.push(Snapshot {
            annotations: std::mem::replace(&mut self.annotations, prev.annotations),
            crop: std::mem::replace(&mut self.crop, prev.crop),
            next_marker: std::mem::replace(&mut self.next_marker, prev.next_marker),
        });
        self.selected = None;
        self.dirty_version += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot {
            annotations: std::mem::replace(&mut self.annotations, next.annotations),
            crop: std::mem::replace(&mut self.crop, next.crop),
            next_marker: std::mem::replace(&mut self.next_marker, next.next_marker),
        });
        self.selected = None;
        self.dirty_version += 1;
        true
    }

    pub fn commit_active(&mut self) {
        if let Some(ann) = self.active.take() {
            let keep = match &ann {
                Annotation::Brush { points, .. } | Annotation::Highlighter { points, .. } => !points.is_empty(),
                Annotation::Arrow { start, end, .. }
                | Annotation::Rect { start, end, .. }
                | Annotation::Ellipse { start, end, .. }
                | Annotation::Line { start, end, .. }
                | Annotation::Mosaic { start, end, .. }
                | Annotation::Blur { start, end, .. } => (end.x - start.x).hypot(end.y - start.y) >= 2.0,
                Annotation::Text { text, .. } => !text.trim().is_empty(),
                Annotation::Marker { .. } => true,
            };
            if keep {
                self.push_undo();
                self.annotations.push(ann);
                self.dirty_version += 1;
            }
        }
    }

    pub fn commit_crop(&mut self) -> bool {
        let Some((a, b)) = self.pending_crop.take() else {
            return false;
        };
        let (bw, bh) = (self.base_pix.width(), self.base_pix.height());
        // Convert crop-local pts into base image coords.
        let a_base = Pt::new(a.x + self.crop.x as f32, a.y + self.crop.y as f32);
        let b_base = Pt::new(b.x + self.crop.x as f32, b.y + self.crop.y as f32);
        if let Some(new_crop) = CropRect::from_pts(a_base, b_base, bw, bh) {
            self.push_undo();
            self.crop = new_crop;
            self.selected = None;
            self.dirty_version += 1;
            return true;
        }
        false
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some(idx) = self.selected.take() else {
            return false;
        };
        if idx < self.annotations.len() {
            self.push_undo();
            self.annotations.remove(idx);
            self.dirty_version += 1;
            return true;
        }
        false
    }

    pub fn hit_test(&self, base_pt: Pt, font: &FontFace) -> Option<usize> {
        for (i, ann) in self.annotations.iter().enumerate().rev() {
            if ann.hit_test(base_pt, font) {
                return Some(i);
            }
        }
        None
    }

    /// Render the cropped canvas + all committed & active annotations at full native resolution.
    pub fn render_cropped(&self, font: &FontFace, include_active: bool) -> Pixmap {
        let mut pix = Pixmap::new(self.crop.w.max(1), self.crop.h.max(1)).expect("pixmap");
        let bw = self.base_pix.width() as usize;
        let cw = self.crop.w as usize;
        let ch = self.crop.h as usize;
        let src = self.base_pix.data();
        let dst = pix.data_mut();
        for row in 0..ch {
            let sy = self.crop.y as usize + row;
            let s_off = (sy * bw + self.crop.x as usize) * 4;
            let d_off = row * cw * 4;
            dst[d_off..d_off + cw * 4].copy_from_slice(&src[s_off..s_off + cw * 4]);
        }

        let ox = -(self.crop.x as f32);
        let oy = -(self.crop.y as f32);
        let mut pm = pix.as_mut();
        for ann in &self.annotations {
            draw_annotation(&mut pm, ann, ox, oy, font);
        }
        if include_active && let Some(ann) = &self.active {
            draw_annotation(&mut pm, ann, ox, oy, font);
        }
        pix
    }

    /// Export final un-premultiplied RGBA image for saving / clipboard copy.
    pub fn render_export(&self, font: &FontFace) -> RgbaImage {
        let pix = self.render_cropped(font, false);
        pixmap_to_rgba(&pix)
    }
}

pub fn snap_angle(start: Pt, end: Pt) -> Pt {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let len = dx.hypot(dy);
    if len < 1e-3 {
        return end;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let ang = (dy.atan2(dx) / step).round() * step;
    Pt::new(start.x + len * ang.cos(), start.y + len * ang.sin())
}

pub fn snap_square(start: Pt, end: Pt) -> Pt {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let side = dx.abs().max(dy.abs());
    Pt::new(start.x + side * dx.signum(), start.y + side * dy.signum())
}

pub fn draw_annotation(pix: &mut PixmapMut<'_>, ann: &Annotation, ox: f32, oy: f32, font: &FontFace) {
    match ann {
        Annotation::Brush { points, color, width } => {
            draw_polyline(pix, points, ox, oy, *color, *width);
        }
        Annotation::Highlighter { points, color, width } => {
            let c = color.with_alpha(96);
            draw_polyline(pix, points, ox, oy, c, (*width * 3.5).max(16.0));
        }
        Annotation::Line { start, end, color, width } => {
            let mut pb = PathBuilder::new();
            pb.move_to(start.x + ox, start.y + oy);
            pb.line_to(end.x + ox, end.y + oy);
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(color.to_skia());
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Arrow { start, end, color, width } => {
            let sx = start.x + ox;
            let sy = start.y + oy;
            let ex = end.x + ox;
            let ey = end.y + oy;
            let dx = ex - sx;
            let dy = ey - sy;
            let len = dx.hypot(dy);
            if len < 1.0 {
                return;
            }
            let head_len = (*width * 3.6).clamp(14.0, 34.0).min(len * 0.65);
            let head_w = head_len * 0.52;
            let ux = dx / len;
            let uy = dy / len;
            let px = -uy;
            let py = ux;

            let base_x = ex - ux * head_len * 0.82;
            let base_y = ey - uy * head_len * 0.82;

            let mut paint = Paint::default();
            paint.set_color(color.to_skia());
            paint.anti_alias = true;

            // Shaft (stops cleanly at head base)
            let mut shaft = PathBuilder::new();
            shaft.move_to(sx, sy);
            shaft.line_to(base_x, base_y);
            if let Some(path) = shaft.finish() {
                let stroke = Stroke {
                    width: *width,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }

            // Filled crisp arrowhead
            let mut head = PathBuilder::new();
            head.move_to(ex, ey);
            head.line_to(ex - ux * head_len + px * head_w, ey - uy * head_len + py * head_w);
            head.line_to(base_x, base_y);
            head.line_to(ex - ux * head_len - px * head_w, ey - uy * head_len - py * head_w);
            head.close();
            if let Some(path) = head.finish() {
                pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        Annotation::Rect { start, end, color, width, filled } => {
            let x = start.x.min(end.x) + ox;
            let y = start.y.min(end.y) + oy;
            let w = (end.x - start.x).abs();
            let h = (end.y - start.y).abs();
            if let Some(rect) = Rect::from_xywh(x, y, w.max(0.5), h.max(0.5)) {
                let path = PathBuilder::from_rect(rect);
                let mut paint = Paint::default();
                paint.anti_alias = true;
                if *filled {
                    paint.set_color(color.with_alpha(64).to_skia());
                    pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
                paint.set_color(color.to_skia());
                let stroke = Stroke {
                    width: *width,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Ellipse { start, end, color, width, filled } => {
            let x = start.x.min(end.x) + ox;
            let y = start.y.min(end.y) + oy;
            let w = (end.x - start.x).abs();
            let h = (end.y - start.y).abs();
            if let Some(rect) = Rect::from_xywh(x, y, w.max(0.5), h.max(0.5))
                && let Some(path) = PathBuilder::from_oval(rect)
            {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                if *filled {
                    paint.set_color(color.with_alpha(64).to_skia());
                    pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
                paint.set_color(color.to_skia());
                let stroke = Stroke {
                    width: *width,
                    ..Stroke::default()
                };
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Mosaic { start, end, block } => {
            apply_mosaic(pix, start.x + ox, start.y + oy, end.x + ox, end.y + oy, (*block).max(4));
        }
        Annotation::Blur { start, end, radius } => {
            apply_box_blur(pix, start.x + ox, start.y + oy, end.x + ox, end.y + oy, (*radius).max(2));
        }
        Annotation::Marker { pos, number, color, radius } => {
            let cx = pos.x + ox;
            let cy = pos.y + oy;
            if let Some(path) = PathBuilder::from_circle(cx, cy, *radius) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(color.to_skia());
                pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                // Crisp outer ring for contrast on similar backgrounds
                paint.set_color(Rgba(255, 255, 255, 220).to_skia());
                let stroke = Stroke { width: 2.0, ..Stroke::default() };
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            let luma = (color.0 as u32 * 299 + color.1 as u32 * 587 + color.2 as u32 * 114) / 1000;
            let fg = if luma > 160 { Rgba::rgb(20, 20, 24) } else { Rgba::rgb(255, 255, 255) };
            let txt = number.to_string();
            let sz = if *number >= 10 { *radius * 1.15 } else { *radius * 1.35 };
            font.draw_centered(pix, &txt, cx, cy, sz, fg);
        }
        Annotation::Text { pos, text, color, size, with_bg } => {
            let x = pos.x + ox;
            let y = pos.y + oy;
            if *with_bg && !text.is_empty() {
                let (tw, th) = font.measure(text, *size);
                let luma = (color.0 as u32 * 299 + color.1 as u32 * 587 + color.2 as u32 * 114) / 1000;
                let bg = if luma > 120 { Rgba(18, 20, 24, 185) } else { Rgba(248, 250, 252, 200) };
                fill_rounded_rect(pix, x - 6.0, y - 4.0, tw + 12.0, th + 8.0, 6.0, bg);
            }
            font.draw(pix, text, x, y, *size, *color);
        }
    }
}

fn draw_polyline(pix: &mut PixmapMut<'_>, points: &[Pt], ox: f32, oy: f32, color: Rgba, width: f32) {
    if points.is_empty() {
        return;
    }
    let mut paint = Paint::default();
    paint.set_color(color.to_skia());
    paint.anti_alias = true;
    if points.len() == 1 {
        if let Some(path) = PathBuilder::from_circle(points[0].x + ox, points[0].y + oy, width * 0.5) {
            pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].x + ox, points[0].y + oy);
    if points.len() == 2 {
        pb.line_to(points[1].x + ox, points[1].y + oy);
    } else {
        for i in 1..points.len() - 1 {
            let mid_x = (points[i].x + points[i + 1].x) * 0.5 + ox;
            let mid_y = (points[i].y + points[i + 1].y) * 0.5 + oy;
            pb.quad_to(points[i].x + ox, points[i].y + oy, mid_x, mid_y);
        }
        let last = points[points.len() - 1];
        pb.line_to(last.x + ox, last.y + oy);
    }
    if let Some(path) = pb.finish() {
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

pub fn fill_rounded_rect(pix: &mut PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgba) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn stroke_rounded_rect(pix: &mut PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, color: Rgba) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        let stroke = Stroke { width, ..Stroke::default() };
        pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = r * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn clamp_region(pix: &PixmapMut<'_>, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<(usize, usize, usize, usize)> {
    let pw = pix.width() as f32;
    let ph = pix.height() as f32;
    let rx0 = x0.min(x1).clamp(0.0, pw).floor() as usize;
    let ry0 = y0.min(y1).clamp(0.0, ph).floor() as usize;
    let rx1 = x0.max(x1).clamp(0.0, pw).ceil() as usize;
    let ry1 = y0.max(y1).clamp(0.0, ph).ceil() as usize;
    if rx1 > rx0 && ry1 > ry0 {
        Some((rx0, ry0, rx1, ry1))
    } else {
        None
    }
}

fn apply_mosaic(pix: &mut PixmapMut<'_>, x0: f32, y0: f32, x1: f32, y1: f32, block: u32) {
    let Some((rx0, ry0, rx1, ry1)) = clamp_region(pix, x0, y0, x1, y1) else {
        return;
    };
    let pw = pix.width() as usize;
    let b = block as usize;
    let data = pix.data_mut();
    let mut by = ry0;
    while by < ry1 {
        let by_end = (by + b).min(ry1);
        let mut bx = rx0;
        while bx < rx1 {
            let bx_end = (bx + b).min(rx1);
            let (mut sr, mut sg, mut sb, mut sa, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in by..by_end {
                for x in bx..bx_end {
                    let i = (y * pw + x) * 4;
                    sr += data[i] as u64;
                    sg += data[i + 1] as u64;
                    sb += data[i + 2] as u64;
                    sa += data[i + 3] as u64;
                    n += 1;
                }
            }
            if n > 0 {
                let (r, g, bl, a) = ((sr / n) as u8, (sg / n) as u8, (sb / n) as u8, (sa / n) as u8);
                for y in by..by_end {
                    for x in bx..bx_end {
                        let i = (y * pw + x) * 4;
                        data[i] = r;
                        data[i + 1] = g;
                        data[i + 2] = bl;
                        data[i + 3] = a;
                    }
                }
            }
            bx = bx_end;
        }
        by = by_end;
    }
}

/// 2-pass separable box blur on the specified region (fast Gaussian approximation).
fn apply_box_blur(pix: &mut PixmapMut<'_>, x0: f32, y0: f32, x1: f32, y1: f32, radius: u32) {
    let Some((rx0, ry0, rx1, ry1)) = clamp_region(pix, x0, y0, x1, y1) else {
        return;
    };
    let pw = pix.width() as usize;
    let rw = rx1 - rx0;
    let rh = ry1 - ry0;
    let r = (radius as usize).min(24).max(1);
    let data = pix.data_mut();

    let mut buf = vec![0u8; rw * rh * 4];
    for y in 0..rh {
        let s = ((ry0 + y) * pw + rx0) * 4;
        let d = y * rw * 4;
        buf[d..d + rw * 4].copy_from_slice(&data[s..s + rw * 4]);
    }
    let mut tmp = vec![0u8; rw * rh * 4];

    for _ in 0..2 {
        // Horizontal pass: buf -> tmp
        for y in 0..rh {
            let row = y * rw * 4;
            for x in 0..rw {
                let x_start = x.saturating_sub(r);
                let x_end = (x + r + 1).min(rw);
                let count = (x_end - x_start) as u32;
                let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
                for k in x_start..x_end {
                    let i = row + k * 4;
                    sr += buf[i] as u32;
                    sg += buf[i + 1] as u32;
                    sb += buf[i + 2] as u32;
                    sa += buf[i + 3] as u32;
                }
                let o = row + x * 4;
                tmp[o] = (sr / count) as u8;
                tmp[o + 1] = (sg / count) as u8;
                tmp[o + 2] = (sb / count) as u8;
                tmp[o + 3] = (sa / count) as u8;
            }
        }
        // Vertical pass: tmp -> buf
        for x in 0..rw {
            for y in 0..rh {
                let y_start = y.saturating_sub(r);
                let y_end = (y + r + 1).min(rh);
                let count = (y_end - y_start) as u32;
                let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
                for k in y_start..y_end {
                    let i = (k * rw + x) * 4;
                    sr += tmp[i] as u32;
                    sg += tmp[i + 1] as u32;
                    sb += tmp[i + 2] as u32;
                    sa += tmp[i + 3] as u32;
                }
                let o = (y * rw + x) * 4;
                buf[o] = (sr / count) as u8;
                buf[o + 1] = (sg / count) as u8;
                buf[o + 2] = (sb / count) as u8;
                buf[o + 3] = (sa / count) as u8;
            }
        }
    }

    for y in 0..rh {
        let s = y * rw * 4;
        let d = ((ry0 + y) * pw + rx0) * 4;
        data[d..d + rw * 4].copy_from_slice(&buf[s..s + rw * 4]);
    }
}

fn dist_to_segment(p: Pt, a: Pt, b: Pt) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let l2 = dx * dx + dy * dy;
    if l2 < 1e-6 {
        return (p.x - a.x).hypot(p.y - a.y);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0);
    (p.x - (a.x + t * dx)).hypot(p.y - (a.y + t * dy))
}

fn rgba_to_pixmap(img: &RgbaImage) -> Pixmap {
    let (w, h) = img.dimensions();
    let mut pix = Pixmap::new(w.max(1), h.max(1)).expect("pixmap");
    let dst = pix.data_mut();
    for (s, d) in img.as_raw().chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = s[3] as u16;
        d[0] = ((s[0] as u16 * a + 127) / 255) as u8;
        d[1] = ((s[1] as u16 * a + 127) / 255) as u8;
        d[2] = ((s[2] as u16 * a + 127) / 255) as u8;
        d[3] = s[3];
    }
    pix
}

fn pixmap_to_rgba(pix: &Pixmap) -> RgbaImage {
    let (w, h) = (pix.width(), pix.height());
    let mut out = vec![0u8; (w * h * 4) as usize];
    for (s, d) in pix.data().chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        let a = s[3];
        if a == 0 {
            d.copy_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            d.copy_from_slice(s);
        } else {
            let af = 255.0 / a as f32;
            d[0] = (s[0] as f32 * af).round().min(255.0) as u8;
            d[1] = (s[1] as f32 * af).round().min(255.0) as u8;
            d[2] = (s[2] as f32 * af).round().min(255.0) as u8;
            d[3] = a;
        }
    }
    RgbaImage::from_raw(w, h, out).expect("rgba image")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_and_crop_work() {
        let img = RgbaImage::from_pixel(200, 120, image::Rgba([40, 50, 60, 255]));
        let mut c = Canvas::new(img, Tool::Brush);
        assert_eq!(c.tool, Tool::Brush);
        assert!(!c.can_undo());

        c.active = Some(Annotation::Arrow {
            start: Pt::new(10.0, 10.0),
            end: Pt::new(80.0, 60.0),
            color: PRESET_COLORS[0],
            width: 4.0,
        });
        c.commit_active();
        assert_eq!(c.annotations.len(), 1);
        assert!(c.can_undo());

        c.pending_crop = Some((Pt::new(10.0, 10.0), Pt::new(110.0, 90.0)));
        assert!(c.commit_crop());
        assert_eq!(c.img_size(), (100, 80));

        assert!(c.undo());
        assert_eq!(c.img_size(), (200, 120));
        assert!(c.redo());
        assert_eq!(c.img_size(), (100, 80));

        let font = FontFace::load_system();
        let exported = c.render_export(&font);
        assert_eq!(exported.dimensions(), (100, 80));
    }
}
