//! Asks which file to open or where to save: through the desktop portal, or with zenity or
//! kdialog where there is none.

use std::ffi::{CStr, CString, OsStr, OsString, c_char, c_int, c_uint, c_void};
use std::io::{ErrorKind, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::null;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

use crate::io::local_file;
use crate::job::Job;
use crate::lang::tr;

/// Lives for exactly as long as its window is interested.
pub struct Chooser {
    /// The suggested place. `None` when choosing a file to open.
    pub save: Option<PathBuf>,
    /// The portal answered with a place on another computer.
    pub elsewhere: bool,
    way: Way,
}

enum Way {
    Portal(Portal),
    Program(Program),
}

impl Chooser {
    /// `parent` is the window's exported handle, or empty.
    pub fn open(save: Option<PathBuf>, parent: String) -> std::io::Result<Self> {
        if let Some(folder) = save.as_ref().and_then(|p| p.parent())
            && !folder.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(folder);
        }
        let way = Way::Portal(Portal::open(save.clone(), parent)?);
        Ok(Self { save, elsewhere: false, way })
    }

    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        match &self.way {
            Way::Portal(portal) => Some(portal.job.fd()),
            Way::Program(program) => program.child.stdout.as_ref().map(AsFd::as_fd),
        }
    }

    /// The chosen path, or `None` when cancelled. `NotFound` means that nothing can ask,
    /// `UnexpectedEof` that the dialog went away without an answer.
    pub fn poll(&mut self) -> std::io::Result<Poll<Option<PathBuf>>> {
        let portal = match &mut self.way {
            Way::Portal(portal) => portal,
            Way::Program(program) => return program.poll(),
        };
        match portal.job.poll() {
            None => Ok(Poll::Pending),
            Some(Answer::Chosen(path)) => Ok(Poll::Ready(Some(path))),
            Some(Answer::Cancelled) => Ok(Poll::Ready(None)),
            Some(Answer::Closed) => Err(ErrorKind::UnexpectedEof.into()),
            Some(answer @ (Answer::NoPortal | Answer::Elsewhere)) => {
                self.elsewhere = matches!(answer, Answer::Elsewhere);
                self.way = Way::Program(Program::open(self.save.as_deref())?);
                Ok(Poll::Pending)
            }
        }
    }
}

fn title(save: bool) -> &'static str {
    if save { tr("Save the annotated picture", "保存标注图片") } else { tr("Open picture", "打开图片") }
}

// ---------- org.freedesktop.portal.FileChooser ----------

const PORTAL: &CStr = c"org.freedesktop.portal.Desktop";

type Callback = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    *mut c_void,
    *mut c_void,
);

// Pango has loaded GIO already, so linking to it costs nothing at the start.
#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_bus_get_sync(bus: c_int, cancellable: *mut c_void, error: *mut *mut c_void) -> *mut c_void;
    fn g_dbus_connection_set_exit_on_close(conn: *mut c_void, exit: c_int);
    fn g_dbus_connection_signal_subscribe(
        conn: *mut c_void,
        sender: *const c_char,
        interface: *const c_char,
        member: *const c_char,
        path: *const c_char,
        arg0: *const c_char,
        flags: c_int,
        callback: Callback,
        data: *mut c_void,
        free: *const c_void,
    ) -> c_uint;
    fn g_dbus_connection_signal_unsubscribe(conn: *mut c_void, id: c_uint);
    fn g_dbus_connection_call_sync(
        conn: *mut c_void,
        name: *const c_char,
        path: *const c_char,
        interface: *const c_char,
        method: *const c_char,
        args: *mut c_void,
        reply: *const c_char,
        flags: c_int,
        timeout: c_int,
        cancellable: *mut c_void,
        error: *mut *mut c_void,
    ) -> *mut c_void;
    fn g_object_unref(obj: *mut c_void);
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_main_context_new() -> *mut c_void;
    fn g_main_context_unref(context: *mut c_void);
    fn g_main_context_push_thread_default(context: *mut c_void);
    fn g_main_context_pop_thread_default(context: *mut c_void);
    fn g_main_context_iteration(context: *mut c_void, may_block: c_int) -> c_int;
    fn g_main_context_wakeup(context: *mut c_void);
    fn g_variant_parse(
        ty: *const c_char,
        text: *const c_char,
        limit: *const c_char,
        end: *mut *const c_char,
        error: *mut *mut c_void,
    ) -> *mut c_void;
    fn g_variant_unref(v: *mut c_void);
    fn g_variant_is_of_type(v: *mut c_void, ty: *const c_char) -> c_int;
    fn g_variant_n_children(v: *mut c_void) -> usize;
    fn g_variant_get_child_value(v: *mut c_void, i: usize) -> *mut c_void;
    fn g_variant_lookup_value(v: *mut c_void, key: *const c_char, ty: *const c_char) -> *mut c_void;
    fn g_variant_get_uint32(v: *mut c_void) -> u32;
    fn g_variant_get_string(v: *mut c_void, len: *mut usize) -> *const c_char;
}

