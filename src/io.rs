use std::convert::Infallible;
use std::ffi::{OsStr, OsString};
use std::fs::{File, Permissions};
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

use crate::ffi::{Failure, Reason, Refuse, Surface, can_write, available_memory, check_size, decode_with_gdk_pixbuf, encode_with_gdk_pixbuf};
use crate::job::Job;
use crate::lang::tr;
use crate::theme::Rgba;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedState {
    pub color: Option<Rgba>,
    pub stroke_width: Option<f64>,
    pub font_size: Option<f64>,
    pub filled: Option<bool>,
    pub last_save_dir: Option<PathBuf>,
}

fn state_file_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("sima").join("state"));
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".cache").join("sima").join("state"))
}

pub fn load_state() -> SavedState {
    let Some(path) = state_file_path() else {
        return SavedState::default();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return SavedState::default();
    };
    parse_state(&text)
}

pub fn save_state(st: &SavedState) {
    let Some(path) = state_file_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, format_state(st));
}

fn parse_state(text: &str) -> SavedState {
    let mut st = SavedState::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k.trim() {
            "color" => {
                let parts: Vec<u8> = v.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if parts.len() == 3 {
                    st.color = Some(Rgba::rgb(parts[0], parts[1], parts[2]));
                }
            }
            "stroke_width" => {
                if let Ok(w) = v.parse::<f64>()
                    && w.is_finite()
                {
                    st.stroke_width = Some(w);
                }
            }
            "font_size" => {
                if let Ok(s) = v.parse::<f64>()
                    && s.is_finite()
                {
                    st.font_size = Some(s);
                }
            }
            "filled" => st.filled = Some(v == "1" || v == "true"),
            "last_save_dir" if !v.is_empty() => st.last_save_dir = Some(PathBuf::from(v)),
            _ => {}
        }
    }
    st
}

fn format_state(st: &SavedState) -> String {
    let mut out = String::new();
    if let Some(c) = st.color {
        out.push_str(&format!("color={},{},{}\n", c.0, c.1, c.2));
    }
    if let Some(w) = st.stroke_width {
        out.push_str(&format!("stroke_width={}\n", w.round() as u32));
    }
    if let Some(s) = st.font_size {
        out.push_str(&format!("font_size={}\n", s.round() as u32));
    }
    if let Some(f) = st.filled {
        out.push_str(&format!("filled={}\n", if f { 1 } else { 0 }));
    }
    if let Some(dir) = st.last_save_dir.as_ref() {
        let s = dir.to_string_lossy();
        if !s.contains('\n') && !s.is_empty() {
            out.push_str(&format!("last_save_dir={s}\n"));
        }
    }
    out
}

/// A picture and where it comes from.
pub struct Picture {
    pub surface: Surface,
    pub name: String,
    pub file: Option<PathBuf>,
    /// It came through a pipe, so it may be nowhere else.
    pub piped: bool,
}

/// Where to read a picture from.
pub enum Source {
    Stdin,
    File(PathBuf),
    /// The clipboard, through wl-paste: before there is a window nobody tells us what is in it.
    Clipboard,
    /// What another program hands over: a picture, or a list of files if `list`.
    Data { from: File, list: bool, dropped: bool },
}

/// A picture being read and decoded.
pub struct Load {
    job: Job<Result<Picture, Failure>>,
    helper: Option<Child>,
}

