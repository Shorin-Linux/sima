use crate::canvas::{Canvas, PRESET_COLORS, Tool};
use crate::lang::tr;
use crate::ffi::{Context, measure_text_standalone};
use crate::theme::{Rgba, Theme};

pub const MIN_STROKE: f64 = 1.0;
pub const MAX_STROKE: f64 = 96.0;
pub const MIN_FONT: f64 = 12.0;
pub const MAX_FONT: f64 = 160.0;

/// What the preset colours are called, in English and Chinese.
const COLOR_NAMES: [(&str, &str); PRESET_COLORS.len()] = [
    ("Red", "红色"),
    ("Orange", "橙色"),
    ("Yellow", "黄色"),
    ("Green", "绿色"),
    ("Blue", "蓝色"),
    ("White", "白色"),
    ("Black", "黑色"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    Tool(Tool),
    Color(usize),
    SizeSlider,
    ToggleFill,
    Undo,
    Redo,
    ResetView,
    Copy,
    Save,
}

#[derive(Clone, Debug)]
pub struct HitBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub action: UiAction,
    pub tip: &'static str,
    pub enabled: bool,
}

impl HitBox {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

pub struct ToolbarLayout {
    pub bar_x: f64,
    pub bar_y: f64,
    pub bar_w: f64,
    pub bar_h: f64,
    pub items: Vec<HitBox>,
    /// Vertical dividers: (x, y0, y1)
    pub v_dividers: Vec<(f64, f64, f64)>,
    /// Optional horizontal divider when wrapped into 2 rows: (x0, x1, y)
    pub h_divider: Option<(f64, f64, f64)>,
}

/// Horizontal track span inside the SizeSlider HitBox: `(track_x0, track_x1)`.
pub fn slider_track_span(it: &HitBox) -> (f64, f64) {
    let x0 = it.x + 8.0;
    let x1 = it.x + it.w - 50.0;
    (x0, x1.max(x0 + 24.0))
}

/// Convert current stroke/font size to normalized `[0.0, 1.0]` slider ratio (quadratic curve for fine control).
pub fn size_to_t(canvas: &Canvas) -> f64 {
    if canvas.tool == Tool::Text {
        ((canvas.font_size - MIN_FONT) / (MAX_FONT - MIN_FONT))
            .clamp(0.0, 1.0)
            .sqrt()
    } else {
        ((canvas.stroke_width - MIN_STROKE) / (MAX_STROKE - MIN_STROKE))
            .clamp(0.0, 1.0)
            .sqrt()
    }
}

/// Convert normalized `[0.0, 1.0]` slider ratio back to stroke or font size.
pub fn t_to_size(t: f64, is_text: bool) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if is_text {
        (MIN_FONT + (MAX_FONT - MIN_FONT) * t * t).round().clamp(MIN_FONT, MAX_FONT)
    } else {
        (MIN_STROKE + (MAX_STROKE - MIN_STROKE) * t * t).round().clamp(MIN_STROKE, MAX_STROKE)
    }
}

