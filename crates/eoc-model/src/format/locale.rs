//! Locale tags and LCIDs are explicit. No process locale or system clock is consulted.
use super::{FormatError, Result};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Locale {
    #[default]
    EnUs,
    EnGb,
    EnCa,
    EnAu,
    EnZa,
    EnIn,
    EnNz,
    EnIe,
    EnIl,
    EnPh,
    EnBs,
    EnBz,
    EnGh,
    EnJm,
    EnTt,
    EnMw,
    EnNa,
    EnZw,
    ZhCn,
    ZhTw,
    ZhHk,
    JaJp,
    DeDe,
    DeCh,
    FrFr,
    FrCa,
    EsEs,
    ItIt,
    PtBr,
}

// MS-LCID. A shared custom-locale identifier cannot select a particular region.
const TAGS: &[(Locale, &str, Option<u16>)] = &[
    (Locale::EnUs, "en-US", Some(0x0409)),
    (Locale::EnGb, "en-GB", Some(0x0809)),
    (Locale::EnCa, "en-CA", Some(0x1009)),
    (Locale::EnAu, "en-AU", Some(0x0c09)),
    (Locale::EnZa, "en-ZA", Some(0x1c09)),
    (Locale::EnIn, "en-IN", Some(0x4009)),
    (Locale::EnNz, "en-NZ", Some(0x1409)),
    (Locale::EnIe, "en-IE", Some(0x1809)),
    (Locale::EnIl, "en-IL", None),
    (Locale::EnPh, "en-PH", Some(0x3409)),
    (Locale::EnBs, "en-BS", None),
    (Locale::EnBz, "en-BZ", Some(0x2809)),
    (Locale::EnGh, "en-GH", None),
    (Locale::EnJm, "en-JM", Some(0x2009)),
    (Locale::EnTt, "en-TT", Some(0x2c09)),
    (Locale::EnMw, "en-MW", None),
    (Locale::EnNa, "en-NA", None),
    (Locale::EnZw, "en-ZW", Some(0x3009)),
    (Locale::ZhCn, "zh-CN", Some(0x0804)),
    (Locale::ZhTw, "zh-TW", Some(0x0404)),
    (Locale::ZhHk, "zh-HK", Some(0x0c04)),
    (Locale::JaJp, "ja-JP", Some(0x0411)),
    (Locale::DeDe, "de-DE", Some(0x0407)),
    (Locale::DeCh, "de-CH", Some(0x0807)),
    (Locale::FrFr, "fr-FR", Some(0x040c)),
    (Locale::FrCa, "fr-CA", Some(0x0c0c)),
    (Locale::EsEs, "es-ES", Some(0x0c0a)),
    (Locale::ItIt, "it-IT", Some(0x0410)),
    (Locale::PtBr, "pt-BR", Some(0x0416)),
];