impl Load {
    pub fn start(source: Source) -> Result<Self, Failure> {
        let mut helper = None;
        let source = if let Source::Clipboard = source {
            let mut child = Command::new("wl-paste")
                .args(["--type", "image/png"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| tr!("Cannot run wl-paste to read the clipboard: {e}", "无法调用 wl-paste 读取剪贴板: {e}"))?;
            let from = File::from(OwnedFd::from(child.stdout.take().unwrap()));
            helper = Some(child);
            Source::Data { from, list: false, dropped: false }
        } else {
            source
        };
        let job = Job::start(move |done| {
            let refuse = |failure| -> Infallible {
                done(Err(failure));
                loop {
                    std::thread::park();
                }
            };
            done(source.read(&refuse));
        });
        Ok(Self { job: job.map_err(|e| e.to_string())?, helper })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.job.fd()
    }

    pub fn poll(&self) -> Option<Result<Picture, Failure>> {
        self.job.poll()
    }

    pub fn wait(&self, limit: Option<Duration>) -> Option<Result<Picture, Failure>> {
        self.job.wait(limit)
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        if let Some(helper) = &mut self.helper {
            end(helper);
        }
    }
}

impl Source {
    fn read(self, refuse: Refuse) -> Result<Picture, Failure> {
        match self {
            Source::Stdin => {
                let surface = decode_reader(std::io::stdin().lock(), refuse)?;
                Ok(Picture { surface, name: "stdin".into(), file: None, piped: true })
            }
            Source::File(path) => read_file(path, refuse),
            Source::Clipboard => unreachable!("Load::start turns it into Data"),
            Source::Data { from, list: false, dropped } => {
                let surface = decode_reader(Patient(from), refuse).map_err(|f| no_picture(f, dropped))?;
                let name = if dropped { tr("Dropped picture", "拖入的图片") } else { tr("Clipboard", "剪贴板") };
                Ok(Picture { surface, name: name.into(), file: None, piped: false })
            }
            Source::Data { from, dropped, .. } => {
                let mut list = Vec::new();
                Patient(from).take(1 << 20).read_to_end(&mut list).map_err(unreadable)?;
                let file = first_file(&list).ok_or_else(|| no_picture("no local file".into(), dropped))?;
                read_file(file, refuse)
            }
        }
    }
}

/// Says where a picture was expected, unless there is a better reason.
fn no_picture(failure: Failure, dropped: bool) -> Failure {
    match failure.reason {
        Reason::Said(_) => failure,
        _ if dropped => Failure::said(tr("What was dropped is not a picture", "拖入的内容不是图片").into()),
        _ => Failure::said(tr("No picture in the clipboard", "剪贴板中没有图片").into()),
    }
}

fn read_file(path: PathBuf, refuse: Refuse) -> Result<Picture, Failure> {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    // In a window, which file it was has to be part of the message.
    let named = |mut failure: Failure| {
        let name = short_name(&name);
        let why = match &failure.reason {
            Reason::Said(why) => why,
            _ => tr("It is not a picture, or damaged", "不是图片，或者已损坏"),
        };
        failure.reason = Reason::Said(tr!("Cannot open '{name}': {why}", "无法打开“{name}”：{why}"));
        failure
    };
    let open = || -> Result<Surface, Failure> {
        let file = File::open(&path).map_err(|e| Failure {
            text: tr!("Cannot open '{}': {e}", "无法打开 '{}': {e}", path.display()),
            reason: Reason::Said(explain(&e)),
        })?;
        decode_reader(file, &|failure| refuse(named(failure)))
    };
    let surface = open().map_err(named)?;
    let file = Some(std::path::absolute(&path).unwrap_or(path));
    Ok(Picture { surface, name, file, piped: false })
}

/// Fits a file name into a message.
pub fn short_name(name: &str) -> String {
    shorten(name, 40)
}

/// Leaves out the middle of what is longer than `max` characters.
pub fn shorten(name: &str, max: usize) -> String {
    let name: Vec<char> = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if name.len() <= max {
        return name.into_iter().collect();
    }
    let end = max * 3 / 8;
    let (start, end) = (&name[..max - 1 - end], &name[name.len() - end..]);
    start.iter().chain(&['…']).chain(end).collect()
}

fn explain(e: &std::io::Error) -> String {
    let text = match e.kind() {
        ErrorKind::NotFound => tr("The file does not exist", "文件不存在"),
        ErrorKind::PermissionDenied => tr("Permission denied", "没有权限"),
        ErrorKind::IsADirectory => tr("It is a folder", "这是文件夹"),
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => tr("The disk is full", "磁盘已满"),
        ErrorKind::ReadOnlyFilesystem => tr("The file system is read-only", "文件系统是只读的"),
        ErrorKind::TimedOut => tr("The other program does not answer", "对方程序没有响应"),
        _ => return e.to_string(),
    };
    text.into()
}

/// The first file on this computer in a `text/uri-list`.
fn first_file(list: &[u8]) -> Option<PathBuf> {
    list.split(|b| matches!(b, b'\r' | b'\n')).find_map(local_file)
}

/// The path in a `file:` address.
pub fn local_file(uri: &[u8]) -> Option<PathBuf> {
    let rest = uri.strip_prefix(b"file://")?;
    let rest = rest.strip_prefix(b"localhost").unwrap_or(rest);
    if !rest.starts_with(b"/") {
        return None;
    }
    let mut path = Vec::with_capacity(rest.len());
    let mut at = 0;
    while at < rest.len() {
        let hex = || u8::from_str_radix(std::str::from_utf8(rest.get(at + 1..at + 3)?).ok()?, 16).ok();
        match hex().filter(|_| rest[at] == b'%') {
            Some(byte) => {
                path.push(byte);
                at += 3;
            }
            None => {
                path.push(rest[at]);
                at += 1;
            }
        }
    }
    // No file has this in its name.
    (!path.contains(&0)).then(|| OsString::from_vec(path).into())
}

/// Reads another program's text.
pub fn read_text(from: File) -> Result<String, String> {
    let mut text = Vec::new();
    let limit = MAX_TEXT as u64 * 4;
    Patient(from).take(limit + 1).read_to_end(&mut text).map_err(|e| explain(&e))?;
    if text.len() as u64 > limit {
        return Err(too_long());
    }
    Ok(plain_text(&String::from_utf8_lossy(&text)))
}

/// Adds pasted text to an annotation, unless that becomes too long.
pub fn add_text(annotation: &mut String, text: &str) -> Result<(), String> {
    if annotation.chars().count() + text.chars().count() > MAX_TEXT {
        return Err(too_long());
    }
    annotation.push_str(text);
    Ok(())
}

fn too_long() -> String {
    tr("The text is too long", "文字太长").into()
}

/// The most characters an annotation gets by pasting. It is laid out anew for every frame.
const MAX_TEXT: usize = 2000;

/// Text as it could have been typed: line breaks, but no other control characters.
fn plain_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n").replace('\t', "    ");
    text.chars().filter(|&c| c == '\n' || !c.is_control()).collect()
}