impl ToolbarLayout {
    /// Responsive floating toolbar: single row on wide windows, automatically wraps into 2 centered rows on narrow windows so nothing is ever clipped.
    pub fn build(win_w: f64, win_h: f64, can_undo: bool, can_redo: bool) -> Self {
        let btn = 38.0;
        let gap = 3.0;
        let pad_x = 12.0;
        let pad_y = 8.0;
        let row_h = btn;
        let div_gap = 8.0;
        let sw_w = 26.0;
        let slider_w = 146.0;

        // Group A: tools
        let n_tools = Tool::ALL.len() as f64;
        let tools_w = n_tools * btn + (n_tools - 1.0) * gap;
        // Group B: 7 colors + divider + size slider + fill + divider + undo/redo/reset + divider + copy/save
        let colors_w = 7.0 * sw_w + 6.0 * 2.0;
        let group_b_w = colors_w
            + (div_gap * 2.0 + 1.0)
            + slider_w
            + gap
            + btn
            + (div_gap * 2.0 + 1.0)
            + (btn * 3.0 + gap * 2.0)
            + (div_gap * 2.0 + 1.0)
            + (btn * 2.0 + gap);

        let single_row_w = pad_x * 2.0 + tools_w + (div_gap * 2.0 + 1.0) + group_b_w;
        let two_row = single_row_w + 24.0 > win_w;

        let mut items = Vec::with_capacity(24);
        let mut v_dividers = Vec::new();

        let (bar_w, bar_h, h_divider) = if !two_row {
            let bh = row_h + pad_y * 2.0;
            let mut cx = pad_x;
            for &t in &Tool::ALL {
                items.push(HitBox { x: cx, y: pad_y, w: btn, h: btn, action: UiAction::Tool(t), tip: t.label(), enabled: true });
                cx += btn + gap;
            }
            cx -= gap;
            cx += div_gap;
            v_dividers.push((cx, pad_y + 6.0, pad_y + row_h - 6.0));
            cx += 1.0 + div_gap;
            Self::push_group_b(&mut items, &mut v_dividers, cx, pad_y, btn, gap, sw_w, slider_w, div_gap, can_undo, can_redo);
            (single_row_w, bh, None)
        } else {
            let bw = tools_w.max(group_b_w) + pad_x * 2.0;
            let row_gap = 10.0;
            let bh = pad_y * 2.0 + row_h * 2.0 + row_gap;
            // Row 1 (centered tools)
            let mut cx1 = (bw - tools_w) * 0.5;
            for &t in &Tool::ALL {
                items.push(HitBox { x: cx1, y: pad_y, w: btn, h: btn, action: UiAction::Tool(t), tip: t.label(), enabled: true });
                cx1 += btn + gap;
            }
            // Row 2 (centered colors + slider + fill + undo/redo)
            let y2 = pad_y + row_h + row_gap;
            let cx2 = (bw - group_b_w) * 0.5;
            Self::push_group_b(&mut items, &mut v_dividers, cx2, y2, btn, gap, sw_w, slider_w, div_gap, can_undo, can_redo);
            let hy = pad_y + row_h + row_gap * 0.5;
            (bw, bh, Some((pad_x + 4.0, bw - pad_x - 4.0, hy)))
        };

        let bar_x = ((win_w - bar_w) * 0.5).max(8.0);
        let bar_y = (win_h - bar_h - 16.0).max(8.0);

        for it in &mut items {
            it.x += bar_x;
            it.y += bar_y;
        }
        for d in &mut v_dividers {
            d.0 += bar_x;
            d.1 += bar_y;
            d.2 += bar_y;
        }
        let h_divider = h_divider.map(|(x0, x1, y)| (x0 + bar_x, x1 + bar_x, y + bar_y));

        Self {
            bar_x,
            bar_y,
            bar_w,
            bar_h,
            items,
            v_dividers,
            h_divider,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_group_b(
        items: &mut Vec<HitBox>,
        v_dividers: &mut Vec<(f64, f64, f64)>,
        mut cx: f64,
        y: f64,
        btn: f64,
        gap: f64,
        sw_w: f64,
        slider_w: f64,
        div_gap: f64,
        can_undo: bool,
        can_redo: bool,
    ) {
        for (i, (en, zh)) in COLOR_NAMES.into_iter().enumerate() {
            items.push(HitBox { x: cx, y, w: sw_w, h: btn, action: UiAction::Color(i), tip: tr(en, zh), enabled: true });
            cx += sw_w + 2.0;
        }
        cx -= 2.0;

        cx += div_gap;
        v_dividers.push((cx, y + 6.0, y + btn - 6.0));
        cx += 1.0 + div_gap;

        items.push(HitBox {
            x: cx,
            y,
            w: slider_w,
            h: btn,
            action: UiAction::SizeSlider,
            tip: tr("Stroke width / font size ([ ])", "粗细 / 字号 ([ ])"),
            enabled: true,
        });
        cx += slider_w + gap;

        items.push(HitBox { x: cx, y, w: btn, h: btn, action: UiAction::ToggleFill, tip: tr("Fill / text background (F)", "填充 / 文字底框 (F)"), enabled: true });
        cx += btn;

        cx += div_gap;
        v_dividers.push((cx, y + 6.0, y + btn - 6.0));
        cx += 1.0 + div_gap;

        items.push(HitBox { x: cx, y, w: btn, h: btn, action: UiAction::Undo, tip: tr("Undo (Ctrl+Z)", "撤销 (Ctrl+Z)"), enabled: can_undo });
        cx += btn + gap;
        items.push(HitBox { x: cx, y, w: btn, h: btn, action: UiAction::Redo, tip: tr("Redo (Ctrl+Y)", "恢复 (Ctrl+Y)"), enabled: can_redo });
        cx += btn + gap;
        items.push(HitBox { x: cx, y, w: btn, h: btn, action: UiAction::ResetView, tip: tr("Reset view (0)", "重置视图 (0)"), enabled: true });
        cx += btn;

        cx += div_gap;
        v_dividers.push((cx, y + 6.0, y + btn - 6.0));
        cx += 1.0 + div_gap;

        items.push(HitBox { x: cx, y, w: btn, h: btn, action: UiAction::Copy, tip: tr("Copy (Ctrl+C)", "复制 (Ctrl+C)"), enabled: true });
        cx += btn + gap;
        items.push(HitBox { x: cx, y, w: btn, h: btn, action: UiAction::Save, tip: tr("Save (Ctrl+S)", "保存 (Ctrl+S)"), enabled: true });
    }

    pub fn hit(&self, px: f64, py: f64) -> Option<&HitBox> {
        self.items.iter().find(|it| it.contains(px, py))
    }

    pub fn slider_item(&self) -> Option<&HitBox> {
        self.items.iter().find(|it| it.action == UiAction::SizeSlider)
    }

    pub fn in_bar(&self, px: f64, py: f64) -> bool {
        px >= self.bar_x && px <= self.bar_x + self.bar_w && py >= self.bar_y && py <= self.bar_y + self.bar_h
    }
}

pub fn draw_toolbar(
    cr: &Context,
    layout: &ToolbarLayout,
    canvas: &Canvas,
    theme: &Theme,
    hover: Option<(f64, f64)>,
    dragging_slider: bool,
    win_w: f64,
) {
    // Drop shadow + surface + 1px border
    let shade = if theme.dark { 110 } else { 44 };
    cr.shadow(layout.bar_x, layout.bar_y, layout.bar_w, layout.bar_h, 14.0, 16.0, shade);
    cr.fill_rounded_rect(layout.bar_x, layout.bar_y, layout.bar_w, layout.bar_h, 14.0, theme.surface);
    cr.stroke_rounded_rect(layout.bar_x + 0.5, layout.bar_y + 0.5, layout.bar_w - 1.0, layout.bar_h - 1.0, 14.0, 1.0, theme.border);

    // Dividers
    cr.set_color(theme.border);
    cr.set_line_width(1.0);
    for &(dx, y0, y1) in &layout.v_dividers {
        cr.move_to(dx + 0.5, y0);
        cr.line_to(dx + 0.5, y1);
        cr.stroke();
    }
    if let Some((x0, x1, y)) = layout.h_divider {
        cr.move_to(x0, y + 0.5);
        cr.line_to(x1, y + 0.5);
        cr.stroke();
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
                let (cx, cy) = (it.x + it.w * 0.5, it.y + it.h * 0.5);
                if selected {
                    cr.new_path();
                    cr.arc(cx, cy, 10.8, 0.0, std::f64::consts::TAU);
                    cr.set_color(theme.accent);
                    cr.set_line_width(2.0);
                    cr.stroke();
                } else if is_hover {
                    cr.new_path();
                    cr.arc(cx, cy, 10.2, 0.0, std::f64::consts::TAU);
                    cr.set_color(theme.text_dim);
                    cr.set_line_width(1.4);
                    cr.stroke();
                }
                cr.new_path();
                cr.arc(cx, cy, 7.8, 0.0, std::f64::consts::TAU);
                cr.set_color(c);
                cr.fill_preserve();
                cr.set_color(Rgba(128, 128, 128, 140));
                cr.set_line_width(1.0);
                cr.stroke();
            }
            UiAction::SizeSlider => {
                let (x0, x1) = slider_track_span(it);
                let cy = it.y + it.h * 0.5;
                let track_w = x1 - x0;
                let track_h = 5.0;
                let t = size_to_t(canvas);
                let thumb_x = x0 + track_w * t;

                // Track background
                let track_bg = if theme.dark {
                    Rgba(255, 255, 255, 42)
                } else {
                    Rgba(0, 0, 0, 34)
                };
                cr.fill_rounded_rect(x0, cy - track_h * 0.5, track_w, track_h, track_h * 0.5, track_bg);

                // Filled active track
                let fill_w = (thumb_x - x0).max(track_h);
                cr.fill_rounded_rect(x0, cy - track_h * 0.5, fill_w, track_h, track_h * 0.5, theme.accent);

                // Thumb
                let thumb_r = if dragging_slider || is_hover { 8.0 } else { 7.0 };
                if dragging_slider || is_hover {
                    cr.new_path();
                    cr.arc(thumb_x, cy, thumb_r + 3.0, 0.0, std::f64::consts::TAU);
                    cr.set_color(theme.accent.with_alpha(55));
                    cr.fill();
                }
                cr.new_path();
                cr.arc(thumb_x, cy, thumb_r, 0.0, std::f64::consts::TAU);
                cr.set_color(Rgba::rgb(250, 251, 255));
                cr.fill_preserve();
                cr.set_color(theme.accent);
                cr.set_line_width(2.0);
                cr.stroke();

                // Live value label on the right
                let val = if canvas.tool == Tool::Text {
                    canvas.font_size.round() as u32
                } else {
                    canvas.stroke_width.round() as u32
                };
                cr.draw_text_centered(
                    &format!("{val}px"),
                    x1 + 27.0,
                    cy,
                    &theme.font_family,
                    13.0,
                    theme.text,
                );
            }
            _ => {
                if is_active {
                    cr.fill_rounded_rect(it.x, it.y, it.w, it.h, 8.0, theme.active_bg);
                } else if is_hover && it.enabled {
                    cr.fill_rounded_rect(it.x, it.y, it.w, it.h, 8.0, theme.hover);
                }

                let fg = if !it.enabled {
                    theme.text_dim.with_alpha(105)
                } else if is_active {
                    theme.accent
                } else {
                    theme.text
                };

                draw_icon(cr, it.action, it.x + it.w * 0.5, it.y + it.h * 0.5, fg, canvas, &theme.font_family);
            }
        }
    }

