//! Small, dependency-free language selection for terminal frontends.

use std::env;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Chinese,
}

impl Language {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en-gb" | "english" => Some(Self::English),
            "zh" | "zh-cn" | "zh-hans" | "chinese" | "中文" => Some(Self::Chinese),
            _ => None,
        }
    }

    pub fn from_env() -> Self {
        env::var("RELAYDECK_LANG")
            .ok()
            .as_deref()
            .and_then(Self::parse)
            .unwrap_or_default()
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Chinese => "zh-CN",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::English => Self::Chinese,
            Self::Chinese => Self::English,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct I18n {
    language: Language,
}

impl I18n {
    pub fn new(language: Language) -> Self {
        Self { language }
    }

    pub fn language(self) -> Language {
        self.language
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    pub fn toggle(&mut self) -> Language {
        self.language = self.language.toggle();
        self.language
    }

    pub fn text(self, english: &'static str, chinese: &'static str) -> &'static str {
        match self.language {
            Language::English => english,
            Language::Chinese => chinese,
        }
    }

    pub fn render(self, english: &'static str, chinese: &'static str, values: &[&str]) -> String {
        let mut rendered = self.text(english, chinese).to_string();
        for value in values {
            rendered = rendered.replacen("{}", value, 1);
        }
        rendered
    }
}

#[cfg(test)]
mod tests {
    use super::{I18n, Language};

    #[test]
    fn parses_common_language_codes() {
        assert_eq!(Language::parse("en-US"), Some(Language::English));
        assert_eq!(Language::parse("zh-cn"), Some(Language::Chinese));
        assert_eq!(Language::parse("fr"), None);
    }

    #[test]
    fn defaults_to_english_and_toggles() {
        let mut i18n = I18n::new(Language::default());
        assert_eq!(i18n.text("Settings", "设置"), "Settings");
        assert_eq!(i18n.toggle(), Language::Chinese);
        assert_eq!(i18n.text("Settings", "设置"), "设置");
        assert_eq!(
            i18n.render("selected {}", "已选择 {}", &["profile"]),
            "已选择 profile"
        );
    }
}