/// Reads from another program, but gives up when nothing comes for a while.
struct Patient(File);

impl Read for Patient {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut fd = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        match unsafe { libc::poll(&mut fd, 1, 10_000) } {
            0 => Err(ErrorKind::TimedOut.into()),
            n if n < 0 => Err(std::io::Error::last_os_error()),
            _ => self.0.read(buf),
        }
    }
}

fn unreadable(e: std::io::Error) -> Failure {
    let reason = if e.kind() == ErrorKind::UnexpectedEof { Reason::NotPicture } else { Reason::Said(explain(&e)) };
    Failure { text: tr!("Cannot read the picture: {e}", "读取图片失败: {e}"), reason }
}

/// The most that is read before looking for a picture in it.
const MAX_INPUT: u64 = 1 << 30;

fn read_most(input: impl Read, limit: u64, bytes: &mut Vec<u8>) -> Result<(), Failure> {
    if input.take(limit).read_to_end(bytes).map_err(unreadable)? as u64 == limit {
        return Err(Failure::said(if limit < MAX_INPUT {
            tr("There is not enough memory for so much data", "内存不够，无法打开这么大的数据").into()
        } else {
            tr("There is too much data for a picture", "数据太大，不能作为图片打开").into()
        }));
    }
    Ok(())
}

fn decode_reader(mut input: impl Read, refuse: Refuse) -> Result<Surface, Failure> {
    let mut bytes = Vec::new();
    input.by_ref().take(2).read_to_end(&mut bytes).map_err(unreadable)?;
    if bytes.len() < 2 {
        let e = std::io::Error::from(ErrorKind::UnexpectedEof);
        let text = tr!("The picture is empty or incomplete: {e}", "图片数据为空或不完整: {e}");
        return Err(Failure { text, reason: if bytes.is_empty() { Reason::Empty } else { Reason::NotPicture } });
    }
    if bytes == b"P6" {
        return decode_ppm_p6(BufReader::with_capacity(128 * 1024, input));
    }
    // Endless or absurd input must not take the memory that unsaved work needs.
    let limit = available_memory().map_or(MAX_INPUT, |free| MAX_INPUT.min(free / 4));
    read_most(input, limit, &mut bytes)?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Surface::from_png_bytes(&bytes);
    }
    decode_with_gdk_pixbuf(&bytes, refuse)
}

// Consume exactly one delimiter after maxval: the first pixel may itself be whitespace.
fn ppm_number(input: &mut impl Read) -> Result<u32, String> {
    let mut value: Option<u32> = None;
    let mut comment = false;
    loop {
        let mut byte = [0];
        input.read_exact(&mut byte).map_err(|_| tr("The PPM header is cut off", "PPM 文件头截断"))?;
        let b = byte[0];
        if comment {
            comment = b != b'\n';
        } else if b == b'#' && value.is_none() {
            comment = true;
        } else if b.is_ascii_whitespace() {
            if let Some(n) = value {
                return Ok(n);
            }
        } else if b.is_ascii_digit() {
            value = Some(value.unwrap_or(0).checked_mul(10)
                .and_then(|v| v.checked_add((b - b'0') as u32))
                .ok_or(tr("A number in the PPM header is too large", "PPM 数值溢出"))?);
        } else {
            return Err(tr("Invalid PPM header", "无效的 PPM 文件头").into());
        }
    }
}

