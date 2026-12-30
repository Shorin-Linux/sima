#[macro_use]
mod lang;

mod canvas;
mod chooser;
mod cli;
mod ffi;
mod io;
mod job;
mod png;
mod theme;
mod ui;
mod wayland;

use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::task::Poll;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use canvas::{Annotation, Canvas, PRESET_COLORS, Preview, Pt, Tool, draw_annotation, painted_bounds, snap_angle, snap_square, text_backing};
use chooser::Chooser;
use cli::{Config, ParseResult, parse_args, resolve_output_path};
use ffi::{Context, Failure, Reason, Surface};
use io::{Format, Load, Picture, Source};
use job::Job;
use lang::tr;
use theme::{Rgba, Theme};
use ui::{
    ContextMenu, Question, MAX_FONT, MAX_STROKE, MIN_FONT, MIN_STROKE, MenuAction, ToolbarLayout, UiAction,
    draw_context_menu, draw_start, draw_toast, draw_toolbar, inside, slider_track_span, start_button, t_to_size,
};
use wayland::{BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, CursorShape, Region, WaylandWindow, WlEvent};

// Standard XKB keysyms
const XK_BACKSPACE: u32 = 0xff08;
const XK_TAB: u32 = 0xff09;
const XK_RETURN: u32 = 0xff0d;
const XK_ESCAPE: u32 = 0xff1b;
const XK_LEFT: u32 = 0xff51;
const XK_RIGHT: u32 = 0xff53;
const XK_LEFT_TAB: u32 = 0xfe20;
const XK_DELETE: u32 = 0xffff;
const XK_KP_ENTER: u32 = 0xff8d;
const XK_SPACE: u32 = 0x0020;

/// How long to wait for the picture before showing the window without it.
const PATIENCE: Duration = Duration::from_millis(700);

/// When to say that closing takes a while, how long the command to copy with may take, and how
/// long everything may still take once the program is told to end.
const CLOSING_NOTICE: Duration = Duration::from_millis(300);
const COPY_LIMIT: Duration = Duration::from_secs(10);
const ENDING_LIMIT: Duration = Duration::from_secs(1);

struct View {
    zoom: f64,
    pan_x: f64,
    pan_y: f64,
    fitted: bool,
    /// The user zoomed or panned, so resizing must keep their view.
    moved: bool,
}

impl View {
    fn new() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            fitted: false,
            moved: false,
        }
    }

    fn fit(&mut self, win_w: f64, win_h: f64, img_w: f64, img_h: f64, bottom_reserve: f64) {
        let pad_x = 24.0;
        let pad_top = 18.0;
        let avail_w = (win_w - pad_x * 2.0).max(64.0);
        let avail_h = (win_h - pad_top - bottom_reserve).max(64.0);
        let z = (avail_w / img_w.max(1.0)).min(avail_h / img_h.max(1.0)).min(1.0);
        self.zoom = z.clamp(0.05, 16.0);
        self.pan_x = (win_w - img_w * self.zoom) * 0.5;
        self.pan_y = pad_top + (avail_h - img_h * self.zoom) * 0.5;
        self.fitted = true;
        self.moved = false;
    }

    fn screen_to_img(&self, sx: f64, sy: f64) -> Pt {
        Pt::new((sx - self.pan_x) / self.zoom, (sy - self.pan_y) / self.zoom)
    }

    fn img_to_screen(&self, p: Pt) -> (f64, f64) {
        (self.pan_x + p.x * self.zoom, self.pan_y + p.y * self.zoom)
    }

    fn zoom_at(&mut self, sx: f64, sy: f64, factor: f64) {
        let old = self.zoom;
        let new_z = (old * factor).clamp(old.min(0.1), 16.0);
        let ratio = new_z / old;
        self.pan_x = sx - (sx - self.pan_x) * ratio;
        self.pan_y = sy - (sy - self.pan_y) * ratio;
        self.zoom = new_z;
        self.moved = true;
    }
}

struct TextEdit {
    pos: Pt,
    text: String,
    preedit: String,
    color: Rgba,
    size: f64,
    with_bg: bool,
    /// Text from the clipboard that is still on its way.
    pasting: Option<Job<Result<String, String>>>,
}

struct ToolbarCache {
    key: (f64, f64, bool, bool),
    layout: Rc<ToolbarLayout>,
}

struct App {
    cfg: Config,
    title_base: String,
    /// The picture size in the window title.
    title_size: (u32, u32),
    /// There is no picture yet: the window only offers to open one.
    start: bool,
    /// The line in that window.
    message: String,
    /// The file the picture was read from.
    source: Option<PathBuf>,
    /// The picture came through a pipe.
    piped: bool,
    load: Option<Load>,
    /// When to say that opening takes a while.
    slow_at: Option<Instant>,
    /// The picture to open with was named in a terminal, so that is where a failure belongs.
    terminal: bool,
    fatal: Option<String>,
    /// Until then, a picture that turns up in the clipboard is opened.
    paste_until: Option<Instant>,
    /// A new picture that waits for an answer.
    question: Option<(Question, Picture)>,
    canvas: Canvas,
    text_edit: Option<TextEdit>,
    theme: Theme,
    view: View,
    last_win_size: Option<(f64, f64)>,
    cached_cropped: Option<Surface>,
    preview: Option<Preview>,
    show_toolbar: bool,
    toolbar_cache: Option<ToolbarCache>,
    context_menu: Option<ContextMenu>,

    // Pointer & interaction state
    pointer: Option<(f64, f64)>,
    left_down: bool,
    panning: bool,
    pan_last: (f64, f64),
    space_down: bool,
    shift_down: bool,
    dragging_slider: bool,
    last_hover_action: Option<UiAction>,
    last_menu_hover: Option<MenuAction>,
    dragging_ann: Option<(usize, Pt)>,
    drag_has_moved: bool,
    drag_patch: Option<canvas::DragPatch>,

    // Save path state & async native file chooser
    saved_path: Option<PathBuf>,
    /// Where `-o` put this picture, and where it put those opened before it.
    output: Option<PathBuf>,
    outputs: Vec<PathBuf>,
    last_save_dir: Option<PathBuf>,
    initial_state: io::SavedState,
    png: Option<Vec<u8>>,
    chooser: Option<Chooser>,
    has_copied: bool,
    has_saved: bool,

    // Toast & lifecycle
    toast: Option<(String, Instant)>,
    last_theme_check: Instant,
    /// The whole window needs a redraw.
    dirty: bool,
    /// Only this area does.
    region: Option<Region>,
    should_exit: bool,
}

impl App {
    fn new(cfg: Config, base: Surface, title_base: String) -> Self {
        let initial_tool = cfg.initial_tool;
        let mut canvas = Canvas::new(base, initial_tool);
        let cached = io::load_state();
        if let Some(c) = cached.color {
            canvas.color = c;
        }
        if let Some(w) = cached.stroke_width {
            canvas.stroke_width = w.clamp(MIN_STROKE, MAX_STROKE);
        }
        if let Some(s) = cached.font_size {
            canvas.font_size = s.clamp(MIN_FONT, MAX_FONT);
        }
        if let Some(f) = cached.filled {
            canvas.filled = f;
        }
        Self {
            cfg,
            title_base,
            title_size: (0, 0),
            start: false,
            message: String::new(),
            source: None,
            piped: false,
            load: None,
            slow_at: None,
            terminal: false,
            fatal: None,
            paste_until: None,
            question: None,
            canvas,
            text_edit: None,
            theme: Theme::load(),
            view: View::new(),
            last_win_size: None,
            cached_cropped: None,
            preview: None,
            show_toolbar: true,
            toolbar_cache: None,
            context_menu: None,
            pointer: None,
            left_down: false,
            panning: false,
            pan_last: (0.0, 0.0),
            space_down: false,
            shift_down: false,
            dragging_slider: false,
            last_hover_action: None,
            last_menu_hover: None,
            dragging_ann: None,
            drag_has_moved: false,
            drag_patch: None,
            saved_path: None,
            output: None,
            outputs: Vec::new(),
            last_save_dir: cached.last_save_dir.clone(),
            initial_state: cached,
            png: None,
            chooser: None,
            has_copied: false,
            has_saved: false,
            toast: None,
            last_theme_check: Instant::now(),
            dirty: true,
            region: None,
            should_exit: false,
        }
    }

    fn persist_state(&self) {
        let current = io::SavedState {
            color: Some(self.canvas.color),
            stroke_width: Some(self.canvas.stroke_width),
            font_size: Some(self.canvas.font_size),
            filled: Some(self.canvas.filled),
            last_save_dir: self.last_save_dir.clone(),
        };
        // An unchanged window must not overwrite settings from a newer window.
        if current != self.initial_state {
            io::save_state(&current);
        }
    }

    fn invalidate_cache(&mut self) {
        self.drag_patch = None;
        self.invalidate_foreground();
    }

    fn mark(&mut self, r: Region) {
        self.region = Some(self.region.map_or(r, |old| old.union(r)));
    }

    /// Redraw the toolbar, its shadow and the tooltip above it.
    fn mark_toolbar(&mut self, win_w: f64, win_h: f64) {
        let y0 = self.toolbar(win_w, win_h).bar_y - 60.0;
        self.mark(Region { x0: 0.0, y0, x1: win_w, y1: win_h });
    }

    /// Redraw the area of the annotation being drawn.
    fn mark_active(&mut self) {
        let Some(ann) = &self.canvas.active else { return };
        let (x0, y0, x1, y1) = painted_bounds(ann, self.canvas.crop, &self.theme.font_family);
        // Scaling samples neighbouring pixels.
        let pad = 2.0 + self.view.zoom;
        let (x0, y0) = self.view.img_to_screen(Pt::new(x0, y0));
        let (x1, y1) = self.view.img_to_screen(Pt::new(x1, y1));
        self.mark(Region { x0: x0 - pad, y0: y0 - pad, x1: x1 + pad, y1: y1 + pad });
    }

