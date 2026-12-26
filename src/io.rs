use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use image::{ImageFormat, RgbaImage};

/// Load image from file path, stdin ("-"), or Wayland clipboard (`None`).
pub fn load_image(filename: Option<&str>) -> Result<(RgbaImage, String), String> {
    match filename {
        Some("-") => {
            let mut buf = Vec::new();
            std::io::stdin()
                .read_to_end(&mut buf)
                .map_err(|e| format!("读取标准输入失败: {e}"))?;
            if buf.is_empty() {
                return Err("标准输入为空，未收到图片数据".into());
            }
            let img = decode_bytes(&buf)?;
            Ok((img, "stdin".into()))
        }
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|e| format!("无法打开 '{path}': {e}"))?;
            let img = decode_bytes(&bytes)?;
            let name = Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string());
            Ok((img, name))
        }
        None => {
            let out = Command::new("wl-paste")
                .args(["--type", "image/png"])
                .output()
                .map_err(|e| format!("无法调用 wl-paste 读取剪贴板: {e}"))?;
            if !out.status.success() || out.stdout.is_empty() {
                return Err("剪贴板中没有图片（可传入文件路径或通过管道输入，如 grim -t ppm - | sima -f -）".into());
            }
            let img = decode_bytes(&out.stdout)?;
            Ok((img, "剪贴板".into()))
        }
    }
}

fn decode_bytes(bytes: &[u8]) -> Result<RgbaImage, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("图片解码失败: {e}"))?;
    Ok(img.to_rgba8())
}

/// Encode `img` to PNG bytes.
pub fn encode_png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut out);
    img.write_to(&mut cursor, ImageFormat::Png)
        .map_err(|e| format!("PNG 编码失败: {e}"))?;
    Ok(out)
}

/// Save image to `path`, creating parent directories automatically.
pub fn save_image(img: &RgbaImage, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let fmt = match ext.as_deref() {
        Some("jpg" | "jpeg") => ImageFormat::Jpeg,
        Some("webp") => ImageFormat::WebP,
        Some("bmp") => ImageFormat::Bmp,
        Some("ppm" | "pnm") => ImageFormat::Pnm,
        _ => ImageFormat::Png,
    };
    if fmt == ImageFormat::Jpeg {
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
        rgb.save_with_format(path, fmt)
            .map_err(|e| format!("保存失败: {e}"))
    } else {
        img.save_with_format(path, fmt)
            .map_err(|e| format!("保存失败: {e}"))
    }
}

/// Copy PNG bytes to clipboard using custom command or `wl-copy --type image/png`.
pub fn copy_image(img: &RgbaImage, copy_cmd: Option<&str>) -> Result<(), String> {
    let png = encode_png(img)?;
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
    // Note: wl-copy forks into background to serve clipboard requests; don't block forever, just wait briefly for fork exit.
    let status = child.wait().map_err(|e| format!("等待复制命令失败: {e}"))?;
    if !status.success() {
        return Err(format!("复制命令退出码异常: {status}"));
    }
    Ok(())
}

/// Best-effort desktop notification via `notify-send`.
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