/// Stream grim's binary PPM (P6) directly into Cairo, retaining only one RGB row.
fn decode_ppm_p6(mut input: impl Read) -> Result<Surface, Failure> {
    let w = ppm_number(&mut input)?;
    let h = ppm_number(&mut input)?;
    let maxv = ppm_number(&mut input)?;
    if maxv != 255 || w == 0 || h == 0 {
        return Err(tr("Only 8-bit P6 PPM is supported", "仅支持 8-bit P6 PPM").into());
    }
    check_size(w, h)?;
    let mut surf = Surface::new(w, h)?;
    let w = w as usize;
    let stride = surf.stride();
    let dst = surf.data_mut();
    let mut srow = vec![0; w * 3];
    for y in 0..h as usize {
        input.read_exact(&mut srow).map_err(|_| tr("The PPM pixels are cut off", "PPM 像素数据截断"))?;
        let drow = &mut dst[y * stride..y * stride + w * 4];
        for (dst, &[r, g, b]) in drow.as_chunks_mut::<4>().0.iter_mut().zip(srow.as_chunks::<3>().0) {
            *dst = [b, g, r, 255];
        }
    }
    surf.mark_dirty();
    Ok(surf)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}

/// The format a file name asks for, if it can be written.
fn format_of(path: &Path) -> Option<Format> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(Format::Png),
        "jpg" | "jpeg" => Some(Format::Jpeg),
        "webp" if can_write("webp") => Some(Format::Webp),
        _ => None,
    }
}

/// What to write for a file name, and the name it gets: `.png` is added to one that asks for
/// something else. `chosen` in a dialog, only the name without it was confirmed to be replaced.
pub fn target(path: &Path, chosen: bool) -> (PathBuf, Format) {
    if let Some(format) = format_of(path) {
        return (path.to_owned(), format);
    }
    // Pipes and devices keep their names, and so does the output when it goes to a file.
    if follow(path).is_none() || std::fs::metadata(path).is_ok_and(|m| !m.is_file() && !m.is_dir()) {
        return (path.to_owned(), Format::Png);
    }
    let name = path.file_name().unwrap_or_default();
    let path = if chosen {
        free_name(path, name, "png".as_ref())
    } else {
        path.with_file_name(joined(name, "", "png".as_ref()))
    };
    (path, Format::Png)
}

fn joined(stem: &OsStr, more: &str, extension: &OsStr) -> OsString {
    let mut name = stem.to_owned();
    name.push(more);
    name.push(".");
    name.push(extension);
    name
}

/// The first name beside `path` that isn't taken: `stem.ext`, `stem-2.ext` and so on.
fn free_name(path: &Path, stem: &OsStr, extension: &OsStr) -> PathBuf {
    (1..)
        .map(|n| path.with_file_name(joined(stem, &if n > 1 { format!("-{n}") } else { String::new() }, extension)))
        .find(|p| p.symlink_metadata().is_err())
        .unwrap()
}

/// The name for a further picture where one name is given for all: it must not replace the last.
pub fn beside(path: &Path) -> PathBuf {
    let (path, _) = target(path, false);
    if follow(&path).is_none() || !std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
        return path;
    }
    free_name(&path, path.file_stem().unwrap_or_default(), path.extension().unwrap_or_default())
}

/// What to call the annotated copy of a file. It never takes the place of the file.
pub fn suggest(file: &Path) -> PathBuf {
    let mut stem = file.file_stem().unwrap_or_default().to_owned();
    stem.push(tr("-annotated", "-标注"));
    let extension = file.extension().filter(|_| format_of(file).is_some());
    free_name(file, &stem, extension.unwrap_or("png".as_ref()))
}

/// Encodes a picture as anything but PNG, which has its own writer.
pub fn encode(surface: &Surface, format: Format) -> Result<Vec<u8>, String> {
    match format {
        Format::Png => surface.to_png_bytes(),
        Format::Jpeg => encode_with_gdk_pixbuf(surface, c"jpeg"),
        Format::Webp => encode_with_gdk_pixbuf(surface, c"webp"),
    }
}

