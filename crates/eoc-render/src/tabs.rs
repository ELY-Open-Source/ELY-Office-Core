use eoc_model::{EMU_PER_TWIP, ParagraphFlow, TabAlignment, TabLeader};
use eoc_text::TabStop;
use std::collections::BTreeMap;

fn alignment(value: TabAlignment) -> Option<eoc_text::TabAlignment> {
    use eoc_text::TabAlignment as Tab;
    Some(match value {
        TabAlignment::Start => Tab::Start,
        TabAlignment::Center => Tab::Center,
        TabAlignment::End => Tab::End,
        TabAlignment::Decimal => Tab::Decimal('.'),
        TabAlignment::Clear | TabAlignment::Bar => return None,
    })
}

fn leader(value: TabLeader) -> eoc_text::TabLeader {
    use eoc_text::TabLeader as Leader;
    match value {
        TabLeader::None => Leader::None,
        TabLeader::Dots => Leader::Dots,
        TabLeader::Dashes => Leader::Dashes,
        TabLeader::Line => Leader::Line,
        TabLeader::Heavy => Leader::Heavy,
        TabLeader::MiddleDot => Leader::MiddleDot,
    }
}

pub fn paragraph_tabs(flow: &ParagraphFlow, number_tab: Option<i32>) -> Vec<TabStop> {
    let emu = |value: i32| i64::from(value) * EMU_PER_TWIP;
    let mut stops = BTreeMap::new();
    if let Some(position) = number_tab {
        stops.insert(
            position,
            TabStop {
                position: emu(position),
                alignment: eoc_text::TabAlignment::Start,
                leader: eoc_text::TabLeader::None,
            },
        );
    }
    for tab in &flow.tabs {
        if let Some(value) = alignment(tab.alignment) {
            stops.insert(
                tab.position,
                TabStop {
                    position: emu(tab.position),
                    alignment: value,
                    leader: leader(tab.leader),
                },
            );
        } else if tab.alignment == TabAlignment::Clear {
            stops.remove(&tab.position);
        }
    }
    stops.into_values().collect()
}
