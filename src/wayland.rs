use std::fs::File;
use std::io::ErrorKind;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use wayland_backend::client::WaylandError;
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, event_created_child};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{self, Shape as WpShape},
    wp_cursor_shape_manager_v1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1, wp_fractional_scale_v1,
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_v3,
};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1,
};
use wayland_protocols::xdg::foreign::zv2::client::{zxdg_exported_v2, zxdg_exporter_v2};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::ffi::{Context, Surface, Xkb};
use crate::lang::tr;

pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// The pictures taken from other programs, best first.
const PICTURE_TYPES: [&str; 7] =
    ["image/png", "image/tiff", "image/bmp", "image/x-bmp", "image/x-MS-bmp", "image/webp", "image/jpeg"];
const FILE_TYPE: &str = "text/uri-list";
const TEXT_TYPES: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING", "TEXT"];

/// How long a size must hold before unused buffer memory is given back.
const RESIZE_SETTLED: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Default,
    Pointer,
    Crosshair,
    Text,
    Grab,
    Grabbing,
    Move,
}

impl CursorShape {
    fn to_wp(self) -> WpShape {
        match self {
            CursorShape::Default => WpShape::Default,
            CursorShape::Pointer => WpShape::Pointer,
            CursorShape::Crosshair => WpShape::Crosshair,
            CursorShape::Text => WpShape::Text,
            CursorShape::Grab => WpShape::Grab,
            CursorShape::Grabbing => WpShape::Grabbing,
            CursorShape::Move => WpShape::Move,
        }
    }
}

/// Something handed over by another program: a picture, or a list of files if `list`.
#[derive(Debug)]
pub struct Data {
    pub from: File,
    pub list: bool,
}

#[derive(Debug)]
pub enum WlEvent {
    Configure { width: u32, height: u32 },
    ScaleChanged,
    Close,
    PointerEnter { x: f64, y: f64 },
    PointerLeave,
    PointerMotion { x: f64, y: f64 },
    PointerButton { button: u32, pressed: bool },
    PointerAxis { dy: f64 },
    Key {
        sym: u32,
        utf8: String,
        pressed: bool,
        /// Sent again because the key is still held.
        repeat: bool,
        ctrl: bool,
        shift: bool,
        alt: bool,
    },
    ImePreedit(String),
    ImeCommit(String),
    /// Something new is in the clipboard, see [`WaylandWindow::clipboard`].
    Selection,
    Dropped(Data),
}

/// Window area in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Region {
    pub const FULL: Region = Region { x0: 0.0, y0: 0.0, x1: f64::INFINITY, y1: f64::INFINITY };

    pub fn union(self, o: Region) -> Region {
        Region {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    /// Outward-rounded buffer rectangle `(x, y, w, h)`.
    fn to_buffer(self, scale: f64, w: u32, h: u32) -> (i32, i32, i32, i32) {
        let lo = |v: f64, max: u32| (v * scale).floor().clamp(0.0, max as f64) as i32;
        let hi = |v: f64, max: u32| (v * scale).ceil().clamp(0.0, max as f64) as i32;
        let (x, y) = (lo(self.x0, w), lo(self.y0, h));
        (x, y, (hi(self.x1, w) - x).max(0), (hi(self.y1, h) - y).max(0))
    }
}

struct ShmSlot {
    /// What changed on screen since this buffer was last drawn.
    stale: Option<Region>,
    fd: OwnedFd,
    pool: wl_shm_pool::WlShmPool,
    ptr: *mut u8,
    /// Bytes mapped, which may exceed what the buffer needs after shrinking.
    size: usize,
    width: u32,
    height: u32,
    stride: u32,
    buffer: wl_buffer::WlBuffer,
    busy: Arc<AtomicBool>,
}

impl ShmSlot {
    /// Row and total bytes of a buffer.
    fn layout(width: u32, height: u32) -> Result<(u32, usize), String> {
        let stride = width.checked_mul(4).ok_or(tr("The shared memory row is too long", "SHM 行宽溢出"))?;
        let size = stride.checked_mul(height)
            .filter(|&n| n <= i32::MAX as u32)
            .ok_or(tr("The shared memory buffer is too large", "SHM 缓冲区过大"))? as usize;
        Ok((stride, size))
    }

    fn new(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<WlState>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let (stride, size) = Self::layout(width, height)?;
        let fd = unsafe {
            let raw = libc::memfd_create(c"sima-shm".as_ptr(), libc::MFD_CLOEXEC);
            if raw < 0 {
                return Err(tr("memfd_create failed", "memfd_create 失败").into());
            }
            if libc::ftruncate(raw, size as libc::off_t) != 0 {
                libc::close(raw);
                return Err(tr("ftruncate failed", "ftruncate 失败").into());
            }
            OwnedFd::from_raw_fd(raw)
        };
        let ptr = unsafe {
            libc::mmap(
                null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(tr("Cannot map the shared memory", "mmap 共享内存失败").into());
        }
        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let busy = Arc::new(AtomicBool::new(false));
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            wl_shm::Format::Xrgb8888,
            qh,
            busy.clone(),
        );
        Ok(Self {
            stale: Some(Region::FULL),
            fd,
            pool,
            ptr: ptr.cast(),
            size,
            width,
            height,
            stride,
            buffer,
            busy,
        })
    }

    /// Give a released slot another size, keeping its memory. Mapping fresh pages for every
    /// step of an interactive resize costs more than drawing the frame.
    fn resize(&mut self, qh: &QueueHandle<WlState>, width: u32, height: u32) -> Result<(), String> {
        let (stride, size) = Self::layout(width, height)?;
        if size > self.size {
            let ptr = unsafe {
                if libc::ftruncate(self.fd.as_raw_fd(), size as libc::off_t) != 0 {
                    return Err(tr("ftruncate failed", "ftruncate 失败").into());
                }
                libc::mremap(self.ptr.cast(), self.size, size, libc::MREMAP_MAYMOVE)
            };
            if ptr == libc::MAP_FAILED {
                return Err(tr("Cannot remap the shared memory", "mremap 共享内存失败").into());
            }
            self.ptr = ptr.cast();
            self.size = size;
            self.pool.resize(size as i32);
        }
        self.buffer.destroy();
        self.buffer = self.pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            wl_shm::Format::Xrgb8888,
            qh,
            self.busy.clone(),
        );
        (self.width, self.height, self.stride) = (width, height, stride);
        self.stale = Some(Region::FULL);
        Ok(())
    }
}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        unsafe {
            libc::munmap(self.ptr.cast(), self.size);
        }
    }
}

