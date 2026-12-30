use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::task::Poll;

use crate::ffi::{Failure, Refuse, Surface, can_write, check_size, decode_with_gdk_pixbuf, encode_with_gdk_pixbuf};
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

/// Load image from file path, stdin ("-"), or Wayland clipboard (`None`).
pub fn load_image(filename: Option<&str>, refuse: Refuse) -> Result<(Surface, String), Failure> {
    match filename {
        Some("-") => {
            let surf = decode_reader(std::io::stdin().lock(), refuse)?;
            Ok((surf, "stdin".into()))
        }
        Some(path) => {
            let file = std::fs::File::open(path).map_err(|e| tr!("Cannot open '{path}': {e}", "无法打开 '{path}': {e}"))?;
            let surf = decode_reader(file, refuse)?;
            let name = Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string());
            Ok((surf, name))
        }
        None => {
            let out = Command::new("wl-paste")
                .args(["--type", "image/png"])
                .output()
                .map_err(|e| tr!("Cannot run wl-paste to read the clipboard: {e}", "无法调用 wl-paste 读取剪贴板: {e}"))?;
            if !out.status.success() || out.stdout.is_empty() {
                return Err(tr("No picture in the clipboard (pass a file or pipe one in, as in grim -t ppm - | sima -f -)", "剪贴板中没有图片（可传入文件路径或通过管道输入，如 grim -t ppm - | sima -f -）").into());
            }
            let surf = Surface::from_png_bytes(&out.stdout)?;
            Ok((surf, tr("Clipboard", "剪贴板").into()))
        }
    }
}

