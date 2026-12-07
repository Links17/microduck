use serde::{Deserialize, Serialize};

/// The studio ships Chinese first because that is the interface it is matching,
/// and English second so the repository's own readers are not locked out.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Locale {
    #[default]
    Zh,
    En,
}

impl Locale {
    pub fn pick(self, zh: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Zh => "zh-CN",
            Self::En => "en",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_follows_locale() {
        assert_eq!(Locale::Zh.pick("连接", "Connect"), "连接");
        assert_eq!(Locale::En.pick("连接", "Connect"), "Connect");
    }

    #[test]
    fn default_is_chinese() {
        assert_eq!(Locale::default(), Locale::Zh);
    }

    #[test]
    fn tag_is_the_bcp47_form() {
        assert_eq!(Locale::Zh.tag(), "zh-CN");
        assert_eq!(Locale::En.tag(), "en");
    }
}
