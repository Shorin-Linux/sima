use std::io::ErrorKind;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wayland_backend::client::WaylandError;
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{self, Shape as WpShape},
    wp_cursor_shape_manager_v1,
};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_v3,
};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1,
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::ffi::{Context, Surface, Xkb};

pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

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

#[derive(Clone, Debug)]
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
        ctrl: bool,
        shift: bool,
        alt: bool,
    },
    ImePreedit(String),
    ImeCommit(String),
}

struct ShmSlot {
    ptr: *mut u8,
    size: usize,
    width: u32,
    height: u32,
    stride: u32,
    buffer: wl_buffer::WlBuffer,
    busy: Arc<AtomicBool>,
}

impl ShmSlot {
    fn new(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<WlState>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);
        let stride = width.checked_mul(4).ok_or("SHM 行宽溢出")?;
        let size = stride.checked_mul(height)
            .filter(|&n| n <= i32::MAX as u32)
            .ok_or("SHM 缓冲区过大")? as usize;
        let fd = unsafe {
            let raw = libc::memfd_create(c"sima-shm".as_ptr(), libc::MFD_CLOEXEC);
            if raw < 0 {
                return Err("memfd_create 失败".into());
            }
            if libc::ftruncate(raw, size as libc::off_t) != 0 {
                libc::close(raw);
                return Err("ftruncate 失败".into());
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
            return Err("mmap 共享内存失败".into());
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
        // wl_buffer retains the pool, and mmap stays valid after fd is closed.
        pool.destroy();
        Ok(Self {
            ptr: ptr.cast(),
            size,
            width,
            height,
            stride,
            buffer,
            busy,
        })
    }
}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        self.buffer.destroy();
        unsafe {
            libc::munmap(self.ptr.cast(), self.size);
        }
    }
}

struct SeatEntry {
    seat: wl_seat::WlSeat,
    pointer: Option<wl_pointer::WlPointer>,
    cursor_shape_dev: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    text_input: Option<zwp_text_input_v3::ZwpTextInputV3>,
    xkb: Xkb,
    enter_serial: u32,
    pointer_inside: bool,
    current_cursor: Option<CursorShape>,
    ime_enabled: bool,
}

impl SeatEntry {
    fn new(seat: wl_seat::WlSeat) -> Self {
        Self {
            seat,
            pointer: None,
            cursor_shape_dev: None,
            keyboard: None,
            text_input: None,
            xkb: Xkb::new(),
            enter_serial: 0,
            pointer_inside: false,
            current_cursor: None,
            ime_enabled: false,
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
    seats: Vec<SeatEntry>,

    surface: Option<wl_surface::WlSurface>,
    xdg_surface: Option<xdg_surface::XdgSurface>,
    xdg_toplevel: Option<xdg_toplevel::XdgToplevel>,
    decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,

    pending_axis: (f64, f64),

    // Pending configure dimensions
    pending_width: u32,
    pending_height: u32,
    configured: bool,

    // IME pending state (applied on `done`)
    ime_pending_preedit: Option<String>,
    ime_pending_commit: Option<String>,

    pub width: u32,
    pub height: u32,
    pub scale: i32,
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
            seats: Vec::new(),
            surface: None,
            xdg_surface: None,
            xdg_toplevel: None,
            decoration: None,
            pending_axis: (0.0, 0.0),
            pending_width: init_w,
            pending_height: init_h,
            configured: false,
            ime_pending_preedit: None,
            ime_pending_commit: None,
            width: init_w,
            height: init_h,
            scale: 1,
            frame_pending: false,
            events: Vec::with_capacity(16),
        }
    }
}

pub struct WaylandWindow {
    conn: Connection,
    queue: EventQueue<WlState>,
    qh: QueueHandle<WlState>,
    state: WlState,
    slots: [Option<ShmSlot>; 3],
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
            .map_err(|e| format!("无法连接到 Wayland 合成器: {e}"))?;
        let display = conn.display();
        let mut queue = conn.new_event_queue::<WlState>();
        let qh = queue.handle();
        let mut state = WlState::new(init_w, init_h);

        let _registry = display.get_registry(&qh, ());
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland 初始化失败: {e}"))?;

        let compositor = state
            .compositor
            .clone()
            .ok_or("合成器缺少 wl_compositor")?;
        if state.shm.is_none() {
            return Err("合成器缺少 wl_shm".into());
        }
        let wm_base = state
            .wm_base
            .clone()
            .ok_or("合成器缺少 xdg_wm_base")?;

