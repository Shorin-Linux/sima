mod canvas;
mod cli;
mod font;
mod io;
mod theme;
mod ui;

use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};

use softbuffer::{Context, Surface};
use tiny_skia::{
    FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Transform,
};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Fullscreen, Window, WindowAttributes, WindowId};

use crate::canvas::{
    Annotation, Canvas, PRESET_COLORS, Pt, Tool, fill_rounded_rect, snap_angle, snap_square,
    stroke_rounded_rect,
};
use crate::cli::{Config, ParseResult, parse_args, resolve_output_path};
use crate::font::FontFace;
use crate::theme::{Rgba, Theme};
use crate::ui::{ToolbarLayout, UiAction, draw_toast, draw_toolbar};

const WIDTH_STEPS: [f32; 4] = [2.0, 4.0, 8.0, 14.0];

struct App {
    cfg: Config,
    title: String,
    window: Option<Rc<Window>>,
    surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    canvas: Canvas,
    theme: Theme,
    font: FontFace,

    /// Cached rendered cropped image + committed annotations (rebuilt only when `dirty_version` changes).
    cached_doc: Option<(u64, Pixmap)>,
    /// Reusable window-sized framebuffer for tiny-skia rendering.
    frame_pix: Option<Pixmap>,

    // Viewport state (image-to-window transform)
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    fit_on_resize: bool,

    // Input state
    mods: ModifiersState,
    cursor_pos: Option<(f32, f32)>,
    space_down: bool,
    panning: Option<(f32, f32, f32, f32)>, // (start_wx, start_wy, start_pan_x, start_pan_y)
    dragging_sel: Option<(usize, Pt, bool)>, // (idx, last_base_pt, pushed_undo)
    drawing: bool,
    typing_text: bool,
    ime_preedit: String,
    show_toolbar: bool,

    // Toast & live theme check
    toast: Option<(String, Instant)>,
    last_theme_check: Instant,
}

