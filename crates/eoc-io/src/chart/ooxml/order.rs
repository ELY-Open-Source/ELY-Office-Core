//! The order of children in the schemas, ECMA-376 Part 1, dml-chart.xsd and dml-main.xsd.

const FILLS: [&str; 6] = [
    "noFill",
    "solidFill",
    "gradFill",
    "blipFill",
    "pattFill",
    "grpFill",
];

const SETTINGS: &str = "idx delete layout tx numFmt spPr txPr dLblPos showLegendKey showVal \
    showCatName showSerName showPercent showBubbleSize separator showLeaderLines leaderLines extLst";

fn sequence(parent: &str) -> Option<&'static str> {
    Some(match parent {
        "chartSpace" => {
            "date1904 lang roundedCorners style clrMapOvr pivotSource protection chart spPr txPr \
             externalData printSettings userShapes extLst"
        }
        "chart" => {
            "title autoTitleDeleted pivotFmts view3D floor sideWall backWall plotArea legend \
             plotVisOnly dispBlanksAs showDLblsOverMax extLst"
        }
        "title" => "tx layout overlay spPr txPr extLst",
        "legend" => "legendPos legendEntry layout overlay spPr txPr extLst",
        "legendEntry" => "idx delete txPr extLst",
        "barChart" => "barDir grouping varyColors ser dLbls gapWidth overlap serLines axId extLst",
        "bar3DChart" => "barDir grouping varyColors ser dLbls gapWidth gapDepth shape axId extLst",
        "view3D" => "rotX hPercent rotY depthPercent rAngAx perspective extLst",
        "lineChart" => {
            "grouping varyColors ser dLbls dropLines hiLowLines upDownBars marker smooth axId extLst"
        }
        "areaChart" => "grouping varyColors ser dLbls dropLines axId extLst",
        "scatterChart" => "scatterStyle varyColors ser dLbls axId extLst",
        "pie3DChart" => "varyColors ser dLbls extLst",
        "pieChart" | "doughnutChart" => "varyColors ser dLbls firstSliceAng holeSize extLst",
        "ser" => {
            "idx order tx spPr invertIfNegative pictureOptions marker explosion dPt dLbls \
             trendline errBars cat xVal val yVal smooth shape extLst"
        }
        "marker" => "symbol size spPr extLst",
        "dPt" => "idx invertIfNegative marker bubble3D explosion spPr pictureOptions extLst",
        "dLbls" => {
            "dLbl delete numFmt spPr txPr dLblPos showLegendKey showVal showCatName showSerName \
             showPercent showBubbleSize separator showLeaderLines leaderLines extLst"
        }
        "dLbl" => SETTINGS,
        "trendline" => {
            "name spPr trendlineType order period forward backward intercept dispRSqr dispEq \
             trendlineLbl extLst"
        }
        "dTable" => "showHorzBorder showVertBorder showOutline showKeys spPr txPr extLst",
        "errBars" => "errDir errBarType errValType noEndCap plus minus val spPr extLst",
        "catAx" | "valAx" | "dateAx" | "serAx" => {
            "axId scaling delete axPos majorGridlines minorGridlines title numFmt majorTickMark \
             minorTickMark tickLblPos spPr txPr crossAx crosses crossesAt crossBetween auto \
             lblAlgn lblOffset tickLblSkip tickMarkSkip noMultiLvlLbl baseTimeUnit majorUnit \
             majorTimeUnit minorUnit minorTimeUnit dispUnits extLst"
        }
        "scaling" => "logBase orientation max min extLst",
        "majorGridlines" | "minorGridlines" => "spPr",
        "dispUnits" => "custUnit builtInUnit dispUnitsLbl extLst",
        "tx" => "strRef rich v",
        "txPr" | "rich" => "bodyPr lstStyle p",
        "p" => "pPr r br fld endParaRPr",
        "pPr" => {
            "lnSpc spcBef spcAft buClrTx buClr buSzTx buSzPct buSzPts buFontTx buFont buNone \
             buAutoNum buChar buBlip tabLst defRPr extLst"
        }
        "spPr" => "xfrm custGeom prstGeom fill ln effectLst effectDag scene3d sp3d extLst",
        "ln" => "fill prstDash custDash round bevel miter headEnd tailEnd extLst",
        "defRPr" | "rPr" => {
            "ln fill effectLst effectDag highlight uLnTx uLn uFillTx uFill latin ea cs sym \
             hlinkClick hlinkMouseOver rtl extLst"
        }
        "numRef" | "strRef" => "f numCache strCache extLst",
        "multiLvlStrRef" => "f multiLvlStrCache extLst",
        "numCache" | "strCache" | "numLit" => "formatCode ptCount pt extLst",
        "multiLvlStrCache" => "ptCount lvl extLst",
        "lvl" => "pt",
        "cat" | "val" | "xVal" | "yVal" | "plus" | "minus" => {
            "multiLvlStrRef strLit strRef numRef numLit"
        }
        "r" | "fld" => "rPr pPr t",
        "gradFill" => "gsLst lin path tileRect",
        _ => return None,
    })
}

pub(super) fn rank(parent: &str, child: &str) -> Option<usize> {
    if parent == "plotArea" {
        return match child {
            "layout" => Some(0),
            "dTable" => Some(3),
            "spPr" => Some(4),
            "extLst" => Some(5),
            name if name.ends_with("Chart") => Some(1),
            name if name.ends_with("Ax") => Some(2),
            _ => None,
        };
    }
    let child = if FILLS.contains(&child) {
        "fill"
    } else {
        child
    };
    sequence(parent)?
        .split_ascii_whitespace()
        .position(|name| name == child)
}

/// Whether the schemas have this child. Parents without a list here allow every name.
pub(super) fn known(parent: &str, child: &str) -> bool {
    rank(parent, child).is_some() || parent != "plotArea" && sequence(parent).is_none()
}

/// Whether the schema allows only one of two different children.
pub(super) fn exclusive(parent: &str, one: &str, other: &str) -> bool {
    let choice = |names: &[&str]| names.contains(&one) && names.contains(&other);
    one != other
        && match parent {
            "tx" => true,
            "dLbl" | "dLbls" => {
                let free = |name| matches!(name, "idx" | "dLbl" | "extLst");
                (one == "delete" || other == "delete") && !free(one) && !free(other)
            }
            "legendEntry" => choice(&["delete", "txPr"]),
            "dispUnits" => choice(&["custUnit", "builtInUnit"]),
            "ln" => choice(&["prstDash", "custDash"]) || choice(&FILLS),
            "catAx" | "valAx" | "dateAx" | "serAx" => choice(&["crosses", "crossesAt"]),
            _ => choice(&FILLS),
        }
}

/// Elements that are replaced as a whole.
pub(super) fn atomic(name: &str) -> bool {
    FILLS.contains(&name)
}
