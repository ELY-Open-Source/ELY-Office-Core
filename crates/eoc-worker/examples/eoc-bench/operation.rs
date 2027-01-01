use eoc::DocumentApp;

/// Fixed names used by the manifest and the round records.
pub trait Keyed: Copy + 'static {
    const ALL: &'static [Self];
    fn key(self) -> &'static str;
}

pub fn parse<T: Keyed>(key: &str) -> Option<T> {
    T::ALL.iter().copied().find(|v| v.key() == key)
}

macro_rules! keyed {
    ($(#[$meta:meta])* $name:ident { $($(#[$note:meta])* $item:ident = $key:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum $name { $($(#[$note])* $item),+ }

        impl $crate::operation::Keyed for $name {
            const ALL: &'static [Self] = &[$(Self::$item),+];

            fn key(self) -> &'static str {
                match self { $(Self::$item => $key),+ }
            }
        }
    };
}
pub(crate) use keyed;

keyed!(
    /// The seventeen endpoint rows of the PRD.
    Endpoint {
        Open = "open",
        WholeDocument = "whole_document",
        Edit = "edit",
        LocalReflow = "local_reflow",
        FullReflow = "full_reflow",
        Fields = "fields",
        Calculate = "calculate",
        Organize = "organize",
        StartShow = "start_show",
        Turn = "turn",
        TransitionTurn = "transition_turn",
        Animate = "animate",
        Media = "media",
        Save = "save",
        Output = "output",
        Reopen = "reopen",
        CloseOrBatch = "close_or_batch",
    }
);

keyed!(Category {
    Open = "open",
    Edit = "edit",
    Paginate = "paginate",
    Calculate = "calculate",
    Organize = "organize",
    Show = "show",
    Save = "save",
    Output = "output",
    MultiDocument = "multi_document",
});

keyed!(Operation {
    New = "new",
    Open = "open",
    FullyAvailable = "fully_available",
    Type = "type",
    Select = "select",
    Paste = "paste",
    Drag = "drag",
    Undo = "undo",
    Redo = "redo",
    LocalReflow = "local_reflow",
    EditReflow = "edit_reflow",
    CommandReflow = "command_reflow",
    /// Every match in the whole document, then stable pages.
    ReplaceAll = "replace_all",
    PageNumbers = "page_numbers",
    RebuildContents = "rebuild_contents",
    UpdateField = "update_field",
    CalculateEdit = "calculate_edit",
    CalculatePending = "calculate_pending",
    CalculateFull = "calculate_full",
    CalculateRebuild = "calculate_rebuild",
    CalculateUnchanged = "calculate_unchanged",
    CancelCalculation = "cancel_calculation",
    Sort = "sort",
    Filter = "filter",
    ArrayFormula = "array_formula",
    PivotRefresh = "pivot_refresh",
    SplitText = "split_text",
    /// The byte search of SplitText alone, only for comparing two implementations of it.
    ScanText = "scan_text",
    StartShow = "start_show",
    TurnPage = "turn_page",
    JumpPage = "jump_page",
    TransitionTurn = "transition_turn",
    Animate = "animate",
    PlayMedia = "play_media",
    SeekMedia = "seek_media",
    Save = "save",
    SaveAs = "save_as",
    ExportPdf = "export_pdf",
    ExportImage = "export_image",
    PrintLayout = "print_layout",
    Reopen = "reopen",
    Close = "close",
    BatchSave = "batch_save",
});

keyed!(
    /// The five recorded start states, then the prepared state that every other operation starts from.
    State {
        AfterInstall = "after_install",
        AfterRestart = "after_restart",
        ProcessCold = "process_cold",
        Prelaunched = "prelaunched",
        Hot = "hot",
        Prepared = "prepared",
    }
);

keyed!(
    /// First rounds build their caches inside the measurement. Repeated rounds built them before it.
    Pass {
        First = "first",
        Repeated = "repeated",
        AfterKeyChange = "after_key_change",
    }
);

keyed!(
    /// What the caller can read at the endpoint. Different kinds are never compared.
    Artifact {
        Pixels = "pixels",
        Instructions = "instructions",
        Values = "values",
        File = "file",
        Released = "released",
    }
);