type MimeTypes = Mutex<Vec<String>>;

/// The best type on offer.
fn wanted(offer: &wl_data_offer::WlDataOffer, files: bool) -> Option<&'static str> {
    first_type(offer, PICTURE_TYPES.into_iter().chain(files.then_some(FILE_TYPE)))
}

fn first_type(offer: &wl_data_offer::WlDataOffer, mut wanted: impl Iterator<Item = &'static str>) -> Option<&'static str> {
    let types = offer.data::<MimeTypes>()?.lock().ok()?;
    wanted.find(|t| types.iter().any(|o| o == t))
}

fn receive(offer: &wl_data_offer::WlDataOffer, mime: &str) -> std::io::Result<Data> {
    let (from, to) = std::io::pipe()?;
    offer.receive(mime.into(), to.as_fd());
    Ok(Data { from: OwnedFd::from(from).into(), list: mime == FILE_TYPE })
}

struct SeatEntry {
    seat: wl_seat::WlSeat,
    data_device: Option<wl_data_device::WlDataDevice>,
    /// What the clipboard holds.
    selection: Option<wl_data_offer::WlDataOffer>,
    /// What is being dragged over the window.
    drag: Option<wl_data_offer::WlDataOffer>,
    pointer: Option<wl_pointer::WlPointer>,
    cursor_shape_dev: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    text_input: Option<zwp_text_input_v3::ZwpTextInputV3>,
    xkb: Xkb,
    enter_serial: u32,
    pointer_inside: bool,
    current_cursor: Option<CursorShape>,
    ime_enabled: bool,
    ime_rect: Option<(i32, i32, i32, i32)>,
    /// The key being held and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// Repeats per second, and milliseconds before the first.
    rate: (u64, u64),
}

impl SeatEntry {
    fn new(seat: wl_seat::WlSeat) -> Self {
        Self {
            seat,
            data_device: None,
            selection: None,
            drag: None,
            pointer: None,
            cursor_shape_dev: None,
            keyboard: None,
            text_input: None,
            xkb: Xkb::new(),
            enter_serial: 0,
            pointer_inside: false,
            current_cursor: None,
            ime_enabled: false,
            ime_rect: None,
            repeat: None,
            rate: (25, 600),
        }
    }

    fn key_event(&self, key: u32, pressed: bool, repeat: bool) -> WlEvent {
        WlEvent::Key {
            sym: self.xkb.key_sym(key),
            utf8: if pressed { self.xkb.key_utf8(key) } else { String::new() },
            pressed,
            repeat,
            ctrl: self.xkb.ctrl(),
            shift: self.xkb.shift(),
            alt: self.xkb.alt(),
        }
    }
}

pub struct WlState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    decoration_mgr: Option<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1>,
    cursor_shape_mgr: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    text_input_mgr: Option<zwp_text_input_manager_v3::ZwpTextInputManagerV3>,
    fractional_mgr: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    data_mgr: Option<wl_data_device_manager::WlDataDeviceManager>,
    exporter: Option<zxdg_exporter_v2::ZxdgExporterV2>,
    exported: Option<zxdg_exported_v2::ZxdgExportedV2>,
    /// The name other programs know the window by, once it was asked for.
    handle: String,
    /// Present when buffers may use any size, which enables true fractional scaling.
    viewport: Option<wp_viewport::WpViewport>,
    seats: Vec<SeatEntry>,
    /// The seat of the last key.
    key_seat: usize,
    /// A drop whose data is still being read.
    dropped: Option<wl_data_offer::WlDataOffer>,

    surface: Option<wl_surface::WlSurface>,
    xdg_surface: Option<xdg_surface::XdgSurface>,
    xdg_toplevel: Option<xdg_toplevel::XdgToplevel>,
    decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,

    pending_axis: (f64, f64),

    // Pending configure dimensions
    pending_width: u32,
    pending_height: u32,
    configured: bool,
    /// A configure was acknowledged, but no commit has applied it yet.
    ack_pending: bool,
    resized_at: Instant,

    // IME pending state (applied on `done`)
    ime_pending_preedit: Option<String>,
    ime_pending_commit: Option<String>,

    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub frame_pending: bool,
    events: Vec<WlEvent>,
}