    if !dragging_slider
        && let Some(it) = hovered_item
    {
        let (tw, th) = cr.measure_text(it.tip, &theme.font_family, 13.5);
        let pw = tw + 18.0;
        let ph = th + 10.0;
        let px = (it.x + it.w * 0.5 - pw * 0.5).clamp(8.0, (win_w - pw - 8.0).max(8.0));
        let py = (layout.bar_y - ph - 10.0).max(8.0);
        cr.shadow(px, py, pw, ph, 8.0, 8.0, if theme.dark { 80 } else { 36 });
        cr.fill_rounded_rect(px, py, pw, ph, 8.0, theme.surface);
        cr.stroke_rounded_rect(px + 0.5, py + 0.5, pw - 1.0, ph - 1.0, 8.0, 1.0, theme.border);
        cr.draw_text(it.tip, px + 9.0, py + 5.0, &theme.font_family, 13.5, theme.text);
    }
}

type Rect = (f64, f64, f64, f64);

pub fn inside((x, y, w, h): Rect, (px, py): (f64, f64)) -> bool {
    px >= x && px <= x + w && py >= y && py <= y + h
}

/// The button of the window without a picture.
pub fn start_button(font: &str, win_w: f64, win_h: f64) -> Rect {
    let (tw, _) = measure_text_standalone(start_label(), font, 14.0);
    let w = tw + 44.0;
    (((win_w - w) * 0.5).round(), ((win_h - 38.0) * 0.5).round(), w.round(), 38.0)
}

