use std::rc::Rc;

use crate::ffi::{Context, Surface, measure_text_standalone};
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
    pub x: f64,
    pub y: f64,
}

impl Pt {
    pub fn new(x: f64, y: f64) -> Self {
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
        let x0 = a.x.min(b.x).clamp(0.0, max_w as f64).round() as u32;
        let y0 = a.y.min(b.y).clamp(0.0, max_h as f64).round() as u32;
        let x1 = a.x.max(b.x).clamp(0.0, max_w as f64).round() as u32;
        let y1 = a.y.max(b.y).clamp(0.0, max_h as f64).round() as u32;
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
        width: f64,
    },
    Highlighter {
        points: Vec<Pt>,
        color: Rgba,
        width: f64,
    },
    Arrow {
        start: Pt,
        end: Pt,
        color: Rgba,
        width: f64,
    },
    Rect {
        start: Pt,
        end: Pt,
        color: Rgba,
        width: f64,
        filled: bool,
    },
    Ellipse {
        start: Pt,
        end: Pt,
        color: Rgba,
        width: f64,
        filled: bool,
    },
    Line {
        start: Pt,
        end: Pt,
        color: Rgba,
        width: f64,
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
        radius: f64,
    },
    Text {
        pos: Pt,
        text: String,
        color: Rgba,
        size: f64,
        with_bg: bool,
    },
}

impl Annotation {
    pub fn bounds(&self, font_family: &str) -> (f64, f64, f64, f64) {
        match self {
            Annotation::Brush { points, width, .. } | Annotation::Highlighter { points, width, .. } => {
                if points.is_empty() {
                    return (0.0, 0.0, 0.0, 0.0);
                }
                let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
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
                let (w, h) = measure_text_standalone(if text.is_empty() { " " } else { text }, font_family, *size);
                (pos.x - 6.0, pos.y - 4.0, pos.x + w.max(24.0) + 6.0, pos.y + h + 4.0)
            }
        }
    }