struct Variant(*mut c_void);

impl Drop for Variant {
    fn drop(&mut self) {
        unsafe { g_variant_unref(self.0) };
    }
}

impl Variant {
    fn child(&self, i: usize) -> Variant {
        Variant(unsafe { g_variant_get_child_value(self.0, i) })
    }

    /// Only for strings and object paths.
    fn text(&self) -> &CStr {
        unsafe { CStr::from_ptr(g_variant_get_string(self.0, null::<usize>().cast_mut())) }
    }
}

enum Answer {
    Chosen(PathBuf),
    Cancelled,
    /// The dialog ended in some other way.
    Closed,
    /// Not a place on this computer.
    Elsewhere,
    /// There is no portal, or it's of no use.
    NoPortal,
}

/// Nobody closes a dialog this quickly, so none was shown.
const AT_ONCE: Duration = Duration::from_millis(500);

/// What a portal's response means. `uri` is what was chosen.
fn answer(code: u32, uri: Option<&[u8]>, after: Duration) -> Answer {
    match (code, uri) {
        (0, Some(uri)) => local_file(uri).map_or(Answer::Elsewhere, Answer::Chosen),
        (1, _) => Answer::Cancelled,
        // Some portals say this when the dialog's window is closed. Another dialog would be wrong then.
        (2.., _) if after > AT_ONCE => Answer::Closed,
        _ => Answer::NoPortal,
    }
}

struct Portal {
    job: Job<Answer>,
    shared: Arc<Shared>,
}

/// What the window and the thread that talks to the portal have in common.
struct Shared {
    context: *mut c_void,
    dropped: AtomicBool,
}

// SAFETY: a GMainContext may be woken from any thread.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe { g_main_context_unref(self.context) };
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        self.shared.dropped.store(true, Ordering::Release);
        unsafe { g_main_context_wakeup(self.shared.context) };
    }
}

impl Portal {
    fn open(save: Option<PathBuf>, parent: String) -> std::io::Result<Self> {
        let shared = Arc::new(Shared { context: unsafe { g_main_context_new() }, dropped: AtomicBool::new(false) });
        let own = shared.clone();
        let job = Job::start(move |done| {
            let method = if save.is_some() { c"SaveFile" } else { c"OpenFile" };
            done(unsafe { ask(&own, method, &request(save.as_deref(), &parent)) });
        })?;
        Ok(Self { job, shared })
    }
}

/// The request and what came of it.
#[derive(Default)]
struct Waiting {
    handle: CString,
    since: Option<Instant>,
    answer: Option<Answer>,
}

/// Returns when there is an answer or nobody waits for it any more.
unsafe fn ask(shared: &Shared, method: &CStr, args: &CStr) -> Answer {
    const SESSION: c_int = 2;
    let none = std::ptr::null_mut();
    unsafe {
        g_main_context_push_thread_default(shared.context);
        let conn = g_bus_get_sync(SESSION, none, none.cast());
        if conn.is_null() {
            g_main_context_pop_thread_default(shared.context);
            return Answer::NoPortal;
        }
        // Without this a lost bus would end the program.
        g_dbus_connection_set_exit_on_close(conn, 0);
        let mut waiting = Waiting::default();
        let data: *mut c_void = (&raw mut waiting).cast();
        let subscribe = |sender: &CStr, interface: &CStr, member: &CStr, arg0: *const c_char, callback| {
            g_dbus_connection_signal_subscribe(
                conn, sender.as_ptr(), interface.as_ptr(), member.as_ptr(), null(), arg0, 0, callback, data, null(),
            )
        };
        let bus = c"org.freedesktop.DBus";
        let signals = [
            subscribe(PORTAL, c"org.freedesktop.portal.Request", c"Response", null(), on_response),
            subscribe(bus, bus, c"NameOwnerChanged", PORTAL.as_ptr(), on_owner_changed),
        ];
        let call = |path: &CStr, interface: &CStr, method: &CStr, args: *mut c_void| {
            g_dbus_connection_call_sync(
                conn, PORTAL.as_ptr(), path.as_ptr(), interface.as_ptr(), method.as_ptr(), args, null(), 0, -1, none, none.cast(),
            )
        };
        let args = g_variant_parse(null(), args.as_ptr(), null(), none.cast(), none.cast());
        let reply = call(c"/org/freedesktop/portal/desktop", c"org.freedesktop.portal.FileChooser", method, args);
        // Signals wait for the iterations below, so none was missed so far.
        if !reply.is_null() {
            let reply = Variant(reply);
            if g_variant_is_of_type(reply.0, c"(o)".as_ptr()) != 0 {
                (*data.cast::<Waiting>()).handle = reply.child(0).text().to_owned();
                (*data.cast::<Waiting>()).since = Some(Instant::now());
                while (*data.cast::<Waiting>()).answer.is_none() {
                    if shared.dropped.load(Ordering::Acquire) {
                        let done = call(&(*data.cast::<Waiting>()).handle, c"org.freedesktop.portal.Request", c"Close", none);
                        if !done.is_null() {
                            g_variant_unref(done);
                        }
                        break;
                    }
                    g_main_context_iteration(shared.context, 1);
                }
            }
        }
        for id in signals {
            g_dbus_connection_signal_unsubscribe(conn, id);
        }
        g_object_unref(conn);
        g_main_context_pop_thread_default(shared.context);
        let asked = !(*data.cast::<Waiting>()).handle.is_empty();
        (*data.cast::<Waiting>()).answer.take().unwrap_or(if asked { Answer::Cancelled } else { Answer::NoPortal })
    }
}

