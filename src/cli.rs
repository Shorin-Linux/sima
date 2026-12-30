use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::canvas::Tool;
use crate::lang::tr;

#[derive(Clone, Debug)]
pub struct Config {
    /// Input path (`None` -> clipboard, `Some("-")` -> stdin, `Some(path)` -> file).
    pub filename: Option<PathBuf>,
    /// Output filename template (supports %Y %m %d %H %M %S).
    pub output_filename: Option<String>,
    /// Exit immediately after copy or save.
    pub early_exit: bool,
    /// Start fullscreen.
    pub fullscreen: bool,
    /// Initial active tool (default: Brush).
    pub initial_tool: Tool,
    /// Custom copy command (reads PNG from stdin).
    pub copy_command: Option<String>,
    /// Disable desktop notifications.
    pub disable_notifications: bool,
    /// Hide window decorations.
    pub no_window_decoration: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            filename: None,
            output_filename: None,
            early_exit: false,
            fullscreen: false,
            initial_tool: Tool::Brush,
            copy_command: None,
            disable_notifications: false,
            no_window_decoration: false,
        }
    }
}

pub enum ParseResult {
    Run(Config),
    Help(String),
    Version(String),
    Error(String),
}

pub fn parse_args<I, S>(args: I) -> ParseResult
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut cfg = Config::default();
    let mut it = args.into_iter().map(Into::into).skip(1);
    // Only a path may be anything but Unicode.
    let text = |value: OsString| value.to_string_lossy().into_owned();
    while let Some(raw) = it.next() {
        match text(raw.clone()).as_str() {
            "-h" | "--help" => return ParseResult::Help(help_text()),
            "-V" | "--version" => {
                return ParseResult::Version(format!("sima {}", env!("CARGO_PKG_VERSION")));
            }
            "-f" | "--filename" => match it.next() {
                Some(v) => cfg.filename = Some(v.into()),
                None => return ParseResult::Error(tr("-f/--filename needs a value", "缺少 -f/--filename 参数值").into()),
            },
            "-o" | "--output-filename" => match it.next() {
                Some(v) => cfg.output_filename = Some(text(v)),
                None => return ParseResult::Error(tr("-o/--output-filename needs a value", "缺少 -o/--output-filename 参数值").into()),
            },
            "--early-exit" => cfg.early_exit = true,
            "--fullscreen" => cfg.fullscreen = true,
            "--disable-notifications" => cfg.disable_notifications = true,
            "--no-window-decoration" => cfg.no_window_decoration = true,
            "--copy-command" => match it.next() {
                Some(v) => cfg.copy_command = Some(text(v)),
                None => return ParseResult::Error(tr("--copy-command needs a value", "缺少 --copy-command 参数值").into()),
            },
            "--initial-tool" => match it.next() {
                Some(v) => match parse_tool(&text(v.clone())) {
                    Some(t) => cfg.initial_tool = t,
                    None => {
                        let v = text(v);
                        return ParseResult::Error(tr!(
                            "Unknown tool '{v}' (one of: pointer/select, crop, brush, highlighter, arrow, rectangle, ellipse, line, mosaic, marker, text)",
                            "未知工具 '{v}'（可选: pointer/select, crop, brush, highlighter, arrow, rectangle, ellipse, line, mosaic, marker, text）"
                        ));
                    }
                },
                None => return ParseResult::Error(tr("--initial-tool needs a value", "缺少 --initial-tool 参数值").into()),
            },
            s if s.starts_with("--filename=") => {
                cfg.filename = Some(s["--filename=".len()..].into());
            }
            s if s.starts_with("--output-filename=") => {
                cfg.output_filename = Some(s["--output-filename=".len()..].to_string());
            }
            s if s.starts_with("--copy-command=") => {
                cfg.copy_command = Some(s["--copy-command=".len()..].to_string());
            }
            s if s.starts_with("--initial-tool=") => {
                let v = &s["--initial-tool=".len()..];
                match parse_tool(v) {
                    Some(t) => cfg.initial_tool = t,
                    None => return ParseResult::Error(tr!("Unknown tool '{v}'", "未知工具 '{v}'")),
                }
            }
            "-" => cfg.filename = Some("-".into()),
            s if s.starts_with('-') => {
                return ParseResult::Error(tr!("Unknown option: {s} (see --help)", "未知选项: {s}（使用 --help 查看用法）"));
            }
            _ => {
                if cfg.filename.is_none() {
                    cfg.filename = Some(raw.into());
                }
            }
        }
    }
    ParseResult::Run(cfg)
}

fn parse_tool(s: &str) -> Option<Tool> {
    match s.to_ascii_lowercase().as_str() {
        "pointer" | "select" => Some(Tool::Select),
        "crop" => Some(Tool::Crop),
        "brush" | "pen" => Some(Tool::Brush),
        "highlighter" | "highlight" => Some(Tool::Highlighter),
        "arrow" => Some(Tool::Arrow),
        "rect" | "rectangle" => Some(Tool::Rect),
        "ellipse" | "circle" => Some(Tool::Ellipse),
        "line" => Some(Tool::Line),
        "mosaic" | "pixelate" => Some(Tool::Mosaic),
        "marker" | "number" | "counter" => Some(Tool::Marker),
        "text" => Some(Tool::Text),
        _ => None,
    }
}