        let surface = compositor.create_surface(&qh, ());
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
                .map_err(|e| format!("Wayland 配置窗口失败: {e}"))?;
        }

        Ok(Self {
            conn,
            queue,
            qh,
            state,
            slots: [None, None, None],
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

    pub fn can_present(&self) -> bool {
        !self.state.frame_pending && self.available_slot().is_some()
    }

    fn buffer_size(&self) -> Result<(u32, u32), String> {
        let scale = self.state.scale.max(1) as u32;
        let physical = |n: u32| n.max(1).checked_mul(scale).ok_or("Wayland 窗口尺寸溢出");
        Ok((physical(self.width())?, physical(self.height())?))
    }


    pub fn set_title(&self, title: &str) {
        if let Some(tl) = self.state.xdg_toplevel.as_ref() {
            tl.set_title(title.to_string());
        }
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

    /// Render a frame directly into an ARGB32 Wayland SHM buffer via Cairo and commit it.
    pub fn present<F>(&mut self, draw: F) -> Result<(), String>
    where
        F: FnOnce(&Context, f64, f64),
    {
        let logical_w = self.state.width.max(1);
        let logical_h = self.state.height.max(1);
        let scale = self.state.scale.max(1);
        let (phys_w, phys_h) = self.buffer_size()?;

        let shm = self.state.shm.as_ref().ok_or("缺少 wl_shm")?;

        // Never overwrite a buffer still held by the compositor.
        let idx = self.available_slot().ok_or("没有可用的 SHM 缓冲区")?;

        let needs_alloc = self.slots[idx]
            .as_ref()
            .is_none_or(|s| s.width != phys_w || s.height != phys_h);
        if needs_alloc {
            self.slots[idx] = Some(ShmSlot::new(shm, &self.qh, phys_w, phys_h)?);
        }

        let slot = self.slots[idx].as_mut().unwrap();
        {
            let surf = unsafe { Surface::for_data(slot.ptr, phys_w, phys_h, slot.stride) }
                .ok_or("无法为 SHM 缓冲区创建 Cairo Surface")?;
            let cr = surf.context();
            if scale > 1 {
                cr.scale(scale as f64, scale as f64);
            }
            draw(&cr, logical_w as f64, logical_h as f64);
            drop(cr);
            surf.flush();
        }

        let surface = self.state.surface.as_ref().ok_or("缺少 wl_surface")?;
        if surface.version() >= 3 {
            surface.set_buffer_scale(scale);
        }
        slot.busy.store(true, Ordering::Release);
        surface.attach(Some(&slot.buffer), 0, 0);
        if surface.version() >= 4 {
            surface.damage_buffer(0, 0, phys_w as i32, phys_h as i32);
        } else {
            surface.damage(0, 0, logical_w as i32, logical_h as i32);
        }
        let _cb = surface.frame(&self.qh, ());
        self.state.frame_pending = true;
        surface.commit();
        let _ = self.conn.flush();
        Ok(())
    }

    /// Poll for Wayland events, blocking up to `timeout_ms` (`-1` = wait forever, `0` = non-blocking).
    pub fn poll_events(&mut self, timeout_ms: i32, dialog_fd: Option<BorrowedFd<'_>>) -> Result<Vec<WlEvent>, String> {
        let dispatched = self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| format!("Wayland 事件分发错误: {e}"))?;
        let mut interest = libc::POLLIN;
        match self.conn.flush() {
            Ok(()) => {}
            Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => interest |= libc::POLLOUT,
            Err(e) => return Err(format!("Wayland 写入失败: {e}")),
        }

        // Frame callbacks and buffer releases don't produce WlEvents, but
        // either can unblock a pending redraw. Never sleep through them.
        if dispatched == 0 && self.state.events.is_empty() && timeout_ms != 0 {
            if let Some(guard) = self.queue.prepare_read() {
                let mut fds = [
                    libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: interest, revents: 0 },
                    libc::pollfd {
                        fd: dialog_fd.map_or(-1, |fd| fd.as_raw_fd()),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                let ret = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout_ms) };
                let pfd = fds[0];
                if ret < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != ErrorKind::Interrupted {
                        return Err(format!("Wayland poll 失败: {err}"));
                    }
                } else if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    return Err("Wayland 连接已断开".into());
                } else if pfd.revents & libc::POLLIN != 0 {
                    match guard.read() {
                        Ok(_) => {}
                        Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                        Err(e) => return Err(format!("Wayland 读取失败: {e}")),
                    }
                }
            }
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|e| format!("Wayland 事件分发错误: {e}"))?;
        }

        // After shrinking a window, even rarely used slots must let go of
        // their old mappings as soon as the compositor releases them.
        let size = self.buffer_size()?;
        for slot in &mut self.slots {
            if let Some(s) = slot
                && (s.width, s.height) != size && !s.busy.load(Ordering::Acquire)
            {
                *slot = None;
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
                _ => {}
            }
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
        if let wl_surface::Event::PreferredBufferScale { factor } = event {
            let factor = factor.max(1);
            if factor != state.scale {
                state.scale = factor;
                state.events.push(WlEvent::ScaleChanged);
            }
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
            let w = state.pending_width.max(1);
            let h = state.pending_height.max(1);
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
                let sym = entry.xkb.key_sym(key);
                let utf8 = if pressed {
                    entry.xkb.key_utf8(key)
                } else {
                    String::new()
                };
                let ev = WlEvent::Key {
                    sym,
                    utf8,
                    pressed,
                    ctrl: entry.xkb.ctrl(),
                    shift: entry.xkb.shift(),
                    alt: entry.xkb.alt(),
                };
                state.events.push(ev);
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