impl Operation {
    pub fn endpoint(self) -> Endpoint {
        use Operation::*;
        match self {
            New | Open => Endpoint::Open,
            FullyAvailable => Endpoint::WholeDocument,
            Type | Select | Paste | Drag | Undo | Redo => Endpoint::Edit,
            LocalReflow => Endpoint::LocalReflow,
            EditReflow | CommandReflow | ReplaceAll => Endpoint::FullReflow,
            PageNumbers | RebuildContents | UpdateField => Endpoint::Fields,
            CalculateEdit | CalculatePending | CalculateFull | CalculateRebuild
            | CalculateUnchanged | CancelCalculation => Endpoint::Calculate,
            Sort | Filter | ArrayFormula | PivotRefresh | SplitText | ScanText => {
                Endpoint::Organize
            }
            StartShow => Endpoint::StartShow,
            TurnPage | JumpPage => Endpoint::Turn,
            TransitionTurn => Endpoint::TransitionTurn,
            Animate => Endpoint::Animate,
            PlayMedia | SeekMedia => Endpoint::Media,
            Save | SaveAs => Endpoint::Save,
            ExportPdf | ExportImage | PrintLayout => Endpoint::Output,
            Reopen => Endpoint::Reopen,
            Close | BatchSave => Endpoint::CloseOrBatch,
        }
    }

    pub fn category(self) -> Category {
        match self.endpoint() {
            Endpoint::Open | Endpoint::WholeDocument => Category::Open,
            Endpoint::Edit => Category::Edit,
            Endpoint::LocalReflow | Endpoint::FullReflow | Endpoint::Fields => Category::Paginate,
            Endpoint::Calculate => Category::Calculate,
            Endpoint::Organize => Category::Organize,
            Endpoint::StartShow
            | Endpoint::Turn
            | Endpoint::TransitionTurn
            | Endpoint::Animate
            | Endpoint::Media => Category::Show,
            Endpoint::Save | Endpoint::Reopen => Category::Save,
            Endpoint::Output => Category::Output,
            Endpoint::CloseOrBatch => Category::MultiDocument,
        }
    }

    pub fn runs_in(self, app: DocumentApp) -> bool {
        use Operation::*;
        match self {
            New | Open | FullyAvailable | Type | Drag | Undo | Redo | Save | SaveAs | ExportPdf
            | ExportImage | Reopen | Close | BatchSave => true,
            Select | Paste | PrintLayout => app != DocumentApp::Show,
            LocalReflow | EditReflow | CommandReflow | ReplaceAll | PageNumbers
            | RebuildContents | UpdateField => app == DocumentApp::Doc,
            CalculateEdit | CalculatePending | CalculateFull | CalculateRebuild
            | CalculateUnchanged | CancelCalculation | Sort | Filter | ArrayFormula
            | PivotRefresh | SplitText | ScanText => app == DocumentApp::Table,
            StartShow | TurnPage | JumpPage | TransitionTurn | Animate | PlayMedia | SeekMedia => {
                app == DocumentApp::Show
            }
        }
    }

    pub fn opens(self) -> bool {
        matches!(self, Self::New | Self::Open | Self::FullyAvailable)
    }

    /// Start states qualify only operations that begin by creating or opening a document.
    pub fn accepts(self, state: State) -> bool {
        self.opens() != (state == State::Prepared)
    }

    /// An idempotent recalculation or a cancellation says nothing about the cost of a real one.
    pub fn ranked(self) -> bool {
        !matches!(self, Self::CalculateUnchanged | Self::CancelCalculation)
    }

    /// Responses that a display refresh can hide, for which equal frames count as a tie.
    pub fn refresh_limited(self) -> bool {
        self.endpoint() == Endpoint::Edit
            || matches!(self, Self::PlayMedia | Self::TurnPage | Self::JumpPage)
    }

    /// Resource sampling continues for thirty seconds after these operations complete.
    pub fn settles(self) -> bool {
        self.opens()
            || matches!(self, Self::Reopen | Self::Close | Self::BatchSave)
            || self.category() == Category::Show
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_endpoint_and_category_has_an_operation() {
        let endpoints: BTreeSet<_> = Operation::ALL.iter().map(|o| o.endpoint()).collect();
        assert_eq!(endpoints.len(), 17);
        assert_eq!(endpoints.len(), Endpoint::ALL.len());
        let categories: BTreeSet<_> = Operation::ALL.iter().map(|o| o.category()).collect();
        assert_eq!(categories.len(), 9);
        for &operation in Operation::ALL {
            assert_eq!(parse(operation.key()), Some(operation));
        }
        assert_eq!(parse::<Operation>("Open"), None);
    }

    #[test]
    fn start_states_only_apply_to_opening() {
        for &state in State::ALL {
            let opening = state != State::Prepared;
            assert_eq!(Operation::Open.accepts(state), opening);
            assert_eq!(Operation::FullyAvailable.accepts(state), opening);
            assert_eq!(Operation::Save.accepts(state), !opening);
        }
        assert!(!Operation::CalculateUnchanged.ranked());
    }
}