impl Locale {
    pub fn tag(self) -> &'static str {
        TAGS.iter().find(|entry| entry.0 == self).unwrap().1
    }

    pub fn from_tag(tag: &str) -> Result<Self> {
        if tag.len() > 10 {
            return Err(FormatError::UnsupportedLocale);
        }
        let tag = match tag.to_ascii_lowercase().as_str() {
            "zh-hans-cn" => "zh-CN",
            "zh-hant-tw" => "zh-TW",
            "zh-hant-hk" => "zh-HK",
            _ => tag,
        };
        TAGS.iter()
            .find(|(_, name, _)| name.eq_ignore_ascii_case(tag))
            .map(|&(locale, _, _)| locale)
            .ok_or(FormatError::UnsupportedLocale)
    }

    pub(super) fn code(id: &str) -> Result<Self> {
        if !(3..=8).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Self::from_tag(id);
        }
        let id = u16::from_str_radix(id, 16).map_err(|_| FormatError::UnsupportedLocale)?;
        TAGS.iter()
            .find(|(_, _, lcid)| *lcid == Some(id))
            .map(|&(locale, _, _)| locale)
            .ok_or(FormatError::UnsupportedLocale)
    }

    pub fn decimal(self) -> char {
        match self {
            Self::DeDe
            | Self::FrFr
            | Self::FrCa
            | Self::EsEs
            | Self::ItIt
            | Self::PtBr
            | Self::EnZa => ',',
            _ => '.',
        }
    }

    pub fn group(self) -> char {
        match self {
            Self::DeDe | Self::EsEs | Self::ItIt | Self::PtBr => '.',
            Self::DeCh => '’',
            Self::EnZa | Self::FrCa => '\u{a0}',
            Self::FrFr => '\u{202f}',
            _ => ',',
        }
    }

    // Unicode TR35, Numbers §Grouping. The last group is always three digits here.
    pub(super) fn secondary(self) -> usize {
        if self == Self::EnIn { 2 } else { 3 }
    }

    pub fn currency(self) -> &'static str {
        match self {
            Self::EnGb => "£",
            Self::EnZa => "R",
            Self::EnIn => "₹",
            Self::EnIe | Self::DeDe | Self::FrFr | Self::EsEs | Self::ItIt => "€",
            Self::EnIl => "₪",
            Self::EnPh => "₱",
            Self::EnGh => "GH₵",
            Self::EnMw => "MK",
            Self::EnZw => "US$",
            Self::ZhCn => "¥",
            Self::ZhHk => "HK$",
            Self::JaJp => "￥",
            Self::DeCh => "CHF",
            Self::PtBr => "R$",
            _ => "$",
        }
    }

    /// An invariant format code with the locale's default symbol, position and decimal places.
    pub fn currency_format(self) -> String {
        let symbol = self.currency();
        match self {
            Self::DeDe | Self::FrFr | Self::FrCa | Self::EsEs | Self::ItIt => {
                format!("#,##0.00\"\u{a0}{symbol}\"")
            }
            Self::DeCh | Self::PtBr => format!("\"{symbol}\u{a0}\"#,##0.00"),
            Self::JaJp => format!("\"{symbol}\"#,##0"),
            _ => format!("\"{symbol}\"#,##0.00"),
        }
    }

    pub fn short_date(self) -> &'static str {
        match self {
            Self::EnUs | Self::EnPh => "m/d/yyyy",
            Self::EnCa | Self::FrCa => "yyyy-mm-dd",
            Self::EnAu | Self::EnZw | Self::ZhHk | Self::EsEs => "d/m/yyyy",
            Self::EnNz => "d/mm/yyyy",
            Self::EnZa | Self::JaJp => "yyyy/mm/dd",
            Self::ZhCn | Self::ZhTw => "yyyy/m/d",
            Self::DeDe | Self::DeCh => "dd.mm.yyyy",
            _ => "dd/mm/yyyy",
        }
    }

    pub(super) fn long_date(self) -> &'static str {
        match self {
            Self::EnUs | Self::EnPh | Self::EnCa => "dddd, mmmm d, yyyy",
            Self::ZhCn | Self::ZhTw | Self::ZhHk | Self::JaJp => "yyyy\"年\"m\"月\"d\"日\"",
            Self::DeDe | Self::DeCh => "dddd, d. mmmm yyyy",
            Self::EsEs | Self::PtBr => "dddd, d \"de\" mmmm \"de\" yyyy",
            Self::FrFr | Self::FrCa | Self::ItIt => "dddd d mmmm yyyy",
            _ => "dddd, d mmmm yyyy",
        }
    }

    pub(super) fn time(self) -> &'static str {
        match self {
            Self::EnUs | Self::EnPh | Self::EnCa | Self::EnAu | Self::EnNz => "h:mm:ss AM/PM",
            _ => "hh:mm:ss",
        }
    }

    pub(super) fn ideographic(self) -> bool {
        matches!(self, Self::ZhCn | Self::ZhTw | Self::ZhHk | Self::JaJp)
    }

    pub(super) fn period(self, pm: bool) -> &'static str {
        let pair = match self {
            Self::ZhCn | Self::ZhTw | Self::ZhHk => ["上午", "下午"],
            Self::JaJp => ["午前", "午後"],
            _ => ["AM", "PM"],
        };
        pair[usize::from(pm)]
    }

    pub(super) fn month(self, month: u8, length: u8) -> &'static str {
        let short = length == 3;
        let names = match (self, short) {
            (Self::ZhCn, false) => {
                "一月 二月 三月 四月 五月 六月 七月 八月 九月 十月 十一月 十二月"
            }
            (Self::ZhCn | Self::ZhHk | Self::ZhTw | Self::JaJp, _) => {
                "1月 2月 3月 4月 5月 6月 7月 8月 9月 10月 11月 12月"
            }
            (Self::DeDe | Self::DeCh, false) => {
                "Januar Februar März April Mai Juni Juli August September Oktober November Dezember"
            }
            (Self::DeDe | Self::DeCh, true) => "Jan Feb Mär Apr Mai Jun Jul Aug Sep Okt Nov Dez",
            (Self::FrFr | Self::FrCa, false) => {
                "janvier février mars avril mai juin juillet août septembre octobre novembre décembre"
            }
            (Self::FrFr, true) => "janv. févr. mars avr. mai juin juil. août sept. oct. nov. déc.",
            (Self::FrCa, true) => "janv. févr. mars avr. mai juin juill. août sept. oct. nov. déc.",
            (Self::EsEs, false) => {
                "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre"
            }
            (Self::EsEs, true) => "ene feb mar abr may jun jul ago sept oct nov dic",
            (Self::ItIt, false) => {
                "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre"
            }
            (Self::ItIt, true) => "gen feb mar apr mag giu lug ago set ott nov dic",
            (Self::PtBr, false) => {
                "janeiro fevereiro março abril maio junho julho agosto setembro outubro novembro dezembro"
            }
            (Self::PtBr, true) => "jan. fev. mar. abr. mai. jun. jul. ago. set. out. nov. dez.",
            (_, false) => {
                "January February March April May June July August September October November December"
            }
            (_, true) => "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec",
        };
        let name = names
            .split_ascii_whitespace()
            .nth(usize::from(month - 1))
            .unwrap();
        if length == 5 {
            &name[..name.chars().next().unwrap().len_utf8()]
        } else {
            name
        }
    }

    pub(super) fn day(self, weekday: usize, short: bool) -> &'static str {
        let names = match (self, short) {
            (Self::ZhCn | Self::ZhTw | Self::ZhHk, false) => {
                "星期日 星期一 星期二 星期三 星期四 星期五 星期六"
            }
            (Self::ZhCn, true) => "周日 周一 周二 周三 周四 周五 周六",
            (Self::ZhTw | Self::ZhHk, true) => "週日 週一 週二 週三 週四 週五 週六",
            (Self::JaJp, false) => "日曜日 月曜日 火曜日 水曜日 木曜日 金曜日 土曜日",
            (Self::JaJp, true) => "日 月 火 水 木 金 土",
            (Self::DeDe | Self::DeCh, false) => {
                "Sonntag Montag Dienstag Mittwoch Donnerstag Freitag Samstag"
            }
            (Self::DeDe | Self::DeCh, true) => "So Mo Di Mi Do Fr Sa",
            (Self::FrFr | Self::FrCa, false) => {
                "dimanche lundi mardi mercredi jeudi vendredi samedi"
            }
            (Self::FrFr | Self::FrCa, true) => "dim. lun. mar. mer. jeu. ven. sam.",
            (Self::EsEs, false) => "domingo lunes martes miércoles jueves viernes sábado",
            (Self::EsEs, true) => "dom lun mar mié jue vie sáb",
            (Self::ItIt, false) => "domenica lunedì martedì mercoledì giovedì venerdì sabato",
            (Self::ItIt, true) => "dom lun mar mer gio ven sab",
            (Self::PtBr, false) => {
                "domingo segunda-feira terça-feira quarta-feira quinta-feira sexta-feira sábado"
            }
            (Self::PtBr, true) => "dom. seg. ter. qua. qui. sex. sáb.",
            (_, false) => "Sunday Monday Tuesday Wednesday Thursday Friday Saturday",
            (_, true) => "Sun Mon Tue Wed Thu Fri Sat",
        };
        names.split_ascii_whitespace().nth(weekday).unwrap()
    }
}
