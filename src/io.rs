use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::ffi::{Surface, decode_with_gdk_pixbuf};

/// Load image from file path, stdin ("-"), or Wayland clipboard (`None`).
pub fn load_image(filename: Option<&str>) -> Result<(Surface, String), String> {
    match filename {
        Some("-") => {
            let mut buf = Vec::new();
            std::io::stdin()
                .read_to_end(&mut buf)
                .map_err(|e| format!("读取标准输入失败: {e}"))?;
            if buf.is_empty() {
                return Err("标准输入为空，未收到图片数据".into());
            }
            let surf = decode_bytes(&buf)?;
            Ok((surf, "stdin".into()))
        }
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|e| format!("无法打开 '{path}': {e}"))?;
            let surf = decode_bytes(&bytes)?;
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
            let surf = decode_bytes(&out.stdout)?;
            Ok((surf, "剪贴板".into()))
        }
    }
}

fn decode_bytes(bytes: &[u8]) -> Result<Surface, String> {
    if bytes.starts_with(b"P6") {
        return decode_ppm_p6(bytes);
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Surface::from_png_bytes(bytes);
    }
    decode_with_gdk_pixbuf(bytes)
}

/// Zero-dependency ultra-fast binary PPM (P6) decoder straight into Cairo ARGB32 (BGRA).
fn decode_ppm_p6(bytes: &[u8]) -> Result<Surface, String> {
    let mut i = 2usize;
    let mut next_token = || -> Option<usize> {
        while i < bytes.len() {
            if bytes[i] == b'#' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            } else if bytes[i].is_ascii_whitespace() {
                i += 1;
            } else {
                break;
            }
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'#' {
            i += 1;
        }
        std::str::from_utf8(&bytes[start..i]).ok()?.parse().ok()
    };
    let w = next_token().ok_or("无效的 PPM 宽度")?;
    let h = next_token().ok_or("无效的 PPM 高度")?;
    let maxv = next_token().ok_or("无效的 PPM 最大值")?;
    if maxv != 255 || w == 0 || h == 0 {
        return Err("仅支持 8-bit P6 PPM".into());
    }
    if i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let raw = bytes.get(i..i + w * h * 3).ok_or("PPM 像素数据截断")?;
    let mut surf = Surface::new(w as u32, h as u32)?;
    let stride = surf.stride();
    let dst = surf.data_mut();
    for y in 0..h {
        let srow = &raw[y * w * 3..(y + 1) * w * 3];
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
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(&png)
            .map_err(|e| format!("写入剪贴板失败: {e}"))?;
    }
    let status = child.wait().map_err(|e| format!("等待复制命令失败: {e}"))?;
    if !status.success() {
        return Err(format!("复制命令退出码异常: {status}"));
    }
    Ok(())
}

pub fn notify(disabled: bool, summary: &str, body: &str) {
    if disabled {
        return;
    }
    let _ = Command::new("notify-send")
        .args(["-a", "sima", "-t", "2000", summary, body])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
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
