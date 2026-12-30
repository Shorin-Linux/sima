use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self(r, g, b, 255)
    }
    pub fn with_alpha(self, a: u8) -> Self {
        Self(self.0, self.1, self.2, a)
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub bg: Rgba,
    pub surface: Rgba,
    pub hover: Rgba,
    pub active_bg: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub text_dim: Rgba,
    pub accent: Rgba,
    pub accent_fg: Rgba,
    /// Text of what loses something.
    pub danger: Rgba,
    pub dark: bool,
    /// System GTK font family (used by Pango with full Fontconfig fallback).
    pub font_family: String,
    stamp: Vec<Option<SystemTime>>,
}

impl Theme {
    pub fn load() -> Self {
        let paths = gtk_css_paths();
        let stamp = paths
            .iter()
            .map(|p| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()))
            .collect();
        let mut defs = HashMap::new();
        let mut visited = HashSet::new();
        for p in &paths {
            parse_css_file(p, &mut defs, &mut visited, 0);
        }

        let get = |names: &[&str]| -> Option<(u8, u8, u8)> {
            for &n in names {
                if let Some(c) = resolve_color(n, &defs, 0) {
                    return Some(c);
                }
            }
            None
        };

        let bg_rgb = get(&["window_bg_color", "theme_bg_color", "view_bg_color"]).unwrap_or((26, 27, 30));
        let luma = (bg_rgb.0 as u32 * 299 + bg_rgb.1 as u32 * 587 + bg_rgb.2 as u32 * 114) / 1000;
        let dark = luma < 140;

        let text_rgb = get(&["window_fg_color", "view_fg_color", "theme_fg_color"])
            .unwrap_or(if dark { (236, 238, 242) } else { (34, 36, 40) });
        let accent_rgb = get(&["accent_bg_color", "accent_color", "theme_selected_bg_color"])
            .unwrap_or((106, 162, 245));
        let accent_luma =
            (accent_rgb.0 as u32 * 299 + accent_rgb.1 as u32 * 587 + accent_rgb.2 as u32 * 114) / 1000;
        let accent_fg_rgb = get(&["accent_fg_color"])
            .unwrap_or(if accent_luma > 155 { (22, 24, 28) } else { (255, 255, 255) });

        let danger_rgb = get(&["error_color", "destructive_color"])
            .unwrap_or(if dark { (255, 138, 128) } else { (179, 38, 30) });

        let surface_rgb = get(&["popover_bg_color", "headerbar_bg_color", "card_bg_color"])
            .unwrap_or_else(|| mix_rgb(bg_rgb, text_rgb, if dark { 0.08 } else { 0.04 }));
        let border_rgb = get(&["borders"])
            .unwrap_or_else(|| mix_rgb(surface_rgb, text_rgb, if dark { 0.18 } else { 0.15 }));
        let hover_rgb = mix_rgb(surface_rgb, text_rgb, if dark { 0.11 } else { 0.07 });
        let active_bg_rgb = mix_rgb(surface_rgb, accent_rgb, if dark { 0.28 } else { 0.22 });
        let canvas_bg_rgb = if dark {
            mix_rgb(bg_rgb, (0, 0, 0), 0.28)
        } else {
            mix_rgb(bg_rgb, (0, 0, 0), 0.08)
        };
        let text_dim_rgb = mix_rgb(text_rgb, surface_rgb, 0.42);

        Theme {
            bg: Rgba::rgb(canvas_bg_rgb.0, canvas_bg_rgb.1, canvas_bg_rgb.2),
            surface: Rgba(surface_rgb.0, surface_rgb.1, surface_rgb.2, if dark { 242 } else { 246 }),
            hover: Rgba::rgb(hover_rgb.0, hover_rgb.1, hover_rgb.2),
            active_bg: Rgba::rgb(active_bg_rgb.0, active_bg_rgb.1, active_bg_rgb.2),
            border: Rgba(border_rgb.0, border_rgb.1, border_rgb.2, if dark { 190 } else { 180 }),
            text: Rgba::rgb(text_rgb.0, text_rgb.1, text_rgb.2),
            text_dim: Rgba::rgb(text_dim_rgb.0, text_dim_rgb.1, text_dim_rgb.2),
            accent: Rgba::rgb(accent_rgb.0, accent_rgb.1, accent_rgb.2),
            accent_fg: Rgba::rgb(accent_fg_rgb.0, accent_fg_rgb.1, accent_fg_rgb.2),
            danger: Rgba::rgb(danger_rgb.0, danger_rgb.1, danger_rgb.2),
            dark,
            font_family: read_gtk_font_family(),
            stamp,
        }
    }

    pub fn reload_if_changed(&mut self) -> bool {
        let paths = gtk_css_paths();
        let now: Vec<Option<SystemTime>> = paths
            .iter()
            .map(|p| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()))
            .collect();
        if now != self.stamp {
            *self = Self::load();
            return true;
        }
        false
    }
}

fn config_root() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn gtk_css_paths() -> Vec<PathBuf> {
    let cfg = config_root();
    vec![
        cfg.join("gtk-3.0").join("colors.css"),
        cfg.join("gtk-3.0").join("gtk.css"),
        cfg.join("gtk-4.0").join("colors.css"),
        cfg.join("gtk-4.0").join("gtk.css"),
        cfg.join("gtk-3.0").join("settings.ini"),
        cfg.join("gtk-4.0").join("settings.ini"),
    ]
}