fn decode_reader(mut input: impl Read, refuse: Refuse) -> Result<Surface, Failure> {
    let mut magic = [0; 2];
    input.read_exact(&mut magic).map_err(|e| tr!("The picture is empty or incomplete: {e}", "图片数据为空或不完整: {e}"))?;
    if &magic == b"P6" {
        return decode_ppm_p6(BufReader::with_capacity(128 * 1024, input));
    }
    let mut bytes = magic.to_vec();
    input.read_to_end(&mut bytes).map_err(|e| tr!("Cannot read the picture: {e}", "读取图片失败: {e}"))?;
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

fn explain(e: &std::io::Error) -> String {
    let text = match e.kind() {
        ErrorKind::PermissionDenied => tr("Permission denied", "没有权限"),
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => tr("The disk is full", "磁盘已满"),
        ErrorKind::ReadOnlyFilesystem => tr("The file system is read-only", "文件系统是只读的"),
        _ => return e.to_string(),
    };
    text.into()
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
    let output = ["/dev/stdout", "/dev/fd", "/proc"].iter().any(|p| path.starts_with(p));
    if output || std::fs::metadata(path).is_ok_and(|m| !m.is_file() && !m.is_dir()) {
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

/// A file is only replaced once the new one is complete, so nothing can destroy it halfway.
fn replace(bytes: &[u8], path: &Path) -> std::io::Result<()> {
    let old = match File::options().write(true).open(path) {
        Ok(mut file) => {
            let meta = file.metadata()?;
            if !meta.is_file() {
                return file.write_all(bytes);
            }
            Some(meta)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    // A link stays a link to the new file.
    let mut path = path.to_owned();
    for _ in 0..40 {
        let Ok(to) = std::fs::read_link(&path) else { break };
        path = path.parent().unwrap_or(Path::new("")).join(to);
    }
    let mut n = 0;
    let (temporary, mut file) = loop {
        let name = path.with_file_name(format!(".sima-{}-{n}.tmp", std::process::id()));
        match File::create_new(&name) {
            Ok(file) => break (name, file),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(e),
        }
    };
    let mut finish = || {
        file.write_all(bytes)?;
        if let Some(old) = &old {
            file.set_permissions(old.permissions())?;
        }
        file.sync_all()?;
        std::fs::rename(&temporary, &path)
    };
    finish().inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Copy PNG bytes to clipboard using custom command or `wl-copy --type image/png`.
pub fn copy_png(png: &[u8], copy_cmd: Option<&str>) -> Result<(), String> {
    let mut child = if let Some(cmd) = copy_cmd {
        Command::new("sh")
            .args(["-c", cmd])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| tr!("Cannot start the copy command: {e}", "启动复制命令失败: {e}"))?
    } else {
        Command::new("wl-copy")
            .args(["--type", "image/png"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| tr!("Cannot run wl-copy: {e}", "无法调用 wl-copy: {e}"))?
    };
    // Close stdin before waiting and reap even if the command closed its pipe early.
    let written = child.stdin.take().unwrap().write_all(png);
    let status = child.wait().map_err(|e| tr!("Cannot wait for the copy command: {e}", "等待复制命令失败: {e}"))?;
    written.map_err(|e| tr!("Cannot write to the clipboard: {e}", "写入剪贴板失败: {e}"))?;
    if !status.success() {
        return Err(tr!("The copy command failed: {status}", "复制命令退出码异常: {status}"));
    }
    Ok(())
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

/// Own the chooser for exactly as long as its parent window is interested.
pub struct SaveDialog {
    child: Child,
    output: Vec<u8>,
}

impl SaveDialog {
    pub fn open(default_path: &Path) -> std::io::Result<Self> {
        if let Some(parent) = default_path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        let name = default_path.to_string_lossy();
        let spawn = |cmd: &mut Command| {
            cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
        };
        let child = spawn(Command::new("zenity").args([
            "--file-selection",
            "--save",
            tr("--title=Save the annotated picture", "--title=保存标注图片"),
            &format!("--filename={name}"),
            tr("--file-filter=PNG pictures (*.png) | *.png", "--file-filter=PNG 图片 (*.png) | *.png"),
            tr("--file-filter=All files | *", "--file-filter=所有文件 | *"),
        ]))
        .or_else(|_| spawn(Command::new("kdialog").args(["--getsavefilename", &name, "image/png"])))?;
        Self::from_child(child)
    }

    fn from_child(child: Child) -> std::io::Result<Self> {
        let dialog = Self { child, output: Vec::new() };
        let fd = dialog.fd().ok_or(ErrorKind::BrokenPipe)?.as_raw_fd();
        // Only the parent's end of this private pipe is made non-blocking.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(dialog)
    }

    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.child.stdout.as_ref().map(AsFd::as_fd)
    }

    /// Drain the pipe even before exit so a writer
    /// can never block on a full pipe while the parent waits for it.
    pub fn poll(&mut self) -> std::io::Result<Poll<Option<PathBuf>>> {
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
        let chosen = String::from_utf8_lossy(&self.output);
        let path = chosen.trim();
        Ok(Poll::Ready((status.success() && !path.is_empty()).then(|| PathBuf::from(path))))
    }
}

impl Drop for SaveDialog {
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
    use crate::ffi::Reason;

    #[test]
    fn closing_dialog_reaps_its_child() {
        let child = Command::new("sleep").arg("30").stdout(Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let mut dialog = SaveDialog::from_child(child).unwrap();
        assert!(dialog.poll().unwrap().is_pending());
        drop(dialog);
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn chooser_distinguishes_completion_and_cancel() {
        for (cmd, expected) in [("printf result", Some(PathBuf::from("result"))), ("exit 1", None)] {
            let child = Command::new("sh").args(["-c", cmd]).stdout(Stdio::piped()).spawn().unwrap();
            let mut dialog = SaveDialog::from_child(child).unwrap();
            dialog.child.wait().unwrap();
            assert_eq!(dialog.poll().unwrap(), Poll::Ready(expected));
        }
    }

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
    fn tells_something_else_from_too_much() {
        assert_eq!(decode(b"x").err().unwrap().reason, Reason::NotPicture);
        assert_eq!(decode(b"P6\n1").err().unwrap().reason, Reason::NotPicture);
        assert_eq!(decode(b"\x89PNG\r\n\x1a\nabc").err().unwrap().reason, Reason::NotPicture);
        assert!(matches!(decode(b"P6 40000 1 255 ").err().unwrap().reason, Reason::Said(_)));
        let mut png = Surface::new(1, 1).unwrap().to_png_bytes().unwrap();
        png[16..20].copy_from_slice(&50000u32.to_be_bytes());
        assert!(matches!(decode(&png).err().unwrap().reason, Reason::Said(_)));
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
}