    /// The crop being dragged: its pixels, and where they are on screen as `(x0, y0, x1, y1)`.
    fn crop_frame(&self) -> Option<(canvas::CropRect, (f64, f64, f64, f64))> {
        let (a, b) = self.canvas.pending_crop?;
        let (iw, ih) = self.canvas.img_size();
        let r = canvas::CropRect::span(a, b, iw, ih);
        let (x0, y0) = self.view.img_to_screen(Pt::new(r.x as f64, r.y as f64));
        let (x1, y1) = self.view.img_to_screen(Pt::new((r.x + r.w) as f64, (r.y + r.h) as f64));
        Some((r, (x0, y0, x1, y1)))
    }

    /// Redraw the crop frame and its size label, which may be wider than the frame.
    fn mark_crop(&mut self, win_w: f64) {
        let Some((_, (x0, y0, x1, y1))) = self.crop_frame() else { return };
        self.mark(Region { x0: x0.min(win_w - 170.0) - 4.0, y0: y0 - 40.0, x1: x1.max(x0.max(8.0) + 170.0) + 4.0, y1: y1.max(48.0) + 4.0 });
    }

    /// The text being typed and where it goes: the text with its preedit, its place and its size on screen.
    fn editor_text(&self) -> Option<(String, (f64, f64), f64)> {
        let te = self.text_edit.as_ref()?;
        let crop = self.canvas.crop;
        let at = self.view.img_to_screen(Pt::new(te.pos.x - crop.x as f64, te.pos.y - crop.y as f64));
        Some((format!("{}{}", te.text, te.preedit), at, (te.size * self.view.zoom).max(10.0)))
    }

    fn invalidate_foreground(&mut self) {
        if let Some(patch) = &mut self.drag_patch && let Some(image) = self.cached_cropped.take() {
            patch.stage(image);
        }
        self.preview = None;
        self.cached_cropped = None;
        self.changed();
    }

    /// The picture isn't what was last encoded, copied or saved.
    fn changed(&mut self) {
        self.png = None;
        self.has_copied = false;
        self.has_saved = false;
        self.dirty = true;
    }