/// Writes `bytes` to `path`, creating its folder if needed.
pub fn save(bytes: &[u8], path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| tr!("Cannot create the folder: {e}", "创建目录失败: {e}"))?;
    }
    replace(bytes, path).map_err(|e| tr!("Cannot save: {}", "保存失败: {}", explain(&e)))
}

/// The file itself behind links. `None` for what a program was given open, like /dev/stdout:
/// it may have no name any more, so it can only be written to.
fn follow(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_owned();
    for _ in 0..40 {
        if ["/dev/fd", "/proc"].iter().any(|p| path.starts_with(p)) {
            return None;
        }
        let Ok(to) = std::fs::read_link(&path) else { break };
        path = path.parent().unwrap_or(Path::new("")).join(to);
    }
    Some(path)
}

/// A file is only replaced once the new one is complete, so nothing can destroy it halfway.
fn replace(bytes: &[u8], path: &Path) -> std::io::Result<()> {
    let Some(path) = follow(path) else { return std::fs::write(path, bytes) };
    let old = match File::options().write(true).open(&path) {
        Ok(mut file) => {
            let meta = file.metadata()?;
            if !meta.is_file() {
                return file.write_all(bytes);
            }
            Some((file, meta))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let mut n = 0;
    let made = loop {
        let name = path.with_file_name(format!(".sima-{}-{n}.tmp", std::process::id()));
        // Nobody else may read what replaces a private file.
        let mode = if old.is_some() { 0o600 } else { 0o666 };
        match File::options().write(true).create_new(true).mode(mode).open(&name) {
            Ok(file) => break Ok((Temporary(name), file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => break Err(e),
        }
    };
    let Some((old, meta)) = old else {
        let (temporary, file) = made?;
        fill(bytes, file, None)?;
        return std::fs::rename(&temporary.0, &path);
    };
    let (temporary, file) = match made {
        Ok(made) => made,
        Err(e) if refused(&e) => return overwrite(bytes, old, &path),
        Err(e) => return Err(e),
    };
    let new = file.metadata()?;
    // What a new file would lack.
    if meta.nlink() > 1
        || (meta.uid(), meta.gid()) != (new.uid(), new.gid())
        || has_attributes(&old)
        || has_attributes(&file)
    {
        drop(temporary);
        return overwrite(bytes, old, &path);
    }
    fill(bytes, file, Some(meta.permissions()))?;
    match std::fs::rename(&temporary.0, &path) {
        Err(e) if refused(&e) => {
            drop(temporary);
            overwrite(bytes, old, &path)
        }
        result => result,
    }
}

/// Whether the folder doesn't let files be made or replaced in it, while the file itself may
/// still be written to. After any other error it's better left alone.
fn refused(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::CrossesDevices)
}

/// Its name is gone once it took the place of the file, otherwise it is removed.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn fill(bytes: &[u8], mut file: File, mode: Option<Permissions>) -> std::io::Result<()> {
    file.write_all(bytes)?;
    if let Some(mode) = mode {
        file.set_permissions(mode)?;
    }
    file.sync_all()
}

/// Whether a file has extended attributes, such as an access list. Every file has a label
/// where SELinux is used, and gets it again.
fn has_attributes(file: &File) -> bool {
    let mut names = [0u8; 1024];
    let len = unsafe { libc::flistxattr(file.as_raw_fd(), names.as_mut_ptr().cast(), names.len()) };
    match usize::try_from(len) {
        Ok(len) => names[..len].split(|&b| b == 0).any(|n| !n.is_empty() && n != b"security.selinux"),
        // Too many to fit, unless the file system has none at all.
        Err(_) => std::io::Error::last_os_error().raw_os_error() == Some(libc::ERANGE),
    }
}

/// Writes into the file as it is. If that fails, its old content is put back.
fn overwrite(bytes: &[u8], mut file: File, path: &Path) -> std::io::Result<()> {
    let old = std::fs::read(path)?;
    let mut write = |bytes: &[u8]| {
        file.seek(SeekFrom::Start(0))?;
        file.write_all(bytes)?;
        file.set_len(bytes.len() as u64)?;
        file.sync_all()
    };
    write(bytes).inspect_err(|_| {
        let _ = write(&old);
    })
}

/// Copy PNG bytes to clipboard using custom command or `wl-copy --type image/png`.
pub fn copy_png(png: &[u8], copy_cmd: Option<&str>) -> Result<(), String> {
    let mut child = copier(copy_cmd)?;
    // Close stdin before waiting and reap even if the command closed its pipe early.
    let written = child.stdin.take().unwrap().write_all(png);
    let status = child.wait().map_err(|e| tr!("Cannot wait for the copy command: {e}", "等待复制命令失败: {e}"))?;
    copied(written, status)
}

/// Starts what takes a PNG from its standard input to the clipboard.
fn copier(copy_cmd: Option<&str>) -> Result<Child, String> {
    let start = |cmd: &mut Command| cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match copy_cmd {
        Some(cmd) => start(Command::new("sh").args(["-c", cmd]))
            .map_err(|e| tr!("Cannot start the copy command: {e}", "启动复制命令失败: {e}")),
        None => start(Command::new("wl-copy").args(["--type", "image/png"]))
            .map_err(|e| tr!("Cannot run wl-copy: {e}", "无法调用 wl-copy: {e}")),
    }
}

fn copied(written: std::io::Result<()>, status: ExitStatus) -> Result<(), String> {
    written.map_err(|e| tr!("Cannot write to the clipboard: {e}", "写入剪贴板失败: {e}"))?;
    if !status.success() {
        return Err(tr!("The copy command failed: {status}", "复制命令退出码异常: {status}"));
    }
    Ok(())
}

/// A PNG on its way to the clipboard, while the window goes on answering. Dropping it ends the command.
pub struct Copying {
    child: Child,
    writing: Job<std::io::Result<()>>,
    written: Option<std::io::Result<()>>,
}

impl Copying {
    pub fn start(png: Vec<u8>, copy_cmd: Option<&str>) -> Result<Self, String> {
        let mut child = copier(copy_cmd)?;
        let mut to = child.stdin.take().unwrap();
        let writing = Job::start(move |done| {
            let written = to.write_all(&png);
            drop(to);
            done(written);
        });
        match writing {
            Ok(writing) => Ok(Self { child, writing, written: None }),
            Err(e) => {
                end(&mut child);
                Err(e.to_string())
            }
        }
    }

    /// What to wait for. `None` when only the end of the command is missing, which has to be looked for.
    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.written.is_none().then(|| self.writing.fd())
    }

    pub fn poll(&mut self) -> Option<Result<(), String>> {
        if self.written.is_none() {
            self.written = Some(self.writing.poll()?);
        }
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(copied(self.written.take()?, status)),
            Err(e) => Some(Err(tr!("Cannot wait for the copy command: {e}", "等待复制命令失败: {e}"))),
        }
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        end(&mut self.child);
    }
}