fn read_gtk_font_family() -> String {
    let cfg = config_root();
    for dir in ["gtk-4.0", "gtk-3.0"] {
        if let Ok(text) = std::fs::read_to_string(cfg.join(dir).join("settings.ini")) {
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=')
                    && k.trim() == "gtk-font-name"
                {
                    let val = v.trim();
                    let fam = val
                        .rsplit_once(' ')
                        .and_then(|(f, sz)| sz.parse::<f32>().ok().map(|_| f.trim()))
                        .unwrap_or(val);
                    if !fam.is_empty() {
                        return fam.to_string();
                    }
                }
            }
        }
    }
    "Sans".to_string()
}

fn parse_css_file(
    path: &Path,
    defs: &mut HashMap<String, String>,
    visited: &mut HashSet<PathBuf>,
    depth: u8,
) {
    if depth > 6 || path.extension().and_then(|e| e.to_str()) != Some("css") {
        return;
    }
    let Ok(canon) = std::fs::canonicalize(path) else { return };
    if !visited.insert(canon.clone()) {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&canon) else { return };
    let dir = canon.parent().unwrap_or(Path::new("/"));
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("@import") {
            let rest = rest.trim().trim_end_matches(';').trim();
            let target = rest
                .strip_prefix("url(")
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(rest)
                .trim()
                .trim_matches(|c| c == '"' || c == '\'');
            if !target.is_empty() && !target.starts_with("http") {
                let next = if Path::new(target).is_absolute() {
                    PathBuf::from(target)
                } else {
                    dir.join(target)
                };
                parse_css_file(&next, defs, visited, depth + 1);
            }
        } else if let Some(rest) = line.strip_prefix("@define-color") {
            let rest = rest.trim().trim_end_matches(';').trim();
            if let Some((name, val)) = rest.split_once(char::is_whitespace) {
                defs.insert(name.trim().to_string(), val.trim().to_string());
            }
        }
    }
}

fn resolve_color(name: &str, defs: &HashMap<String, String>, depth: u8) -> Option<(u8, u8, u8)> {
    if depth > 8 {
        return None;
    }
    let val = defs.get(name)?.trim();
    parse_color_expr(val, defs, depth + 1)
}

fn parse_color_expr(val: &str, defs: &HashMap<String, String>, depth: u8) -> Option<(u8, u8, u8)> {
    if depth > 10 {
        return None;
    }
    let val = val.trim();
    if let Some(ref_name) = val.strip_prefix('@') {
        return resolve_color(ref_name.trim(), defs, depth + 1);
    }
    if let Some(hex) = val.strip_prefix('#') {
        return parse_hex(hex);
    }
    if let Some(inner) = val.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let p: Vec<&str> = inner.split(',').collect();
        if p.len() == 3 {
            return Some((p[0].trim().parse().ok()?, p[1].trim().parse().ok()?, p[2].trim().parse().ok()?));
        }
    }
    if let Some(inner) = val.strip_prefix("rgba(").and_then(|s| s.strip_suffix(')')) {
        let p: Vec<&str> = inner.split(',').collect();
        if p.len() == 4 {
            return Some((p[0].trim().parse().ok()?, p[1].trim().parse().ok()?, p[2].trim().parse().ok()?));
        }
    }
    if let Some(inner) = val.strip_prefix("alpha(").and_then(|s| s.strip_suffix(')'))
        && let Some((c, _)) = inner.split_once(',')
    {
        return parse_color_expr(c, defs, depth + 1);
    }
    if let Some(inner) = val.strip_prefix("mix(").and_then(|s| s.strip_suffix(')')) {
        let p: Vec<&str> = inner.split(',').collect();
        if p.len() == 3 {
            let a = parse_color_expr(p[0], defs, depth + 1)?;
            let b = parse_color_expr(p[1], defs, depth + 1)?;
            let t = p[2].trim().parse::<f32>().ok()?.clamp(0.0, 1.0);
            return Some(mix_rgb(a, b, t));
        }
    }
    None
}

fn parse_hex(hex: &str) -> Option<(u8, u8, u8)> {
    match hex.len() {
        3 => Some((
            u8::from_str_radix(&hex[0..1], 16).ok()? * 17,
            u8::from_str_radix(&hex[1..2], 16).ok()? * 17,
            u8::from_str_radix(&hex[2..3], 16).ok()? * 17,
        )),
        6 | 8 => Some((
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
        )),
        _ => None,
    }
}

pub fn mix_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let f = |x: u8, y: u8| ((x as f32) * (1.0 - t) + (y as f32) * t).round().clamp(0.0, 255.0) as u8;
    (f(a.0, b.0), f(a.1, b.1), f(a.2, b.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_rgb_and_mix() {
        let mut defs = HashMap::new();
        defs.insert("base".into(), "#1e1e2e".into());
        defs.insert("accent".into(), "rgb(137, 180, 250)".into());
        defs.insert("mixed".into(), "mix(@base, @accent, 0.5)".into());
        assert_eq!(resolve_color("base", &defs, 0), Some((30, 30, 46)));
        assert_eq!(resolve_color("accent", &defs, 0), Some((137, 180, 250)));
        assert_eq!(resolve_color("mixed", &defs, 0), Some((84, 105, 148)));
    }
}
