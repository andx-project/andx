//! Minimal bilingual copy (English / Chinese).
//!
//! Per `docs/cli-design.md` §8 the language follows the terminal locale:
//! `LANG=zh*` selects Chinese, everything else falls back to English.

use std::ffi::OsStr;

/// UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Zh,
}

impl Lang {
    /// Detects the language from the environment, honouring `ANDX_LANG` first.
    pub fn detect() -> Self {
        Self::from_env_values(
            std::env::var("ANDX_LANG").ok(),
            std::env::var("LC_ALL").ok(),
            std::env::var("LC_MESSAGES").ok(),
            std::env::var("LANG").ok(),
        )
    }

    /// Pure decision function, separated for testability.
    pub fn from_env_values(
        andx_lang: Option<String>,
        lc_all: Option<String>,
        lc_messages: Option<String>,
        lang: Option<String>,
    ) -> Self {
        for candidate in [andx_lang, lc_all, lc_messages, lang] {
            if let Some(value) = candidate
                && let Some(parsed) = Self::parse(&value)
            {
                return parsed;
            }
        }
        Lang::En
    }

    fn parse(value: &str) -> Option<Self> {
        let lower = value.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        if lower.starts_with("zh") {
            Some(Lang::Zh)
        } else if lower.starts_with("en") {
            Some(Lang::En)
        } else {
            None
        }
    }

    pub fn messages(self) -> &'static Messages {
        match self {
            Lang::En => &EN,
            Lang::Zh => &ZH,
        }
    }
}

/// Static copy for one language.
#[derive(Debug)]
pub struct Messages {
    pub what_happened: &'static str,
    pub why: &'static str,
    pub can_fix: &'static str,
    pub can_fix_yes: &'static str,
    pub can_fix_no: &'static str,
    pub next_step: &'static str,
    pub done: &'static str,
    pub warning: &'static str,
    pub error: &'static str,
}

static EN: Messages = Messages {
    what_happened: "What happened",
    why: "Why",
    can_fix: "andx can fix this automatically",
    can_fix_yes: "yes",
    can_fix_no: "no",
    next_step: "Next step",
    done: "done",
    warning: "warning",
    error: "error",
};

static ZH: Messages = Messages {
    what_happened: "发生了什么",
    why: "为什么",
    can_fix: "andx 可以自动修复",
    can_fix_yes: "是",
    can_fix_no: "否",
    next_step: "下一步",
    done: "完成",
    warning: "警告",
    error: "错误",
};

/// Helper used by callers that only have an `OsStr` (e.g. from `Command`).
pub fn lang_from_os(value: Option<&OsStr>) -> Option<Lang> {
    value.and_then(|v| v.to_str()).and_then(Lang::parse)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_locale_selects_chinese() {
        assert_eq!(
            Lang::from_env_values(None, None, None, Some("zh_CN.UTF-8".into())),
            Lang::Zh
        );
    }

    #[test]
    fn english_locale_selects_english() {
        assert_eq!(
            Lang::from_env_values(None, None, None, Some("en_US.UTF-8".into())),
            Lang::En
        );
    }

    #[test]
    fn andx_lang_overrides_locale() {
        assert_eq!(
            Lang::from_env_values(Some("en".into()), None, None, Some("zh_CN.UTF-8".into())),
            Lang::En
        );
    }

    #[test]
    fn unknown_locale_falls_back_to_english() {
        assert_eq!(
            Lang::from_env_values(None, None, None, Some("fr_FR.UTF-8".into())),
            Lang::En
        );
        assert_eq!(Lang::from_env_values(None, None, None, None), Lang::En);
    }

    #[test]
    fn empty_values_are_ignored() {
        assert_eq!(
            Lang::from_env_values(Some(String::new()), None, None, Some("zh".into())),
            Lang::Zh
        );
    }
}