impl WlState {
    fn new(init_w: u32, init_h: u32) -> Self {
        Self {
            compositor: None,
            shm: None,
            wm_base: None,
            decoration_mgr: None,
            cursor_shape_mgr: None,
            text_input_mgr: None,
            fractional_mgr: None,
            viewporter: None,
            data_mgr: None,
            exporter: None,
            exported: None,
            handle: String::new(),
            viewport: None,
            seats: Vec::new(),
            key_seat: 0,
            dropped: None,
            surface: None,
            xdg_surface: None,
            xdg_toplevel: None,
            decoration: None,
            pending_axis: (0.0, 0.0),
            pending_width: init_w,
            pending_height: init_h,
            configured: false,
            ack_pending: false,
            resized_at: Instant::now(),
            ime_pending_preedit: None,
            ime_pending_commit: None,
            width: init_w,
            height: init_h,
            scale: 1.0,
            frame_pending: false,
            events: Vec::with_capacity(16),
        }
    }

    fn set_scale(&mut self, scale: f64) {
        let scale = scale.max(1.0);
        if scale != self.scale {
            self.scale = scale;
            self.events.push(WlEvent::ScaleChanged);
        }
    }
}

pub struct WaylandWindow {
    conn: Connection,
    queue: EventQueue<WlState>,
    qh: QueueHandle<WlState>,
    state: WlState,
    slots: [Option<ShmSlot>; 3],
    /// A frame drawn ahead of its turn: its slot and damage.
    ready: Option<(usize, Region)>,
    /// Buffer size on screen.
    shown: (u32, u32),
}

impl WaylandWindow {
    pub fn connect(
        title: &str,
        app_id: &str,
        init_w: u32,
        init_h: u32,
        fullscreen: bool,
        no_decoration: bool,
    ) -> Result<Self, String> {
        let conn = Connection::connect_to_env()
            .map_err(|e| tr!("Cannot connect to the Wayland compositor: {e}", "无法连接到 Wayland 合成器: {e}"))?;
        let display = conn.display();
        let mut queue = conn.new_event_queue::<WlState>();
        let qh = queue.handle();
        let mut state = WlState::new(init_w, init_h);

        let _registry = display.get_registry(&qh, ());
        queue
            .roundtrip(&mut state)
            .map_err(|e| tr!("Cannot initialize Wayland: {e}", "Wayland 初始化失败: {e}"))?;

        let compositor = state
            .compositor
            .clone()
            .ok_or(tr("The compositor has no wl_compositor", "合成器缺少 wl_compositor"))?;
        if state.shm.is_none() {
            return Err(tr("The compositor has no wl_shm", "合成器缺少 wl_shm").into());
        }
        let wm_base = state
            .wm_base
            .clone()
            .ok_or(tr("The compositor has no xdg_wm_base", "合成器缺少 xdg_wm_base"))?;

        let surface = compositor.create_surface(&qh, ());
        // Without these the compositor asks for the next whole scale, e.g. 2x on a 1.3x
        // screen, and shrinks the result: more than twice the pixels, and blurrier.
        if let (Some(mgr), Some(vp)) = (&state.fractional_mgr, &state.viewporter) {
            mgr.get_fractional_scale(&surface, &qh, ());
            state.viewport = Some(vp.get_viewport(&surface, &qh, ()));
        }
        let xdg_surf = wm_base.get_xdg_surface(&surface, &qh, ());
        let toplevel = xdg_surf.get_toplevel(&qh, ());
        toplevel.set_title(title.to_string());
        toplevel.set_app_id(app_id.to_string());
        toplevel.set_min_size(420, 300);
        if fullscreen {
            toplevel.set_fullscreen(None);
        }

        if let Some(mgr) = state.decoration_mgr.as_ref() {
            let dec = mgr.get_toplevel_decoration(&toplevel, &qh, ());
            if no_decoration {
                dec.set_mode(zxdg_toplevel_decoration_v1::Mode::ClientSide);
            } else {
                dec.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
            }
            state.decoration = Some(dec);
        }

        if let Some(mgr) = state.data_mgr.clone() {
            for (idx, entry) in state.seats.iter_mut().enumerate() {
                entry.data_device = Some(mgr.get_data_device(&entry.seat, &qh, idx));
            }
        }
        if let Some(ti_mgr) = state.text_input_mgr.clone() {
            for entry in &mut state.seats {
                entry.text_input = Some(ti_mgr.get_text_input(&entry.seat, &qh, ()));
            }
        }
        if let Some(cs_mgr) = state.cursor_shape_mgr.clone() {
            for entry in &mut state.seats {
                if entry.cursor_shape_dev.is_none()
                    && let Some(ptr) = entry.pointer.as_ref()
                {
                    entry.cursor_shape_dev = Some(cs_mgr.get_pointer(ptr, &qh, ()));
                }
            }
        }

        state.surface = Some(surface.clone());
        state.xdg_surface = Some(xdg_surf);
        state.xdg_toplevel = Some(toplevel);

        surface.commit();

        // Wait for initial xdg_surface::configure (and seat capabilities)
        while !state.configured {
            queue
                .blocking_dispatch(&mut state)
                .map_err(|e| tr!("Cannot set up the Wayland window: {e}", "Wayland 配置窗口失败: {e}"))?;
        }

        Ok(Self {
            conn,
            queue,
            qh,
            state,
            slots: [None, None, None],
            ready: None,
            shown: (0, 0),
        })
    }