fn start_label() -> &'static str {
    tr("Open picture", "打开图片")
}

/// The window without a picture. `message` says what went wrong or what is going on.
pub fn draw_start(cr: &Context, message: &str, theme: &Theme, hover: Option<(f64, f64)>, win_w: f64, win_h: f64) {
    let font = &theme.font_family;
    let b = start_button(font, win_w, win_h);
    cr.fill_smooth_rect(b, 12.0, theme.accent);
    if hover.is_some_and(|p| inside(b, p)) {
        cr.fill_smooth_rect(b, 12.0, theme.accent_fg.with_alpha(28));
    }
    cr.draw_text_centered(start_label(), b.0 + b.2 * 0.5, b.1 + b.3 * 0.5, font, 14.0, theme.accent_fg);

    let width = (win_w - 48.0).max(100.0);
    let hint = tr("You can also drag a picture here, or paste one with Ctrl+V", "也可以把图片拖到这里，或按 Ctrl+V 粘贴");
    cr.paragraph(hint, (24.0, b.1 + b.3 + 14.0), width, true, (font, 12.0), Some(theme.text.with_alpha(178)));
    if !message.is_empty() {
        let h = cr.paragraph(message, (0.0, 0.0), width, true, (font, 14.0), None);
        cr.paragraph(message, (24.0, b.1 - 18.0 - h), width, true, (font, 14.0), Some(theme.text));
    }
}

/// Asks before a new picture takes the place of unsaved work.
pub struct Question {
    /// The button the keyboard is on: 0 cancels, 1 opens.
    pub focus: usize,
}

pub struct QuestionLayout {
    panel: Rect,
    pub buttons: [Rect; 2],
}

impl Question {
    const PAD: f64 = 22.0;