impl App {
    fn new(cfg: Config, img: image::RgbaImage, source_name: String) -> Self {
        let tool = cfg.initial_tool;
        Self {
            cfg,
            title: format!("sima — {source_name}"),
            window: None,
            surface: None,
            canvas: Canvas::new(img, tool),
            theme: Theme::load(),
            font: FontFace::load_system(),
            cached_doc: None,
            frame_pix: None,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            fit_on_resize: true,
            mods: ModifiersState::empty(),
            cursor_pos: None,
            space_down: false,
            panning: None,
            dragging_sel: None,
            drawing: false,
            typing_text: false,
            ime_preedit: String::new(),
            show_toolbar: true,
            toast: None,
            last_theme_check: Instant::now(),
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_millis(1800)));
    }

    fn win_size(&self) -> (f32, f32) {
        self.window
            .as_ref()
            .map(|w| {
                let s = w.inner_size();
                (s.width.max(1) as f32, s.height.max(1) as f32)
            })
            .unwrap_or((960.0, 640.0))
    }

    fn fit_view(&mut self) {
        let (ww, wh) = self.win_size();
        let (iw, ih) = self.canvas.img_size();
        let pad_x = 32.0;
        let pad_top = 24.0;
        let pad_bot = if self.show_toolbar { 76.0 } else { 24.0 };
        let avail_w = (ww - pad_x * 2.0).max(64.0);
        let avail_h = (wh - pad_top - pad_bot).max(64.0);
        let z = (avail_w / iw as f32).min(avail_h / ih as f32).min(1.0);
        self.zoom = z.max(0.05);
        self.pan_x = (ww - iw as f32 * self.zoom) * 0.5;
        self.pan_y = pad_top + (avail_h - ih as f32 * self.zoom) * 0.5;
    }

    /// Convert window physical pixel coordinates -> cropped-image coordinates.
    fn win_to_crop(&self, wx: f32, wy: f32) -> Pt {
        Pt::new((wx - self.pan_x) / self.zoom, (wy - self.pan_y) / self.zoom)
    }

    /// Convert window physical pixel coordinates -> base-image coordinates.
    fn win_to_base(&self, wx: f32, wy: f32) -> Pt {
        let c = self.win_to_crop(wx, wy);
        Pt::new(c.x + self.canvas.crop.x as f32, c.y + self.canvas.crop.y as f32)
    }

    fn set_tool(&mut self, t: Tool) {
        if self.typing_text {
            self.finish_text(true);
        }
        if self.canvas.pending_crop.is_some() && t != Tool::Crop {
            self.canvas.pending_crop = None;
        }
        self.canvas.tool = t;
        if t != Tool::Select {
            self.canvas.selected = None;
        }
        self.update_cursor();
        self.request_redraw();
    }

    fn update_cursor(&self) {
        let Some(w) = &self.window else { return };
        let icon = if self.panning.is_some() {
            CursorIcon::Grabbing
        } else if self.space_down {
            CursorIcon::Grab
        } else {
            match self.canvas.tool {
                Tool::Select => CursorIcon::Default,
                Tool::Text => CursorIcon::Text,
                _ => CursorIcon::Crosshair,
            }
        };
        w.set_cursor(icon);
    }

    fn start_text_at(&mut self, base_pt: Pt) {
        if self.typing_text {
            self.finish_text(true);
        }
        self.canvas.active = Some(Annotation::Text {
            pos: base_pt,
            text: String::new(),
            color: self.canvas.color,
            size: self.canvas.font_size,
            with_bg: self.canvas.filled,
        });
        self.typing_text = true;
        self.ime_preedit.clear();
        if let Some(w) = &self.window {
            w.set_ime_allowed(true);
            let wx = (base_pt.x - self.canvas.crop.x as f32) * self.zoom + self.pan_x;
            let wy = (base_pt.y - self.canvas.crop.y as f32) * self.zoom + self.pan_y;
            w.set_ime_cursor_area(LogicalPosition::new(wx as f64, wy as f64), LogicalSize::new(120.0, 32.0));
        }
    }

    fn finish_text(&mut self, commit: bool) {
        self.typing_text = false;
        self.ime_preedit.clear();
        if let Some(w) = &self.window {
            w.set_ime_allowed(false);
        }
        if commit {
            self.canvas.commit_active();
        } else {
            self.canvas.active = None;
        }
    }

    fn do_copy(&mut self, event_loop: &ActiveEventLoop) {
        if self.typing_text {
            self.finish_text(true);
        }
        let img = self.canvas.render_export(&self.font);
        match io::copy_image(&img, self.cfg.copy_command.as_deref()) {
            Ok(()) => {
                io::notify(self.cfg.disable_notifications, "sima", "已复制到剪贴板");
                if self.cfg.early_exit {
                    event_loop.exit();
                } else {
                    self.show_toast("已复制到剪贴板");
                }
            }
            Err(e) => self.show_toast(e),
        }
    }

    fn do_save(&mut self, event_loop: &ActiveEventLoop) {
        if self.typing_text {
            self.finish_text(true);
        }
        let path = resolve_output_path(self.cfg.output_filename.as_deref());
        let img = self.canvas.render_export(&self.font);
        match io::save_image(&img, &path) {
            Ok(()) => {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                io::notify(self.cfg.disable_notifications, "sima", &format!("已保存到 {name}"));
                if self.cfg.early_exit {
                    event_loop.exit();
                } else {
                    self.show_toast(format!("已保存到 {name}"));
                }
            }
            Err(e) => self.show_toast(e),
        }
    }

    fn handle_ui_action(&mut self, action: UiAction, event_loop: &ActiveEventLoop) {
        match action {
            UiAction::Tool(t) => self.set_tool(t),
            UiAction::Color(i) => {
                self.canvas.color = PRESET_COLORS[i];
                if let Some(Annotation::Text { color, .. }) = &mut self.canvas.active {
                    *color = self.canvas.color;
                }
            }
            UiAction::CycleWidth => {
                let idx = WIDTH_STEPS
                    .iter()
                    .position(|&w| (w - self.canvas.stroke_width).abs() < 0.5)
                    .map_or(1, |i| (i + 1) % WIDTH_STEPS.len());
                self.canvas.stroke_width = WIDTH_STEPS[idx];
                self.canvas.font_size = match idx {
                    0 => 18.0,
                    1 => 24.0,
                    2 => 32.0,
                    _ => 42.0,
                };
                self.show_toast(format!("粗细 {}px / 字号 {}px", self.canvas.stroke_width as u32, self.canvas.font_size as u32));
            }
            UiAction::ToggleFill => {
                self.canvas.filled = !self.canvas.filled;
                if let Some(Annotation::Text { with_bg, .. }) = &mut self.canvas.active {
                    *with_bg = self.canvas.filled;
                }
                self.show_toast(if self.canvas.filled { "填充 / 文字底框：开" } else { "填充 / 文字底框：关" });
            }
            UiAction::Undo => {
                if self.canvas.undo() {
                    self.fit_view();
                }
            }
            UiAction::Redo => {
                if self.canvas.redo() {
                    self.fit_view();
                }
            }
            UiAction::Copy => self.do_copy(event_loop),
            UiAction::Save => self.do_save(event_loop),
        }
        self.request_redraw();
    }

    fn adjust_size(&mut self, delta: f32) {
        if self.canvas.tool == Tool::Text || self.typing_text {
            self.canvas.font_size = (self.canvas.font_size + delta * 4.0).clamp(12.0, 96.0);
            if let Some(Annotation::Text { size, .. }) = &mut self.canvas.active {
                *size = self.canvas.font_size;
            }
            self.show_toast(format!("字号 {}px", self.canvas.font_size as u32));
        } else {
            self.canvas.stroke_width = (self.canvas.stroke_width + delta * 2.0).clamp(1.0, 32.0);
            self.show_toast(format!("线宽 {}px", self.canvas.stroke_width as u32));
        }
    }

    fn request_redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn redraw(&mut self) {
        // Periodic live GTK theme sync (cheap stat check every 1.5s)
        if self.last_theme_check.elapsed() > Duration::from_millis(1500) {
            self.last_theme_check = Instant::now();
            self.theme.reload_if_changed();
        }
        if let Some((_, until)) = &self.toast
            && Instant::now() >= *until
        {
            self.toast = None;
        }

        let Some(window) = self.window.clone() else { return };
        let size = window.inner_size();
        let (ww, wh) = (size.width, size.height);
        if ww == 0 || wh == 0 {
            return;
        }

        // Ensure cached document pixmap is up to date
        let ver = self.canvas.dirty_version;
        let rebuild = self.cached_doc.as_ref().is_none_or(|(v, _)| *v != ver);
        if rebuild {
            let pix = self.canvas.render_cropped(&self.font, false);
            self.cached_doc = Some((ver, pix));
        }

        // Ensure reusable frame pixmap matches window size
        let need_new_frame = self
            .frame_pix
            .as_ref()
            .is_none_or(|p| p.width() != ww || p.height() != wh);
        if need_new_frame {
            self.frame_pix = Pixmap::new(ww, wh);
        }
        let Some(frame) = self.frame_pix.as_mut() else { return };

        // Clear backdrop
        frame.fill(self.theme.bg.to_skia());

        let (cw, ch) = self.canvas.img_size();
        let draw_w = cw as f32 * self.zoom;
        let draw_h = ch as f32 * self.zoom;

        // Subtle drop shadow behind canvas
        fill_rounded_rect(
            &mut frame.as_mut(),
            self.pan_x - 1.0,
            self.pan_y + 4.0,
            draw_w + 2.0,
            draw_h + 2.0,
            4.0,
            Rgba(0, 0, 0, if self.theme.dark { 95 } else { 42 }),
        );

        // Blit cached document (or document + live active annotation)
        let active_override = if self.canvas.active.is_some() {
            let mut live_doc = self.cached_doc.as_ref().unwrap().1.clone();
            let ox = -(self.canvas.crop.x as f32);
            let oy = -(self.canvas.crop.y as f32);
            if let Some(mut ann) = self.canvas.active.clone() {
                if let Annotation::Text { text, .. } = &mut ann {
                    if !self.ime_preedit.is_empty() {
                        text.push_str(&self.ime_preedit);
                    }
                    text.push('|');
                }
                canvas::draw_annotation(&mut live_doc.as_mut(), &ann, ox, oy, &self.font);
            }
            Some(live_doc)
        } else {
            None
        };

        let doc_ref = active_override
            .as_ref()
            .unwrap_or_else(|| &self.cached_doc.as_ref().unwrap().1);
        let quality = if self.zoom >= 1.5 {
            FilterQuality::Nearest
        } else {
            FilterQuality::Bilinear
        };
        let mut paint = PixmapPaint::default();
        paint.quality = quality;
        let xform = Transform::from_scale(self.zoom, self.zoom).post_translate(self.pan_x, self.pan_y);
        frame.draw_pixmap(0, 0, doc_ref.as_ref(), &paint, xform, None);

        // Draw selection bounding box if an annotation is selected
        if let Some(idx) = self.canvas.selected
            && let Some(ann) = self.canvas.annotations.get(idx)
        {
            let (x0, y0, x1, y1) = ann.bounds(&self.font);
            let sx0 = (x0 - self.canvas.crop.x as f32) * self.zoom + self.pan_x;
            let sy0 = (y0 - self.canvas.crop.y as f32) * self.zoom + self.pan_y;
            let sx1 = (x1 - self.canvas.crop.x as f32) * self.zoom + self.pan_x;
            let sy1 = (y1 - self.canvas.crop.y as f32) * self.zoom + self.pan_y;
            stroke_rounded_rect(
                &mut frame.as_mut(),
                sx0,
                sy0,
                (sx1 - sx0).max(4.0),
                (sy1 - sy0).max(4.0),
                4.0,
                1.8,
                self.theme.accent,
            );
        }

        // Draw pending crop overlay
        if let Some((a, b)) = self.canvas.pending_crop {
            let rx0 = a.x.min(b.x).clamp(0.0, cw as f32) * self.zoom + self.pan_x;
            let ry0 = a.y.min(b.y).clamp(0.0, ch as f32) * self.zoom + self.pan_y;
            let rx1 = a.x.max(b.x).clamp(0.0, cw as f32) * self.zoom + self.pan_x;
            let ry1 = a.y.max(b.y).clamp(0.0, ch as f32) * self.zoom + self.pan_y;

            // Dim outside crop area
            let mut dim = Paint::default();
            dim.set_color(Rgba(0, 0, 0, 130).to_skia());
            let mut pb = PathBuilder::new();
            if let Some(outer) = Rect::from_xywh(self.pan_x, self.pan_y, draw_w, draw_h) {
                pb.push_rect(outer);
            }
            if let Some(inner) = Rect::from_xywh(rx0, ry0, (rx1 - rx0).max(1.0), (ry1 - ry0).max(1.0)) {
                pb.push_rect(inner);
            }
            if let Some(path) = pb.finish() {
                frame.fill_path(&path, &dim, FillRule::EvenOdd, Transform::identity(), None);
            }
            stroke_rounded_rect(
                &mut frame.as_mut(),
                rx0,
                ry0,
                (rx1 - rx0).max(1.0),
                (ry1 - ry0).max(1.0),
                0.0,
                2.0,
                self.theme.accent,
            );
            let rw = (a.x - b.x).abs().round() as u32;
            let rh = (a.y - b.y).abs().round() as u32;
            let dim_label = format!("{rw} × {rh}  (Enter 确认 / Esc 取消)");
            draw_toast(&mut frame.as_mut(), &dim_label, &self.theme, &self.font);
        } else if let Some((msg, _)) = &self.toast {
            draw_toast(&mut frame.as_mut(), msg, &self.theme, &self.font);
        }

        // Draw floating bottom pill toolbar
        if self.show_toolbar {
            let layout = ToolbarLayout::build(
                ww as f32,
                wh as f32,
                self.canvas.can_undo(),
                self.canvas.can_redo(),
            );
            draw_toolbar(
                &mut frame.as_mut(),
                &layout,
                &self.canvas,
                &self.theme,
                &self.font,
                self.cursor_pos,
            );
        }

        // Blit tiny-skia premultiplied RGBA -> softbuffer 0x00RRGGBB
        if let Some(surface) = self.surface.as_mut()
            && let (Some(nw), Some(nh)) = (NonZeroU32::new(ww), NonZeroU32::new(wh))
        {
            let _ = surface.resize(nw, nh);
            if let Ok(mut buf) = surface.buffer_mut() {
                let src = frame.data();
                for (dst_px, s) in buf.iter_mut().zip(src.chunks_exact(4)) {
                    *dst_px = ((s[0] as u32) << 16) | ((s[1] as u32) << 8) | (s[2] as u32);
                }
                let _ = buf.present();
            }
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (iw, ih) = self.canvas.img_size();
        let init_w = (iw as f64 + 64.0).clamp(760.0, 1440.0);
        let init_h = (ih as f64 + 110.0).clamp(520.0, 920.0);
        let mut attrs = WindowAttributes::default()
            .with_title(self.title.clone())
            .with_inner_size(LogicalSize::new(init_w, init_h))
            .with_decorations(!self.cfg.no_window_decoration);
        if self.cfg.fullscreen {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let win = Rc::new(event_loop.create_window(attrs).expect("create window"));
        let ctx = Context::new(win.clone()).expect("softbuffer context");
        let surf = Surface::new(&ctx, win.clone()).expect("softbuffer surface");
        self.window = Some(win);
        self.surface = Some(surf);
        self.fit_view();
        self.update_cursor();
        self.request_redraw();
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some((_, until)) = &self.toast {
            if Instant::now() >= *until {
                self.toast = None;
                self.request_redraw();
                event_loop.set_control_flow(ControlFlow::Wait);
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(*until));
            }
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) => {
                if self.fit_on_resize {
                    self.fit_view();
                }
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (wx, wy) = (position.x as f32, position.y as f32);
                self.cursor_pos = Some((wx, wy));

                if let Some((sx, sy, px, py)) = self.panning {
                    self.pan_x = px + (wx - sx);
                    self.pan_y = py + (wy - sy);
                    self.fit_on_resize = false;
                    self.request_redraw();
                    return;
                }

                if let Some((idx, last, pushed)) = self.dragging_sel {
                    let cur = self.win_to_base(wx, wy);
                    let dx = cur.x - last.x;
                    let dy = cur.y - last.y;
                    if dx.abs() > 0.1 || dy.abs() > 0.1 {
                        if !pushed {
                            self.canvas.push_undo();
                        }
                        if let Some(ann) = self.canvas.annotations.get_mut(idx) {
                            ann.translate(dx, dy);
                            self.canvas.dirty_version += 1;
                        }
                        self.dragging_sel = Some((idx, cur, true));
                        self.request_redraw();
                    }
                    return;
                }

                if self.drawing {
                    if self.canvas.tool == Tool::Crop {
                        if let Some((a, _)) = self.canvas.pending_crop {
                            self.canvas.pending_crop = Some((a, self.win_to_crop(wx, wy)));
                        }
                    } else {
                        let cur = self.win_to_base(wx, wy);
                        let shift = self.mods.shift_key();
                        if let Some(ann) = &mut self.canvas.active {
                            match ann {
                                Annotation::Brush { points, .. } | Annotation::Highlighter { points, .. } => {
                                    if points.last().is_none_or(|p| (p.x - cur.x).hypot(p.y - cur.y) >= 1.5) {
                                        points.push(cur);
                                    }
                                }
                                Annotation::Arrow { start, end, .. } | Annotation::Line { start, end, .. } => {
                                    *end = if shift { snap_angle(*start, cur) } else { cur };
                                }
                                Annotation::Rect { start, end, .. } | Annotation::Ellipse { start, end, .. } => {
                                    *end = if shift { snap_square(*start, cur) } else { cur };
                                }
                                Annotation::Mosaic { end, .. } | Annotation::Blur { end, .. } => {
                                    *end = cur;
                                }
                                _ => {}
                            }
                        }
                    }
                    self.request_redraw();
                    return;
                }

                // Redraw when hovering toolbar for crisp hover highlight & tooltip
                if self.show_toolbar {
                    let (ww, wh) = self.win_size();
                    let layout = ToolbarLayout::build(ww, wh, self.canvas.can_undo(), self.canvas.can_redo());
                    if layout.in_bar(wx, wy) || wy > layout.bar_y - 40.0 {
                        self.request_redraw();
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 32.0,
                };
                if dy.abs() < 1e-4 {
                    return;
                }
                if self.mods.shift_key() {
                    self.adjust_size(dy.signum());
                } else {
                    let (mx, my) = self.cursor_pos.unwrap_or_else(|| {
                        let (ww, wh) = self.win_size();
                        (ww * 0.5, wh * 0.5)
                    });
                    let factor = if dy > 0.0 { 1.12 } else { 1.0 / 1.12 };
                    let old_z = self.zoom;
                    self.zoom = (self.zoom * factor).clamp(0.05, 16.0);
                    let ratio = self.zoom / old_z;
                    self.pan_x = mx - (mx - self.pan_x) * ratio;
                    self.pan_y = my - (my - self.pan_y) * ratio;
                    self.fit_on_resize = false;
                }
                self.request_redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some((wx, wy)) = self.cursor_pos else { return };
                match (button, state) {
                    (MouseButton::Middle, ElementState::Pressed) => {
                        self.panning = Some((wx, wy, self.pan_x, self.pan_y));
                        self.update_cursor();
                    }
                    (MouseButton::Middle, ElementState::Released) => {
                        self.panning = None;
                        self.update_cursor();
                    }
                    (MouseButton::Left, ElementState::Pressed) => {
                        if self.space_down {
                            self.panning = Some((wx, wy, self.pan_x, self.pan_y));
                            self.update_cursor();
                            return;
                        }
                        // Check toolbar click first
                        if self.show_toolbar {
                            let (ww, wh) = self.win_size();
                            let layout = ToolbarLayout::build(ww, wh, self.canvas.can_undo(), self.canvas.can_redo());
                            if let Some(hit) = layout.hit(wx, wy) {
                                if hit.enabled {
                                    self.handle_ui_action(hit.action, event_loop);
                                }
                                return;
                            }
                            if layout.in_bar(wx, wy) {
                                return;
                            }
                        }

                        let base_pt = self.win_to_base(wx, wy);
                        match self.canvas.tool {
                            Tool::Select => {
                                let hit = self.canvas.hit_test(base_pt, &self.font);
                                self.canvas.selected = hit;
                                if let Some(idx) = hit {
                                    self.dragging_sel = Some((idx, base_pt, false));
                                }
                            }
                            Tool::Crop => {
                                let cp = self.win_to_crop(wx, wy);
                                self.canvas.pending_crop = Some((cp, cp));
                                self.drawing = true;
                            }
                            Tool::Brush => {
                                self.canvas.active = Some(Annotation::Brush {
                                    points: vec![base_pt],
                                    color: self.canvas.color,
                                    width: self.canvas.stroke_width,
                                });
                                self.drawing = true;
                            }
                            Tool::Highlighter => {
                                self.canvas.active = Some(Annotation::Highlighter {
                                    points: vec![base_pt],
                                    color: self.canvas.color,
                                    width: self.canvas.stroke_width,
                                });
                                self.drawing = true;
                            }
                            Tool::Arrow => {
                                self.canvas.active = Some(Annotation::Arrow {
                                    start: base_pt,
                                    end: base_pt,
                                    color: self.canvas.color,
                                    width: self.canvas.stroke_width,
                                });
                                self.drawing = true;
                            }
                            Tool::Rect => {
                                self.canvas.active = Some(Annotation::Rect {
                                    start: base_pt,
                                    end: base_pt,
                                    color: self.canvas.color,
                                    width: self.canvas.stroke_width,
                                    filled: self.canvas.filled,
                                });
                                self.drawing = true;
                            }
                            Tool::Ellipse => {
                                self.canvas.active = Some(Annotation::Ellipse {
                                    start: base_pt,
                                    end: base_pt,
                                    color: self.canvas.color,
                                    width: self.canvas.stroke_width,
                                    filled: self.canvas.filled,
                                });
                                self.drawing = true;
                            }
                            Tool::Line => {
                                self.canvas.active = Some(Annotation::Line {
                                    start: base_pt,
                                    end: base_pt,
                                    color: self.canvas.color,
                                    width: self.canvas.stroke_width,
                                });
                                self.drawing = true;
                            }
                            Tool::Mosaic => {
                                self.canvas.active = Some(Annotation::Mosaic {
                                    start: base_pt,
                                    end: base_pt,
                                    block: (self.canvas.stroke_width as u32 * 3).clamp(8, 36),
                                });
                                self.drawing = true;
                            }
                            Tool::Blur => {
                                self.canvas.active = Some(Annotation::Blur {
                                    start: base_pt,
                                    end: base_pt,
                                    radius: (self.canvas.stroke_width as u32 * 2).clamp(4, 24),
                                });
                                self.drawing = true;
                            }
                            Tool::Marker => {
                                let num = self.canvas.next_marker;
                                self.canvas.push_undo();
                                self.canvas.next_marker += 1;
                                self.canvas.annotations.push(Annotation::Marker {
                                    pos: base_pt,
                                    number: num,
                                    color: self.canvas.color,
                                    radius: (self.canvas.stroke_width * 2.5 + 8.0).clamp(12.0, 26.0),
                                });
                                self.canvas.dirty_version += 1;
                            }
                            Tool::Text => {
                                self.start_text_at(base_pt);
                            }
                        }
                        self.request_redraw();
                    }
                    (MouseButton::Left, ElementState::Released) => {
                        if self.panning.is_some() {
                            self.panning = None;
                            self.update_cursor();
                        }
                        if self.dragging_sel.is_some() {
                            self.dragging_sel = None;
                        }
                        if self.drawing {
                            self.drawing = false;
                            if self.canvas.tool != Tool::Crop {
                                self.canvas.commit_active();
                            }
                            self.request_redraw();
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::Ime(ime) => {
                if !self.typing_text {
                    return;
                }
                match ime {
                    Ime::Preedit(s, _) => {
                        self.ime_preedit = s;
                        self.request_redraw();
                    }
                    Ime::Commit(s) => {
                        self.ime_preedit.clear();
                        if let Some(Annotation::Text { text, .. }) = &mut self.canvas.active {
                            text.push_str(&s);
                        }
                        self.request_redraw();
                    }
                    _ => {}
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Released {
                    if event.logical_key == Key::Named(NamedKey::Space) {
                        self.space_down = false;
                        self.update_cursor();
                    }
                    return;
                }

                let ctrl = self.mods.control_key();
                let shift = self.mods.shift_key();

                // Active text annotation typing mode
                if self.typing_text {
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) => {
                            self.finish_text(false);
                        }
                        Key::Named(NamedKey::Enter) if !shift => {
                            self.finish_text(true);
                        }
                        Key::Named(NamedKey::Enter) if shift => {
                            if let Some(Annotation::Text { text, .. }) = &mut self.canvas.active {
                                text.push('\n');
                            }
                        }
                        Key::Named(NamedKey::Backspace) => {
                            if let Some(Annotation::Text { text, .. }) = &mut self.canvas.active {
                                text.pop();
                            }
                        }
                        Key::Character(c) if ctrl && c.eq_ignore_ascii_case("c") => {
                            self.do_copy(event_loop);
                        }
                        Key::Character(c) if ctrl && c.eq_ignore_ascii_case("s") => {
                            self.do_save(event_loop);
                        }
                        _ => {
                            if !ctrl && !self.mods.alt_key() && self.ime_preedit.is_empty()
                                && let Some(s) = &event.text
                                && !s.chars().all(|c| c.is_control())
                                && let Some(Annotation::Text { text, .. }) = &mut self.canvas.active
                            {
                                text.push_str(s);
                            }
                        }
                    }
                    self.request_redraw();
                    return;
                }

                // Normal canvas shortcuts
                match &event.logical_key {
                    Key::Named(NamedKey::Space) => {
                        self.space_down = true;
                        self.update_cursor();
                    }
                    Key::Named(NamedKey::Tab) => {
                        self.show_toolbar = !self.show_toolbar;
                        self.request_redraw();
                    }
                    Key::Named(NamedKey::Enter) if self.canvas.pending_crop.is_some() => {
                        if self.canvas.commit_crop() {
                            self.fit_view();
                            self.show_toast("已裁剪");
                            self.request_redraw();
                        }
                    }
                    Key::Named(NamedKey::Escape) => {
                        if self.canvas.pending_crop.is_some() {
                            self.canvas.pending_crop = None;
                            self.request_redraw();
                        } else if self.canvas.selected.is_some() {
                            self.canvas.selected = None;
                            self.request_redraw();
                        } else {
                            event_loop.exit();
                        }
                    }
                    Key::Named(NamedKey::Delete | NamedKey::Backspace) => {
                        if self.canvas.delete_selected() {
                            self.request_redraw();
                        }
                    }
                    Key::Character(c) if ctrl => match c.to_ascii_lowercase().as_str() {
                        "c" => self.do_copy(event_loop),
                        "s" => self.do_save(event_loop),
                        "z" if shift => {
                            if self.canvas.redo() {
                                self.fit_view();
                                self.request_redraw();
                            }
                        }
                        "z" => {
                            if self.canvas.undo() {
                                self.fit_view();
                                self.request_redraw();
                            }
                        }
                        "y" => {
                            if self.canvas.redo() {
                                self.fit_view();
                                self.request_redraw();
                            }
                        }
                        "0" => {
                            self.fit_on_resize = true;
                            self.fit_view();
                            self.request_redraw();
                        }
                        "1" => {
                            let (ww, wh) = self.win_size();
                            let (iw, ih) = self.canvas.img_size();
                            self.zoom = 1.0;
                            self.pan_x = (ww - iw as f32) * 0.5;
                            self.pan_y = (wh - ih as f32) * 0.5;
                            self.fit_on_resize = false;
                            self.request_redraw();
                        }
                        "q" => event_loop.exit(),
                        _ => {}
                    },
                    Key::Character(c) if !self.mods.alt_key() => match c.to_ascii_lowercase().as_str() {
                        "1" => self.set_tool(Tool::Select),
                        "2" => self.set_tool(Tool::Crop),
                        "3" => self.set_tool(Tool::Brush),
                        "4" => self.set_tool(Tool::Highlighter),
                        "5" => self.set_tool(Tool::Arrow),
                        "6" => self.set_tool(Tool::Rect),
                        "7" => self.set_tool(Tool::Ellipse),
                        "8" => self.set_tool(Tool::Line),
                        "9" => self.set_tool(Tool::Mosaic),
                        "b" => self.set_tool(Tool::Blur),
                        "0" => self.set_tool(Tool::Marker),
                        "t" => self.set_tool(Tool::Text),
                        "f" => self.handle_ui_action(UiAction::ToggleFill, event_loop),
                        "[" => {
                            self.adjust_size(-1.0);
                            self.request_redraw();
                        }
                        "]" => {
                            self.adjust_size(1.0);
                            self.request_redraw();
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }
}

fn main() {
    let cfg = match parse_args(std::env::args()) {
        ParseResult::Run(c) => c,
        ParseResult::Help(h) => {
            print!("{h}");
            return;
        }
        ParseResult::Version(v) => {
            println!("{v}");
            return;
        }
        ParseResult::Error(e) => {
            eprintln!("sima: {e}");
            std::process::exit(2);
        }
    };

    let (img, name) = match io::load_image(cfg.filename.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("sima: {e}");
            std::process::exit(1);
        }
    };

    let event_loop = EventLoop::new().expect("wayland event loop");
    let mut app = App::new(cfg, img, name);
    event_loop.run_app(&mut app).expect("run app");
}