unsafe extern "C" fn on_response(
    _: *mut c_void,
    _: *const c_char,
    path: *const c_char,
    _: *const c_char,
    _: *const c_char,
    args: *mut c_void,
    data: *mut c_void,
) {
    unsafe {
        let waiting = &mut *data.cast::<Waiting>();
        if CStr::from_ptr(path) != waiting.handle.as_c_str() || g_variant_is_of_type(args, c"(ua{sv})".as_ptr()) == 0 {
            return;
        }
        let code = Variant(g_variant_get_child_value(args, 0));
        let results = Variant(g_variant_get_child_value(args, 1));
        let uris = g_variant_lookup_value(results.0, c"uris".as_ptr(), c"as".as_ptr());
        let uris = (!uris.is_null()).then(|| Variant(uris));
        let uri = uris.filter(|uris| g_variant_n_children(uris.0) > 0).map(|uris| uris.child(0));
        let after = waiting.since.map_or(Duration::ZERO, |at| at.elapsed());
        waiting.answer = Some(answer(g_variant_get_uint32(code.0), uri.as_ref().map(|uri| uri.text().to_bytes()), after));
    }
}

/// A portal that is gone never answers.
unsafe extern "C" fn on_owner_changed(
    _: *mut c_void,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
    args: *mut c_void,
    data: *mut c_void,
) {
    unsafe {
        if g_variant_is_of_type(args, c"(sss)".as_ptr()) != 0
            && Variant(g_variant_get_child_value(args, 2)).text().is_empty()
        {
            (*data.cast::<Waiting>()).answer.get_or_insert(Answer::NoPortal);
        }
    }
}

/// The arguments of the request, in GVariant's text format.
fn request(save: Option<&Path>, parent: &str) -> CString {
    let mut options = String::new();
    if let Some(path) = save {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        options.push_str(&format!("'current_name': <{}>, ", quoted(&name)));
        if let Some(folder) = path.parent().filter(|p| p.is_absolute()) {
            options.push_str(&format!("'current_folder': <{}>, ", quoted_bytes(folder.as_os_str())));
        }
    }
    let types: &[&str] = if save.is_some() { &["image/png", "image/jpeg", "image/webp"] } else { &["image/*"] };
    let types: Vec<String> = types.iter().map(|t| format!("(uint32 1, '{t}')")).collect();
    let parent = if parent.is_empty() { String::new() } else { format!("wayland:{parent}") };
    let text = format!(
        "({}, {}, {{{options}'filters': <[({}, [{}]), ({}, [(uint32 0, '*')])]>}})",
        quoted(&parent),
        quoted(title(save.is_some())),
        quoted(tr("Pictures", "图片")),
        types.join(", "),
        quoted(tr("All files", "所有文件")),
    );
    CString::new(text).unwrap_or_default()
}