    // Appending a top layer doesn't change any of the layers below it.
    fn annotation_added(&mut self) {
        self.preview = None;
        if let Some(surf) = self.cached_cropped.as_mut() {
            let crop = self.canvas.crop;
            let ann = self.canvas.annotations.last().unwrap();
            draw_annotation(surf, ann, -(crop.x as f64), -(crop.y as f64), &self.theme.font_family);
        }
        self.changed();
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_millis(2200)));
        self.dirty = true;
    }

    /// Says something in the window without a picture, or above the picture.
    fn tell(&mut self, msg: String) {
        if self.start {
            self.message = msg;
            self.dirty = true;
        } else {
            self.show_toast(msg);
        }
    }

    /// Whether the picture isn't as it was opened.
    fn altered(&self) -> bool {
        let base = &self.canvas.base;
        !self.canvas.annotations.is_empty() || self.canvas.crop != canvas::CropRect::full(base.width(), base.height())
    }

    /// Whether another picture would destroy work that is nowhere else.
    fn unsaved(&self) -> bool {
        self.altered() && !(self.start || self.has_copied || self.has_saved)
    }

    /// Shows another picture, with the tool and its settings as they are.
    fn open(&mut self, picture: Picture) {
        let mut canvas = Canvas::new(picture.surface, self.canvas.tool);
        canvas.color = self.canvas.color;
        canvas.stroke_width = self.canvas.stroke_width;
        canvas.font_size = self.canvas.font_size;
        canvas.filled = self.canvas.filled;
        self.canvas = canvas;
        self.title_base = picture.name;
        self.title_size = (0, 0);
        self.source = picture.file;
        self.piped = picture.piped;
        self.saved_path = None;
        self.outputs.extend(self.output.take());
        self.start = false;
        self.message.clear();
        self.toast = None;
        self.view = View::new();
        self.context_menu = None;
        self.last_hover_action = None;
        self.dragging_ann = None;
        // It would save the new picture in the place meant for the old one.
        if self.chooser.as_ref().is_some_and(|c| c.save.is_some()) {
            self.chooser = None;
        }
        self.invalidate_cache();
    }

    /// Starts to read a picture. It takes the place of one still being read.
    fn load(&mut self, source: Source, win: &mut WaylandWindow) {
        if !matches!(source, Source::Data { dropped: true, .. }) {
            win.finish_drop();
        }
        self.paste_until = None;
        self.terminal = false;
        match Load::start(source) {
            Ok(load) => {
                self.load = Some(load);
                self.slow_at = Some(Instant::now() + Duration::from_millis(300));
            }
            Err(failure) => self.load_failed(failure),
        }
    }

    fn load_failed(&mut self, failure: Failure) {
        if self.terminal {
            self.fatal = Some(failure.text);
            self.should_exit = true;
        } else if let Reason::Said(text) = failure.reason {
            self.tell(text);
        }
    }

    /// Whether the pointer is in the middle of something that must not be interrupted.
    fn holding(&self) -> bool {
        self.left_down || self.panning || self.dragging_slider
    }

    fn poll_load(&mut self, win: &mut WaylandWindow) {
        if self.holding() {
            return;
        }
        let Some(result) = self.load.as_ref().and_then(Load::poll) else {
            if self.slow_at.is_some_and(|at| at <= Instant::now()) {
                self.slow_at = None;
                self.tell(tr("Opening…", "正在打开…").into());
                // It stays until there is a result.
                if let Some((_, until)) = &mut self.toast {
                    *until += Duration::from_secs(3600);
                }
            }
            return;
        };
        self.load = None;
        self.slow_at = None;
        self.message.clear();
        self.toast = None;
        self.dirty = true;
        win.finish_drop();
        match result {
            Ok(picture) => {
                self.commit_text_edit(win);
                self.context_menu = None;
                if self.unsaved() {
                    self.question = Some((Question { focus: 0 }, picture));
                } else {
                    self.open(picture);
                }
            }
            Err(failure) => self.load_failed(failure),
        }
        self.terminal = false;
    }

    fn cannot_paste(&mut self, why: &str) {
        self.show_toast(tr!("Cannot paste: {why}", "粘贴失败：{why}"));
    }

    fn poll_text(&mut self, win: &mut WaylandWindow) {
        let Some(te) = self.text_edit.as_mut() else { return };
        let Some(result) = te.pasting.as_ref().and_then(Job::poll) else { return };
        te.pasting = None;
        match result.and_then(|text| io::add_text(&mut te.text, &text)) {
            Ok(()) => {
                self.dirty = true;
                self.update_ime_rect(win);
            }
            Err(e) => self.cannot_paste(&e),
        }
    }

    /// Opens what is in the clipboard, or adds it to the text being typed. `asked` for by the user, or just looked at the start.
    fn paste(&mut self, asked: bool, win: &mut WaylandWindow) {
        if let Some(te) = self.text_edit.as_mut()
            && let Some(data) = win.clipboard_text().transpose()
        {
            match data.and_then(|data| Job::start(move |done| done(io::read_text(data.from)))) {
                Ok(job) => te.pasting = Some(job),
                Err(e) => self.cannot_paste(&e.to_string()),
            }
            return;
        }
        match if asked { win.clipboard() } else { win.any_picture() } {
            Ok(Some(data)) => self.load(Source::Data { from: data.from, list: data.list, dropped: false }, win),
            Ok(None) if asked => self.tell(tr("No picture in the clipboard", "剪贴板中没有图片").into()),
            Ok(None) => {}
            Err(e) => self.tell(tr!("Cannot read the picture: {e}", "读取图片失败: {e}")),
        }
    }

    fn bottom_reserve(&mut self, win_w: f64, win_h: f64) -> f64 {
        if !self.show_toolbar {
            return 18.0;
        }
        let layout = self.toolbar(win_w, win_h);
        layout.bar_h + 26.0
    }

    fn ensure_fit(&mut self, win_w: f64, win_h: f64) {
        if !self.view.fitted {
            let (iw, ih) = self.canvas.img_size();
            let reserve = self.bottom_reserve(win_w, win_h);
            self.view.fit(win_w, win_h, iw as f64, ih as f64, reserve);
            self.last_win_size = Some((win_w, win_h));
        }
    }

    fn reset_view(&mut self, win_w: f64, win_h: f64) {
        let (iw, ih) = self.canvas.img_size();
        let reserve = self.bottom_reserve(win_w, win_h);
        self.view.fit(win_w, win_h, iw as f64, ih as f64, reserve);
        self.dirty = true;
    }

    fn screen_to_base(&self, sx: f64, sy: f64) -> Pt {
        let img = self.view.screen_to_img(sx, sy);
        Pt::new(img.x + self.canvas.crop.x as f64, img.y + self.canvas.crop.y as f64)
    }

    // Motion, cursor hit-testing and rendering all use the same geometry.
    fn toolbar(&mut self, win_w: f64, win_h: f64) -> Rc<ToolbarLayout> {
        let undo = self.canvas.can_undo();
        let redo = self.canvas.can_redo();
        let key = (win_w, win_h, undo, redo);
        if let Some(cache) = &self.toolbar_cache && cache.key == key {
            return Rc::clone(&cache.layout);
        }
        let layout = Rc::new(ToolbarLayout::build(win_w, win_h, undo, redo));
        self.toolbar_cache = Some(ToolbarCache { key, layout: Rc::clone(&layout) });
        layout
    }

    fn adjust_size(&mut self, delta: f64) {
        if self.canvas.tool == Tool::Text {
            let step = if self.canvas.font_size >= 48.0 { delta * 4.0 } else { delta * 2.0 };
            self.canvas.font_size = (self.canvas.font_size + step).clamp(MIN_FONT, MAX_FONT);
            if let Some(te) = self.text_edit.as_mut() {
                te.size = self.canvas.font_size;
            }
            self.show_toast(tr!("Font size {} px", "字号 {}px", self.canvas.font_size.round() as u32));
        } else {
            let step = if self.canvas.stroke_width >= 32.0 {
                delta * 4.0
            } else if self.canvas.stroke_width >= 12.0 {
                delta * 2.0
            } else {
                delta
            };
            self.canvas.stroke_width = (self.canvas.stroke_width + step).clamp(MIN_STROKE, MAX_STROKE);
            self.show_toast(tr!("Stroke width {} px", "画笔粗细 {}px", self.canvas.stroke_width.round() as u32));
        }
        self.dirty = true;
    }

    fn update_slider_from_x(&mut self, px: f64, ww: f64, wh: f64) {
        let tb = self.toolbar(ww, wh);
        let Some(it) = tb.slider_item() else { return };
        let (x0, x1) = slider_track_span(it);
        let t = ((px - x0) / (x1 - x0)).clamp(0.0, 1.0);
        let is_text = self.canvas.tool == Tool::Text;
        let val = t_to_size(t, is_text);
        if is_text {
            if (self.canvas.font_size - val).abs() > 0.1 {
                self.canvas.font_size = val;
                if let Some(te) = self.text_edit.as_mut() {
                    te.size = val;
                }
                self.show_toast(tr!("Font size {} px", "字号 {}px", val as u32));
            }
        } else if (self.canvas.stroke_width - val).abs() > 0.1 {
            self.canvas.stroke_width = val;
            self.show_toast(tr!("Stroke width {} px", "画笔粗细 {}px", val as u32));
        }
    }

    fn update_hover_dirty(&mut self, x: f64, y: f64, ww: f64, wh: f64) {
        if let Some(menu) = self.context_menu.as_ref() {
            let next = menu.hit(x, y).map(|it| it.action);
            if next != self.last_menu_hover {
                self.last_menu_hover = next;
                self.dirty = true;
            }
            return;
        }
        if self.last_menu_hover.take().is_some() {
            self.dirty = true;
        }
        let next = if self.show_toolbar {
            self.toolbar(ww, wh).hit(x, y).map(|it| it.action)
        } else {
            None
        };
        if next != self.last_hover_action {
            self.last_hover_action = next;
            self.mark_toolbar(ww, wh);
        }
    }

    fn do_undo(&mut self, ww: f64, wh: f64) {
        let old_crop = self.canvas.crop;
        if self.canvas.undo() {
            self.invalidate_cache();
            if self.canvas.crop != old_crop {
                self.reset_view(ww, wh);
            }
        }
    }

    fn do_redo(&mut self, ww: f64, wh: f64) {
        let old_crop = self.canvas.crop;
        if self.canvas.redo() {
            self.invalidate_cache();
            if self.canvas.crop != old_crop {
                self.reset_view(ww, wh);
            }
        }
    }

    fn commit_text_edit(&mut self, win: &mut WaylandWindow) {
        if let Some(te) = self.text_edit.take() {
            let content = te.text.trim_end().to_string();
            if !content.is_empty() {
                self.canvas.push_undo();
                self.canvas.annotations.push(Rc::new(Annotation::Text {
                    pos: te.pos,
                    text: content,
                    color: te.color,
                    size: te.size,
                    with_bg: te.with_bg,
                }));
                self.annotation_added();
            } else {
                self.dirty = true;
            }
        }
        win.set_ime(false, None);
    }

    /// Tells the input method where the caret is, so its window opens beside it.
    fn update_ime_rect(&self, win: &mut WaylandWindow) {
        if let Some((text, (sx, sy), size)) = self.editor_text() {
            let (x, y, h) = caret(&text, size, |t| ffi::measure_text_standalone(t, &self.theme.font_family, size));
            win.set_ime(true, Some(((sx + x).round() as i32, (sy + y).round() as i32, 2, h.round() as i32)));
        }
    }

    fn set_tool(&mut self, tool: Tool, win: &mut WaylandWindow) {
        if self.canvas.tool == tool {
            return;
        }
        self.commit_text_edit(win);
        self.canvas.pending_crop = None;
        self.canvas.active = None;
        self.preview = None;
        self.canvas.selected = None;
        self.drag_patch = None;
        self.dragging_ann = None;
        self.canvas.tool = tool;
        self.dirty = true;
    }

    fn prepare_drag(&mut self) {
        let font = &self.theme.font_family;
        if self.cached_cropped.is_none() && self.drag_has_moved
            && let Some((idx, _)) = self.dragging_ann
            && self.canvas.selected == Some(idx)
            && idx + 1 == self.canvas.annotations.len()
            // Pango ink can extend beyond logical text and marker bounds.
            && !matches!(*self.canvas.annotations[idx], Annotation::Text { .. } | Annotation::Marker { .. })
        {
            let patch = self.drag_patch.get_or_insert_default();
            self.cached_cropped = Some(patch.draw(&self.canvas, idx, font));
        }
    }

    /// Encodes the picture, unless it hasn't changed since the last time.
    fn encode(&mut self) -> Result<&[u8], String> {
        if self.png.is_none() {
            self.prepare_drag();
            let surf = self.canvas.committed(&mut self.cached_cropped, &self.theme.font_family);
            self.png = Some(surf.to_png_bytes()?);
        }
        Ok(self.png.as_deref().unwrap_or_default())
    }

    fn copy_png(&mut self) -> Result<(), String> {
        let command = self.cfg.copy_command.clone();
        io::copy_png(self.encode()?, command.as_deref())
    }

    fn do_copy(&mut self, win: &mut WaylandWindow) {
        self.commit_text_edit(win);
        match self.copy_png() {
            Ok(()) => {
                self.has_copied = true;
                io::notify(self.cfg.disable_notifications, "sima", tr("Copied the annotated picture to the clipboard", "已复制标注图片到剪贴板"));
                self.show_toast(tr("Copied to the clipboard", "已复制到剪贴板"));
                if self.cfg.early_exit {
                    self.should_exit = true;
                }
            }
            Err(e) => self.show_toast(e),
        }
    }

    /// Whether work would be lost with the window, which leaves pictures only looked at alone.
    fn copies_on_exit(&self) -> bool {
        !(self.start || self.has_copied) && (self.cfg.early_exit || self.piped || self.altered())
    }

    /// Encodes the picture on a thread.
    ///
    /// # Safety
    /// From now on the picture must neither change nor go away before the program ends.
    unsafe fn encode_apart(&mut self) -> std::io::Result<Job<Result<Vec<u8>, String>>> {
        if let Some(png) = self.png.take() {
            return Job::start(move |done| done(Ok(png)));
        }
        self.prepare_drag();
        let surf = self.canvas.committed(&mut self.cached_cropped, &self.theme.font_family);
        // SAFETY: the caller sees to it that this outlives the thread.
        let pixels: png::Pixels<'static> = unsafe { std::mem::transmute(surf.pixels()) };
        Job::start(move |done| done(png::encode(pixels, png::Effort::Hasty)))
    }

    /// Copies the picture while the window stays, so nobody takes it for done too early.
    /// There may be no window any more. The program has to end after this.
    fn copy_and_close(&mut self, mut win: Option<WaylandWindow>) -> Result<(), String> {
        for signal in [libc::SIGTERM, libc::SIGHUP] {
            unsafe {
                if libc::signal(signal, on_signal as *const () as usize) == libc::SIG_IGN {
                    libc::signal(signal, libc::SIG_IGN);
                }
            }
        }
        self.context_menu = None;
        self.question = None;
        let notice_at = Instant::now() + CLOSING_NOTICE;
        let mut noticed = false;
        let mut until: Option<Instant> = None;
        let sooner = |old: Option<Instant>, limit| Some(old.map_or(Instant::now() + limit, |o| o.min(Instant::now() + limit)));
        // SAFETY: only the window's size is handled below, and the program ends without freeing the picture.
        let mut step = Closing::Encoding(unsafe { self.encode_apart() }.map_err(|e| e.to_string())?);
        loop {
            if let Closing::Encoding(job) = &step
                && let Some(png) = job.poll()
            {
                step = Closing::Copying(io::Copying::start(png?, self.cfg.copy_command.as_deref())?);
                until = sooner(until, COPY_LIMIT);
            }
            if let Closing::Copying(copying) = &mut step
                && let Some(result) = copying.poll()
            {
                return result;
            }
            if ENDING.swap(false, Ordering::Relaxed) {
                until = sooner(until, ENDING_LIMIT);
            }
            let now = Instant::now();
            if until.is_some_and(|at| at <= now) {
                return Err(tr("Copying took too long and was given up", "复制时间过长，已放弃").into());
            }
            if !noticed && notice_at <= now {
                noticed = true;
                self.toast = Some((tr("Copying…", "正在复制…").into(), now + Duration::from_secs(3600)));
                self.dirty = true;
            }

            let fd = match &step {
                Closing::Encoding(job) => Some(job.fd()),
                Closing::Copying(copying) => copying.fd(),
            };
            // Another thread may get the signal, and nothing tells when the command ends.
            let mut wait = if fd.is_some() { 100 } else { 10 };
            if !noticed {
                wait = wait.min(notice_at.saturating_duration_since(now).as_millis() as i32 + 1);
            }
            let Some(window) = &mut win else {
                let mut fds = libc::pollfd { fd: fd.map_or(-1, |fd| fd.as_raw_fd()), events: libc::POLLIN, revents: 0 };
                unsafe { libc::poll(&mut fds, 1, wait) };
                continue;
            };
            let Ok(events) = window.poll_events(wait, [fd, None, None]) else {
                win = None;
                continue;
            };
            for ev in events {
                match ev {
                    WlEvent::Configure { .. } | WlEvent::ScaleChanged => self.handle_event(ev, window),
                    // Before the notice it's only an impatient second press.
                    _ if !noticed => {}
                    WlEvent::Close
                    | WlEvent::Key { sym: XK_ESCAPE, pressed: true, repeat: false, .. }
                    | WlEvent::Key { sym: 0x0071 | 0x0051, pressed: true, repeat: false, ctrl: true, .. } => {
                        return Err(tr("Closed before the picture was copied", "图片还没复制完就关闭了").into());
                    }
                    _ => {}
                }
            }
            if self.dirty && window.can_present() {
                if self.present(window).is_err() {
                    win = None;
                }
            } else if !self.dirty {
                window.commit_ack();
            }
        }
    }

    /// `chosen` in a dialog just now, or known from before.
    fn save_to_path(&mut self, path: &Path, chosen: bool, win: &mut WaylandWindow) -> bool {
        self.commit_text_edit(win);
        let (path, format) = io::target(path, chosen);
        let result = if format == Format::Png {
            self.encode().and_then(|png| io::save(png, &path))
        } else {
            self.prepare_drag();
            let surf = self.canvas.committed(&mut self.cached_cropped, &self.theme.font_family);
            io::encode(surf, format).and_then(|bytes| io::save(&bytes, &path))
        };
        match result {
            Ok(()) => {
                self.has_saved = true;
                // The next screenshot doesn't belong to the folder of a photo.
                if self.source.is_none()
                    && let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    self.last_save_dir = Some(parent.to_path_buf());
                }
                let display = io::short_name(&path.file_name().unwrap_or(path.as_os_str()).to_string_lossy());
                io::notify(
                    self.cfg.disable_notifications,
                    "sima",
                    &tr!("Saved to {}", "已保存到 {}", path.display()),
                );
                if self.cfg.early_exit {
                    self.should_exit = true;
                } else {
                    self.show_toast(tr!("Saved: {display}", "已保存: {display}"));
                }
                self.saved_path = Some(path);
                true
            }
            Err(e) => {
                self.show_toast(e);
                false
            }
        }
    }

    fn trigger_save(&mut self, force_dialog: bool, win: &mut WaylandWindow) {
        self.commit_text_edit(win);
        if !force_dialog {
            if let Some(tpl) = self.cfg.output_filename.as_deref() {
                let mut path = resolve_output_path(Some(tpl));
                if self.outputs.contains(&path) {
                    path = self.output.clone().unwrap_or_else(|| io::beside(&path));
                }
                if self.save_to_path(&path, false, win) {
                    self.output = Some(path);
                }
                return;
            }
            if let Some(existing) = self.saved_path.clone() {
                self.save_to_path(&existing, false, win);
                return;
            }
        }
        let suggested = self.suggested_path();
        self.choose(Some(suggested), win);
    }

    fn suggested_path(&self) -> PathBuf {
        if let Some(path) = &self.saved_path {
            return path.clone();
        }
        if self.cfg.output_filename.is_none()
            && let Some(file) = &self.source
        {
            return io::suggest(file);
        }
        let resolved = resolve_output_path(self.cfg.output_filename.as_deref());
        if self.cfg.output_filename.is_none()
            && let Some(dir) = self.last_save_dir.as_ref()
            && dir.is_dir()
            && let Some(name) = resolved.file_name()
        {
            return dir.join(name);
        }
        resolved
    }

    /// Asks where to save, or without a suggestion which picture to open. One question at a time.
    fn choose(&mut self, save: Option<PathBuf>, win: &mut WaylandWindow) {
        if self.chooser.is_some() {
            return;
        }
        match Chooser::open(save, win.exported_handle()) {
            Ok(chooser) => self.chooser = Some(chooser),
            Err(e) => self.tell(tr!("Could not open the file chooser: {e}", "打开文件选择器失败: {e}")),
        }
    }

    fn poll_chooser(&mut self, win: &mut WaylandWindow) {
        let Some(chooser) = self.chooser.as_mut() else { return };
        let result = chooser.poll();
        if matches!(result, Ok(Poll::Pending)) {
            return;
        }
        let (saving, elsewhere) = (chooser.save.is_some(), chooser.elsewhere);
        self.chooser = None;
        match result {
            Ok(Poll::Ready(Some(path))) if saving => {
                self.save_to_path(&path, true, win);
            }
            Ok(Poll::Ready(Some(path))) => self.load(Source::File(path), win),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && saving => {
                // Nothing can ask, so it goes where nothing is in the way.
                let path = self.source.as_deref().map_or_else(|| resolve_output_path(None), io::suggest);
                if self.save_to_path(&path, false, win)
                    && elsewhere
                    && let Some(path) = &self.saved_path
                {
                    let path = io::shorten(&path.to_string_lossy(), 60);
                    self.show_toast(tr!("Not on this computer, saved to {path}", "所选位置不在本机，已保存到 {path}"));
                    if let Some((_, until)) = &mut self.toast {
                        *until += Duration::from_secs(3);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && elsewhere => {
                self.tell(tr("That file is not on this computer", "所选文件不在本机").into());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.tell(
                tr("No file chooser found (xdg-desktop-portal, zenity or kdialog)", "没有可用的文件选择器（xdg-desktop-portal、zenity 或 kdialog）").into(),
            ),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => self.tell(tr("No file was chosen", "未选择文件").into()),
            Err(e) => self.tell(tr!("Could not read from the file chooser: {e}", "文件选择器读取失败: {e}")),
            _ => {}
        }
    }

    /// Whether there are only a few buttons in the window, instead of a picture to work on.
    fn has_panel(&self) -> bool {
        self.start || self.question.is_some()
    }

    /// The button of the start window or of the question at the pointer.
    fn panel_hit(&self, ww: f64, wh: f64) -> Option<usize> {
        let at = self.pointer?;
        let font = &self.theme.font_family;
        if self.question.is_none() {
            return inside(start_button(font, ww, wh), at).then_some(0);
        }
        let scratch = Surface::new(1, 1).ok()?;
        Question::layout(&scratch.context(), font, ww, wh).buttons.iter().position(|&b| inside(b, at))
    }

    fn press_panel(&mut self, button: usize, win: &mut WaylandWindow) {
        match self.question.take() {
            Some((_, picture)) if button == 1 => self.open(picture),
            Some(_) => self.dirty = true,
            None => self.choose(None, win),
        }
    }

    /// Pointer and keys while there is no picture to work on, or a question about it.
    fn handle_panel_event(&mut self, ev: WlEvent, win: &mut WaylandWindow) {
        let (ww, wh) = (win.width() as f64, win.height() as f64);
        let before = self.panel_hit(ww, wh);
        match ev {
            WlEvent::PointerEnter { x, y } | WlEvent::PointerMotion { x, y } => self.pointer = Some((x, y)),
            WlEvent::PointerLeave => self.pointer = None,
            WlEvent::PointerButton { button: BTN_LEFT, pressed: true } => {
                if let Some(button) = before {
                    self.press_panel(button, win);
                }
                return;
            }
            WlEvent::Key { sym, pressed, repeat: false, ctrl, shift, alt: false, .. } => {
                self.shift_down = shift;
                if sym == XK_SPACE && !pressed {
                    self.space_down = false;
                }
                if !pressed {
                    return;
                }
                let focus = self.question.as_mut().map(|(q, _)| &mut q.focus);
                match (sym, focus) {
                    (0x0071 | 0x0051, _) if ctrl => self.should_exit = true, // Ctrl+Q
                    (0x006f | 0x004f, None) if ctrl => self.choose(None, win), // Ctrl+O
                    (0x0076 | 0x0056, None) if ctrl => self.paste(true, win), // Ctrl+V
                    _ if ctrl => {}
                    (XK_ESCAPE, None) => self.should_exit = true,
                    (XK_ESCAPE, _) => self.press_panel(0, win),
                    (XK_TAB | XK_LEFT_TAB | XK_LEFT | XK_RIGHT, Some(focus)) => {
                        *focus = match sym {
                            XK_LEFT => 0,
                            XK_RIGHT => 1,
                            _ => 1 - *focus,
                        };
                        self.dirty = true;
                    }
                    (XK_RETURN | XK_KP_ENTER | XK_SPACE, focus) => {
                        let button = focus.map_or(0, |f| *f);
                        self.press_panel(button, win);
                    }
                    _ => {}
                }
                return;
            }
            _ => return,
        }
        if self.panel_hit(ww, wh) != before {
            self.dirty = true;
        }
    }

    fn compute_cursor(&mut self, win_w: f64, win_h: f64) -> CursorShape {
        if self.has_panel() {
            return if self.panel_hit(win_w, win_h).is_some() { CursorShape::Pointer } else { CursorShape::Default };
        }
        if self.panning || self.dragging_slider {
            return CursorShape::Grabbing;
        }
        if self.space_down {
            return CursorShape::Grab;
        }
        let Some((px, py)) = self.pointer else {
            return CursorShape::Default;
        };
        if let Some(menu) = self.context_menu.as_ref() {
            if let Some(it) = menu.hit(px, py) {
                return if it.enabled { CursorShape::Pointer } else { CursorShape::Default };
            }
            return CursorShape::Default;
        }
        if self.show_toolbar {
            let tb = self.toolbar(win_w, win_h);
            if let Some(it) = tb.hit(px, py) {
                return if it.enabled { CursorShape::Pointer } else { CursorShape::Default };
            }
            if tb.in_bar(px, py) {
                return CursorShape::Default;
            }
        }
        match self.canvas.tool {
            Tool::Select => {
                let base_pt = self.screen_to_base(px, py);
                if self.dragging_ann.is_some()
                    || self.canvas.hit_test(base_pt, &self.theme.font_family).is_some()
                {
                    CursorShape::Move
                } else {
                    CursorShape::Default
                }
            }
            Tool::Text => CursorShape::Text,
            _ => CursorShape::Crosshair,
        }
    }

    fn handle_toolbar_action(&mut self, action: UiAction, win: &mut WaylandWindow) {
        let (ww, wh) = (win.width() as f64, win.height() as f64);
        match action {
            UiAction::Tool(t) => self.set_tool(t, win),
            UiAction::Color(idx) => {
                if let Some(&c) = PRESET_COLORS.get(idx) {
                    self.canvas.color = c;
                    if let Some(te) = self.text_edit.as_mut() {
                        te.color = c;
                    }
                    self.dirty = true;
                }
            }
            UiAction::SizeSlider => {}
            UiAction::ToggleFill => {
                self.canvas.filled = !self.canvas.filled;
                if let Some(te) = self.text_edit.as_mut() {
                    te.with_bg = self.canvas.filled;
                }
                self.show_toast(if self.canvas.filled { tr("Fill / text background: on", "填充 / 底框：开") } else { tr("Fill / text background: off", "填充 / 底框：关") });
                self.dirty = true;
            }
            UiAction::Undo => self.do_undo(ww, wh),
            UiAction::Redo => self.do_redo(ww, wh),
            UiAction::ResetView => self.reset_view(ww, wh),
            UiAction::Copy => self.do_copy(win),
            UiAction::Save => self.trigger_save(false, win),
        }
    }

    fn handle_menu_action(&mut self, action: MenuAction, win: &mut WaylandWindow) {
        let (ww, wh) = (win.width() as f64, win.height() as f64);
        match action {
            MenuAction::Copy => self.do_copy(win),
            MenuAction::Save => self.trigger_save(false, win),
            MenuAction::SaveAs => self.trigger_save(true, win),
            MenuAction::Undo => self.do_undo(ww, wh),
            MenuAction::Redo => self.do_redo(ww, wh),
            MenuAction::ToggleToolbar => {
                self.show_toolbar = !self.show_toolbar;
                self.dirty = true;
            }
            MenuAction::ResetView => self.reset_view(ww, wh),
        }
    }

    fn handle_event(&mut self, ev: WlEvent, win: &mut WaylandWindow) {
        let (ww, wh) = (win.width() as f64, win.height() as f64);
        match ev {
            WlEvent::Configure { width, height } => {
                let (w, h) = (width as f64, height as f64);
                if self.last_win_size == Some((w, h)) && self.context_menu.is_none() {
                    return;
                }
                // Compositors often resize right after mapping. Follow until the view is touched.
                if !self.view.moved {
                    let (iw, ih) = self.canvas.img_size();
                    let reserve = self.bottom_reserve(w, h);
                    self.view.fit(w, h, iw as f64, ih as f64, reserve);
                } else if let Some((old_w, old_h)) = self.last_win_size {
                    // Preserve user's zoom & pan, keeping the viewport center anchored.
                    self.view.pan_x += (w - old_w) * 0.5;
                    self.view.pan_y += (h - old_h) * 0.5;
                }
                self.last_win_size = Some((w, h));
                self.context_menu = None;
                self.dirty = true;
            }
            WlEvent::ScaleChanged => {
                self.dirty = true;
            }
            WlEvent::Close => {
                self.should_exit = true;
            }
            WlEvent::Selection => {
                if self.paste_until.is_some_and(|until| Instant::now() < until) {
                    self.paste(false, win);
                }
            }
            WlEvent::Dropped(data) => self.load(Source::Data { from: data.from, list: data.list, dropped: true }, win),
            ev if self.has_panel() => self.handle_panel_event(ev, win),
            WlEvent::PointerEnter { x, y } => {
                self.pointer = Some((x, y));
                self.update_hover_dirty(x, y, ww, wh);
            }
            WlEvent::PointerLeave => {
                self.pointer = None;
                if self.last_hover_action.take().is_some() || self.last_menu_hover.take().is_some() {
                    self.dirty = true;
                }
            }
            WlEvent::PointerMotion { x, y } => {
                self.pointer = Some((x, y));
                if self.panning {
                    self.view.pan_x += x - self.pan_last.0;
                    self.view.pan_y += y - self.pan_last.1;
                    self.pan_last = (x, y);
                    self.view.moved = true;
                    self.dirty = true;
                    return;
                }
                if self.dragging_slider {
                    self.update_slider_from_x(x, ww, wh);
                    return;
                }
                if self.context_menu.is_some() {
                    self.update_hover_dirty(x, y, ww, wh);
                    return;
                }
                if self.left_down {
                    self.on_left_drag(x, y, ww);
                } else {
                    self.update_hover_dirty(x, y, ww, wh);
                }
            }
            WlEvent::PointerButton { button, pressed } => {
                let Some((px, py)) = self.pointer else { return };
                match button {
                    BTN_LEFT => {
                        if pressed {
                            self.on_left_press(px, py, ww, wh, win);
                        } else {
                            self.on_left_release(ww, wh);
                        }
                    }
                    BTN_RIGHT => {
                        if pressed {
                            // While drawing it takes back what's being drawn.
                            if !self.cancel_drawing() && !self.left_down {
                                self.commit_text_edit(win);
                                self.context_menu = Some(ContextMenu::open(
                                    px,
                                    py,
                                    ww,
                                    wh,
                                    self.canvas.can_undo(),
                                    self.canvas.can_redo(),
                                    self.show_toolbar,
                                ));
                                self.dirty = true;
                            }
                        }
                    }
                    BTN_MIDDLE => {
                        self.panning = pressed;
                        if pressed {
                            self.context_menu = None;
                            self.pan_last = (px, py);
                        }
                        self.dirty = true;
                    }
                    _ => {}
                }
            }
            WlEvent::PointerAxis { dy } => {
                if dy.abs() < 1e-4 {
                    return;
                }
                let step = if dy < 0.0 { 1.0 } else { -1.0 };
                let Some((px, py)) = self.pointer else { return };

                // Scrolling over the size widget adjusts brush/font size directly!
                if self.show_toolbar {
                    let tb = self.toolbar(ww, wh);
                    if let Some(it) = tb.hit(px, py)
                        && it.action == UiAction::SizeSlider
                    {
                        self.adjust_size(step);
                        return;
                    }
                }
                if self.shift_down {
                    self.adjust_size(step);
                } else {
                    let factor = if dy < 0.0 { 1.12 } else { 1.0 / 1.12 };
                    self.view.zoom_at(px, py, factor);
                    self.dirty = true;
                }
            }
            WlEvent::Key {
                sym,
                utf8,
                pressed,
                repeat,
                ctrl,
                shift,
                alt,
            } => {
                if repeat && !repeats(sym, ctrl, alt, self.text_edit.is_some()) {
                    return;
                }
                self.shift_down = shift;
                if sym == XK_SPACE {
                    self.space_down = pressed;
                    if !pressed {
                        self.panning = false;
                    }
                }
                if !pressed {
                    return;
                }
                self.on_key_press(sym, &utf8, ctrl, shift, alt, win);
            }
            WlEvent::ImePreedit(pre) => {
                if let Some(te) = self.text_edit.as_mut() {
                    te.preedit = pre;
                    self.dirty = true;
                }
            }
            WlEvent::ImeCommit(text) => {
                if let Some(te) = self.text_edit.as_mut() {
                    te.preedit.clear();
                    te.text.push_str(&text);
                    self.dirty = true;
                }
            }
        }
    }

    fn on_left_press(&mut self, px: f64, py: f64, ww: f64, wh: f64, win: &mut WaylandWindow) {
        if let Some(menu) = self.context_menu.take() {
            self.dirty = true;
            if let Some(it) = menu.hit(px, py) {
                if it.enabled {
                    self.handle_menu_action(it.action, win);
                }
            }
            return;
        }

        if self.space_down {
            self.panning = true;
            self.pan_last = (px, py);
            self.dirty = true;
            return;
        }

        if self.show_toolbar {
            let tb = self.toolbar(ww, wh);
            if let Some(it) = tb.hit(px, py) {
                if it.action == UiAction::SizeSlider {
                    self.dragging_slider = true;
                    self.dirty = true;
                    self.update_slider_from_x(px, ww, wh);
                } else if it.enabled {
                    self.handle_toolbar_action(it.action, win);
                }
                return;
            }
            if tb.in_bar(px, py) {
                return;
            }
        }

        let base_pt = self.screen_to_base(px, py);
        let img_pt = self.view.screen_to_img(px, py);

        if self.canvas.tool == Tool::Text {
            self.commit_text_edit(win);
            self.text_edit = Some(TextEdit {
                pos: base_pt,
                text: String::new(),
                preedit: String::new(),
                color: self.canvas.color,
                size: self.canvas.font_size,
                with_bg: self.canvas.filled,
                pasting: None,
            });
            self.update_ime_rect(win);
            self.dirty = true;
            return;
        }

        self.commit_text_edit(win);
        self.left_down = true;
        self.drag_patch = None;
        self.drag_has_moved = false;

        match self.canvas.tool {
            Tool::Select => {
                if let Some(idx) = self.canvas.hit_test(base_pt, &self.theme.font_family) {
                    self.canvas.selected = Some(idx);
                    self.dragging_ann = Some((idx, base_pt));
                } else {
                    self.canvas.selected = None;
                    self.dragging_ann = None;
                }
                self.dirty = true;
            }
            Tool::Crop => {
                self.canvas.pending_crop = Some((img_pt, img_pt));
                self.dirty = true;
            }
            Tool::Brush => {
                self.canvas.active = Some(Annotation::Brush {
                    points: vec![base_pt],
                    color: self.canvas.color,
                    width: self.canvas.stroke_width,
                });
                self.dirty = true;
            }
            Tool::Highlighter => {
                self.canvas.active = Some(Annotation::Highlighter {
                    points: vec![base_pt],
                    color: self.canvas.color,
                    width: (self.canvas.stroke_width * 3.5).max(14.0),
                });
                self.dirty = true;
            }
            Tool::Arrow => {
                self.canvas.active = Some(Annotation::Arrow {
                    start: base_pt,
                    end: base_pt,
                    color: self.canvas.color,
                    width: self.canvas.stroke_width,
                });
                self.dirty = true;
            }
            Tool::Rect => {
                self.canvas.active = Some(Annotation::Rect {
                    start: base_pt,
                    end: base_pt,
                    color: self.canvas.color,
                    width: self.canvas.stroke_width,
                    filled: self.canvas.filled,
                });
                self.dirty = true;
            }
            Tool::Ellipse => {
                self.canvas.active = Some(Annotation::Ellipse {
                    start: base_pt,
                    end: base_pt,
                    color: self.canvas.color,
                    width: self.canvas.stroke_width,
                    filled: self.canvas.filled,
                });
                self.dirty = true;
            }
            Tool::Line => {
                self.canvas.active = Some(Annotation::Line {
                    start: base_pt,
                    end: base_pt,
                    color: self.canvas.color,
                    width: self.canvas.stroke_width,
                });
                self.dirty = true;
            }
            Tool::Mosaic => {
                let block = (self.canvas.stroke_width * 2.0).round().clamp(6.0, 64.0) as u32;
                self.canvas.active = Some(Annotation::Mosaic {
                    start: base_pt,
                    end: base_pt,
                    block,
                });
                self.dirty = true;
            }
            Tool::Marker => {
                self.canvas.push_undo();
                let num = self.canvas.next_marker;
                self.canvas.next_marker += 1;
                self.canvas.annotations.push(Rc::new(Annotation::Marker {
                    pos: base_pt,
                    number: num,
                    color: self.canvas.color,
                    radius: (self.canvas.stroke_width * 1.8).clamp(11.0, 44.0),
                }));
                self.left_down = false;
                self.annotation_added();
            }
            Tool::Text => unreachable!(),
        }
    }

    /// Drops the shape or crop being drawn. False when there is none.
    fn cancel_drawing(&mut self) -> bool {
        if self.canvas.active.take().is_none() && self.canvas.pending_crop.take().is_none() {
            return false;
        }
        self.preview = None;
        self.left_down = false;
        self.dirty = true;
        true
    }

    fn on_left_drag(&mut self, px: f64, py: f64, ww: f64) {
        let base_pt = self.screen_to_base(px, py);
        let img_pt = self.view.screen_to_img(px, py);

        if let Some((idx, prev)) = self.dragging_ann {
            if self.canvas.selected != Some(idx) || base_pt == prev {
                return;
            }
            // A selection click must neither allocate a snapshot nor clear redo.
            if !self.drag_has_moved {
                self.canvas.push_undo();
                self.drag_has_moved = true;
            }
            if let Some(ann) = self.canvas.annotations.get_mut(idx) {
                Rc::make_mut(ann).translate(base_pt.x - prev.x, base_pt.y - prev.y);
                self.dragging_ann = Some((idx, base_pt));
                self.invalidate_foreground();
            }
            return;
        }

        if let Some((a, _)) = self.canvas.pending_crop {
            self.mark_crop(ww);
            self.canvas.pending_crop = Some((a, img_pt));
            self.mark_crop(ww);
            return;
        }

        let before = self.region;
        self.mark_active();
        let mut changed = false;
        if let Some(ann) = self.canvas.active.as_mut() {
            match ann {
                Annotation::Brush { points, .. } | Annotation::Highlighter { points, .. } => {
                    if let Some(&last) = points.last()
                        && (last.x - base_pt.x).hypot(last.y - base_pt.y) >= 1.5
                    {
                        points.push(base_pt);
                        changed = true;
                    }
                }
                Annotation::Arrow { start, end, .. } | Annotation::Line { start, end, .. } => {
                    *end = if self.shift_down { snap_angle(*start, base_pt) } else { base_pt };
                    changed = true;
                }
                Annotation::Rect { start, end, .. }
                | Annotation::Ellipse { start, end, .. }
                | Annotation::Mosaic { start, end, .. } => {
                    *end = if self.shift_down { snap_square(*start, base_pt) } else { base_pt };
                    changed = true;
                }
                _ => {}
            }
        }
        if changed {
            self.mark_active();
        } else {
            self.region = before;
        }
    }

    fn on_left_release(&mut self, ww: f64, wh: f64) {
        if self.dragging_slider {
            self.dragging_slider = false;
            self.dirty = true;
        }
        if self.panning {
            self.panning = false;
            self.dirty = true;
        }
        if !self.left_down {
            return;
        }
        self.left_down = false;
        self.dragging_ann = None;
        self.drag_patch = None;

        if self.canvas.active.is_some() {
            let previous_len = self.canvas.annotations.len();
            self.canvas.commit_active();
            if self.canvas.annotations.len() > previous_len {
                self.annotation_added();
            } else {
                self.preview = None;
                self.dirty = true;
            }
        }
        if self.canvas.pending_crop.is_some() {
            if self.canvas.commit_crop() {
                self.invalidate_cache();
                self.reset_view(ww, wh);
                self.show_toast(tr!("Cropped to {}×{}", "已裁剪为 {}×{}", self.canvas.crop.w, self.canvas.crop.h));
            } else {
                self.dirty = true;
            }
        }
    }

    fn on_key_press(
        &mut self,
        sym: u32,
        utf8: &str,
        ctrl: bool,
        shift: bool,
        alt: bool,
        win: &mut WaylandWindow,
    ) {
        let (ww, wh) = (win.width() as f64, win.height() as f64);

        // Close context menu on Escape
        if self.context_menu.is_some() && sym == XK_ESCAPE {
            self.context_menu = None;
            self.dirty = true;
            return;
        }

        // Text editing mode takes priority for non-Ctrl typing
        if self.text_edit.is_some() && !ctrl && !alt {
            match sym {
                XK_ESCAPE => {
                    self.text_edit = None;
                    win.set_ime(false, None);
                    self.dirty = true;
                    return;
                }
                XK_RETURN | XK_KP_ENTER => {
                    if shift {
                        if let Some(te) = self.text_edit.as_mut() {
                            te.text.push('\n');
                            self.dirty = true;
                        }
                    } else {
                        self.commit_text_edit(win);
                    }
                    return;
                }
                XK_BACKSPACE => {
                    if let Some(te) = self.text_edit.as_mut() {
                        te.text.pop();
                        self.dirty = true;
                    }
                    return;
                }
                _ => {
                    if !utf8.is_empty() && !utf8.chars().all(|c| c.is_control()) {
                        if let Some(te) = self.text_edit.as_mut() {
                            te.text.push_str(utf8);
                            self.dirty = true;
                        }
                        return;
                    }
                }
            }
        }

        if ctrl {
            match sym {
                0x0063 | 0x0043 => self.do_copy(win),                          // Ctrl+C
                0x0073 | 0x0053 => self.trigger_save(shift, win),              // Ctrl+S / Ctrl+Shift+S
                0x007a | 0x005a => {                                           // Ctrl+Z / Ctrl+Shift+Z
                    if shift {
                        self.do_redo(ww, wh);
                    } else {
                        self.do_undo(ww, wh);
                    }
                }
                0x0079 | 0x0059 => {                                           // Ctrl+Y
                    self.do_redo(ww, wh);
                }
                0x006f | 0x004f => self.choose(None, win),                     // Ctrl+O
                0x0076 | 0x0056 => self.paste(true, win),                      // Ctrl+V
                0x0071 | 0x0051 => self.should_exit = true,                    // Ctrl+Q
                _ => {}
            }
            return;
        }

        if alt {
            return;
        }

        match sym {
            XK_ESCAPE => {
                if self.cancel_drawing() {
                } else if self.canvas.selected.is_some() {
                    self.canvas.selected = None;
                    self.dirty = true;
                } else {
                    self.should_exit = true;
                }
            }
            XK_TAB => {
                self.show_toolbar = !self.show_toolbar;
                self.dirty = true;
            }
            XK_DELETE | XK_BACKSPACE => {
                if self.canvas.delete_selected() {
                    self.invalidate_cache();
                }
            }
            0x005b => self.adjust_size(-1.0), // '['
            0x005d => self.adjust_size(1.0),  // ']'
            0x002d => {                       // '-'
                self.view.zoom_at(ww * 0.5, wh * 0.5, 1.0 / 1.15);
                self.dirty = true;
            }
            0x003d | 0x002b => {              // '=' / '+'
                self.view.zoom_at(ww * 0.5, wh * 0.5, 1.15);
                self.dirty = true;
            }
            0x0030 => self.reset_view(ww, wh), // '0'
            // Tool shortcuts (1-9, 0/b/h/a/r/e/l/m/u/n/t/c/v/f)
            0x0031 | 0x0076 => self.set_tool(Tool::Select, win),      // 1 / v
            0x0032 | 0x0063 => self.set_tool(Tool::Crop, win),        // 2 / c
            0x0033 | 0x0062 => self.set_tool(Tool::Brush, win),       // 3 / b
            0x0034 | 0x0068 => self.set_tool(Tool::Highlighter, win), // 4 / h
            0x0035 | 0x0061 => self.set_tool(Tool::Arrow, win),       // 5 / a
            0x0036 | 0x0072 => self.set_tool(Tool::Rect, win),        // 6 / r
            0x0037 | 0x0065 => self.set_tool(Tool::Ellipse, win),     // 7 / e
            0x0038 | 0x006c => self.set_tool(Tool::Line, win),        // 8 / l
            0x0039 | 0x006d => self.set_tool(Tool::Mosaic, win),      // 9 / m
            0x006e => self.set_tool(Tool::Marker, win),               // n
            0x0074 => self.set_tool(Tool::Text, win),                 // t
            0x0066 => {                                               // f
                self.canvas.filled = !self.canvas.filled;
                self.show_toast(if self.canvas.filled { tr("Fill / text background: on", "填充 / 底框：开") } else { tr("Fill / text background: off", "填充 / 底框：关") });
                self.dirty = true;
            }
            _ => {}
        }
    }

    /// Draws what changed.
    fn present(&mut self, win: &mut WaylandWindow) -> Result<(), String> {
        let damage = if self.dirty { Region::FULL } else { self.region.unwrap_or(Region::FULL) };
        win.present(damage, |cr, w, h| self.render(cr, w, h))?;
        self.dirty = false;
        self.region = None;
        Ok(())
    }

    fn render(&mut self, cr: &Context, win_w: f64, win_h: f64) {
        // Backdrop
        cr.set_color(self.theme.bg);
        cr.paint();
        if self.start {
            draw_start(cr, &self.message, &self.theme, self.pointer, win_w, win_h);
            return;
        }
        self.ensure_fit(win_w, win_h);

        let (iw, ih) = self.canvas.img_size();
        let draw_w = iw as f64 * self.view.zoom;
        let draw_h = ih as f64 * self.view.zoom;

        // Subtle canvas shadow
        let shade = if self.theme.dark { 90 } else { 36 };
        cr.shadow(self.view.pan_x, self.view.pan_y, draw_w, draw_h, 1.0, 16.0, shade);

        self.prepare_drag();
        let font = &self.theme.font_family;
        let source = self.canvas.committed(&mut self.cached_cropped, font);
        let image = if let Some(active) = &self.canvas.active {
            let preview = self.preview.get_or_insert_with(|| Preview::new(source));
            preview.draw(source, active, self.canvas.crop, font)
        } else {
            source
        };
        cr.blit_surface(image, self.view.pan_x, self.view.pan_y, self.view.zoom, self.view.zoom >= 3.0);

        // Thin canvas border
        cr.stroke_rounded_rect(
            self.view.pan_x - 0.5,
            self.view.pan_y - 0.5,
            draw_w + 1.0,
            draw_h + 1.0,
            1.0,
            1.0,
            self.theme.border,
        );

        // Selection box
        if let Some(idx) = self.canvas.selected
            && let Some(ann) = self.canvas.annotations.get(idx)
        {
            let (x0, y0, x1, y1) = ann.bounds(&self.theme.font_family);
            let ox = self.canvas.crop.x as f64;
            let oy = self.canvas.crop.y as f64;
            let (sx0, sy0) = self.view.img_to_screen(Pt::new(x0 - ox, y0 - oy));
            let (sx1, sy1) = self.view.img_to_screen(Pt::new(x1 - ox, y1 - oy));
            cr.stroke_rounded_rect(
                sx0 - 4.0,
                sy0 - 4.0,
                (sx1 - sx0).max(8.0) + 8.0,
                (sy1 - sy0).max(8.0) + 8.0,
                4.0,
                1.6,
                self.theme.accent,
            );
        }

        // Live text editor preview + caret
        if let Some(te) = self.text_edit.as_ref()
            && let Some((display, (sx, sy), px_size)) = self.editor_text()
        {
            let (tw, th) = if display.is_empty() {
                (0.0, px_size * 1.25)
            } else {
                cr.measure_text(&display, &self.theme.font_family, px_size)
            };
            let box_w = tw.max(24.0) + 12.0;
            let box_h = th.max(px_size * 1.25) + 8.0;

            if te.with_bg {
                cr.fill_rounded_rect(sx - 6.0, sy - 4.0, box_w, box_h, 6.0, text_backing(te.color));
            }
            cr.stroke_rounded_rect(sx - 6.0, sy - 4.0, box_w, box_h, 6.0, 1.3, self.theme.accent);
            if !display.is_empty() {
                cr.draw_text(&display, sx, sy, &self.theme.font_family, px_size, te.color);
            }
            // Caret line
            let (cx, cy, ch) = caret(&display, px_size, |t| cr.measure_text(t, &self.theme.font_family, px_size));
            cr.set_color(self.theme.accent);
            cr.set_line_width(1.8);
            cr.move_to(sx + cx + 1.0, sy + cy + 1.0);
            cr.line_to(sx + cx + 1.0, sy + cy + ch - 1.0);
            cr.stroke();
        }

        // Pending crop overlay
        if let Some((r, (sx0, sy0, sx1, sy1))) = self.crop_frame() {
            let rw = (sx1 - sx0).max(1.0);
            let rh = (sy1 - sy0).max(1.0);
            cr.save();
            cr.set_even_odd();
            cr.new_path();
            cr.rectangle(self.view.pan_x, self.view.pan_y, draw_w, draw_h);
            cr.rectangle(sx0, sy0, rw, rh);
            cr.set_color(Rgba(0, 0, 0, 130));
            cr.fill();
            cr.restore();

            cr.stroke_rounded_rect(sx0, sy0, rw, rh, 1.0, 1.6, self.theme.accent);
            let badge = format!("{} × {}", r.w, r.h);
            let (bw, bh) = cr.measure_text(&badge, &self.theme.font_family, 11.5);
            let bx = sx0.clamp(8.0, (win_w - bw - 20.0).max(8.0));
            let by = (sy0 - bh - 12.0).max(8.0);
            cr.fill_rounded_rect(bx, by, bw + 14.0, bh + 6.0, 6.0, self.theme.surface);
            cr.draw_text(&badge, bx + 7.0, by + 3.0, &self.theme.font_family, 11.5, self.theme.text);
        }

        // Bottom floating responsive toolbar
        if self.show_toolbar {
            let layout = self.toolbar(win_w, win_h);
            let hover = if self.context_menu.is_some() || self.question.is_some() { None } else { self.pointer };
            draw_toolbar(cr, &layout, &self.canvas, &self.theme, hover, self.dragging_slider, win_w);
        }

        // Right-click context menu
        if let Some(menu) = self.context_menu.as_ref() {
            draw_context_menu(cr, menu, &self.theme, self.pointer);
        }

        if let Some((question, _)) = &self.question {
            question.draw(cr, &self.theme, self.pointer, win_w, win_h);
        }

        // Top toast
        if let Some((msg, until)) = self.toast.as_ref()
            && Instant::now() < *until
        {
            draw_toast(cr, msg, &self.theme, win_w);
        }
    }
}

/// Where the caret goes after `text`, as x, y and height from its corner. `measure` sizes text.
fn caret(text: &str, size: f64, measure: impl Fn(&str) -> (f64, f64)) -> (f64, f64, f64) {
    if text.is_empty() {
        return (0.0, 0.0, size * 1.25);
    }
    let last = text.rsplit('\n').next().unwrap_or_default();
    let h = measure(text).1 / text.split('\n').count() as f64;
    (if last.is_empty() { 0.0 } else { measure(last).0 }, measure(text).1 - h, h)
}

/// What a held key may do again and again. The rest, like copying, happens once.
fn repeats(sym: u32, ctrl: bool, alt: bool, typing: bool) -> bool {
    match sym {
        _ if alt => false,
        _ if ctrl => matches!(sym, 0x007a | 0x005a | 0x0079 | 0x0059),
        XK_ESCAPE | XK_RETURN | XK_KP_ENTER | XK_TAB => false,
        _ if typing => true,
        _ => matches!(sym, 0x005b | 0x005d | 0x002d | 0x003d | 0x002b),
    }
}

fn main() {
    let cfg = match parse_args(std::env::args_os()) {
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

    let source = match &cfg.filename {
        None => Source::Clipboard,
        Some(path) if path.as_os_str() == "-" => Source::Stdin,
        Some(path) => Source::File(path.clone()),
    };
    // Whoever writes into a pipe may be waiting for the user, like a screenshot of an area.
    // A window in the way would be wrong.
    let patience = match &source {
        Source::Stdin => None,
        Source::File(path) if !path.is_file() => None,
        _ => Some(PATIENCE),
    };
    let from_clipboard = cfg.filename.is_none();
    let terminal = matches!(source, Source::File(_)) && std::io::IsTerminal::is_terminal(&std::io::stderr());
    let (first, load) = match Load::start(source) {
        Ok(load) => match load.wait(patience) {
            None => (None, Some(load)),
            first => (first, None),
        },
        Err(failure) => (Some(Err(failure)), None),
    };
    let mut message = String::new();
    let mut paste_until = None;
    let picture = match first {
        Some(Ok(picture)) => Some(picture),
        Some(Err(failure)) => {
            if from_clipboard {
                // wl-paste only looked for a PNG, if it's installed at all.
                paste_until = Some(Instant::now() + Duration::from_secs(1));
            } else if failure.reason != Reason::Empty {
                eprintln!("sima: {}", failure.text);
                if terminal {
                    std::process::exit(1);
                }
                message = match failure.reason {
                    Reason::Said(text) => text,
                    _ => tr("What came in is not a picture", "输入的内容不是图片").into(),
                };
            }
            None
        }
        None => {
            message = tr("Opening…", "正在打开…").into();
            None
        }
    };

    let (init_w, init_h, title) = match &picture {
        Some(p) => {
            let (iw, ih) = (p.surface.width(), p.surface.height());
            ((iw + 80).clamp(720, 1440), (ih + 140).clamp(500, 940), format!("sima — {} ({iw}×{ih})", p.name))
        }
        None => (960, 640, "sima".to_string()),
    };

    let mut win = match WaylandWindow::connect(
        &title,
        "sima",
        init_w,
        init_h,
        cfg.fullscreen,
        cfg.no_window_decoration,
    ) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("sima: {e}");
            std::process::exit(1);
        }
    };

    let mut app = match picture {
        Some(p) => {
            let mut app = App::new(cfg, p.surface, p.name);
            app.title_size = app.canvas.img_size();
            app.source = p.file;
            app.piped = p.piped;
            app
        }
        None => {
            let nothing = Surface::new(1, 1).unwrap_or_else(|e| {
                eprintln!("sima: {e}");
                std::process::exit(1);
            });
            let mut app = App::new(cfg, nothing, String::new());
            app.start = true;
            (app.message, app.load, app.terminal, app.paste_until) = (message, load, terminal, paste_until);
            app
        }
    };

    let mut connected = true;
    // connect() queued the initial Configure. Render it once via the normal loop.
    while !app.should_exit {
        // Compute poll timeout (for toast auto-hide, async file dialog, or theme live reload)
        let mut timeout_ms: i32 = 1500;
        if let Some((_, until)) = app.toast {
            let now = Instant::now();
            if now >= until {
                app.toast = None;
                app.dirty = true;
                timeout_ms = 0;
            } else {
                let rem = (until - now).as_millis() as i32;
                timeout_ms = timeout_ms.min(rem.max(10));
            }
        }
        if let Some(at) = app.slow_at {
            let rem = at.saturating_duration_since(Instant::now()).as_millis() as i32 + 1;
            timeout_ms = timeout_ms.min(rem);
        }
        let chooser_fd = app.chooser.as_ref().and_then(Chooser::fd);
        // A chooser can close stdout just before it exits. Don't poll a hung-up fd.
        if app.chooser.is_some() && chooser_fd.is_none() {
            timeout_ms = timeout_ms.min(80);
        }
        // A picture that has to wait would end every wait at once.
        let load_fd = app.load.as_ref().filter(|_| !app.holding()).map(Load::fd);

        let text_fd = app.text_edit.as_ref().and_then(|te| te.pasting.as_ref()).map(Job::fd);

        let events = match win.poll_events(timeout_ms, [chooser_fd, load_fd, text_fd]) {
            Ok(ev) => ev,
            Err(e) => {
                eprintln!("sima: {e}");
                connected = false;
                break;
            }
        };

        let had_input = !events.is_empty();
        for ev in events {
            app.handle_event(ev, &mut win);
            if app.should_exit {
                break;
            }
        }

        if app.should_exit {
            break;
        }
        app.poll_chooser(&mut win);
        app.poll_load(&mut win);
        app.poll_text(&mut win);
        if app.should_exit {
            break;
        }

        // Live-reload GTK theme every ~1.5s
        if app.last_theme_check.elapsed() >= Duration::from_millis(1500) {
            app.last_theme_check = Instant::now();
            if app.theme.reload_if_changed() {
                let done = (app.has_copied, app.has_saved);
                app.invalidate_cache();
                (app.has_copied, app.has_saved) = done;
            }
        }

        // Typing moves the caret
        if had_input && app.dirty {
            app.update_ime_rect(&mut win);
        }

        // Update compositor cursor shape per region
        if had_input || app.dirty || app.region.is_some() {
            let cursor = app.compute_cursor(win.width() as f64, win.height() as f64);
            win.set_cursor(cursor);
        }

        // Update window title if crop changed
        if (app.dirty || app.region.is_some()) && win.can_present() {
            let (cw, ch) = app.canvas.img_size();
            if !app.start && app.title_size != (cw, ch) {
                win.set_title(&format!("sima — {} ({cw}×{ch})", app.title_base));
                app.title_size = (cw, ch);
            }
            if let Err(e) = app.present(&mut win) {
                eprintln!("sima: {}", tr!("Cannot draw: {e}", "渲染失败: {e}"));
                connected = false;
                break;
            }
        } else if !app.dirty {
            win.commit_ack();
        }
    }

    app.chooser = None;
    app.load = None;
    app.commit_text_edit(&mut win);
    app.persist_state();
    if app.copies_on_exit()
        && let Err(e) = app.copy_and_close(connected.then_some(win))
    {
        eprintln!("sima: {e}");
    }
    if let Some(text) = &app.fatal {
        eprintln!("sima: {text}");
    }
    // Not `return`: a thread may still be reading the picture.
    std::process::exit(app.fatal.is_some() as i32);
}

/// Somebody wants the program to end.
static ENDING: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    ENDING.store(true, Ordering::Relaxed);
}

/// The last thing to do with a picture.
enum Closing {
    Encoding(Job<Result<Vec<u8>, String>>),
    Copying(io::Copying),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_top_layer_matches_full_render_with_clipping_and_coalesced_motion() {
        let mut base = Surface::new(160, 120).unwrap();
        for (i, byte) in base.data_mut().iter_mut().enumerate() {
            *byte = if i % 4 == 3 { 255 } else { (i * 57) as u8 };
        }
        base.mark_dirty();
        let mut app = App::new(Config::default(), base, String::new());
        app.canvas.crop = canvas::CropRect { x: 12, y: 9, w: 130, h: 91 };
        let start = Pt::new(30., 28.);
        let end = Pt::new(80., 64.);
        app.canvas.annotations.push(Rc::new(Annotation::Mosaic { start, end, block: 4 }));
        app.canvas.annotations.push(Rc::new(Annotation::Rect {
            start, end, color: PRESET_COLORS[0], width: 6., filled: true,
        }));
        app.canvas.selected = Some(1);
        app.dragging_ann = Some((1, start));
        app.left_down = true;
        for x in [75., 60., -10., -160., 17.] {
            app.on_left_drag(x - 1., 25., 400.);
            app.on_left_drag(x, 25., 400.);
            app.prepare_drag();
            assert!(app.drag_patch.is_some());
            let expected = app.canvas.render_cropped(&app.theme.font_family);
            assert!(app.cached_cropped.as_ref().unwrap().data() == expected.data());
        }
        app.on_left_release(800., 600.);
        assert!(app.drag_patch.is_none());
        app.do_undo(800., 600.);
        assert!(app.cached_cropped.is_none());
    }

    #[test]
    fn view_refits_on_resize_until_the_user_moves_it() {
        let mut view = View::new();
        view.fit(720., 940., 640., 1200., 80.);
        let first = view.zoom;
        view.fit(1200., 800., 640., 1200., 80.);
        assert!(view.zoom < first && !view.moved);
        assert!(view.pan_y >= 0. && view.pan_y + 1200. * view.zoom <= 720.);
        view.zoom_at(10., 10., 1.12);
        assert!(view.moved);
    }

    #[test]
    fn toolbar_cache_tracks_resize_and_history() {
        let mut app = App::new(Config::default(), Surface::new(64, 64).unwrap(), String::new());
        let first = app.toolbar(800., 600.);
        assert!(Rc::ptr_eq(&first, &app.toolbar(800., 600.)));
        let resized = app.toolbar(1400., 600.);
        assert!(!Rc::ptr_eq(&first, &resized));
        app.canvas.push_undo();
        let updated = app.toolbar(1400., 600.);
        assert!(updated.items.iter().any(|it| it.action == UiAction::Undo && it.enabled));
        assert!(app.canvas.undo());
        let undone = app.toolbar(1400., 600.);
        assert!(undone.items.iter().any(|it| it.action == UiAction::Redo && it.enabled));
    }

    #[test]
    fn exports_match_full_render_across_layer_changes_and_undo() {
        let mut app = App::new(Config::default(), Surface::new(64, 64).unwrap(), String::new());
        let assert_render = |app: &mut App| {
            let font = &app.theme.font_family;
            let actual = app.canvas.committed(&mut app.cached_cropped, font);
            let expected = app.canvas.render_cropped(font);
            assert!(actual.data() == expected.data());
        };
        assert_render(&mut app);
        assert!(app.cached_cropped.is_none());
        let start = Pt::new(3., 4.);
        let end = Pt::new(52., 60.);
        for ann in [
            Annotation::Brush { points: vec![start, end], color: PRESET_COLORS[0], width: 4. },
            Annotation::Mosaic { start, end, block: 5 },
        ] {
            app.canvas.active = Some(ann);
            app.left_down = true;
            app.on_left_release(800., 600.);
            assert_render(&mut app);
        }
        app.do_undo(800., 600.);
        assert_render(&mut app);
        app.do_redo(800., 600.);
        assert_render(&mut app);
    }

    #[test]
    fn caret_follows_the_last_line() {
        let measure = |t: &str| (t.split('\n').map(|l| l.len()).max().unwrap_or(0) as f64 * 10.0, t.split('\n').count() as f64 * 20.0);
        assert_eq!(caret("", 16.0, measure), (0.0, 0.0, 20.0));
        assert_eq!(caret("hello", 16.0, measure), (50.0, 0.0, 20.0));
        assert_eq!(caret("hello\nab", 16.0, measure), (20.0, 20.0, 20.0));
        assert_eq!(caret("hello\nab\n", 16.0, measure), (0.0, 40.0, 20.0));
    }

    #[test]
    fn only_harmless_keys_repeat() {
        assert!(repeats(XK_BACKSPACE, false, false, true) && !repeats(XK_BACKSPACE, false, false, false));
        assert!(repeats(0x7a, true, false, false) && !repeats(0x63, true, false, true));
        assert!(!repeats(XK_ESCAPE, false, false, true) && !repeats(XK_RETURN, false, false, true));
    }

    #[test]
    fn selection_preserves_redo_and_drag_creates_one_independent_snapshot() {
        let mut app = App::new(Config::default(), Surface::new(64, 64).unwrap(), String::new());
        let pos = Pt::new(20., 20.);
        for _ in 0..2 {
            app.canvas.active = Some(Annotation::Brush {
                points: vec![pos],
                color: PRESET_COLORS[0],
                width: 4.,
            });
            app.canvas.commit_active();
        }
        assert!(app.canvas.undo());
        let original = app.canvas.annotations[0].clone();
        app.canvas.selected = Some(0);
        app.dragging_ann = Some((0, pos));
        app.on_left_drag(20., 20., 400.);
        assert!(app.canvas.can_redo());
        app.on_left_drag(21., 21., 400.);
        app.on_left_drag(25., 30., 400.);
        assert!(!app.canvas.can_redo());
        assert!(!Rc::ptr_eq(&original, &app.canvas.annotations[0]));
        assert!(app.canvas.undo());
        assert!(Rc::ptr_eq(&original, &app.canvas.annotations[0]));
        assert!(app.canvas.redo());
        let Annotation::Brush { points, .. } = &*app.canvas.annotations[0] else { panic!() };
        assert_eq!(points, &[Pt::new(25., 30.)]);
    }

    #[test]
    fn closing_copies_only_what_was_changed() {
        let mut app = App::new(Config::default(), Surface::new(64, 64).unwrap(), String::new());
        assert!(!app.copies_on_exit());
        app.canvas.active = Some(Annotation::Line { start: Pt::new(3., 4.), end: Pt::new(52., 60.), color: PRESET_COLORS[0], width: 4. });
        app.left_down = true;
        app.on_left_release(800., 600.);
        assert!(app.copies_on_exit());
        app.has_copied = true;
        assert!(!app.copies_on_exit());
        app.do_undo(800., 600.);
        assert!(!app.copies_on_exit());
        app.piped = true;
        assert!(app.copies_on_exit());
        app.piped = false;
        app.canvas.crop.w = 20;
        assert!(app.copies_on_exit());
        app.do_redo(800., 600.);
        app.canvas.annotations.clear();
        app.canvas.crop.w = 64;
        app.cfg.early_exit = true;
        assert!(app.copies_on_exit());
    }
}