    pub fn hit_test(&self, p: Pt, font_family: &str) -> bool {
        let (x0, y0, x1, y1) = self.bounds(font_family);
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
                    || points.first().is_some_and(|&q| (p.x - q.x).hypot(p.y - q.y) <= tol)
            }
            Annotation::Marker { pos, radius, .. } => (p.x - pos.x).hypot(p.y - pos.y) <= *radius + 4.0,
            _ => true,
        }
    }

    pub fn translate(&mut self, dx: f64, dy: f64) {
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

// Snapshots share committed strokes and text. Only a moved annotation is copied.
struct Snapshot {
    annotations: Vec<Rc<Annotation>>,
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
    pub base: Surface,
    pub crop: CropRect,
    pub annotations: Vec<Rc<Annotation>>,
    pub active: Option<Annotation>,
    pub pending_crop: Option<(Pt, Pt)>,
    pub selected: Option<usize>,
    pub tool: Tool,
    pub color: Rgba,
    pub stroke_width: f64,
    pub font_size: f64,
    pub filled: bool,
    pub next_marker: u32,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Canvas {
    pub fn new(base: Surface, initial_tool: Tool) -> Self {
        let (w, h) = (base.width(), base.height());
        Self {
            base,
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
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(Snapshot {
            annotations: std::mem::replace(&mut self.annotations, prev.annotations),
            crop: std::mem::replace(&mut self.crop, prev.crop),
            next_marker: std::mem::replace(&mut self.next_marker, prev.next_marker),
        });
        self.selected = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(Snapshot {
            annotations: std::mem::replace(&mut self.annotations, next.annotations),
            crop: std::mem::replace(&mut self.crop, next.crop),
            next_marker: std::mem::replace(&mut self.next_marker, next.next_marker),
        });
        self.selected = None;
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
                self.annotations.push(Rc::new(ann));
            }
        }
    }

    pub fn commit_crop(&mut self) -> bool {
        let Some((a, b)) = self.pending_crop.take() else { return false };
        let (bw, bh) = (self.base.width(), self.base.height());
        let a_base = Pt::new(a.x + self.crop.x as f64, a.y + self.crop.y as f64);
        let b_base = Pt::new(b.x + self.crop.x as f64, b.y + self.crop.y as f64);
        if let Some(new_crop) = CropRect::from_pts(a_base, b_base, bw, bh) {
            self.push_undo();
            self.crop = new_crop;
            self.selected = None;
            return true;
        }
        false
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some(idx) = self.selected.take() else { return false };
        if idx < self.annotations.len() {
            self.push_undo();
            self.annotations.remove(idx);
            return true;
        }
        false
    }

    pub fn hit_test(&self, base_pt: Pt, font_family: &str) -> Option<usize> {
        for (i, ann) in self.annotations.iter().enumerate().rev() {
            if ann.hit_test(base_pt, font_family) {
                return Some(i);
            }
        }
        None
    }

    /// The unmodified image is already a valid full-resolution render.
    pub fn committed<'a>(&'a self, cache: &'a mut Option<Surface>, font: &str) -> &'a Surface {
        if self.annotations.is_empty() && self.crop == CropRect::full(self.base.width(), self.base.height()) {
            return &self.base;
        }
        cache.get_or_insert_with(|| self.render_cropped(font))
    }

    /// Render the cropped image + committed annotations into a full-res Cairo Surface.
    pub fn render_cropped(&self, font_family: &str) -> Surface {
        let mut surf = Surface::new(self.crop.w.max(1), self.crop.h.max(1)).expect("render surface");
        let bw = self.base.stride();
        let cw = self.crop.w as usize;
        let ch = self.crop.h as usize;
        let dst_stride = surf.stride();
        let src = self.base.data();
        let dst = surf.data_mut();
        for row in 0..ch {
            let sy = self.crop.y as usize + row;
            let s_off = sy * bw + self.crop.x as usize * 4;
            let d_off = row * dst_stride;
            dst[d_off..d_off + cw * 4].copy_from_slice(&src[s_off..s_off + cw * 4]);
        }
        surf.mark_dirty();

        let ox = -(self.crop.x as f64);
        let oy = -(self.crop.y as f64);
        for ann in &self.annotations {
            draw_annotation(&mut surf, ann, ox, oy, font_family);
        }
        surf
    }
}

/// One scratch image per drag. Never paint a preview into the export cache.
pub struct Preview {
    image: Surface,
    damage: Option<(usize, usize, usize, usize)>,
}

impl Preview {
    pub fn new(source: &Surface) -> Self {
        Self { image: source.clone_surface(), damage: None }
    }

    pub fn draw(&mut self, source: &Surface, active: &Annotation, crop: CropRect, font: &str) -> &Surface {
        // Restore only the last preview's footprint, including antialiased edges.
        if let Some((x0, y0, x1, y1)) = self.damage {
            let src = source.data();
            let stride = source.stride();
            debug_assert_eq!(self.image.stride(), stride);
            let dst = self.image.data_mut();
            for y in y0..y1 {
                let range = y * stride + x0 * 4..y * stride + x1 * 4;
                dst[range.clone()].copy_from_slice(&src[range]);
            }
            self.image.mark_dirty();
        }
        let (ox, oy) = (-(crop.x as f64), -(crop.y as f64));
        let (x0, y0, x1, y1) = active.bounds(font);
        // Hit-test bounds omit the wide highlighter stroke and arrow wings.
        let pad = match active {
            Annotation::Highlighter { width, .. } => (width * 1.75).max(8.0),
            Annotation::Arrow { width, .. } => (width * 2.0).max(16.0),
            _ => 0.0,
        } + 2.0;
        self.damage = clamp_region(source, x0 + ox - pad, y0 + oy - pad, x1 + ox + pad, y1 + oy + pad);
        draw_annotation(&mut self.image, active, ox, oy, font);
        &self.image
    }
}

pub fn snap_angle(start: Pt, end: Pt) -> Pt {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let len = dx.hypot(dy);
    if len < 1e-3 {
        return end;
    }
    let step = std::f64::consts::FRAC_PI_4;
    let ang = (dy.atan2(dx) / step).round() * step;
    Pt::new(start.x + len * ang.cos(), start.y + len * ang.sin())
}

pub fn snap_square(start: Pt, end: Pt) -> Pt {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let side = dx.abs().max(dy.abs());
    Pt::new(start.x + side * dx.signum(), start.y + side * dy.signum())
}

pub fn draw_annotation(surf: &mut Surface, ann: &Annotation, ox: f64, oy: f64, font_family: &str) {
    match ann {
        Annotation::Mosaic { start, end, block } => {
            apply_mosaic(surf, start.x + ox, start.y + oy, end.x + ox, end.y + oy, (*block).max(4));
            return;
        }
        Annotation::Blur { start, end, radius } => {
            apply_box_blur(surf, start.x + ox, start.y + oy, end.x + ox, end.y + oy, (*radius).max(2));
            return;
        }
        _ => {}
    }

    let cr = surf.context();
    match ann {
        Annotation::Brush { points, color, width } => {
            draw_polyline(&cr, points, ox, oy, *color, *width);
        }
        Annotation::Highlighter { points, color, width } => {
            draw_polyline(&cr, points, ox, oy, color.with_alpha(96), (*width * 3.5).max(16.0));
        }
        Annotation::Line { start, end, color, width } => {
            cr.set_color(*color);
            cr.set_line_width(*width);
            cr.set_round_caps();
            cr.move_to(start.x + ox, start.y + oy);
            cr.line_to(end.x + ox, end.y + oy);
            cr.stroke();
        }
        Annotation::Arrow { start, end, color, width } => {
            let (sx, sy) = (start.x + ox, start.y + oy);
            let (ex, ey) = (end.x + ox, end.y + oy);
            let (dx, dy) = (ex - sx, ey - sy);
            let len = dx.hypot(dy);
            if len < 1.0 {
                return;
            }
            let (ux, uy) = (dx / len, dy / len);
            let (px, py) = (-uy, ux);
            let angle = dy.atan2(dx);

            // Scale arrowhead proportionally with stroke width so thick arrows remain crisp and unmistakable.
            let head_len = (*width * 3.4).max(16.0).min(len * 0.62);
            let head_half_w = (head_len * 0.55).max((*width * 1.45).min(len * 0.42));
            let neck_dist = head_len * 0.78;
            let shaft_len = (len - neck_dist).max(0.0);
            let neck_half_w = (*width * 0.5).min(head_half_w * 0.48);
            let tail_r = (*width * 0.36).max(1.0).min(neck_half_w);

            let (nx, ny) = (ex - ux * neck_dist, ey - uy * neck_dist);
            let (wx1, wy1) = (ex - ux * head_len + px * head_half_w, ey - uy * head_len + py * head_half_w);
            let (wx2, wy2) = (ex - ux * head_len - px * head_half_w, ey - uy * head_len - py * head_half_w);

            cr.set_color(*color);
            cr.new_path();
            cr.move_to(ex, ey);
            cr.line_to(wx1, wy1);
            cr.line_to(nx + px * neck_half_w, ny + py * neck_half_w);
            if shaft_len > 0.5 {
                cr.arc(sx, sy, tail_r, angle + std::f64::consts::FRAC_PI_2, angle + std::f64::consts::PI * 1.5);
            }
            cr.line_to(nx - px * neck_half_w, ny - py * neck_half_w);
            cr.line_to(wx2, wy2);
            cr.close_path();
            cr.fill();
        }
        Annotation::Rect { start, end, color, width, filled } => {
            let x = start.x.min(end.x) + ox;
            let y = start.y.min(end.y) + oy;
            let w = (end.x - start.x).abs();
            let h = (end.y - start.y).abs();
            cr.rectangle(x, y, w.max(0.5), h.max(0.5));
            if *filled {
                cr.set_color(color.with_alpha(64));
                cr.fill_preserve();
            }
            cr.set_color(*color);
            cr.set_line_width(*width);
            cr.set_round_caps();
            cr.stroke();
        }
        Annotation::Ellipse { start, end, color, width, filled } => {
            let cx = (start.x + end.x) * 0.5 + ox;
            let cy = (start.y + end.y) * 0.5 + oy;
            let rx = ((end.x - start.x).abs() * 0.5).max(0.5);
            let ry = ((end.y - start.y).abs() * 0.5).max(0.5);
            cr.save();
            cr.translate(cx, cy);
            cr.scale(rx, ry);
            cr.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
            cr.restore();
            if *filled {
                cr.set_color(color.with_alpha(64));
                cr.fill_preserve();
            }
            cr.set_color(*color);
            cr.set_line_width(*width);
            cr.stroke();
        }
        Annotation::Marker { pos, number, color, radius } => {
            let (cx, cy) = (pos.x + ox, pos.y + oy);
            cr.arc(cx, cy, *radius, 0.0, std::f64::consts::TAU);
            cr.set_color(*color);
            cr.fill_preserve();
            cr.set_color(Rgba(255, 255, 255, 220));
            cr.set_line_width(2.0);
            cr.stroke();
            let luma = (color.0 as u32 * 299 + color.1 as u32 * 587 + color.2 as u32 * 114) / 1000;
            let fg = if luma > 160 { Rgba::rgb(20, 20, 24) } else { Rgba::rgb(255, 255, 255) };
            let txt = number.to_string();
            let sz = if *number >= 10 { *radius * 1.05 } else { *radius * 1.25 };
            cr.draw_text_centered(&txt, cx, cy, font_family, sz, fg);
        }
        Annotation::Text { pos, text, color, size, with_bg } => {
            let (x, y) = (pos.x + ox, pos.y + oy);
            if *with_bg && !text.is_empty() {
                let (tw, th) = cr.measure_text(text, font_family, *size);
                let luma = (color.0 as u32 * 299 + color.1 as u32 * 587 + color.2 as u32 * 114) / 1000;
                let bg = if luma > 120 { Rgba(18, 20, 24, 190) } else { Rgba(248, 250, 252, 205) };
                cr.fill_rounded_rect(x - 6.0, y - 4.0, tw + 12.0, th + 8.0, 6.0, bg);
            }
            cr.draw_text(text, x, y, font_family, *size, *color);
        }
        Annotation::Mosaic { .. } | Annotation::Blur { .. } => {}
    }
}

fn draw_polyline(cr: &Context, points: &[Pt], ox: f64, oy: f64, color: Rgba, width: f64) {
    if points.is_empty() {
        return;
    }
    cr.set_color(color);
    if points.len() == 1 {
        cr.arc(points[0].x + ox, points[0].y + oy, width * 0.5, 0.0, std::f64::consts::TAU);
        cr.fill();
        return;
    }
    cr.set_line_width(width);
    cr.set_round_caps();
    cr.move_to(points[0].x + ox, points[0].y + oy);
    if points.len() == 2 {
        cr.line_to(points[1].x + ox, points[1].y + oy);
    } else {
        for i in 1..points.len() - 1 {
            let p0 = points[i - 1];
            let p1 = points[i];
            let p2 = points[i + 1];
            let mid_x = (p1.x + p2.x) * 0.5 + ox;
            let mid_y = (p1.y + p2.y) * 0.5 + oy;
            let cx1 = (p0.x + p1.x) * 0.5 + ox;
            let cy1 = (p0.y + p1.y) * 0.5 + oy;
            // Convert quadratic (cx1,cy1)->(p1)->(mid) to smooth cubic
            let c1x = cx1 + (2.0 / 3.0) * (p1.x + ox - cx1);
            let c1y = cy1 + (2.0 / 3.0) * (p1.y + oy - cy1);
            let c2x = mid_x + (2.0 / 3.0) * (p1.x + ox - mid_x);
            let c2y = mid_y + (2.0 / 3.0) * (p1.y + oy - mid_y);
            cr.curve_to(c1x, c1y, c2x, c2y, mid_x, mid_y);
        }
        let last = points[points.len() - 1];
        cr.line_to(last.x + ox, last.y + oy);
    }
    cr.stroke();
}

fn clamp_region(surf: &Surface, x0: f64, y0: f64, x1: f64, y1: f64) -> Option<(usize, usize, usize, usize)> {
    let pw = surf.width() as f64;
    let ph = surf.height() as f64;
    let rx0 = x0.min(x1).clamp(0.0, pw).floor() as usize;
    let ry0 = y0.min(y1).clamp(0.0, ph).floor() as usize;
    let rx1 = x0.max(x1).clamp(0.0, pw).ceil() as usize;
    let ry1 = y0.max(y1).clamp(0.0, ph).ceil() as usize;
    if rx1 > rx0 && ry1 > ry0 { Some((rx0, ry0, rx1, ry1)) } else { None }
}

fn apply_mosaic(surf: &mut Surface, x0: f64, y0: f64, x1: f64, y1: f64, block: u32) {
    let Some((rx0, ry0, rx1, ry1)) = clamp_region(surf, x0, y0, x1, y1) else { return };
    let stride = surf.stride();
    let b = block as usize;
    let data = surf.data_mut();
    let mut by = ry0;
    while by < ry1 {
        let by_end = (by + b).min(ry1);
        let mut bx = rx0;
        while bx < rx1 {
            let bx_end = (bx + b).min(rx1);
            let (mut s0, mut s1, mut s2, mut s3, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in by..by_end {
                let row = y * stride;
                for x in bx..bx_end {
                    let i = row + x * 4;
                    s0 += data[i] as u64;
                    s1 += data[i + 1] as u64;
                    s2 += data[i + 2] as u64;
                    s3 += data[i + 3] as u64;
                    n += 1;
                }
            }
            if n > 0 {
                let (c0, c1, c2, c3) = ((s0 / n) as u8, (s1 / n) as u8, (s2 / n) as u8, (s3 / n) as u8);
                for y in by..by_end {
                    let row = y * stride;
                    for x in bx..bx_end {
                        let i = row + x * 4;
                        data[i] = c0;
                        data[i + 1] = c1;
                        data[i + 2] = c2;
                        data[i + 3] = c3;
                    }
                }
            }
            bx = bx_end;
        }
        by = by_end;
    }
    surf.mark_dirty();
}

fn apply_box_blur(surf: &mut Surface, x0: f64, y0: f64, x1: f64, y1: f64, radius: u32) {
    let Some((rx0, ry0, rx1, ry1)) = clamp_region(surf, x0, y0, x1, y1) else { return };
    let stride = surf.stride();
    let rw = rx1 - rx0;
    let rh = ry1 - ry0;
    let r = (radius as usize).clamp(1, 24);
    let data = surf.data_mut();

    // Keep only the horizontally filtered rows still needed by the vertical
    // window. Each source row is read before its pixels are overwritten.
    let window = 2 * r + 1;
    let mut rows = vec![[0u8; 4]; rw * window];
    let mut columns = vec![[0u32; 4]; rw];
    for _ in 0..2 {
        columns.fill([0; 4]);
        for next_y in 0..rh + r {
            let slot = (next_y % window) * rw;
            let row = &mut rows[slot..slot + rw];
            if next_y >= window {
                for (sum, pixel) in columns.iter_mut().zip(row.iter()) {
                    for c in 0..4 {
                        sum[c] -= pixel[c] as u32;
                    }
                }
            }
            if next_y < rh {
                let start = (ry0 + next_y) * stride + rx0 * 4;
                let src = &data[start..start + rw * 4];
                let mut sum = [0u32; 4];
                for next_x in 0..rw + r {
                    if next_x >= window {
                        let i = (next_x - window) * 4;
                        for c in 0..4 {
                            sum[c] -= src[i + c] as u32;
                        }
                    }
                    if next_x < rw {
                        for c in 0..4 {
                            sum[c] += src[next_x * 4 + c] as u32;
                        }
                    }
                    if next_x >= r {
                        let x = next_x - r;
                        let count = ((next_x + 1).min(rw) - x.saturating_sub(r)) as u32;
                        // Truncate after each axis, exactly as in the two-pass box filter.
                        row[x] = sum.map(|v| (v / count) as u8);
                        for c in 0..4 {
                            columns[x][c] += row[x][c] as u32;
                        }
                    }
                }
            }
            if next_y >= r {
                let y = next_y - r;
                let count = ((next_y + 1).min(rh) - y.saturating_sub(r)) as u32;
                let start = (ry0 + y) * stride + rx0 * 4;
                let dst = &mut data[start..start + rw * 4];
                for (pixel, sum) in dst.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                    *pixel = sum.map(|v| (v / count) as u8);
                }
            }
        }
    }
    surf.mark_dirty();
}

fn dist_to_segment(p: Pt, a: Pt, b: Pt) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let l2 = dx * dx + dy * dy;
    if l2 < 1e-6 {
        return (p.x - a.x).hypot(p.y - a.y);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0);
    (p.x - (a.x + t * dx)).hypot(p.y - (a.y + t * dy))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_matches_naive_filter_including_edges_and_alpha() {
        for (w, h, r) in [(1, 3, 24), (19, 1, 2), (8, 7, 4), (61, 57, 24), (31, 27, 1)] {
            let mut surf = Surface::new(w + 4, h + 4).unwrap();
            let stride = surf.stride();
            for (i, byte) in surf.data_mut().iter_mut().enumerate() {
                *byte = (i * 137 + i / 17) as u8;
            }
            surf.mark_dirty();
            let mut expected = surf.data().to_vec();
            let (w, h) = (w as usize, h as usize);
            for horizontal in [true, false, true, false] {
                let src = expected.clone();
                let (lines, length, step, across) = if horizontal {
                    (h, w, 4, stride)
                } else {
                    (w, h, stride, 4)
                };
                for line in 0..lines {
                    for i in 0..length {
                        let range = i.saturating_sub(r)..(i + r + 1).min(length);
                        for c in 0..4 {
                            let base = 2 * stride + 8 + line * across + c;
                            let sum: usize = range.clone().map(|j| src[base + j * step] as usize).sum();
                            expected[base + i * step] = (sum / range.len()) as u8;
                        }
                    }
                }
            }
            apply_box_blur(&mut surf, 2., 2., w as f64 + 2., h as f64 + 2., r as u32);
            assert_eq!(surf.data(), expected);
        }
    }

    #[test]
    fn drag_preview_restores_previous_pixels_without_changing_source() {
        let mut src = Surface::new(320, 180).unwrap();
        for (i, b) in src.data_mut().iter_mut().enumerate() {
            *b = if i % 4 == 3 { 255 } else { (i * 37) as u8 };
        }
        src.mark_dirty();
        let original = src.data().to_vec();
        let crop = CropRect { x: 13, y: 19, w: 320, h: 180 };
        let mut preview = Preview::new(&src);
        let start = Pt::new(43.5, 67.);
        let end = Pt::new(210., 158.);
        let color = PRESET_COLORS[0];
        for ann in [
            Annotation::Highlighter { points: vec![start, end], color, width: 33. },
            Annotation::Arrow { start: end, end: start, color, width: 40. },
            Annotation::Blur { start, end, radius: 8 },
            Annotation::Mosaic { start, end, block: 7 },
            Annotation::Brush { points: vec![Pt::new(329., 23.)], color, width: 8. },
        ] {
            let mut expected = src.clone_surface();
            draw_annotation(&mut expected, &ann, -13., -19., "Sans");
            let actual = preview.draw(&src, &ann, crop, "Sans");
            assert!(actual.data() == expected.data(), "stale pixels after {ann:?}");
            assert!(src.data() == original);
        }
    }

    #[test]
    fn undo_redo_and_crop_work() {
        let surf = Surface::new(200, 120).unwrap();
        let mut c = Canvas::new(surf, Tool::Brush);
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

        let exported = c.render_cropped("Sans");
        assert_eq!((exported.width(), exported.height()), (100, 80));
        assert!(!exported.to_png_bytes().unwrap().is_empty());
    }
}