    pub fn width(&self) -> u32 {
        self.state.width
    }

    pub fn height(&self) -> u32 {
        self.state.height
    }

    fn available_slot(&self) -> Option<usize> {
        self.slots.iter().position(|slot| {
            slot.as_ref().is_none_or(|s| !s.busy.load(Ordering::Acquire))
        })
    }

    /// Whether to draw now. A new size is drawn as soon as it is known and shown when its turn
    /// comes: compositors send the next size right after a commit, so drawing gets the whole
    /// frame time. Anything else waits, to include the latest input.
    pub fn can_present(&self) -> bool {
        (!self.state.frame_pending || self.ready.is_none() && self.buffer_size() != Ok(self.shown))
            && self.available_slot().is_some()
    }

    fn buffer_size(&self) -> Result<(u32, u32), String> {
        let physical = |n: u32| {
            let px = (n.max(1) as f64 * self.state.scale).round();
            if px <= i32::MAX as f64 { Ok(px as u32) } else { Err(tr("The Wayland window is too large", "Wayland 窗口尺寸溢出")) }
        };
        Ok((physical(self.width())?, physical(self.height())?))
    }

    pub fn set_title(&self, title: &str) {
        if let Some(tl) = self.state.xdg_toplevel.as_ref() {
            tl.set_title(title.to_string());
        }
    }

    /// The clipboard of whoever used the keyboard last.
    fn selection(&self) -> Option<&wl_data_offer::WlDataOffer> {
        self.state.seats.get(self.state.key_seat)?.selection.as_ref()
    }

    /// The picture or list of files in the clipboard.
    pub fn clipboard(&self) -> std::io::Result<Option<Data>> {
        let Some(offer) = self.selection() else { return Ok(None) };
        wanted(offer, true).map(|mime| receive(offer, mime)).transpose()
    }

    /// The first picture in the clipboard of any seat.
    pub fn any_picture(&self) -> std::io::Result<Option<Data>> {
        let mut offers = self.state.seats.iter().filter_map(|s| s.selection.as_ref());
        offers.find_map(|offer| Some(receive(offer, wanted(offer, false)?))).transpose()
    }

    /// The text in the clipboard.
    pub fn clipboard_text(&self) -> std::io::Result<Option<Data>> {
        let Some(offer) = self.selection() else { return Ok(None) };
        first_type(offer, TEXT_TYPES.into_iter()).map(|mime| receive(offer, mime)).transpose()
    }

    /// Tells the program something was dragged from that its data was read.
    pub fn finish_drop(&mut self) {
        if let Some(offer) = self.state.dropped.take() {
            if offer.version() >= 3 {
                offer.finish();
            }
            offer.destroy();
        }
    }

    /// The name another program's dialog can use to belong to this window. Empty if there is none.
    pub fn exported_handle(&mut self) -> String {
        if let (None, Some(exporter), Some(surface)) = (&self.state.exported, &self.state.exporter, &self.state.surface) {
            self.state.exported = Some(exporter.export_toplevel(surface, &self.qh, ()));
            let _ = self.queue.roundtrip(&mut self.state);
        }
        self.state.handle.clone()
    }