/// Ends a child that is still running.
fn end(child: &mut Child) {
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn notify(disabled: bool, summary: &str, body: &str) {
    if disabled {
        return;
    }
    if let Ok(mut child) = Command::new("notify-send")
        .args(["-a", "sima", "-t", "2000", summary, body])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        // Keep notification delivery asynchronous without leaving a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_state_roundtrip() {
        let st = SavedState {
            color: Some(Rgba::rgb(250, 114, 152)),
            stroke_width: Some(12.0),
            font_size: Some(32.0),
            filled: Some(true),
            last_save_dir: Some(PathBuf::from("/tmp/shots")),
        };
        let parsed = parse_state(&format_state(&st));
        assert_eq!(parsed, st);
    }

    /// Decoders in a test may not find anything too large.
    fn decode(bytes: &[u8]) -> Result<Surface, Failure> {
        decode_reader(bytes, &|failure| panic!("{failure:?}"))
    }

    /// An empty folder of a test's own.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sima-test-{}-{name}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn streams_ppm_with_comments_and_binary_whitespace() {
        let input = b"P6\n# comment\n1 2\n255\n\x20\x0a\x23\x01\x02\x03";
        let surf = decode(&input[..]).unwrap();
        assert_eq!(surf.data(), &[35, 10, 32, 255, 3, 2, 1, 255]);
        assert!(decode(&input[..input.len() - 1]).is_err());
        assert!(decode(&b"P6\n4294967297 1\n255\nabc"[..]).is_err());
    }

    #[test]
    fn png_round_trip_preserves_alpha_and_opaque_pixels() {
        for alpha in [128, 255] {
            let mut src = Surface::new(1, 1).unwrap();
            src.data_mut().copy_from_slice(&[0, alpha, 0, alpha]);
            src.mark_dirty();
            let png = src.to_png_bytes().unwrap();
            let decoded = decode(&png[..]).unwrap();
            assert_eq!(src.data(), decoded.data());
        }
    }

    #[test]
    fn tells_nothing_from_something_else_and_from_too_much() {
        assert_eq!(decode(b"").err().unwrap().reason, Reason::Empty);
        assert_eq!(decode(b"x").err().unwrap().reason, Reason::NotPicture);
        assert_eq!(decode(b"P6\n1").err().unwrap().reason, Reason::NotPicture);
        assert_eq!(decode(b"\x89PNG\r\n\x1a\nabc").err().unwrap().reason, Reason::NotPicture);
        assert!(matches!(decode(b"P6 40000 1 255 ").err().unwrap().reason, Reason::Said(_)));
        let mut png = Surface::new(1, 1).unwrap().to_png_bytes().unwrap();
        png[16..20].copy_from_slice(&50000u32.to_be_bytes());
        assert!(matches!(decode(&png).err().unwrap().reason, Reason::Said(_)));
    }

    #[test]
    fn finds_the_first_local_file_in_a_list() {
        let list = b"# from somewhere\r\nhttps://example.org/a.png\r\nfile:///a%20b/%E5%9B%BE%0a%25.png\r\nfile:///second\r\n";
        assert_eq!(first_file(list), Some(PathBuf::from("/a b/图\n%.png")));
        assert_eq!(first_file(b"file://localhost/x%zz%2"), Some(PathBuf::from("/x%zz%2")));
        assert_eq!(first_file(b"file://elsewhere/x\nfile:x\n/x\n"), None);
        assert_eq!(first_file(b"file:///a%00b.png"), None);
        assert_eq!(first_file(b""), None);
    }

    #[test]
    fn long_and_odd_names_fit_into_a_message() {
        assert_eq!(short_name("a\nb.png"), "a b.png");
        let short = short_name(&"图".repeat(200));
        assert_eq!(short.chars().count(), 40);
    }

    #[test]
    fn the_name_decides_the_format() {
        let dir = folder("format");
        let to = |name: &str, chosen| {
            let (path, format) = target(&dir.join(name), chosen);
            (path.file_name().unwrap().to_str().unwrap().to_string(), format)
        };
        for name in ["a.png", "a.PNG", "a.b.png"] {
            assert_eq!(to(name, true), (name.into(), Format::Png));
        }
        assert_eq!(to("a.jpg", true), ("a.jpg".into(), Format::Jpeg));
        assert_eq!(to("a.JPEG", true), ("a.JPEG".into(), Format::Jpeg));
        assert_eq!(to("a", true), ("a.png".into(), Format::Png));
        assert_eq!(to("a.gif", true), ("a.gif.png".into(), Format::Png));
        assert_eq!(to("v1.2", false), ("v1.2.png".into(), Format::Png));
        std::fs::write(dir.join("a.png"), "").unwrap();
        // The dialog asked about "a", not about "a.png".
        assert_eq!(to("a", true).0, "a-2.png");
        assert_eq!(to("a", false).0, "a.png");
        for path in ["/dev/null", "/dev/stdout"] {
            assert_eq!(target(Path::new(path), true), (path.into(), Format::Png));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn suggests_names_that_are_free() {
        let dir = folder("suggest");
        let more = tr("-annotated", "-标注");
        assert_eq!(suggest(&dir.join("cat.jpg")), dir.join(format!("cat{more}.jpg")));
        assert_eq!(suggest(&dir.join("cat.gif")), dir.join(format!("cat{more}.png")));
        assert_eq!(suggest(&dir.join("cat")), dir.join(format!("cat{more}.png")));
        std::fs::write(dir.join(format!("cat{more}.jpg")), "").unwrap();
        std::os::unix::fs::symlink("/nowhere", dir.join(format!("cat{more}-2.jpg"))).unwrap();
        assert_eq!(suggest(&dir.join("cat.jpg")), dir.join(format!("cat{more}-3.jpg")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replacing_keeps_mode_and_links_and_cleans_up() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = folder("replace");
        let (file, link) = (dir.join("a.png"), dir.join("link.png"));
        save(b"one", &file).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o640)).unwrap();
        symlink("a.png", &link).unwrap();
        symlink("new.png", dir.join("dangling.png")).unwrap();
        save(b"two", &link).unwrap();
        save(b"three", &dir.join("dangling.png")).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert_eq!(std::fs::read(dir.join("new.png")).unwrap(), b"three");
        // Protected files and folders in the way stay as they are.
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o440)).unwrap();
        assert!(save(b"four", &file).is_err() && save(b"four", &dir).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert_eq!(names(&dir), ["a.png", "dangling.png", "link.png", "new.png"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_a_new_file_would_lose_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("keep");
        let (file, other) = (dir.join("a.png"), dir.join("b.png"));
        std::fs::write(&file, b"a longer old one").unwrap();
        std::fs::hard_link(&file, &other).unwrap();
        save(b"new", &file).unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), b"new");
        std::fs::remove_file(&other).unwrap();

        let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
        let set = unsafe { libc::setxattr(path.as_ptr(), c"user.note".as_ptr(), c"x".as_ptr().cast(), 1, 0) };
        // Not every file system has them.
        if set == 0 {
            let inode = std::fs::metadata(&file).unwrap().ino();
            save(b"newer", &file).unwrap();
            assert_eq!(std::fs::metadata(&file).unwrap().ino(), inode);
            assert!(has_attributes(&File::open(&file).unwrap()));
        }
        // The file may be written, its folder may not.
        std::fs::set_permissions(&dir, PermissionsExt::from_mode(0o500)).unwrap();
        save(b"newest", &file).unwrap();
        assert!(save(b"new", &other).is_err());
        std::fs::set_permissions(&dir, PermissionsExt::from_mode(0o700)).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"newest");
        assert_eq!(names(&dir), ["a.png"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writes_into_open_files_that_have_no_name() {
        let dir = folder("open");
        let name = dir.join("gone");
        let mut file = File::options().read(true).write(true).create_new(true).open(&name).unwrap();
        std::fs::remove_file(&name).unwrap();
        let path = PathBuf::from(format!("/dev/fd/{}", file.as_raw_fd()));
        assert_eq!(target(&path, false).0, path);
        save(b"here", &path).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "here");
        assert!(names(&dir).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_further_picture_gets_its_own_name() {
        let dir = folder("beside");
        assert_eq!(beside(&dir.join("a.jpg")), dir.join("a.jpg"));
        std::fs::write(dir.join("a.jpg"), "").unwrap();
        assert_eq!(beside(&dir.join("a.jpg")), dir.join("a-2.jpg"));
        assert_eq!(beside(Path::new("/dev/null")), Path::new("/dev/null"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pasted_text_is_like_typed_text() {
        assert_eq!(plain_text("a\r\nb\rc\n\u{1b}[0m\td\0"), "a\nb\nc\n[0m    d");
    }

    #[test]
    fn endless_input_is_refused() {
        let end = read_most(std::io::repeat(b'x'), 100_000, &mut Vec::new());
        assert!(matches!(end.unwrap_err().reason, Reason::Said(_)));
        assert!(read_most(&[1; 99][..], 100, &mut Vec::new()).is_ok());
    }

    #[test]
    fn pasting_counts_for_the_whole_annotation() {
        let mut text = "字".repeat(1500);
        assert!(add_text(&mut text, &"a".repeat(501)).is_err());
        assert_eq!(text.chars().count(), 1500);
        assert!(add_text(&mut text, &"a".repeat(500)).is_ok());
        assert!(add_text(&mut text, "b").is_err());
    }

    #[test]
    fn only_a_refusal_makes_it_write_into_the_original() {
        let is = |code| refused(&std::io::Error::from_raw_os_error(code));
        assert!([libc::EACCES, libc::EPERM, libc::EROFS, libc::EXDEV].into_iter().all(is));
        assert!(![libc::EIO, libc::ENOSPC, libc::EDQUOT, libc::EMFILE, libc::EINVAL].into_iter().any(is));
    }

    #[test]
    fn copying_waits_for_the_command_and_can_be_ended() {
        let run = |cmd: &str| {
            let mut copying = Copying::start(vec![7; 300_000], Some(cmd)).unwrap();
            loop {
                if let Some(result) = copying.poll() {
                    return result;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        assert_eq!(run("[ $(wc -c) = 300000 ]"), Ok(()));
        assert!(run("cat > /dev/null; exit 3").is_err());
        assert!(run("exec <&-").is_err());
        let mut hanging = Copying::start(vec![7; 300_000], Some("exec sleep 30")).unwrap();
        assert!(hanging.poll().is_none());
        let pid = hanging.child.id();
        drop(hanging);
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }
}
