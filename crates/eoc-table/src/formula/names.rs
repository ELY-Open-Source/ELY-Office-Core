//! Names that Excel stores with a prefix or that OpenFormula spells differently, as Excel writes both.

/// Excel name, OpenFormula name, and whether XLSX stores it as a future function.
const NAMES: &[(&str, &str, bool)] = &[
    ("ACOT", "ACOT", true),
    ("ACOTH", "ACOTH", true),
    ("ARABIC", "ARABIC", true),
    ("BASE", "BASE", true),
    ("BETA.DIST", "BETADIST", true),
    ("BETA.INV", "BETAINV", true),
    ("BETADIST", "COM.MICROSOFT.BETADIST", false),
    ("BINOM.DIST", "BINOMDIST", true),
    ("BINOM.DIST.RANGE", "BINOM.DIST.RANGE", true),
    ("BINOM.INV", "CRITBINOM", true),
    ("CEILING", "COM.MICROSOFT.CEILING", false),
    ("CEILING.MATH", "CEILING", true),
    ("CEILING.PRECISE", "COM.MICROSOFT.CEILING.PRECISE", true),
    ("CHIDIST", "LEGACY.CHIDIST", false),
    ("CHIINV", "LEGACY.CHIINV", false),
    ("CHISQ.DIST", "CHISQDIST", true),
    ("CHISQ.DIST.RT", "LEGACY.CHIDIST", true),
    ("CHISQ.INV", "CHISQINV", true),
    ("CHISQ.INV.RT", "LEGACY.CHIINV", true),
    ("CHISQ.TEST", "LEGACY.CHITEST", true),
    ("CHITEST", "LEGACY.CHITEST", false),
    ("COMBINA", "COMBINA", true),
    ("CONFIDENCE.NORM", "CONFIDENCE", true),
    ("CONFIDENCE.T", "COM.MICROSOFT.CONFIDENCE.T", true),
    ("COT", "COT", true),
    ("COTH", "COTH", true),
    ("COVARIANCE.P", "COVAR", true),
    ("COVARIANCE.S", "COM.MICROSOFT.COVARIANCE.S", true),
    ("CSC", "CSC", true),
    ("CSCH", "CSCH", true),
    ("DECIMAL", "DECIMAL", true),
    ("EXPON.DIST", "EXPONDIST", true),
    ("F.DIST", "FDIST", true),
    ("F.DIST.RT", "LEGACY.FDIST", true),
    ("F.INV", "FINV", true),
    ("F.INV.RT", "LEGACY.FINV", true),
    ("F.TEST", "COM.MICROSOFT.F.TEST", true),
    ("FDIST", "LEGACY.FDIST", false),
    ("FINV", "LEGACY.FINV", false),
    ("FLOOR", "COM.MICROSOFT.FLOOR", false),
    ("FLOOR.MATH", "FLOOR", true),
    ("FLOOR.PRECISE", "COM.MICROSOFT.FLOOR.PRECISE", true),
    ("FORECAST.ETS", "FORECAST.ETS", true),
    ("FORECAST.ETS.CONFINT", "FORECAST.ETS.CONFINT", true),
    ("FORECAST.ETS.SEASONALITY", "FORECAST.ETS.SEASONALITY", true),
    ("FORECAST.ETS.STAT", "FORECAST.ETS.STAT", true),
    ("FORECAST.LINEAR", "FORECAST.LINEAR", true),
    ("GAMMA", "GAMMA", true),
    ("GAMMA.DIST", "GAMMADIST", true),
    ("GAMMA.INV", "GAMMAINV", true),
    ("GAMMALN.PRECISE", "GAMMALN", true),
    ("GAUSS", "GAUSS", true),
    ("HYPGEOM.DIST", "HYPGEOMDIST", true),
    ("HYPGEOMDIST", "COM.MICROSOFT.HYPGEOMDIST", false),
    ("ISO.CEILING", "COM.MICROSOFT.ISO.CEILING", false),
    ("LOGNORM.DIST", "LOGNORMDIST", true),
    ("LOGNORM.INV", "LOGINV", true),
    ("LOGNORMDIST", "COM.MICROSOFT.LOGNORMDIST", false),
    ("MODE.MULT", "COM.MICROSOFT.MODE.MULT", true),
    ("MODE.SNGL", "MODE", true),
    ("NEGBINOM.DIST", "COM.MICROSOFT.NEGBINOM.DIST", true),
    ("NORM.DIST", "NORMDIST", true),
    ("NORM.INV", "NORMINV", true),
    ("NORM.S.DIST", "COM.MICROSOFT.NORM.S.DIST", true),
    ("NORM.S.INV", "LEGACY.NORMSINV", true),
    ("NORMSDIST", "LEGACY.NORMSDIST", false),
    ("NORMSINV", "LEGACY.NORMSINV", false),
    ("PERCENTILE.EXC", "COM.MICROSOFT.PERCENTILE.EXC", true),
    ("PERCENTILE.INC", "PERCENTILE", true),
    ("PERCENTOF", "COM.MICROSOFT.PERCENTOF", true),
    ("PERCENTRANK.EXC", "COM.MICROSOFT.PERCENTRANK.EXC", true),
    ("PERCENTRANK.INC", "PERCENTRANK", true),
    ("PERMUTATIONA", "PERMUTATIONA", true),
    ("PHI", "PHI", true),
    ("POISSON.DIST", "POISSON", true),
    ("QUARTILE.EXC", "COM.MICROSOFT.QUARTILE.EXC", true),
    ("QUARTILE.INC", "QUARTILE", true),
    ("RANDARRAY", "COM.MICROSOFT.RANDARRAY", true),
    ("RANK.AVG", "COM.MICROSOFT.RANK.AVG", true),
    ("RANK.EQ", "RANK", true),
    ("SEC", "SEC", true),
    ("SECH", "SECH", true),
    ("SKEW.P", "SKEWP", true),
    ("STDEV.P", "STDEVP", true),
    ("T.DIST", "COM.MICROSOFT.T.DIST", true),
    ("T.DIST.2T", "COM.MICROSOFT.T.DIST.2T", true),
    ("T.DIST.RT", "COM.MICROSOFT.T.DIST.RT", true),
    ("T.INV", "COM.MICROSOFT.T.INV", true),
    ("T.INV.2T", "TINV", true),
    ("T.TEST", "COM.MICROSOFT.T.TEST", true),
    ("TDIST", "LEGACY.TDIST", false),
    ("VAR.P", "VARP", true),
    ("VAR.S", "VAR", true),
    ("WEIBULL.DIST", "WEIBULL", true),
    ("Z.TEST", "ZTEST", true),
];

