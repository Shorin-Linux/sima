use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Rect, Stroke, Transform,
};

use crate::canvas::{
    Canvas, PRESET_COLORS, Tool, fill_rounded_rect, stroke_rounded_rect,
};
use crate::font::FontFace;
use crate::theme::{Rgba, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    Tool(Tool),
    Color(usize),
    CycleWidth,
    ToggleFill,
    Undo,
    Redo,
    Copy,
    Save,
}

#[derive(Clone, Debug)]
pub struct HitBox {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub action: UiAction,
    pub tip: &'static str,
    pub enabled: bool,
}

impl HitBox {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

pub struct ToolbarLayout {
    pub bar_x: f32,
    pub bar_y: f32,
    pub bar_w: f32,
    pub bar_h: f32,
    pub items: Vec<HitBox>,
    pub dividers: Vec<f32>,
}

impl ToolbarLayout {
    pub fn build(win_w: f32, win_h: f32, can_undo: bool, can_redo: bool) -> Self {
        let btn = 32.0;
        let gap = 3.0;
        let pad_x = 10.0;
        let div_gap = 7.0;
        let bar_h = 44.0;

        let mut items = Vec::with_capacity(26);
        let mut dividers = Vec::new();
        let mut cx = pad_x;

        // 12 tools
        for &t in &Tool::ALL {
            items.push(HitBox {
                x: cx,
                y: (bar_h - btn) * 0.5,
                w: btn,
                h: btn,
                action: UiAction::Tool(t),
                tip: t.label(),
                enabled: true,
            });
            cx += btn + gap;
        }
        cx -= gap;

        // Divider 1
        cx += div_gap;
        dividers.push(cx);
        cx += 1.0 + div_gap;

        // 7 preset colors
        let sw_w = 22.0;
        for i in 0..PRESET_COLORS.len() {
            items.push(HitBox {
                x: cx,
                y: (bar_h - btn) * 0.5,
                w: sw_w,
                h: btn,
                action: UiAction::Color(i),
                tip: "切换颜色",
                enabled: true,
            });
            cx += sw_w + 2.0;
        }
        cx -= 2.0;

        // Divider 2
        cx += div_gap;
        dividers.push(cx);
        cx += 1.0 + div_gap;

        // Width & Fill toggle
        items.push(HitBox {
            x: cx,
            y: (bar_h - btn) * 0.5,
            w: btn,
            h: btn,
            action: UiAction::CycleWidth,
            tip: "切换粗细 ([ / ])",
            enabled: true,
        });
        cx += btn + gap;
        items.push(HitBox {
            x: cx,
            y: (bar_h - btn) * 0.5,
            w: btn,
            h: btn,
            action: UiAction::ToggleFill,
            tip: "切换填充 / 文字底框 (F)",
            enabled: true,
        });
        cx += btn;

        // Divider 3
        cx += div_gap;
        dividers.push(cx);
        cx += 1.0 + div_gap;

        // Undo / Redo
        items.push(HitBox {
            x: cx,
            y: (bar_h - btn) * 0.5,
            w: btn,
            h: btn,
            action: UiAction::Undo,
            tip: "撤销 (Ctrl+Z)",
            enabled: can_undo,
        });
        cx += btn + gap;
        items.push(HitBox {
            x: cx,
            y: (bar_h - btn) * 0.5,
            w: btn,
            h: btn,
            action: UiAction::Redo,
            tip: "重做 (Ctrl+Shift+Z)",
            enabled: can_redo,
        });
        cx += btn;

        // Divider 4
        cx += div_gap;
        dividers.push(cx);
        cx += 1.0 + div_gap;

        // Copy / Save
        items.push(HitBox {
            x: cx,
            y: (bar_h - btn) * 0.5,
            w: btn,
            h: btn,
            action: UiAction::Copy,
            tip: "复制 (Ctrl+C)",
            enabled: true,
        });
        cx += btn + gap;
        items.push(HitBox {
            x: cx,
            y: (bar_h - btn) * 0.5,
            w: btn,
            h: btn,
            action: UiAction::Save,
            tip: "保存 (Ctrl+S)",
            enabled: true,
        });
        cx += btn + pad_x;

        let bar_w = cx;
        let bar_x = ((win_w - bar_w) * 0.5).max(8.0);
        let bar_y = (win_h - bar_h - 16.0).max(8.0);

        for it in &mut items {
            it.x += bar_x;
            it.y += bar_y;
        }
        for d in &mut dividers {
            *d += bar_x;
        }

        Self {
            bar_x,
            bar_y,
            bar_w,
            bar_h,
            items,
            dividers,
        }
    }

    pub fn hit(&self, px: f32, py: f32) -> Option<&HitBox> {
        self.items.iter().find(|it| it.contains(px, py))
    }

