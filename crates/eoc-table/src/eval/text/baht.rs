//! BAHTTEXT: an amount of baht and satang in Thai words.
use super::{Scalar, error};
use crate::format::round_number;

const DIGITS: [&str; 10] = [
    "ศูนย์",
    "หนึ่ง",
    "สอง",
    "สาม",
    "สี่",
    "ห้า",
    "หก",
    "เจ็ด",
    "แปด",
    "เก้า",
];
const PLACES: [&str; 6] = ["", "สิบ", "ร้อย", "พัน", "หมื่น", "แสน"];
const MILLION: &str = "ล้าน";

/// Up to six digits. A one after higher digits has a word of its own.
fn group(digits: &[u8], higher: bool, out: &mut String) {
    for (at, digit) in digits.iter().enumerate() {
        let place = digits.len() - 1 - at;
        let digit = usize::from(digit - b'0');
        match (digit, place) {
            (0, _) => continue,
            (1, 1) => {}
            (2, 1) => out.push_str("ยี่"),
            (1, 0) if higher || digits[..at].iter().any(|&d| d != b'0') => out.push_str("เอ็ด"),
            _ => out.push_str(DIGITS[digit]),
        }
        out.push_str(PLACES[place]);
    }
}

fn whole(digits: &str, out: &mut String) {
    let digits = digits.as_bytes();
    let first = match digits.len() % 6 {
        0 => 6,
        n => n,
    }
    .min(digits.len());
    let mut from = 0;
    let mut to = first;
    while from < digits.len() {
        group(&digits[from..to], from > 0, out);
        from = to;
        to += 6;
        if from < digits.len() {
            out.push_str(MILLION);
        }
    }
}

pub(super) fn spelled(value: f64) -> Scalar<String> {
    let value = round_number(value, 2).map_err(|_| error("#NUM!"))?;
    let digits = format!("{:.2}", value.abs());
    let (baht, satang) = digits.split_once('.').unwrap_or((&digits, "00"));
    let mut out = String::new();
    if value < 0.0 {
        out.push_str("ลบ");
    }
    if baht != "0" {
        whole(baht, &mut out);
        out.push_str("บาท");
    } else if satang == "00" {
        out.push_str(DIGITS[0]);
        out.push_str("บาท");
    }
    if satang == "00" {
        out.push_str("ถ้วน");
    } else {
        group(satang.as_bytes(), false, &mut out);
        out.push_str("สตางค์");
    }
    Ok(out)
}