pub fn help_text() -> String {
    tr!(
        "sima {} - Simple Image Annotator (Wayland-native, ultra-fast)\n\n\
Usage:\n  sima [OPTIONS] [FILE | -]\n  grim -t ppm - | sima -f -\n\n\
Options:\n  -f, --filename <PATH|->        Picture to open, '-' reads standard input; without it the clipboard is read\n  -o, --output-filename <FMT>    Where to save (%Y %m %d %H %M %S are filled in)\n      --initial-tool <TOOL>      Tool to start with (default: brush)\n      --fullscreen               Start fullscreen\n      --early-exit               Quit after copying or saving\n      --copy-command <CMD>       Command to copy with (reads a PNG from standard input)\n      --disable-notifications    Send no desktop notifications\n      --no-window-decoration     Start without a window border\n  -h, --help                     Show this help\n  -V, --version                  Show the version\n",
        "sima {} - Simple Image Annotator (Wayland-native, ultra-fast)\n\n\
用法:\n  sima [选项] [文件路径 | -]\n  grim -t ppm - | sima -f -\n\n\
选项:\n  -f, --filename <PATH|->        输入图片路径，'-' 表示从标准输入读取；省略则读取剪贴板\n  -o, --output-filename <FMT>    保存路径模板（支持 %Y %m %d %H %M %S）\n      --initial-tool <TOOL>      初始工具（默认 brush）\n      --fullscreen               全屏启动\n      --early-exit               复制或保存后立即退出\n      --copy-command <CMD>       自定义复制命令（从 stdin 读取 PNG）\n      --disable-notifications    禁用桌面通知\n      --no-window-decoration     无边框启动\n  -h, --help                     显示帮助\n  -V, --version                  显示版本\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// Resolve output path from optional template or default Pictures/Screenshots directory.
pub fn resolve_output_path(template: Option<&str>) -> PathBuf {
    let raw = match template {
        Some(t) if !t.is_empty() => expand_tilde(&format_now(t)),
        _ => {
            let base = default_screenshots_dir();
            base.join(format_now("sima-%Y%m%d-%H%M%S.png"))
        }
    };
    raw
}

fn default_screenshots_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        let p = PathBuf::from(&home).join("Pictures").join("Screenshots");
        if p.exists() || std::fs::create_dir_all(&p).is_ok() {
            return p;
        }
        return PathBuf::from(home);
    }
    PathBuf::from("/tmp")
}

fn expand_tilde(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(s)
}

/// Format `%Y %m %d %H %M %S` in local time using libc `localtime_r` fallback-free pure math / UTC+offset.
pub fn format_now(fmt: &str) -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (y, m, d, hh, mm, ss) = local_datetime(secs);
    fmt.replace("%Y", &format!("{y:04}"))
        .replace("%m", &format!("{m:02}"))
        .replace("%d", &format!("{d:02}"))
        .replace("%H", &format!("{hh:02}"))
        .replace("%M", &format!("{mm:02}"))
        .replace("%S", &format!("{ss:02}"))
}

fn local_datetime(epoch_secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    // Use libc localtime_r via minimal FFI so timestamps match local timezone without extra crates.
    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: isize,
        tm_zone: *const i8,
    }
    unsafe extern "C" {
        fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
    }
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 1,
        tm_mon: 0,
        tm_year: 70,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    unsafe {
        if !localtime_r(&epoch_secs, &mut tm).is_null() {
            return (
                tm.tm_year + 1900,
                (tm.tm_mon + 1).max(1) as u32,
                tm.tm_mday.max(1) as u32,
                tm.tm_hour.max(0) as u32,
                tm.tm_min.max(0) as u32,
                tm.tm_sec.max(0) as u32,
            );
        }
    }
    (1970, 1, 1, 0, 0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_satty_compatible_flags() {
        let res = parse_args([
            "sima",
            "-f",
            "-",
            "-o",
            "~/Pictures/out-%Y.png",
            "--early-exit",
            "--fullscreen",
            "--initial-tool",
            "arrow",
            "--disable-notifications",
        ]);
        let ParseResult::Run(cfg) = res else {
            panic!("expected Run");
        };
        assert_eq!(cfg.filename, Some("-".into()));
        assert_eq!(cfg.output_filename.as_deref(), Some("~/Pictures/out-%Y.png"));
        assert!(cfg.early_exit);
        assert!(cfg.fullscreen);
        assert_eq!(cfg.initial_tool, Tool::Arrow);
        assert!(cfg.disable_notifications);
    }

    #[test]
    fn defaults_to_brush_and_no_early_exit() {
        let ParseResult::Run(cfg) = parse_args(["sima", "shot.png"]) else {
            panic!("expected Run");
        };
        assert_eq!(cfg.filename, Some("shot.png".into()));
        assert_eq!(cfg.initial_tool, Tool::Brush);
        assert!(!cfg.early_exit);
    }
}