    pub fn in_bar(&self, px: f32, py: f32) -> bool {
        px >= self.bar_x
            && px <= self.bar_x + self.bar_w
            && py >= self.bar_y
            && py <= self.bar_y + self.bar_h
    }
}

pub fn draw_toolbar(
    pix: &mut PixmapMut<'_>,
    layout: &ToolbarLayout,
    canvas: &Canvas,
    theme: &Theme,
    font: &FontFace,
    hover: Option<(f32, f32)>,
) {
    // Soft outer drop shadow
    fill_rounded_rect(
        pix,
        layout.bar_x - 2.0,
        layout.bar_y + 3.0,
        layout.bar_w + 4.0,
        layout.bar_h + 2.0,
        15.0,
        Rgba(0, 0, 0, if theme.dark { 90 } else { 36 }),
    );
    // Pill surface + 1px border
    fill_rounded_rect(
        pix,
        layout.bar_x,
        layout.bar_y,
        layout.bar_w,
        layout.bar_h,
        13.0,
        theme.surface,
    );
    stroke_rounded_rect(
        pix,
        layout.bar_x + 0.5,
        layout.bar_y + 0.5,
        layout.bar_w - 1.0,
        layout.bar_h - 1.0,
        13.0,
        1.0,
        theme.border,
    );

    // Vertical dividers
    for &dx in &layout.dividers {
        fill_rounded_rect(
            pix,
            dx,
            layout.bar_y + 11.0,
            1.0,
            layout.bar_h - 22.0,
            0.5,
            theme.border,
        );
    }

    let hovered_item = hover.and_then(|(hx, hy)| layout.hit(hx, hy));

    for it in &layout.items {
        let is_hover = hovered_item.is_some_and(|h| h.action == it.action);
        let is_active = match it.action {
            UiAction::Tool(t) => canvas.tool == t,
            UiAction::ToggleFill => canvas.filled,
            _ => false,
        };

        match it.action {
            UiAction::Color(idx) => {
                let c = PRESET_COLORS[idx];
                let selected = canvas.color == c;
                let cx = it.x + it.w * 0.5;
                let cy = it.y + it.h * 0.5;
                if selected {
                    draw_circle_stroke(pix, cx, cy, 9.5, 1.8, theme.accent);
                } else if is_hover {
                    draw_circle_stroke(pix, cx, cy, 9.0, 1.2, theme.text_dim);
                }
                draw_circle_fill(pix, cx, cy, 6.8, c);
                draw_circle_stroke(pix, cx, cy, 6.8, 1.0, Rgba(128, 128, 128, 90));
            }
            _ => {
                if is_active {
                    fill_rounded_rect(pix, it.x, it.y, it.w, it.h, 8.0, theme.active_bg);
                } else if it.action == UiAction::Save {
                    let bg = if is_hover {
                        theme.accent
                    } else {
                        theme.accent.with_alpha(225)
                    };
                    fill_rounded_rect(pix, it.x, it.y, it.w, it.h, 8.0, bg);
                } else if is_hover && it.enabled {
                    fill_rounded_rect(pix, it.x, it.y, it.w, it.h, 8.0, theme.hover);
                }

                let fg = if !it.enabled {
                    theme.text_dim.with_alpha(105)
                } else if it.action == UiAction::Save {
                    theme.accent_fg
                } else if is_active {
                    theme.accent
                } else {
                    theme.text
                };

                let cx = it.x + it.w * 0.5;
                let cy = it.y + it.h * 0.5;
                draw_icon(pix, it.action, cx, cy, fg, canvas, font);
            }
        }
    }

    // Hover tooltip above toolbar
    if let Some(it) = hovered_item {
        let (tw, th) = font.measure(it.tip, 12.5);
        let pw = tw + 16.0;
        let ph = th + 8.0;
        let px = (it.x + it.w * 0.5 - pw * 0.5).clamp(8.0, (pix.width() as f32 - pw - 8.0).max(8.0));
        let py = (layout.bar_y - ph - 8.0).max(8.0);
        fill_rounded_rect(pix, px, py, pw, ph, 7.0, theme.surface);
        stroke_rounded_rect(pix, px + 0.5, py + 0.5, pw - 1.0, ph - 1.0, 7.0, 1.0, theme.border);
        font.draw(pix, it.tip, px + 8.0, py + 4.0, 12.5, theme.text);
    }
}

pub fn draw_toast(pix: &mut PixmapMut<'_>, msg: &str, theme: &Theme, font: &FontFace) {
    let (tw, th) = font.measure(msg, 13.0);
    let pw = tw + 24.0;
    let ph = th + 12.0;
    let px = ((pix.width() as f32 - pw) * 0.5).max(12.0);
    let py = 16.0;
    fill_rounded_rect(pix, px, py + 2.0, pw, ph, 10.0, Rgba(0, 0, 0, 65));
    fill_rounded_rect(pix, px, py, pw, ph, 10.0, theme.surface);
    stroke_rounded_rect(pix, px + 0.5, py + 0.5, pw - 1.0, ph - 1.0, 10.0, 1.0, theme.border);
    font.draw(pix, msg, px + 12.0, py + 6.0, 13.0, theme.text);
}

fn draw_icon(
    pix: &mut PixmapMut<'_>,
    action: UiAction,
    cx: f32,
    cy: f32,
    fg: Rgba,
    canvas: &Canvas,
    font: &FontFace,
) {
    match action {
        UiAction::Tool(Tool::Select) => {
            // Pointer cursor arrow
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.0, cy - 7.0);
            pb.line_to(cx - 5.0, cy + 6.0);
            pb.line_to(cx - 1.5, cy + 2.5);
            pb.line_to(cx + 1.5, cy + 7.0);
            pb.line_to(cx + 3.5, cy + 6.0);
            pb.line_to(cx + 0.8, cy + 1.5);
            pb.line_to(cx + 5.5, cy + 1.5);
            pb.close();
            fill_path(pix, pb, fg);
        }
        UiAction::Tool(Tool::Crop) => {
            stroke_segments(
                pix,
                &[
                    (cx - 7.0, cy - 4.0, cx + 4.0, cy - 4.0),
                    (cx + 4.0, cy - 4.0, cx + 4.0, cy + 7.0),
                    (cx - 4.0, cy - 7.0, cx - 4.0, cy + 4.0),
                    (cx - 4.0, cy + 4.0, cx + 7.0, cy + 4.0),
                ],
                1.7,
                fg,
            );
        }
        UiAction::Tool(Tool::Brush) => {
            // Smooth S-curve brush stroke
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 6.5, cy + 5.0);
            pb.cubic_to(cx - 3.0, cy - 6.0, cx + 2.0, cy + 6.0, cx + 6.5, cy - 5.0);
            stroke_path(pix, pb, 2.0, fg);
        }
        UiAction::Tool(Tool::Highlighter) => {
            // Thick diagonal highlighter bar
            stroke_segments(pix, &[(cx - 5.5, cy + 4.5, cx + 5.5, cy - 4.5)], 4.8, fg.with_alpha(170));
            stroke_segments(pix, &[(cx - 6.0, cy + 6.5, cx + 6.0, cy + 6.5)], 1.5, fg);
        }
        UiAction::Tool(Tool::Arrow) => {
            stroke_segments(
                pix,
                &[
                    (cx - 6.0, cy + 6.0, cx + 5.5, cy - 5.5),
                    (cx + 5.5, cy - 5.5, cx - 0.5, cy - 5.5),
                    (cx + 5.5, cy - 5.5, cx + 5.5, cy + 0.5),
                ],
                1.8,
                fg,
            );
        }
        UiAction::Tool(Tool::Rect) => {
            stroke_rounded_rect(pix, cx - 6.5, cy - 5.0, 13.0, 10.0, 1.5, 1.7, fg);
        }
        UiAction::Tool(Tool::Ellipse) => {
            if let Some(r) = Rect::from_xywh(cx - 7.0, cy - 5.2, 14.0, 10.4)
                && let Some(p) = PathBuilder::from_oval(r)
            {
                let mut paint = Paint::default();
                paint.set_color(fg.to_skia());
                paint.anti_alias = true;
                let st = Stroke { width: 1.7, ..Stroke::default() };
                pix.stroke_path(&p, &paint, &st, Transform::identity(), None);
            }
        }
        UiAction::Tool(Tool::Line) => {
            stroke_segments(pix, &[(cx - 6.5, cy + 5.5, cx + 6.5, cy - 5.5)], 1.8, fg);
        }
        UiAction::Tool(Tool::Mosaic) => {
            // 3x3 checker grid
            let s = 4.0;
            for gy in 0..3 {
                for gx in 0..3 {
                    if (gx + gy) % 2 == 0 {
                        let x = cx - 6.0 + gx as f32 * s;
                        let y = cy - 6.0 + gy as f32 * s;
                        fill_rounded_rect(pix, x, y, s, s, 0.5, fg);
                    }
                }
            }
        }
        UiAction::Tool(Tool::Blur) => {
            // Concentric droplet/blur rings
            draw_circle_stroke(pix, cx, cy, 6.2, 1.4, fg.with_alpha(120));
            draw_circle_stroke(pix, cx, cy, 3.6, 1.4, fg.with_alpha(190));
            draw_circle_fill(pix, cx, cy, 1.6, fg);
        }
        UiAction::Tool(Tool::Marker) => {
            draw_circle_stroke(pix, cx, cy, 6.8, 1.6, fg);
            font.draw_centered(pix, "1", cx, cy, 10.5, fg);
        }
        UiAction::Tool(Tool::Text) => {
            font.draw_centered(pix, "T", cx, cy, 15.0, fg);
        }
        UiAction::CycleWidth => {
            let r = match canvas.stroke_width as u32 {
                0..=2 => 2.5,
                3..=5 => 4.2,
                6..=10 => 6.0,
                _ => 7.5,
            };
            draw_circle_fill(pix, cx, cy, r, fg);
        }
        UiAction::ToggleFill => {
            if canvas.filled {
                fill_rounded_rect(pix, cx - 6.0, cy - 5.0, 12.0, 10.0, 2.0, fg);
            } else {
                stroke_rounded_rect(pix, cx - 6.0, cy - 5.0, 12.0, 10.0, 2.0, 1.6, fg);
                stroke_segments(pix, &[(cx - 5.0, cy + 4.0, cx + 5.0, cy - 4.0)], 1.3, fg);
            }
        }
        UiAction::Undo => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.5, cy - 1.5);
            pb.line_to(cx + 2.0, cy - 1.5);
            pb.cubic_to(cx + 6.5, cy - 1.5, cx + 6.5, cy + 5.0, cx + 2.0, cy + 5.0);
            pb.line_to(cx - 2.0, cy + 5.0);
            stroke_path(pix, pb, 1.7, fg);
            stroke_segments(
                pix,
                &[
                    (cx - 5.5, cy - 1.5, cx - 2.0, cy - 5.0),
                    (cx - 5.5, cy - 1.5, cx - 2.0, cy + 2.0),
                ],
                1.7,
                fg,
            );
        }
        UiAction::Redo => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx + 5.5, cy - 1.5);
            pb.line_to(cx - 2.0, cy - 1.5);
            pb.cubic_to(cx - 6.5, cy - 1.5, cx - 6.5, cy + 5.0, cx - 2.0, cy + 5.0);
            pb.line_to(cx + 2.0, cy + 5.0);
            stroke_path(pix, pb, 1.7, fg);
            stroke_segments(
                pix,
                &[
                    (cx + 5.5, cy - 1.5, cx + 2.0, cy - 5.0),
                    (cx + 5.5, cy - 1.5, cx + 2.0, cy + 2.0),
                ],
                1.7,
                fg,
            );
        }
        UiAction::Copy => {
            stroke_rounded_rect(pix, cx - 2.5, cy - 5.5, 8.5, 9.5, 1.5, 1.5, fg);
            stroke_segments(
                pix,
                &[
                    (cx - 2.5, cy - 2.5, cx - 5.5, cy - 2.5),
                    (cx - 5.5, cy - 2.5, cx - 5.5, cy + 6.0),
                    (cx - 5.5, cy + 6.0, cx + 2.5, cy + 6.0),
                    (cx + 2.5, cy + 6.0, cx + 2.5, cy + 4.0),
                ],
                1.5,
                fg,
            );
        }
        UiAction::Save => {
            // Download / save arrow into tray
            stroke_segments(
                pix,
                &[
                    (cx, cy - 6.0, cx, cy + 2.5),
                    (cx, cy + 2.5, cx - 3.5, cy - 1.0),
                    (cx, cy + 2.5, cx + 3.5, cy - 1.0),
                    (cx - 6.0, cy + 3.0, cx - 6.0, cy + 6.0),
                    (cx - 6.0, cy + 6.0, cx + 6.0, cy + 6.0),
                    (cx + 6.0, cy + 6.0, cx + 6.0, cy + 3.0),
                ],
                1.7,
                fg,
            );
        }
        UiAction::Color(_) => {}
    }
}

fn fill_path(pix: &mut PixmapMut<'_>, pb: PathBuilder, color: Rgba) {
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_path(pix: &mut PixmapMut<'_>, pb: PathBuilder, width: f32, color: Rgba) {
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        let st = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pix.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}

fn stroke_segments(pix: &mut PixmapMut<'_>, segs: &[(f32, f32, f32, f32)], width: f32, color: Rgba) {
    let mut pb = PathBuilder::new();
    for &(x0, y0, x1, y1) in segs {
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
    }
    stroke_path(pix, pb, width, color);
}

fn draw_circle_fill(pix: &mut PixmapMut<'_>, cx: f32, cy: f32, r: f32, color: Rgba) {
    if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_circle_stroke(pix: &mut PixmapMut<'_>, cx: f32, cy: f32, r: f32, width: f32, color: Rgba) {
    if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        let st = Stroke { width, ..Stroke::default() };
        pix.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}
