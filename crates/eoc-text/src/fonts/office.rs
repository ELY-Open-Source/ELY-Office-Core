//! The font Microsoft Office takes for one that is not installed, or that lacks a character.
//! Measured with Microsoft 365 16.0.20625 on Windows 11. The answers are in `tests/office_fonts.tsv`.
use std::collections::{BTreeMap, BTreeSet};

use crate::face::{FaceInfo, name_key};

/// The program whose choice of fonts a document follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeApp {
    Word,
    Excel,
    PowerPoint,
}

/// How a program draws emoji.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmojiColors {
    /// As black outlines.
    None,
    /// In the plain colours of the first version of the COLR table.
    Flat,
    /// With the gradients of its second version.
    Shaded,
}

/// The kind of letters, as the font table of a file names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontKind {
    Serif,
    Sans,
    Fixed,
    Other,
}

/// What a file says about a font that it names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeclaredFont {
    /// The Windows character set.
    pub charset: Option<u8>,
    pub kind: Option<FontKind>,
}

/// How a document picks fonts that it names and that are missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeFonts {
    app: OfficeApp,
    declared: BTreeMap<String, DeclaredFont>,
}

const SHIFT_JIS: u8 = 128;
const HANGUL: u8 = 129;
const SIMPLIFIED: u8 = 134;
const TRADITIONAL: u8 = 136;
/// The code pages of Japanese, Chinese and Korean in an OS/2 table.
const EAST_ASIAN: u32 = 0x3e_0000;

/// Chinese characters and kana.
fn cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}')
}

fn hangul(c: char) -> bool {
    matches!(c, '\u{ac00}'..='\u{d7a3}')
}

/// Names of East Asian fonts for systems that lack them, as `name_key` writes them.
pub(super) fn east_asian_name(key: &str) -> bool {
    const LATIN_NAMES: [&str; 20] = [
        "simsun",
        "nsimsun",
        "simhei",
        "dengxian",
        "dengxian light",
        "kaiti",
        "kaiti_gb2312",
        "fangsong",
        "fangsong_gb2312",
        "microsoft yahei",
        "microsoft jhenghei",
        "pmingliu",
        "mingliu",
        "ms mincho",
        "ms gothic",
        "yu gothic",
        "yu mincho",
        "malgun gothic",
        "batang",
        "gulim",
    ];
    LATIN_NAMES.contains(&key) || key.chars().any(|c| cjk(c) || hangul(c))
}

impl OfficeFonts {
    /// Of several declarations of one name the first that says something counts.
    pub fn new(app: OfficeApp, declared: impl IntoIterator<Item = (String, DeclaredFont)>) -> Self {
        let mut fonts = BTreeMap::new();
        for (name, font) in declared {
            if font != DeclaredFont::default() || app == OfficeApp::Word {
                fonts.entry(name_key(&name)).or_insert(font);
            }
        }
        Self {
            app,
            declared: fonts,
        }
    }

    pub(super) fn emoji(&self) -> EmojiColors {
        match self.app {
            OfficeApp::Word => EmojiColors::Flat,
            OfficeApp::Excel => EmojiColors::None,
            OfficeApp::PowerPoint => EmojiColors::Shaded,
        }
    }

    /// Excel draws shapes and charts with the fonts that PowerPoint takes. Measured for Aptos Narrow.
    /// What the font table of the workbook says holds for cells only.
    pub(super) fn for_drawings(&self) -> &Self {
        static DRAWINGS: OfficeFonts = OfficeFonts {
            app: OfficeApp::PowerPoint,
            declared: BTreeMap::new(),
        };
        if self.app == OfficeApp::Excel {
            &DRAWINGS
        } else {
            self
        }
    }

    /// Excel asks Windows for its fonts, and Windows also replaces installed ones that its list of
    /// substitutes names. Word and PowerPoint find installed fonts by themselves.
    pub(super) fn replaces_installed(&self) -> bool {
        self.app == OfficeApp::Excel
    }

    /// Whether letters have the widths of a printer, not those of the grid of their font.
    pub(super) fn measures_on_printer(&self) -> bool {
        self.app == OfficeApp::Excel
    }

    /// Whether the program finds an installed font by its name. Without a character set in the file
    /// Excel asks Windows for the western one, and Windows then passes over a font of East Asian
    /// pages that does not declare the western page.
    pub(super) fn finds(&self, key: &str, pages: u32) -> bool {
        const WESTERN: u32 = 1;
        let charset = self.declared.get(key).and_then(|font| font.charset);
        self.app != OfficeApp::Excel
            || charset.unwrap_or(0) != 0
            || pages & WESTERN != 0
            || pages & EAST_ASIAN == 0
    }