    fn title() -> &'static str {
        tr("Open the new picture?", "打开新图片？")
    }

    fn text() -> &'static str {
        tr(
            "The changes to this picture have not been saved or copied. They will be lost.",
            "当前图片的修改还没有保存或复制，打开后会丢失。",
        )
    }

    fn labels() -> [&'static str; 2] {
        [tr("Cancel", "取消"), tr("Discard and open", "放弃并打开")]
    }

    pub fn layout(cr: &Context, font: &str, win_w: f64, win_h: f64) -> QuestionLayout {
        let w = 380f64.min(win_w - 32.0);
        let inner = w - Self::PAD * 2.0;
        let title = cr.paragraph(Self::title(), (0.0, 0.0), inner, false, (&bold(font), 16.0), None);
        let text = cr.paragraph(Self::text(), (0.0, 0.0), inner, false, (font, 14.0), None);
        let h = Self::PAD * 2.0 + title + 8.0 + text + 20.0 + 36.0;
        let (x, y) = (((win_w - w) * 0.5).round(), ((win_h - h) * 0.5).round());
        let mut right = x + w - Self::PAD;
        let mut buttons = [(0.0, 0.0, 0.0, 0.0); 2];
        for (button, label) in buttons.iter_mut().zip(Self::labels()).rev() {
            let bw = (cr.measure_text(label, font, 14.0).0 + 32.0).max(76.0);
            *button = (right - bw, y + h - Self::PAD - 36.0, bw, 36.0);
            right -= bw + 10.0;
        }
        QuestionLayout { panel: (x, y, w, h), buttons }
    }

    pub fn draw(&self, cr: &Context, theme: &Theme, hover: Option<(f64, f64)>, win_w: f64, win_h: f64) {
        let font = &theme.font_family;
        let layout = Self::layout(cr, font, win_w, win_h);
        let (x, y, w, h) = layout.panel;
        cr.set_color(Rgba(0, 0, 0, if theme.dark { 110 } else { 70 }));
        cr.paint();
        cr.shadow(x, y, w, h, 16.0, 18.0, if theme.dark { 120 } else { 50 });
        cr.fill_smooth_rect(layout.panel, 16.0, theme.surface.with_alpha(255));
        cr.stroke_smooth_rect(layout.panel, 16.0, 1.0, theme.text.with_alpha(31));
        let (tx, inner) = (x + Self::PAD, w - Self::PAD * 2.0);
        let title = cr.paragraph(Self::title(), (tx, y + Self::PAD), inner, false, (&bold(font), 16.0), Some(theme.text));
        cr.paragraph(Self::text(), (tx, y + Self::PAD + title + 8.0), inner, false, (font, 14.0), Some(theme.text));
        for (i, (b, label)) in layout.buttons.into_iter().zip(Self::labels()).enumerate() {
            let over = hover.is_some_and(|p| inside(b, p));
            cr.fill_smooth_rect(b, 10.0, theme.text.with_alpha(if over { 41 } else { 20 }));
            if self.focus == i {
                cr.stroke_smooth_rect(b, 10.0, 2.0, theme.accent);
            }
            let color = if i == 1 { theme.danger } else { theme.text };
            cr.draw_text_centered(label, b.0 + b.2 * 0.5, b.1 + b.3 * 0.5, font, 14.0, color);
        }
    }
}

fn bold(font: &str) -> String {
    format!("{font} Bold")
}

pub fn draw_toast(cr: &Context, msg: &str, theme: &Theme, win_w: f64) {
    let (tw, th) = cr.measure_text(msg, &theme.font_family, 14.0);
    let pw = tw + 28.0;
    let ph = th + 14.0;
    let px = ((win_w - pw) * 0.5).max(12.0);
    let py = 16.0;
    let r = ph * 0.5;
    cr.shadow(px, py, pw, ph, r, 12.0, if theme.dark { 90 } else { 40 });
    cr.fill_rounded_rect(px, py, pw, ph, r, theme.surface);
    cr.stroke_rounded_rect(px + 0.5, py + 0.5, pw - 1.0, ph - 1.0, r, 1.0, theme.border);
    cr.draw_text(msg, px + 14.0, py + 7.0, &theme.font_family, 14.0, theme.text);
}