fn row(name: &str) -> Option<&'static (&'static str, &'static str, bool)> {
    let index = NAMES.binary_search_by(|row| row.0.cmp(name)).ok()?;
    Some(&NAMES[index])
}

pub(super) fn future(name: &str) -> bool {
    row(name).is_some_and(|row| row.2)
}

pub(super) fn to_open(name: &str) -> Option<&'static str> {
    row(name).map(|row| row.1)
}

/// The Excel function behind an OpenFormula name that Excel would read differently or not at all.
pub(crate) fn from_open(open: &str) -> Option<&'static str> {
    let own = open
        .strip_prefix("COM.MICROSOFT.")
        .or_else(|| open.strip_prefix("LEGACY."));
    let found = match own {
        Some(own) => row(own).filter(|row| row.1 == open),
        None if SHARED.contains(&open) => None,
        None => NAMES.iter().find(|row| row.1 == open && row.0 != open),
    };
    found.map(|row| row.0)
}

/// Older names that mean the same in both applications.
const SHARED: &[&str] = &[
    "BETAINV",
    "BINOMDIST",
    "CONFIDENCE",
    "COVAR",
    "CRITBINOM",
    "EXPONDIST",
    "GAMMADIST",
    "GAMMAINV",
    "GAMMALN",
    "LOGINV",
    "MODE",
    "NORMDIST",
    "NORMINV",
    "PERCENTILE",
    "PERCENTRANK",
    "POISSON",
    "QUARTILE",
    "RANK",
    "STDEVP",
    "TINV",
    "VAR",
    "VARP",
    "WEIBULL",
    "ZTEST",
];