    /// The family that stands in for a missing one. `key` is the name as `name_key` writes it.
    pub(super) fn stand_in(&self, key: &str) -> &'static str {
        self.chosen(key, self.declared.get(key).copied())
    }

    /// The same for the headings of a sheet, for which Excel does not say that the font has serifs or a
    /// fixed width.
    pub(super) fn heading_stand_in(&self, key: &str) -> &'static str {
        let entry = self.declared.get(key).map(|&font| DeclaredFont {
            kind: font.kind.map(|_| FontKind::Sans),
            ..font
        });
        self.chosen(key, entry)
    }

    fn chosen(&self, key: &str, entry: Option<DeclaredFont>) -> &'static str {
        use FontKind::{Fixed, Serif};
        let DeclaredFont { charset, kind } = entry.unwrap_or_default();
        if self.app == OfficeApp::Excel {
            return match (key, charset, kind) {
                (_, Some(2), _) => "Wingdings",
                (_, Some(222), _) => "Leelawadee UI",
                // Windows looks for these on its own, so they are not the fonts of the language.
                (_, Some(SHIFT_JIS | HANGUL | SIMPLIFIED | TRADITIONAL), Some(Serif)) => {
                    "MingLiU-ExtB"
                }
                (_, Some(SIMPLIFIED), Some(Fixed)) => "NSimSun",
                (_, Some(SIMPLIFIED), _) => "SimSun",
                (_, Some(SHIFT_JIS | HANGUL | TRADITIONAL), Some(Fixed)) => "MS Gothic",
                (_, Some(SHIFT_JIS), _) => "MS PGothic",
                (_, Some(HANGUL | TRADITIONAL), Some(_)) => "Gadugi",
                (_, Some(HANGUL | TRADITIONAL), None) => "Ebrima",
                (_, _, Some(Serif)) => "Times New Roman",
                (_, _, Some(Fixed)) => "Courier New",
                _ => "Arial",
            };
        }
        let word = self.app == OfficeApp::Word;
        match key {
            "helvetica neue" | "geneva" | "liberation sans" | "arial unicode ms" => {
                return "Arial";
            }
            "liberation serif" => return "Times New Roman",
            "courier" => return "Courier New",
            "dejavu sans" => return "Verdana",
            _ => {}
        }
        match charset {
            Some(2) if word => return "Wingdings",
            Some(SHIFT_JIS) => return "Yu Gothic",
            Some(HANGUL) => return "Malgun Gothic",
            Some(SIMPLIFIED) if word && kind == Some(Serif) => return "SimSun",
            Some(SIMPLIFIED) => return "Microsoft YaHei",
            Some(TRADITIONAL) if key == "標楷體" => return "Microsoft YaHei",
            Some(TRADITIONAL) => return "Microsoft JhengHei",
            Some(177 | 178) => return "Arial",
            Some(222) => return "Leelawadee UI",
            _ => {}
        }
        if !word {
            return match key {
                // PowerPoint knows some names without a character set.
                "隶书" | "lisu" | "fzshuti" | "fzyaoti" => "Microsoft YaHei",
                "나눔고딕" => "Malgun Gothic",
                _ if key.starts_with("方正") => "Microsoft YaHei",
                _ => "Calibri",
            };
        }
        // Word draws Aptos Display with Calibri although its own files call it a roman font.
        if [
            "aptos",
            "aptos narrow",
            "aptos display",
            "aptos mono",
            "aptos serif",
        ]
        .contains(&key)
        {
            return "Calibri";
        }
        match (key, entry) {
            (_, Some(font)) if font.kind != Some(Serif) => "Calibri",
            (_, Some(_)) => "Cambria",
            // Word knows these without an entry in the file.
            ("ms mincho", _) => "Yu Gothic",
            ("batang" | "gulim" | "dotum", _) => "Malgun Gothic",
            ("angsana new", _) => "Leelawadee UI",
            ("新細明體" | "pmingliu", _) => "Microsoft JhengHei",
            ("標楷體", _) => "Microsoft YaHei",
            ("ｍｓ 明朝" | "ｍｓ ｐ明朝" | "游明朝" | "メイリオ", _) => "Yu Gothic",
            _ if key.chars().any(hangul) => "Malgun Gothic",
            _ if key.chars().any(cjk) => "SimSun",
            _ => "Cambria",
        }
    }

    /// The kind of an installed font, which decides who helps out for a missing character.
    fn kind(&self, names: &BTreeSet<String>, info: &FaceInfo) -> FontKind {
        let [letters, serif, _, proportion, ..] = info.panose;
        // Word sees a font of one width only in those of East Asia, not in Consolas.
        let seen = self.app != OfficeApp::Word || info.pages & EAST_ASIAN != 0;
        if letters == 2 && proportion == 9 && seen {
            return FontKind::Fixed;
        }
        if self.app == OfficeApp::Word {
            let sans = [
                "arial",
                "leelawadee ui",
                "malgun gothic",
                "microsoft jhenghei",
                "microsoft yahei",
            ];
            return if sans.iter().any(|name| names.contains(*name)) {
                FontKind::Sans
            } else {
                FontKind::Serif
            };
        }
        let sans = ["dengxian", "dengxian light", "stxihei"];
        if self.app == OfficeApp::PowerPoint && sans.iter().any(|name| names.contains(*name)) {
            return FontKind::Sans;
        }
        match (self.app, serif) {
            (_, 11..=15) | (OfficeApp::PowerPoint, 0) => FontKind::Sans,
            _ => FontKind::Serif,
        }
    }

    /// The families to try, in this order, for a script that the font of the text lacks.
    /// Only the first one was measured, the others are an assumption for systems without it.
    /// No list or call of Windows names Noto Sans SC here, so that choice is Office's own.
    pub(super) fn helpers(
        &self,
        (script, first): ([u8; 4], char),
        names: &BTreeSet<String>,
        info: &FaceInfo,
    ) -> &'static [&'static str] {
        let word = self.app == OfficeApp::Word;
        // Word has these from East Asian fonts and thus black, also where U+FE0F asks for an emoji.
        match first {
            '\u{3297}' | '\u{3299}' if word => return &["MS PGothic", "MS Gothic"],
            '\u{3030}' | '\u{303d}' if word => return &["Microsoft YaHei", "MS Gothic"],
            // Excel and PowerPoint have them from the helper for Chinese unless U+FE0F follows.
            '\u{3030}' | '\u{303d}' | '\u{3297}' | '\u{3299}' if &script == b"Zsym" => {
                return &["Noto Sans SC", "Microsoft YaHei"];
            }
            _ => {}
        }
        let kind = self.kind(names, info);
        match &script {
            b"Hani" | b"Hira" | b"Kana" | b"Bopo" => {
                let chinese = [
                    "fangsong",
                    "fangsong_gb2312",
                    "kaiti",
                    "kaiti_gb2312",
                    "malgun gothic",
                    "microsoft jhenghei",
                    "ms gothic",
                ];
                if !word {
                    &["Noto Sans SC", "Microsoft YaHei", "SimSun"]
                } else if chinese.iter().any(|name| names.contains(*name)) {
                    &["Microsoft YaHei", "SimSun"]
                } else {
                    &["SimSun", "Microsoft YaHei"]
                }
            }
            b"Hang" => &["Malgun Gothic"],
            b"Thai" if self.app == OfficeApp::Excel => &["Tahoma", "Leelawadee UI"],
            b"Thai" => &["Leelawadee UI", "Tahoma"],
            b"Deva" => &["Nirmala UI"],
            b"Java" => &["Javanese Text", "Leelawadee UI"],
            b"Zsye" => &["Segoe UI Emoji", "Segoe UI Symbol"],
            b"Zsym" => &["Segoe UI Symbol"],
            b"Zmth" => &["Cambria Math", "Segoe UI Symbol"],
            b"Arab" | b"Hebr" => match kind {
                FontKind::Serif => &["Times New Roman"],
                FontKind::Fixed => &["Courier New"],
                FontKind::Sans | FontKind::Other => &["Arial"],
            },
            b"Cyrl" if kind == FontKind::Fixed => &["Calibri", "Courier New"],
            b"Grek" | b"Cyrl" => match kind {
                FontKind::Serif => &["Cambria", "Times New Roman"],
                FontKind::Fixed => &["Courier New"],
                FontKind::Sans | FontKind::Other => &["Calibri", "Arial"],
            },
            _ => match kind {
                FontKind::Serif => &["Times New Roman", "Segoe UI Symbol"],
                FontKind::Fixed => &["Courier New", "Segoe UI Symbol"],
                FontKind::Sans | FontKind::Other => &["Arial", "Segoe UI Symbol"],
            },
        }
    }
}
