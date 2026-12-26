use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::ffi::{Surface, decode_with_gdk_pixbuf};

/// Load image from file path, stdin ("-"), or Wayland clipboard (`None`).
pub fn load_image(filename: Option<&str>) -> Result<(Surface, String), String> {
    match filename {
        Some("-") => {
            let surf = decode_reader(std::io::stdin().lock())?;
            Ok((surf, "stdin".into()))
        }
        Some(path) => {
            let file = std::fs::File::open(path).map_err(|e| format!("无法打开 '{path}': {e}"))?;
            let surf = decode_reader(file)?;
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
                .map_err(|e| format!("无法调用 wl-paste 读取剪贴板: {e}"))?;
            if !out.status.success() || out.stdout.is_empty() {
                return Err("剪贴板中没有图片（可传入文件路径或通过管道输入，如 grim -t ppm - | sima -f -）".into());
            }
            let surf = Surface::from_png_bytes(&out.stdout)?;
            Ok((surf, "剪贴板".into()))
        }
    }
}

fn decode_reader(mut input: impl Read) -> Result<Surface, String> {
    let mut magic = [0; 2];
    input.read_exact(&mut magic).map_err(|e| format!("图片数据为空或不完整: {e}"))?;
    if &magic == b"P6" {
        return decode_ppm_p6(BufReader::new(input));
    }
    let mut bytes = magic.to_vec();
    input.read_to_end(&mut bytes).map_err(|e| format!("读取图片失败: {e}"))?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Surface::from_png_bytes(&bytes);
    }
    decode_with_gdk_pixbuf(&bytes)
}

// Consume exactly one delimiter after maxval: the first pixel may itself be whitespace.
fn ppm_number(input: &mut impl Read) -> Result<u32, String> {
    let mut value: Option<u32> = None;
    let mut comment = false;
    loop {
        let mut byte = [0];
        input.read_exact(&mut byte).map_err(|_| "PPM 文件头截断")?;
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
                .ok_or("PPM 数值溢出")?);
        } else {
            return Err("无效的 PPM 文件头".into());
        }
    }
}

/// Stream grim's binary PPM (P6) directly into Cairo, retaining only one RGB row.
fn decode_ppm_p6(mut input: impl Read) -> Result<Surface, String> {
    let w = ppm_number(&mut input)?;
    let h = ppm_number(&mut input)?;
    let maxv = ppm_number(&mut input)?;
    if maxv != 255 || w == 0 || h == 0 {
        return Err("仅支持 8-bit P6 PPM".into());
    }
    let mut surf = Surface::new(w, h)?;
    let w = w as usize;
    let stride = surf.stride();
    let dst = surf.data_mut();
    let mut srow = vec![0; w * 3];
    for y in 0..h as usize {
        input.read_exact(&mut srow).map_err(|_| "PPM 像素数据截断")?;
        let drow = &mut dst[y * stride..y * stride + w * 4];
        for x in 0..w {
            drow[x * 4] = srow[x * 3 + 2];     // B
            drow[x * 4 + 1] = srow[x * 3 + 1]; // G
            drow[x * 4 + 2] = srow[x * 3];     // R
            drow[x * 4 + 3] = 255;             // A
        }
    }
    surf.mark_dirty();
    Ok(surf)
}

/// Save Cairo ARGB32 surface as PNG (creating parent dirs automatically).
pub fn save_surface(surf: &Surface, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let png = surf.to_png_bytes()?;
    std::fs::write(path, png).map_err(|e| format!("保存失败: {e}"))
}

/// Copy PNG bytes to clipboard using custom command or `wl-copy --type image/png`.
pub fn copy_surface(surf: &Surface, copy_cmd: Option<&str>) -> Result<(), String> {
    let png = surf.to_png_bytes()?;
    let mut child = if let Some(cmd) = copy_cmd {
        Command::new("sh")
            .args(["-c", cmd])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动复制命令失败: {e}"))?
    } else {
        Command::new("wl-copy")
            .args(["--type", "image/png"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法调用 wl-copy: {e}"))?
    };
    // Close stdin before waiting and reap even if the command closed its pipe early.
    let written = child.stdin.take().unwrap().write_all(&png);
    let status = child.wait().map_err(|e| format!("等待复制命令失败: {e}"))?;
    written.map_err(|e| format!("写入剪贴板失败: {e}"))?;
    if !status.success() {
        return Err(format!("复制命令退出码异常: {status}"));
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

/// Open a native save-file dialog (`zenity` GTK4 or `kdialog` fallback).
/// Returns `Ok(Some(path))` if chosen, `Ok(None)` if canceled, or `Err` if no dialog tool is available.
pub fn pick_save_path(default_path: &Path) -> Result<Option<PathBuf>, String> {
    if let Some(parent) = default_path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let default_str = default_path.to_string_lossy().into_owned();

    if let Ok(out) = Command::new("zenity")
        .args([
            "--file-selection",
            "--save",
            "--title=保存标注图片",
            &format!("--filename={default_str}"),
            "--file-filter=PNG 图片 (*.png) | *.png",
            "--file-filter=所有文件 | *",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !chosen.is_empty() {
                return Ok(Some(ensure_png_ext(PathBuf::from(chosen))));
            }
        }
        return Ok(None);
    }

    if let Ok(out) = Command::new("kdialog")
        .args(["--getsavefilename", &default_str, "image/png"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !chosen.is_empty() {
                return Ok(Some(ensure_png_ext(PathBuf::from(chosen))));
            }
        }
        return Ok(None);
    }

    Err("未找到文件选择器 (zenity/kdialog)".into())
}

fn ensure_png_ext(mut p: PathBuf) -> PathBuf {
    if p.extension().is_none() {
        p.set_extension("png");
    }
    p
}
