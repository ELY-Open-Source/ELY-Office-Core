//! ECMA-376-1 §17.15.3, ECMA-376-4 §9.2.10, MS-DOCX §2.3.5.
use eoc_model::WordSettings;
use roxmltree::Node;

use crate::word::{sections::on, whitespace};
use crate::{Error, Result};

/// Options that change lines or pages and that the layout does not carry out.
fn unsupported(name: &str) -> bool {
    matches!(
        name,
        "alignTablesRowByRow"
            | "allowSpaceOfSameStyleInTable"
            | "applyBreakingRules"
            | "autofitToFirstFixedWidthCell"
            | "autoSpaceLikeWord95"
            | "balanceSingleByteDoubleByteWidth"
            | "cachedColBalance"
            | "displayHangulFixedWidth"
            | "doNotAutofitConstrainedTables"
            | "doNotBreakConstrainedForcedTable"
            | "doNotBreakWrappedTables"
            | "doNotSnapToGridInCell"
            | "doNotSuppressIndentation"
            | "doNotUseEastAsianBreakRules"
            | "doNotVertAlignCellWithSp"
            | "doNotVertAlignInTxbx"
            | "footnoteLayoutLikeWW8"
            | "forgetLastTabAlignment"
            | "growAutofit"
            | "layoutRawTableWidth"
            | "layoutTableRowsApart"
            | "lineWrapLikeWord6"
            | "mwSmallCaps"
            | "noLeading"
            | "noSpaceRaiseLower"
            | "shapeLayoutLikeWW8"
            | "spaceForUL"
            | "spacingInWholePoints"
            | "subFontBySize"
            | "suppressBottomSpacing"
            | "suppressTopSpacingWP"
            | "truncateFontHeightsLikeWP6"
            | "useAltKinsokuLineBreakRules"
            | "useAnsiKerningPairs"
            | "useWord97LineBreakRules"
            | "wpJustification"
            | "wpSpaceWidth"
            | "wrapTrailSpaces"
    )
}

// CT_Compat has independent on/off properties in addition to namespaced compatSetting values.
fn switch(name: &str) -> bool {
    matches!(
        name,
        "adjustLineHeightInTable"
            | "alignTablesRowByRow"
            | "allowSpaceOfSameStyleInTable"
            | "applyBreakingRules"
            | "autofitToFirstFixedWidthCell"
            | "autoSpaceLikeWord95"
            | "balanceSingleByteDoubleByteWidth"
            | "cachedColBalance"
            | "convMailMergeEsc"
            | "displayHangulFixedWidth"
            | "doNotAutofitConstrainedTables"
            | "doNotBreakConstrainedForcedTable"
            | "doNotBreakWrappedTables"
            | "doNotExpandShiftReturn"
            | "doNotLeaveBackslashAlone"
            | "doNotSnapToGridInCell"
            | "doNotSuppressIndentation"
            | "doNotSuppressParagraphBorders"
            | "doNotUseEastAsianBreakRules"
            | "doNotUseHTMLParagraphAutoSpacing"
            | "doNotUseIndentAsNumberingTabStop"
            | "doNotVertAlignCellWithSp"
            | "doNotVertAlignInTxbx"
            | "doNotWrapTextWithPunct"
            | "footnoteLayoutLikeWW8"
            | "forgetLastTabAlignment"
            | "growAutofit"
            | "layoutRawTableWidth"
            | "layoutTableRowsApart"
            | "lineWrapLikeWord6"
            | "mwSmallCaps"
            | "noColumnBalance"
            | "noExtraLineSpacing"
            | "noLeading"
            | "noSpaceRaiseLower"
            | "noTabHangInd"
            | "printBodyTextBeforeHeader"
            | "printColBlack"
            | "selectFldWithFirstOrLastChar"
            | "shapeLayoutLikeWW8"
            | "showBreaksInFrames"
            | "spaceForUL"
            | "spacingInWholePoints"
            | "splitPgBreakAndParaMark"
            | "subFontBySize"
            | "suppressBottomSpacing"
            | "suppressSpacingAtTopOfPage"
            | "suppressSpBfAfterPgBrk"
            | "suppressTopSpacing"
            | "suppressTopSpacingWP"
            | "swapBordersFacingPages"
            | "truncateFontHeightsLikeWP6"
            | "underlineTabInNumList"
            | "ulTrailSpace"
            | "useAltKinsokuLineBreakRules"
            | "useAnsiKerningPairs"
            | "useFELayout"
            | "useNormalStyleForList"
            | "usePrinterMetrics"
            | "useSingleBorderforContiguousCells"
            | "useWord2002TableStyleRules"
            | "useWord97LineBreakRules"
            | "wpJustification"
            | "wpSpaceWidth"
            | "wrapTrailSpaces"
    )
}

pub(super) fn read(settings: &mut WordSettings, node: Node<'_, '_>, w: &str) -> Result<bool> {
    if node.tag_name().namespace() != Some(w) {
        return Ok(false);
    }
    let name = node.tag_name().name();
    let attributes: &[&str] = if name == "compatSetting" {
        if node.attribute((w, "uri")) != Some("http://schemas.microsoft.com/office/word") {
            return Ok(false);
        }
        match node.attribute((w, "name")) {
            Some("compatibilityMode") => {
                let mode = node
                    .attribute((w, "val"))
                    .ok_or(Error::InvalidPackage)?
                    .trim_ascii()
                    .parse::<u32>()
                    .map_err(|_| Error::InvalidPackage)?;
                if settings.compatibility_mode.replace(mode).is_some() {
                    return Err(Error::InvalidPackage);
                }
                if !matches!(mode, 11 | 12 | 14 | 15) {
                    return Ok(false);
                }
            }
            Some(
                key @ ("enableOpenTypeFeatures"
                | "allowHyphenationAtTrackBottom"
                | "useWord2013TrackBottomHyphenation"),
            ) => {
                let raw = node.attribute((w, "val")).ok_or(Error::InvalidPackage)?;
                let value = on(Some(raw), false)?;
                if settings
                    .compatibility
                    .insert(key.to_owned(), value)
                    .is_some()
                {
                    return Err(Error::InvalidPackage);
                }
            }
            // Word 16.0.20625 lays out mode 15 in the same way if these are missing. Only the other value changes it.
            Some(
                key @ ("overrideTableStyleFontSizeAndJustification"
                | "doNotFlipMirrorIndents"
                | "differentiateMultirowTableHeaders"),
            ) => {
                let value = on(node.attribute((w, "val")), false)?;
                settings.compatibility.insert(key.to_owned(), value);
                if !value || settings.mode() != 15 {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
        &["uri", "name", "val"]
    } else if switch(name) {
        let value = on(node.attribute((w, "val")), true)?;
        if settings
            .compatibility
            .insert(name.to_owned(), value)
            .is_some()
        {
            return Err(Error::InvalidPackage);
        }
        if value && unsupported(name) {
            return Ok(false);
        }
        &["val"]
    } else {
        return Ok(false);
    };
    Ok(node
        .attributes()
        .all(|a| a.namespace() == Some(w) && attributes.contains(&a.name()))
        && node.children().all(|n| whitespace(n) || n.is_comment()))
}