    pub fn set_cursor(&mut self, shape: CursorShape) {
        let mut changed = false;
        for entry in &mut self.state.seats {
            if !entry.pointer_inside || entry.current_cursor == Some(shape) {
                continue;
            }
            if let Some(dev) = entry.cursor_shape_dev.as_ref() {
                dev.set_shape(entry.enter_serial, shape.to_wp());
                entry.current_cursor = Some(shape);
                changed = true;
            }
        }
        if changed {
            let _ = self.conn.flush();
        }
    }

    pub fn set_ime(&mut self, enabled: bool, cursor_rect: Option<(i32, i32, i32, i32)>) {
        let mut touched = false;
        for entry in &mut self.state.seats {
            let Some(ti) = entry.text_input.as_ref() else {
                continue;
            };
            if enabled {
                // The input method answers every commit, so only tell it news.
                if entry.ime_enabled && entry.ime_rect == cursor_rect {
                    continue;
                }
                entry.ime_rect = cursor_rect;
                if !entry.ime_enabled {
                    ti.enable();
                    ti.set_content_type(
                        zwp_text_input_v3::ContentHint::None,
                        zwp_text_input_v3::ContentPurpose::Normal,
                    );
                    entry.ime_enabled = true;
                }
                if let Some((x, y, w, h)) = cursor_rect {
                    ti.set_cursor_rectangle(x, y, w.max(1), h.max(1));
                }
                ti.commit();
                touched = true;
            } else if entry.ime_enabled {
                ti.disable();
                ti.commit();
                entry.ime_enabled = false;
                touched = true;
            }
        }
        if touched {
            let _ = self.conn.flush();
        }
    }

    /// Render a frame directly into an ARGB32 Wayland SHM buffer via Cairo, and commit it
    /// once the previous one was shown.
    /// `damage` is what changed since the previous frame; drawing is clipped to what this
    /// particular buffer is missing.
    pub fn present<F>(&mut self, damage: Region, draw: F) -> Result<(), String>
    where
        F: FnOnce(&Context, f64, f64),
    {
        let logical_w = self.state.width.max(1);
        let logical_h = self.state.height.max(1);
        let scale = self.state.scale;
        let (phys_w, phys_h) = self.buffer_size()?;

        let shm = self.state.shm.as_ref().ok_or(tr("wl_shm is missing", "缺少 wl_shm"))?;

        // Never overwrite a buffer still held by the compositor.
        let idx = self.available_slot().ok_or(tr("No free shared memory buffer", "没有可用的 SHM 缓冲区"))?;

        match &mut self.slots[idx] {
            Some(s) if (s.width, s.height) == (phys_w, phys_h) => {}
            Some(s) => s.resize(&self.qh, phys_w, phys_h)?,
            empty => *empty = Some(ShmSlot::new(shm, &self.qh, phys_w, phys_h)?),
        }

        for slot in self.slots.iter_mut().flatten() {
            slot.stale = Some(slot.stale.map_or(damage, |r| r.union(damage)));
        }
        let slot = self.slots[idx].as_mut().unwrap();
        let (cx, cy, cw, ch) = slot.stale.take().unwrap_or(damage).to_buffer(scale, phys_w, phys_h);
        {
            let surf = unsafe { Surface::for_data(slot.ptr, phys_w, phys_h, slot.stride) }
                .ok_or(tr("Cannot create a Cairo surface for the shared memory buffer", "无法为 SHM 缓冲区创建 Cairo Surface"))?;
            let cr = surf.context();
            // Whole buffer pixels, so the clip never blends an edge.
            cr.clip_rect(cx as f64, cy as f64, cw as f64, ch as f64);
            cr.scale(scale, scale);
            draw(&cr, logical_w as f64, logical_h as f64);
            drop(cr);
            surf.flush();
        }

        self.ready = Some((idx, damage));
        self.commit_ready()
    }

