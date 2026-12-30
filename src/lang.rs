//! English, or Chinese on Chinese systems.

use std::sync::OnceLock;

/// Whether texts are Chinese. Read once, from the first call on.
pub fn zh() -> bool {
    static ZH: OnceLock<bool> = OnceLock::new();
    *ZH.get_or_init(|| chinese(|name| std::env::var(name).ok()))
}

/// The locale decides like in gettext: `LANGUAGE` counts only when there is one.
fn chinese(var: impl Fn(&str) -> Option<String>) -> bool {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| var(name).filter(|v| !v.is_empty()))
        .unwrap_or_default();
    if matches!(locale.split('.').next(), Some("" | "C" | "POSIX")) {
        return false;
    }
    let list = var("LANGUAGE").unwrap_or_default();
    list.split(':').find(|l| l.starts_with("zh") || l.starts_with("en")).unwrap_or(&locale).starts_with("zh")
}

/// A text in both languages.
pub fn tr(en: &'static str, zh: &'static str) -> &'static str {
    if self::zh() { zh } else { en }
}

/// Like `format!`, in both languages.
macro_rules! tr {
    ($en:literal, $zh:literal $($args:tt)*) => {
        if $crate::lang::zh() { format!($zh $($args)*) } else { format!($en $($args)*) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_only_on_chinese_systems() {
        for (set, expected) in [
            (&[][..], false),
            (&[("LANG", "zh_CN.UTF-8")], true),
            (&[("LANG", "zh_TW.UTF-8")], true),
            (&[("LANG", "en_US.UTF-8")], false),
            (&[("LANG", "de_DE.UTF-8")], false),
            (&[("LANG", "zh_CN.UTF-8"), ("LC_MESSAGES", "en_US.UTF-8")], false),
            (&[("LANG", "en_US.UTF-8"), ("LC_MESSAGES", "fr_FR"), ("LC_ALL", "zh_CN.UTF-8")], true),
            (&[("LANG", "zh_CN.UTF-8"), ("LC_ALL", "")], true),
            (&[("LANG", "zh_CN.UTF-8"), ("LC_ALL", "C.UTF-8")], false),
            (&[("LANG", "zh_CN.UTF-8"), ("LANGUAGE", "de:en:zh")], false),
            (&[("LANG", "de_DE.UTF-8"), ("LANGUAGE", "ja:zh_CN:en")], true),
            (&[("LANG", "zh_CN.UTF-8"), ("LANGUAGE", "ja")], true),
            (&[("LANG", "C"), ("LANGUAGE", "zh_CN")], false),
        ] {
            let var = |name: &str| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string());
            assert_eq!(chinese(var), expected, "{set:?}");
        }
    }
}
