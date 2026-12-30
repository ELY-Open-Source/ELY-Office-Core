pub fn valid_sheet_name(sheet: &str) -> bool {
    !sheet.trim().is_empty()
        && sheet.encode_utf16().take(32).count() <= 31
        && !sheet.eq_ignore_ascii_case("History")
        && !sheet.starts_with('\'')
        && !sheet.ends_with('\'')
        && !sheet.contains([':', '\\', '/', '?', '*', '[', ']'])
        && !sheet.chars().any(char::is_control)
        && !sheet.contains(['\u{fffe}', '\u{ffff}'])
}