    /// Show the frame drawn ahead, if it is its turn.
    fn commit_ready(&mut self) -> Result<(), String> {
        if self.state.frame_pending {
            return Ok(());
        }
        let Some((idx, damage)) = self.ready.take() else { return Ok(()) };
        let (phys_w, phys_h) = self.buffer_size()?;
        let Some(slot) = &mut self.slots[idx] else { return Ok(()) };
        if (slot.width, slot.height) != (phys_w, phys_h) {
            // The size changed again. That marked the window dirty, so a new frame follows.
            slot.stale = Some(Region::FULL);
            return Ok(());
        }
        let logical_w = self.state.width.max(1);
        let logical_h = self.state.height.max(1);
        let scale = self.state.scale;
        let surface = self.state.surface.as_ref().ok_or(tr("wl_surface is missing", "缺少 wl_surface"))?;
        if let Some(vp) = &self.state.viewport {
            vp.set_destination(logical_w as i32, logical_h as i32);
        } else if surface.version() >= 3 {
            surface.set_buffer_scale(scale as i32);
        }
        slot.busy.store(true, Ordering::Release);
        surface.attach(Some(&slot.buffer), 0, 0);
        if surface.version() >= 4 {
            let (x, y, w, h) = damage.to_buffer(scale, phys_w, phys_h);
            surface.damage_buffer(x, y, w, h);
        } else {
            surface.damage(0, 0, logical_w as i32, logical_h as i32);
        }
        let _cb = surface.frame(&self.qh, ());
        self.state.frame_pending = true;
        surface.commit();
        self.state.ack_pending = false;
        self.shown = (phys_w, phys_h);
        let _ = self.conn.flush();
        Ok(())
    }

    /// Apply an acknowledged configure that needs no new frame, such as one that only changes
    /// the window state. Until the commit, compositors may hold back every further resize.
    pub fn commit_ack(&mut self) {
        if self.ready.is_none()
            && std::mem::take(&mut self.state.ack_pending)
            && let Some(surface) = &self.state.surface
        {
            surface.commit();
            let _ = self.conn.flush();
        }
    }

    /// Poll for Wayland events, blocking up to `timeout_ms` (`-1` = wait forever, `0` = non-blocking).
    /// Something to read from any of `others` ends the wait as well.
    pub fn poll_events(&mut self, timeout_ms: i32, others: [Option<BorrowedFd<'_>>; 3]) -> Result<Vec<WlEvent>, String> {
        let next = self.state.seats.iter().filter_map(|s| s.repeat).map(|r| r.1).min();
        let timeout_ms = next.map_or(timeout_ms, |at| {
            let ms = at.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000) as i32;
            if timeout_ms < 0 { ms } else { ms.min(timeout_ms) }
        });
        let dispatched = self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| tr!("Cannot handle a Wayland event: {e}", "Wayland 事件分发错误: {e}"))?;
        let mut interest = libc::POLLIN;
        match self.conn.flush() {
            Ok(()) => {}
            Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => interest |= libc::POLLOUT,
            Err(e) => return Err(tr!("Cannot write to Wayland: {e}", "Wayland 写入失败: {e}")),
        }

        // Frame callbacks and buffer releases don't produce WlEvents, but
        // either can unblock a pending redraw. Never sleep through them.
        if dispatched == 0 && self.state.events.is_empty() && timeout_ms != 0 {
            if let Some(guard) = self.queue.prepare_read() {
                let other = |fd: Option<BorrowedFd>| libc::pollfd {
                    fd: fd.map_or(-1, |fd| fd.as_raw_fd()),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let mut fds = [
                    libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: interest, revents: 0 },
                    other(others[0]),
                    other(others[1]),
                    other(others[2]),
                ];
                let ret = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout_ms) };
                let pfd = fds[0];
                if ret < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != ErrorKind::Interrupted {
                        return Err(tr!("Cannot wait for Wayland: {err}", "Wayland poll 失败: {err}"));
                    }
                } else if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    return Err(tr("The Wayland connection was lost", "Wayland 连接已断开").into());
                } else if pfd.revents & libc::POLLIN != 0 {
                    match guard.read() {
                        Ok(_) => {}
                        Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                        Err(e) => return Err(tr!("Cannot read from Wayland: {e}", "Wayland 读取失败: {e}")),
                    }
                }
            }
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|e| tr!("Cannot handle a Wayland event: {e}", "Wayland 事件分发错误: {e}"))?;
        }

        // After reading, so a release that already arrived stops it first.
        let now = Instant::now();
        for i in 0..self.state.seats.len() {
            let seat = &mut self.state.seats[i];
            if let Some((key, at)) = seat.repeat
                && at <= now
            {
                seat.repeat = Some((key, now + Duration::from_millis(1000 / seat.rate.0.max(1))));
                let ev = seat.key_event(key, true, true);
                self.state.events.push(ev);
            }
        }

        self.commit_ready()?;

        // Once a resize has settled, slots must let go of memory the window no
        // longer needs. During one, the next frame reuses it.
        if self.ready.is_none() && self.state.resized_at.elapsed() >= RESIZE_SETTLED {
            let (w, h) = self.buffer_size()?;
            let need = ShmSlot::layout(w, h)?.1;
            for slot in &mut self.slots {
                if let Some(s) = slot
                    && ((s.width, s.height) != (w, h) || s.size > need)
                    && !s.busy.load(Ordering::Acquire)
                {
                    *slot = None;
                }
            }
        }
        Ok(std::mem::take(&mut self.state.events))
    }
}

// ---------- Wayland Dispatch Implementations ----------

