/// Text shown to people is supplied elsewhere. The tool prints these keys in its place.
pub struct Message {
    pub key: &'static str,
    /// Members of the reported error or result that the text may use.
    pub variables: &'static [&'static str],
}

const fn help(key: &'static str) -> Message {
    Message {
        key,
        variables: &[],
    }
}

const fn outcome(key: &'static str, variables: &'static [&'static str]) -> Message {
    Message { key, variables }
}

pub const SUMMARY: &str = "cli.help.summary";
pub const EXIT_CODES: &str = "cli.help.exit_codes";
pub const DIFFERENT: &str = "cli.result.different";
pub const INVALID: &str = "cli.result.invalid";
pub const MISMATCH: &str = "cli.result.mismatch";

pub const MESSAGES: &[Message] = &[
    help(SUMMARY),
    help(EXIT_CODES),
    help("cli.command.inspect"),
    help("cli.command.edit"),
    help("cli.command.convert"),
    help("cli.command.render"),
    help("cli.command.recalc"),
    help("cli.command.compare"),
    help("cli.command.validate"),
    help("cli.command.bench"),
    help("cli.option.input_type"),
    help("cli.option.password_file"),
    help("cli.option.password_stdin"),
    help("cli.option.font_dir"),
    help("cli.option.font"),
    help("cli.option.chart_word"),
    help("cli.option.no_system_fonts"),
    help("cli.option.out"),
    help("cli.option.out_dir"),
    help("cli.option.now"),
    help("cli.option.seed"),
    help("cli.option.threads"),
    help("cli.option.objects"),
    help("cli.option.text"),
    help("cli.option.parts"),
    help("cli.option.manifest"),
    help("cli.option.to"),
    help("cli.option.odf_version"),
    help("cli.option.strict"),
    help("cli.option.confirm_loss"),
    help("cli.option.pages"),
    help("cli.option.allow_omissions"),
    help("cli.option.pictures"),
    help("cli.option.sheet"),
    help("cli.option.formulas"),
    help("cli.option.prefix"),
    help("cli.option.render_as"),
    help("cli.option.quality"),
    help("cli.option.script"),
    help("cli.option.at"),
    help("cli.option.dpi"),
    help("cli.option.background"),
    help("cli.option.recalc_mode"),
    help("cli.option.limit"),
    help("cli.option.repair"),
    help("cli.option.trace"),
    help("cli.option.repeat"),
    help("cli.option.desktop"),
    outcome(DIFFERENT, &["total"]),
    outcome(INVALID, &["complete", "blocks_save"]),
    outcome(MISMATCH, &["mismatched"]),
    outcome(
        "cli.error.invalid_argument",
        &[
            "reason",
            "option",
            "value",
            "file_kind",
            "line",
            "column",
            "action",
            "event",
            "step",
        ],
    ),
    outcome(
        "cli.error.unsupported",
        &["reason", "count", "location", "action"],
    ),
    outcome("cli.error.corrupt", &["reason"]),
    outcome("cli.error.password_required", &[]),
    outcome("cli.error.invalid_password", &[]),
    outcome("cli.error.protection_unavailable", &["reason", "action"]),
    outcome(
        "cli.error.read_only",
        &["reason", "restriction", "location", "action"],
    ),
    outcome(
        "cli.error.stale_revision",
        &["expected", "actual", "action"],
    ),
    outcome(
        "cli.error.conflict",
        &["reason", "file", "expected", "actual", "action"],
    ),
    outcome("cli.error.commit_unknown", &["files"]),
    outcome("cli.error.invalid_handle", &["reason"]),
    outcome(
        "cli.error.version_mismatch",
        &["file_kind", "expected", "actual"],
    ),
    outcome(
        "cli.error.calculation_failed",
        &["reason", "cause", "location", "action"],
    ),
    outcome(
        "cli.error.lossy_save",
        &["reason", "count", "plan", "location"],
    ),
    outcome("cli.error.resource_limit", &["reason"]),
    outcome("cli.error.cancelled", &[]),
    outcome("cli.error.io", &["reason", "file", "option"]),
    outcome("cli.error.internal", &["reason"]),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::COMMANDS;
    use crate::error::Code;
    use std::collections::BTreeSet;

    #[test]
    fn the_table_holds_exactly_the_keys_in_use() {
        let table: BTreeSet<_> = MESSAGES.iter().map(|m| m.key).collect();
        assert_eq!(table.len(), MESSAGES.len());
        let mut used = BTreeSet::from([SUMMARY, EXIT_CODES, DIFFERENT, INVALID, MISMATCH]);
        for command in COMMANDS {
            used.insert(command.key);
            used.extend(command.options().map(|option| option.key));
        }
        used.extend(Code::ALL.iter().map(|code| code.message()));
        assert_eq!(table, used);
    }
}