fn quoted(text: &str) -> String {
    let mut out = String::from("'");
    for c in text.chars() {
        match c {
            '\'' | '\\' => out.extend(['\\', c]),
            _ if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
    }
    out + "'"
}

/// A path as bytes, which end with a zero.
fn quoted_bytes(path: &OsStr) -> String {
    let bytes: String = path.as_bytes().iter().map(|b| format!("\\{b:03o}")).collect();
    format!("b'{bytes}'")
}

// ---------- zenity and kdialog ----------

struct Program {
    child: Child,
    output: Vec<u8>,
}

impl Program {
    fn open(save: Option<&Path>) -> std::io::Result<Self> {
        let run = |cmd: &mut Command| cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let mut zenity = Command::new("zenity");
        zenity.args(["--file-selection", &format!("--title={}", title(save.is_some()))]);
        let mut kdialog = Command::new("kdialog");
        let pictures = tr("Pictures", "图片");
        if let Some(path) = save {
            let mut name = OsString::from("--filename=");
            name.push(path);
            // zenity 4 always asks before replacing a file, and ignores the option.
            zenity.args(["--save", "--confirm-overwrite"]).arg(name).arg(format!("--file-filter={pictures} | *.png *.jpg *.jpeg *.webp"));
            kdialog.arg("--getsavefilename").arg(path).arg("image/png image/jpeg image/webp");
        } else {
            zenity.arg(format!("--file-filter={pictures} | *.png *.jpg *.jpeg *.webp *.bmp *.tif *.tiff *.gif *.svg *.ppm"));
            kdialog.args(["--getopenfilename", ".", "image/png image/jpeg image/webp image/bmp image/tiff image/gif image/svg+xml"]);
        }
        zenity.arg(tr("--file-filter=All files | *", "--file-filter=所有文件 | *"));
        Self::from_child(run(&mut zenity).or_else(|_| run(&mut kdialog))?)
    }

    fn from_child(child: Child) -> std::io::Result<Self> {
        let program = Self { child, output: Vec::new() };
        let fd = program.child.stdout.as_ref().ok_or(ErrorKind::BrokenPipe)?.as_raw_fd();
        // Only the parent's end of this private pipe is made non-blocking.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(program)
    }

    /// Drain the pipe even before exit so a writer
    /// can never block on a full pipe while the parent waits for it.
    fn poll(&mut self) -> std::io::Result<Poll<Option<PathBuf>>> {
        let status = self.child.try_wait()?;
        if let Some(pipe) = self.child.stdout.as_mut() {
            let mut buf = [0u8; 1024];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) => {
                        self.child.stdout = None;
                        break;
                    }
                    Ok(n) => {
                        if self.output.len() + n > libc::PATH_MAX as usize + 1 {
                            return Err(ErrorKind::InvalidData.into());
                        }
                        self.output.extend_from_slice(&buf[..n]);
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
        }
        let Some(status) = status else { return Ok(Poll::Pending) };
        // One line break ends the output. Any other belongs to the name.
        let path = self.output.strip_suffix(b"\n").unwrap_or(&self.output);
        Ok(Poll::Ready((status.success() && !path.is_empty()).then(|| OsString::from_vec(path.to_vec()).into())))
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_dialog_reaps_its_child() {
        let child = Command::new("sleep").arg("30").stdout(Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let mut dialog = Program::from_child(child).unwrap();
        assert!(dialog.poll().unwrap().is_pending());
        drop(dialog);
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn chooser_distinguishes_completion_and_cancel() {
        for (cmd, expected) in [
            ("printf result", Some(PathBuf::from("result"))),
            ("printf '/a b\\nc \\n\\n'", Some(PathBuf::from("/a b\nc \n"))),
            ("exit 1", None),
        ] {
            let child = Command::new("sh").args(["-c", cmd]).stdout(Stdio::piped()).spawn().unwrap();
            let mut dialog = Program::from_child(child).unwrap();
            dialog.child.wait().unwrap();
            assert_eq!(dialog.poll().unwrap(), Poll::Ready(expected));
        }
    }

    #[test]
    fn only_cancelling_is_silent() {
        let (soon, late) = (Duration::ZERO, Duration::from_secs(5));
        assert!(matches!(answer(0, Some(b"file:///a"), late), Answer::Chosen(_)));
        assert!(matches!(answer(0, None, late), Answer::NoPortal));
        assert!(matches!(answer(0, Some(b"smb://host/a"), late), Answer::Elsewhere));
        assert!(matches!(answer(1, None, soon), Answer::Cancelled));
        assert!(matches!(answer(2, None, soon), Answer::NoPortal));
        assert!(matches!(answer(2, None, late), Answer::Closed));
    }

    #[test]
    fn requests_survive_any_name() {
        for name in ["a.png", "it's 100% \\ \"x\".png", "图片 🎨.png", "two\nlines\t.png"] {
            for save in [None, Some(Path::new("/some 'dir'/图").join(name))] {
                let text = request(save.as_deref(), "abc");
                unsafe {
                    let v = g_variant_parse(c"(ssa{sv})".as_ptr(), text.as_ptr(), null(), null::<c_void>().cast_mut().cast(), null::<c_void>().cast_mut().cast());
                    assert!(!v.is_null(), "{text:?}");
                    let v = Variant(v);
                    assert_eq!(v.child(0).text(), c"wayland:abc");
                    if save.is_some() {
                        let options = v.child(2);
                        let got = Variant(g_variant_lookup_value(options.0, c"current_name".as_ptr(), c"s".as_ptr()));
                        assert_eq!(got.text().to_str(), Ok(name));
                        let folder = Variant(g_variant_lookup_value(options.0, c"current_folder".as_ptr(), c"ay".as_ptr()));
                        assert_eq!(g_variant_n_children(folder.0), "/some 'dir'/图".len() + 1);
                    }
                }
            }
        }
    }
}