impl Dispatch<wl_registry::WlRegistry, ()> for WlState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, 1, qh, ()));
                }
                "xdg_wm_base" => {
                    state.wm_base = Some(registry.bind(name, version.min(5), qh, ()));
                }
                "zxdg_decoration_manager_v1" => {
                    state.decoration_mgr = Some(registry.bind(name, 1, qh, ()));
                }
                "wl_seat" => {
                    let idx = state.seats.len();
                    let seat = registry.bind(name, version.min(8), qh, idx);
                    state.seats.push(SeatEntry::new(seat));
                }
                "wp_cursor_shape_manager_v1" => {
                    state.cursor_shape_mgr = Some(registry.bind(name, 1, qh, ()));
                }
                "zwp_text_input_manager_v3" => {
                    state.text_input_mgr = Some(registry.bind(name, 1, qh, ()));
                }
                "wp_fractional_scale_manager_v1" => {
                    state.fractional_mgr = Some(registry.bind(name, 1, qh, ()));
                }
                "wl_data_device_manager" => {
                    state.data_mgr = Some(registry.bind(name, version.min(3), qh, ()));
                }
                "zxdg_exporter_v2" => {
                    state.exporter = Some(registry.bind(name, 1, qh, ()));
                }
                "wp_viewporter" => {
                    state.viewporter = Some(registry.bind(name, 1, qh, ()));
                }
                _ => {}
            }
        }
    }
}

