/// A field that a formula makes from the sums of others. Values refer to it after the fields of the source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotFormula {
    pub name: String,
    /// Without a leading equals sign. Names with other characters than letters stand in quotes.
    pub formula: String,
}
