use super::Locale;

/// The Windows code page of the host, which CHAR, CODE, ASC, DBCS and the byte functions depend on.
/// Checked against the conversions of Windows, not against Excel: the Excel at hand runs on a Windows with UTF-8.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CodePage(u16);

impl CodePage {
    pub const UTF_8: Self = Self(65001);

    /// None for a number that is no ANSI code page of Windows.
    pub fn new(number: u16) -> Option<Self> {
        matches!(number, 874 | 932 | 936 | 949 | 950 | 1250..=1258 | 65001).then_some(Self(number))
    }

    /// The page that Windows uses for a language.
    pub fn of(locale: Locale) -> Self {
        Self(match locale {
            Locale::JaJp => 932,
            Locale::ZhCn => 936,
            Locale::ZhTw | Locale::ZhHk => 950,
            _ => 1252,
        })
    }

    pub fn number(self) -> u16 {
        self.0
    }

    /// Letters beyond ASCII take two bytes in such a page.
    pub fn is_double_byte(self) -> bool {
        matches!(self.0, 932 | 936 | 949 | 950)
    }
}

impl Default for CodePage {
    fn default() -> Self {
        Self::of(Locale::default())
    }
}