macro_rules! ignore_events {
    ($($proxy:ty),* $(,)?) => {$(
        impl Dispatch<$proxy, ()> for WlState {
            fn event(
                _: &mut Self,
                _: &$proxy,
                _: <$proxy as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}

ignore_events!(
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_viewporter::WpViewporter,
    wp_viewport::WpViewport,
    wl_data_device_manager::WlDataDeviceManager,
    zxdg_exporter_v2::ZxdgExporterV2,
);

impl Dispatch<zxdg_exported_v2::ZxdgExportedV2, ()> for WlState {
    fn event(
        state: &mut Self,
        _: &zxdg_exported_v2::ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            state.handle = handle;
        }
    }
}

impl Dispatch<wl_data_offer::WlDataOffer, MimeTypes> for WlState {
    fn event(
        _: &mut Self,
        _: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        types: &MimeTypes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event
            && let Ok(mut types) = types.lock()
        {
            types.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, usize> for WlState {
    event_created_child!(WlState, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, MimeTypes::default()),
    ]);

    fn event(
        state: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        &idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(entry) = state.seats.get_mut(idx) else { return };
        match event {
            wl_data_device::Event::Selection { id } => {
                if let Some(old) = std::mem::replace(&mut entry.selection, id) {
                    old.destroy();
                }
                state.events.push(WlEvent::Selection);
            }
            wl_data_device::Event::Enter { serial, id: Some(offer), .. } => {
                let mime = wanted(&offer, true);
                offer.accept(serial, mime.map(String::from));
                if offer.version() >= 3 {
                    let action = match mime {
                        Some(_) => wl_data_device_manager::DndAction::Copy,
                        None => wl_data_device_manager::DndAction::None,
                    };
                    offer.set_actions(action, action);
                }
                entry.drag = Some(offer);
            }
            wl_data_device::Event::Leave => {
                if let Some(offer) = entry.drag.take() {
                    offer.destroy();
                }
            }
            wl_data_device::Event::Drop => {
                let Some(offer) = entry.drag.take() else { return };
                match wanted(&offer, true).map(|mime| receive(&offer, mime)) {
                    Some(Ok(data)) => {
                        if let Some(old) = state.dropped.replace(offer) {
                            old.destroy();
                        }
                        state.events.push(WlEvent::Dropped(data));
                    }
                    _ => offer.destroy(),
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for WlState {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            // The protocol counts in 120ths.
            state.set_scale(scale as f64 / 120.0);
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for WlState {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        busy: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            busy.store(false, Ordering::Release);
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for WlState {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.frame_pending = false;
        }
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for WlState {
    fn event(
        state: &mut Self,
        _: &wl_surface::WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event
            && state.viewport.is_none()
        {
            state.set_scale(factor as f64);
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for WlState {
    fn event(
        _: &mut Self,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for WlState {
    fn event(
        state: &mut Self,
        xdg_surf: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surf.ack_configure(serial);
            state.configured = true;
            state.ack_pending = true;
            let w = state.pending_width.max(1);
            let h = state.pending_height.max(1);
            if (w, h) != (state.width, state.height) {
                state.resized_at = Instant::now();
            }
            state.width = w;
            state.height = h;
            state.events.push(WlEvent::Configure { width: w, height: h });
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for WlState {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if width > 0 {
                    state.pending_width = width as u32;
                }
                if height > 0 {
                    state.pending_height = height as u32;
                }
            }
            xdg_toplevel::Event::Close => {
                state.events.push(WlEvent::Close);
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
        _: zxdg_decoration_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1,
        _: zxdg_toplevel_decoration_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, usize> for WlState {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        &idx: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            let cs_mgr = state.cursor_shape_mgr.clone();
            if let Some(entry) = state.seats.get_mut(idx) {
                if caps.contains(wl_seat::Capability::Pointer) && entry.pointer.is_none() {
                    let ptr = seat.get_pointer(qh, idx);
                    if let Some(mgr) = cs_mgr.as_ref() {
                        entry.cursor_shape_dev = Some(mgr.get_pointer(&ptr, qh, ()));
                    }
                    entry.pointer = Some(ptr);
                }
                if caps.contains(wl_seat::Capability::Keyboard) && entry.keyboard.is_none() {
                    entry.keyboard = Some(seat.get_keyboard(qh, idx));
                }
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, usize> for WlState {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        &idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                if let Some(entry) = state.seats.get_mut(idx) {
                    entry.enter_serial = serial;
                    entry.pointer_inside = true;
                    entry.current_cursor = None;
                }
                state.events.push(WlEvent::PointerEnter {
                    x: surface_x,
                    y: surface_y,
                });
            }
            wl_pointer::Event::Leave { .. } => {
                if let Some(entry) = state.seats.get_mut(idx) {
                    entry.pointer_inside = false;
                    entry.current_cursor = None;
                }
                state.events.push(WlEvent::PointerLeave);
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.events.push(WlEvent::PointerMotion {
                    x: surface_x,
                    y: surface_y,
                });
            }
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(btn_state),
                ..
            } => {
                let pressed = btn_state == wl_pointer::ButtonState::Pressed;
                state.events.push(WlEvent::PointerButton { button, pressed });
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(axis),
                value,
                ..
            } => match axis {
                wl_pointer::Axis::VerticalScroll => state.pending_axis.1 += value,
                wl_pointer::Axis::HorizontalScroll => state.pending_axis.0 += value,
                _ => {}
            },
            wl_pointer::Event::Frame => {
                if state.pending_axis.1 != 0.0 {
                    let dy = state.pending_axis.1;
                    state.pending_axis = (0.0, 0.0);
                    state.events.push(WlEvent::PointerAxis { dy });
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        _: wp_cursor_shape_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &wp_cursor_shape_device_v1::WpCursorShapeDeviceV1,
        _: wp_cursor_shape_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, usize> for WlState {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        &idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(entry) = state.seats.get_mut(idx) else {
            return;
        };
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                entry.xkb.load_keymap_fd(fd.as_raw_fd(), size);
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                entry
                    .xkb
                    .update_mods(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(kstate),
                ..
            } => {
                let pressed = kstate == wl_keyboard::KeyState::Pressed;
                if pressed {
                    // A rate of 0 turns repeating off.
                    if entry.rate.0 > 0 && entry.xkb.repeats(key) {
                        entry.repeat = Some((key, Instant::now() + Duration::from_millis(entry.rate.1)));
                    }
                } else if entry.repeat.is_some_and(|r| r.0 == key) {
                    entry.repeat = None;
                }
                let ev = entry.key_event(key, pressed, false);
                state.key_seat = idx;
                state.events.push(ev);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                entry.rate = (rate.max(0) as u64, delay.max(0) as u64);
                entry.repeat = None;
            }
            wl_keyboard::Event::Leave { .. } => {
                entry.repeat = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        _: zwp_text_input_manager_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for WlState {
    fn event(
        state: &mut Self,
        _: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::PreeditString { text, .. } => {
                state.ime_pending_preedit = Some(text.unwrap_or_default());
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                state.ime_pending_commit = text;
            }
            zwp_text_input_v3::Event::Done { .. } => {
                if let Some(commit) = state.ime_pending_commit.take()
                    && !commit.is_empty()
                {
                    state.events.push(WlEvent::ImeCommit(commit));
                }
                if let Some(preedit) = state.ime_pending_preedit.take() {
                    state.events.push(WlEvent::ImePreedit(preedit));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_round_outward_and_stay_inside_the_buffer() {
        let r = Region { x0: 10.1, y0: -5.0, x1: 20.2, y1: 700.0 };
        assert_eq!(r.to_buffer(1.5, 300, 200), (15, 0, 16, 200));
        assert_eq!(Region::FULL.to_buffer(1.3, 300, 200), (0, 0, 300, 200));
        assert_eq!(r.union(Region::FULL).to_buffer(1.0, 300, 200), (0, 0, 300, 200));
        // Entirely off screen
        let r = Region { x0: 900.0, y0: 0.0, x1: 950.0, y1: 10.0 };
        assert_eq!(r.to_buffer(1.0, 300, 200).2, 0);
    }
}