fn draw_icon(cr: &Context, action: UiAction, cx: f64, cy: f64, fg: Rgba, canvas: &Canvas, font_family: &str) {
    cr.set_color(fg);
    cr.set_round_caps();
    match action {
        UiAction::Tool(Tool::Select) => {
            cr.new_path();
            cr.move_to(cx - 5.8, cy - 8.2);
            cr.line_to(cx - 5.8, cy + 7.0);
            cr.line_to(cx - 1.5, cy + 2.8);
            cr.line_to(cx + 2.0, cy + 8.2);
            cr.line_to(cx + 4.1, cy + 7.0);
            cr.line_to(cx + 1.0, cy + 1.6);
            cr.line_to(cx + 6.4, cy + 1.6);
            cr.close_path();
            cr.fill();
        }
        UiAction::Tool(Tool::Crop) => {
            cr.set_line_width(2.0);
            for (x0, y0, x1, y1) in [
                (cx - 8.2, cy - 4.4, cx + 4.4, cy - 4.4),
                (cx + 4.4, cy - 4.4, cx + 4.4, cy + 8.2),
                (cx - 4.4, cy - 8.2, cx - 4.4, cy + 4.4),
                (cx - 4.4, cy + 4.4, cx + 8.2, cy + 4.4),
            ] {
                cr.move_to(x0, y0);
                cr.line_to(x1, y1);
            }
            cr.stroke();
        }
        UiAction::Tool(Tool::Brush) => {
            cr.set_line_width(2.3);
            cr.move_to(cx - 7.5, cy + 5.8);
            cr.curve_to(cx - 3.0, cy - 7.0, cx + 2.5, cy + 7.0, cx + 7.5, cy - 5.8);
            cr.stroke();
        }
        UiAction::Tool(Tool::Highlighter) => {
            cr.set_color(fg.with_alpha(165));
            cr.set_line_width(5.4);
            cr.move_to(cx - 6.2, cy + 5.0);
            cr.line_to(cx + 6.2, cy - 5.0);
            cr.stroke();
            cr.set_color(fg);
            cr.set_line_width(1.8);
            cr.move_to(cx - 7.0, cy + 7.5);
            cr.line_to(cx + 7.0, cy + 7.5);
            cr.stroke();
        }
        UiAction::Tool(Tool::Arrow) => {
            cr.set_line_width(2.1);
            cr.move_to(cx - 7.0, cy + 7.0);
            cr.line_to(cx + 6.5, cy - 6.5);
            cr.move_to(cx - 0.5, cy - 6.5);
            cr.line_to(cx + 6.5, cy - 6.5);
            cr.line_to(cx + 6.5, cy + 0.5);
            cr.stroke();
        }
        UiAction::Tool(Tool::Rect) => {
            cr.stroke_rounded_rect(cx - 7.5, cy - 5.8, 15.0, 11.6, 2.0, 2.0, fg);
        }
        UiAction::Tool(Tool::Ellipse) => {
            cr.save();
            cr.translate(cx, cy);
            cr.scale(8.2, 6.0);
            cr.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
            cr.restore();
            cr.set_line_width(2.0);
            cr.stroke();
        }
        UiAction::Tool(Tool::Line) => {
            cr.set_line_width(2.1);
            cr.move_to(cx - 7.5, cy + 6.2);
            cr.line_to(cx + 7.5, cy - 6.2);
            cr.stroke();
        }
        UiAction::Tool(Tool::Mosaic) => {
            let s = 4.8;
            for gy in 0..3 {
                for gx in 0..3 {
                    if (gx + gy) % 2 == 0 {
                        cr.rectangle(cx - 7.2 + gx as f64 * s, cy - 7.2 + gy as f64 * s, s, s);
                    }
                }
            }
            cr.fill();
        }
        UiAction::Tool(Tool::Marker) => {
            cr.set_line_width(1.9);
            cr.arc(cx, cy, 8.2, 0.0, std::f64::consts::TAU);
            cr.stroke();
            cr.draw_text_centered("1", cx, cy, font_family, 12.0, fg);
        }
        UiAction::Tool(Tool::Text) => {
            cr.draw_text_centered("T", cx, cy, font_family, 17.5, fg);
        }
        UiAction::ToggleFill => {
            if canvas.filled {
                cr.fill_rounded_rect(cx - 7.0, cy - 5.8, 14.0, 11.6, 2.5, fg);
            } else {
                cr.stroke_rounded_rect(cx - 7.0, cy - 5.8, 14.0, 11.6, 2.5, 1.9, fg);
                cr.set_line_width(1.6);
                cr.move_to(cx - 5.8, cy + 4.4);
                cr.line_to(cx + 5.8, cy - 4.4);
                cr.stroke();
            }
        }
        UiAction::Undo => {
            cr.set_line_width(2.0);
            cr.move_to(cx - 6.5, cy - 2.0);
            cr.line_to(cx + 2.5, cy - 2.0);
            cr.curve_to(cx + 7.5, cy - 2.0, cx + 7.5, cy + 5.8, cx + 2.5, cy + 5.8);
            cr.line_to(cx - 2.5, cy + 5.8);
            cr.move_to(cx - 6.5, cy - 2.0);
            cr.line_to(cx - 2.4, cy - 5.8);
            cr.move_to(cx - 6.5, cy - 2.0);
            cr.line_to(cx - 2.4, cy + 2.0);
            cr.stroke();
        }
        UiAction::Redo => {
            cr.set_line_width(2.0);
            cr.move_to(cx + 6.5, cy - 2.0);
            cr.line_to(cx - 2.5, cy - 2.0);
            cr.curve_to(cx - 7.5, cy - 2.0, cx - 7.5, cy + 5.8, cx - 2.5, cy + 5.8);
            cr.line_to(cx + 2.5, cy + 5.8);
            cr.move_to(cx + 6.5, cy - 2.0);
            cr.line_to(cx + 2.4, cy - 5.8);
            cr.move_to(cx + 6.5, cy - 2.0);
            cr.line_to(cx + 2.4, cy + 2.0);
            cr.stroke();
        }
        UiAction::ResetView => {
            // Crisp 4-corner fit-to-view frame + center dot
            cr.set_line_width(2.0);
            let o = 7.2;
            let arm = 4.2;
            // Top-left
            cr.move_to(cx - o, cy - o + arm);
            cr.line_to(cx - o, cy - o);
            cr.line_to(cx - o + arm, cy - o);
            // Top-right
            cr.move_to(cx + o - arm, cy - o);
            cr.line_to(cx + o, cy - o);
            cr.line_to(cx + o, cy - o + arm);
            // Bottom-left
            cr.move_to(cx - o, cy + o - arm);
            cr.line_to(cx - o, cy + o);
            cr.line_to(cx - o + arm, cy + o);
            // Bottom-right
            cr.move_to(cx + o - arm, cy + o);
            cr.line_to(cx + o, cy + o);
            cr.line_to(cx + o, cy + o - arm);
            cr.stroke();

            cr.new_path();
            cr.arc(cx, cy, 2.0, 0.0, std::f64::consts::TAU);
            cr.fill();
        }
        UiAction::Copy => {
            // Front sheet
            cr.stroke_rounded_rect(cx - 2.4, cy - 6.4, 9.6, 11.2, 1.8, 1.8, fg);
            // Back sheet peeking out bottom-left
            cr.set_line_width(1.8);
            cr.new_path();
            cr.move_to(cx - 2.4, cy - 2.8);
            cr.line_to(cx - 6.4, cy - 2.8);
            cr.line_to(cx - 6.4, cy + 7.0);
            cr.line_to(cx + 3.0, cy + 7.0);
            cr.line_to(cx + 3.0, cy + 4.8);
            cr.stroke();
        }
        UiAction::Save => {
            // Floppy disk (软盘) outline with top-right beveled corner
            cr.set_line_width(1.9);
            cr.new_path();
            cr.move_to(cx - 7.0, cy - 7.0);
            cr.line_to(cx + 3.6, cy - 7.0);
            cr.line_to(cx + 7.0, cy - 3.6);
            cr.line_to(cx + 7.0, cy + 7.0);
            cr.line_to(cx - 7.0, cy + 7.0);
            cr.close_path();
            cr.stroke();
            // Top metal shutter slot
            cr.new_path();
            cr.move_to(cx - 3.6, cy - 7.0);
            cr.line_to(cx - 3.6, cy - 2.2);
            cr.line_to(cx + 2.4, cy - 2.2);
            cr.line_to(cx + 2.4, cy - 7.0);
            cr.stroke();
            // Bottom label area
            cr.new_path();
            cr.move_to(cx - 4.2, cy + 7.0);
            cr.line_to(cx - 4.2, cy + 1.6);
            cr.line_to(cx + 4.2, cy + 1.6);
            cr.line_to(cx + 4.2, cy + 7.0);
            cr.stroke();
        }
        UiAction::Color(_) | UiAction::SizeSlider => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Copy,
    Save,
    SaveAs,
    Undo,
    Redo,
    ToggleToolbar,
    ResetView,
}

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub y: f64,
    pub h: f64,
    pub label: &'static str,
    pub shortcut: &'static str,
    pub action: MenuAction,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub struct ContextMenu {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub items: Vec<MenuItem>,
    pub dividers: Vec<f64>,
}

impl ContextMenu {
    pub fn open(
        anchor_x: f64,
        anchor_y: f64,
        win_w: f64,
        win_h: f64,
        can_undo: bool,
        can_redo: bool,
        show_toolbar: bool,
    ) -> Self {
        let w = 232.0;
        let pad_y = 6.0;
        let item_h = 32.0;
        let div_h = 9.0;

        let mut items = Vec::with_capacity(7);
        let mut dividers = Vec::new();
        let mut cy = pad_y;

        for (label, shortcut, action, enabled) in [
            (tr("Copy picture", "复制图片"), "Ctrl+C", MenuAction::Copy, true),
            (tr("Save…", "保存…"), "Ctrl+S", MenuAction::Save, true),
            (tr("Save as…", "另存为…"), "Ctrl+Shift+S", MenuAction::SaveAs, true),
        ] {
            items.push(MenuItem { y: cy, h: item_h, label, shortcut, action, enabled });
            cy += item_h;
        }

        dividers.push(cy + div_h * 0.5);
        cy += div_h;

        for (label, shortcut, action, enabled) in [
            (tr("Undo", "撤销"), "Ctrl+Z", MenuAction::Undo, can_undo),
            (tr("Redo", "恢复"), "Ctrl+Y", MenuAction::Redo, can_redo),
        ] {
            items.push(MenuItem { y: cy, h: item_h, label, shortcut, action, enabled });
            cy += item_h;
        }

        dividers.push(cy + div_h * 0.5);
        cy += div_h;

        for (label, shortcut, action, enabled) in [
            (if show_toolbar { tr("Hide toolbar", "隐藏工具栏") } else { tr("Show toolbar", "显示工具栏") }, "Tab", MenuAction::ToggleToolbar, true),
            (tr("Reset view", "重置视图"), "0", MenuAction::ResetView, true),
        ] {
            items.push(MenuItem { y: cy, h: item_h, label, shortcut, action, enabled });
            cy += item_h;
        }

        let h = cy + pad_y;
        let x = if anchor_x + w + 8.0 <= win_w {
            anchor_x
        } else {
            (anchor_x - w).max(8.0)
        };
        let y = if anchor_y + h + 8.0 <= win_h {
            anchor_y
        } else {
            (anchor_y - h).max(8.0)
        };

        Self { x, y, w, h, items, dividers }
    }

    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub fn hit(&self, px: f64, py: f64) -> Option<&MenuItem> {
        if !self.contains(px, py) {
            return None;
        }
        let ly = py - self.y;
        self.items.iter().find(|it| ly >= it.y && ly < it.y + it.h)
    }
}

pub fn draw_context_menu(cr: &Context, menu: &ContextMenu, theme: &Theme, hover: Option<(f64, f64)>) {
    cr.shadow(menu.x, menu.y, menu.w, menu.h, 12.0, 18.0, if theme.dark { 120 } else { 50 });
    cr.fill_rounded_rect(menu.x, menu.y, menu.w, menu.h, 12.0, theme.surface);
    cr.stroke_rounded_rect(menu.x + 0.5, menu.y + 0.5, menu.w - 1.0, menu.h - 1.0, 12.0, 1.0, theme.border);

    cr.set_color(theme.border);
    cr.set_line_width(1.0);
    for &dy in &menu.dividers {
        let y = menu.y + dy + 0.5;
        cr.move_to(menu.x + 12.0, y);
        cr.line_to(menu.x + menu.w - 12.0, y);
        cr.stroke();
    }

    let hovered = hover.and_then(|(hx, hy)| menu.hit(hx, hy)).map(|it| it.action);
    for it in &menu.items {
        let iy = menu.y + it.y;
        if it.enabled && hovered == Some(it.action) {
            cr.fill_rounded_rect(menu.x + 6.0, iy, menu.w - 12.0, it.h, 7.0, theme.hover);
        }
        let fg = if it.enabled {
            theme.text
        } else {
            theme.text_dim.with_alpha(110)
        };
        let sc_fg = if it.enabled {
            theme.text_dim
        } else {
            theme.text_dim.with_alpha(80)
        };
        let (_, lh) = cr.measure_text(it.label, &theme.font_family, 14.0);
        cr.draw_text(it.label, menu.x + 16.0, iy + (it.h - lh) * 0.5, &theme.font_family, 14.0, fg);

        let (sw, sh) = cr.measure_text(it.shortcut, &theme.font_family, 12.0);
        cr.draw_text(
            it.shortcut,
            menu.x + menu.w - 16.0 - sw,
            iy + (it.h - sh) * 0.5,
            &theme.font_family,
            12.0,
            sc_fg,
        );
    }
}
