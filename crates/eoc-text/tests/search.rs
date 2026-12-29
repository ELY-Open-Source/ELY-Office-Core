use eoc_text::Boundary;
use eoc_text::Position::{Grapheme, Utf8, Utf16};
use eoc_text::search::{Direction, Search, SearchError, SearchHit, SearchOptions};

type Result<T = ()> = std::result::Result<T, SearchError>;

fn regex(pattern: &str) -> Result<Search> {
    Search::new(
        pattern,
        SearchOptions {
            regex: true,
            ..SearchOptions::default()
        },
    )
}

fn spans(hits: &[SearchHit]) -> Vec<(usize, usize)> {
    hits.iter()
        .map(|hit| (hit.start.grapheme, hit.end.grapheme))
        .collect()
}

fn originals<'a>(text: &'a str, hits: &[SearchHit]) -> Vec<&'a str> {
    hits.iter()
        .map(|hit| &text[hit.start.utf8..hit.end.utf8])
        .collect()
}

#[test]
fn literal_search_escapes_metacharacters_and_preserves_replacement_dollars() -> Result {
    let text = "中.+[à]$ .+[À]$ .+[a]$";
    let search = Search::new(".+[À]$", SearchOptions::default())?;
    let hits = search.scan(text, None, Some("$1$$"), || false)?;
    assert_eq!(originals(text, &hits), [".+[à]$", ".+[À]$"]);
    assert!(
        hits.iter()
            .all(|hit| hit.replacement.as_deref() == Some("$1$$"))
    );
    let exact = Search::new(
        ".+[À]$",
        SearchOptions {
            case_sensitive: true,
            ..SearchOptions::default()
        },
    )?;
    let hits = exact.scan(text, None, None, || false)?;
    assert_eq!(originals(text, &hits), [".+[À]$"]);
    assert_eq!(hits[0].replacement, None);
    Ok(())
}

#[test]
fn unicode_case_folding_uses_the_original_byte_lengths() -> Result {
    let text = "KkKΣςσ";
    let hits = regex("k|σ")?.scan(text, None, Some("<$0>"), || false)?;
    assert_eq!(originals(text, &hits), ["K", "k", "K", "Σ", "ς", "σ"]);
    assert_eq!(hits[0].end.utf8, 3);
    assert_eq!(hits[1].end.utf8, 4);
    assert_eq!(hits[4].replacement.as_deref(), Some("<ς>"));
    Ok(())
}

#[test]
fn range_anchors_and_groups_keep_absolute_mixed_encoding_positions() -> Result {
    let text = "👩🏽\u{200d}💻e\u{301}中😀";
    let search = regex(r"^(?P<accent>e\p{M})(中)$")?;
    assert!(search.scan(text, None, None, || false)?.is_empty());
    let hits = search.scan(
        text,
        Some(Utf16(7)..Grapheme(3)),
        Some("${2}/${accent}/$0/$$"),
        || false,
    )?;
    assert_eq!(
        hits,
        [SearchHit {
            start: Boundary {
                utf8: 15,
                utf16: 7,
                grapheme: 1,
            },
            end: Boundary {
                utf8: 21,
                utf16: 10,
                grapheme: 3,
            },
            replacement: Some("中/e\u{301}/e\u{301}中/$".to_owned()),
        }]
    );
    assert_eq!(
        search.scan(text, Some(Utf8(15)..Utf16(10)), Some(""), || false)?[0]
            .replacement
            .as_deref(),
        Some("")
    );
    Ok(())
}

#[test]
fn whole_words_use_unicode_boundaries_even_at_clipped_scope_edges() -> Result {
    let options = SearchOptions {
        regex: true,
        whole_word: true,
        ..SearchOptions::default()
    };
    let text = "can can't cannot CAN 12.5 12 形式式 foo_bar foo سلام سلامنا";
    let hits = Search::new("can|12|形式|foo|سلام", options)?.scan(text, None, None, || false)?;
    assert_eq!(
        originals(text, &hits),
        ["can", "CAN", "12", "形式", "foo", "سلام"]
    );
    let text = "Xcat catY";
    let search = Search::new("cat", options)?;
    let hits = search.scan(text, Some(Utf8(1)..Utf8(8)), None, || false)?;
    assert!(hits.is_empty());
    let hits = Search::new("cat cat|cat", options)?.scan("scat cat", None, None, || false)?;
    assert_eq!(spans(&hits), [(5, 8)]);
    assert!(
        Search::new("", options)?
            .scan("中文", None, None, || false)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn rejected_cluster_fragments_do_not_hide_later_valid_matches() -> Result {
    let text = "e\u{301}a👩🏽\u{200d}💻b\r\nc🇨🇳d";
    let search = regex("\u{301}a|a|💻b|b|\nc|c|🇳d|d")?;
    let hits = search.scan(text, None, None, || false)?;
    assert_eq!(originals(text, &hits), ["a", "b", "c", "d"]);
    let hits = regex("e|👩|\r|🇨")?.scan(text, None, Some(""), || false)?;
    assert!(hits.is_empty());
    let text = "e\u{301}ab\u{301}b";
    let hits = regex("e\u{301}ab|a|b")?.scan(text, None, None, || false)?;
    assert_eq!(spans(&hits), [(1, 2), (3, 4)]);
    Ok(())
}

#[test]
fn backward_is_the_reverse_of_non_overlapping_forward_results() -> Result {
    let text = "ababa aba";
    let forward = Search::new("aba", SearchOptions::default())?;
    let backward = Search::new(
        "aba",
        SearchOptions {
            direction: Direction::Backward,
            ..SearchOptions::default()
        },
    )?;
    assert_eq!(
        spans(&forward.scan(text, None, None, || false)?),
        [(0, 3), (6, 9)]
    );
    assert_eq!(
        spans(&backward.scan(text, None, None, || false)?),
        [(6, 9), (0, 3)]
    );
    let hits = backward.scan(text, Some(Grapheme(2)..Utf8(9)), Some("x"), || false)?;
    assert_eq!(spans(&hits), [(6, 9), (2, 5)]);
    Ok(())
}

#[test]
fn empty_matches_visit_each_grapheme_boundary_once_including_the_end() -> Result {
    let text = "e\u{301}👩🏽\u{200d}💻\r\n中";
    let search = regex("")?;
    let hits = search.scan(text, None, Some("+"), || false)?;
    assert_eq!(spans(&hits), [(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)]);
    assert_eq!(
        hits.iter().map(|hit| hit.start.utf8).collect::<Vec<_>>(),
        [0, 3, 18, 20, 23]
    );
    assert!(hits.iter().all(|hit| hit.start == hit.end));
    assert_eq!(spans(&search.scan("", None, None, || false)?), [(0, 0)]);
    let hits = regex("^|$")?.scan(text, Some(Utf8(3)..Utf16(9)), None, || false)?;
    assert_eq!(spans(&hits), [(1, 1), (2, 2)]);
    let hits = regex("^$")?.scan(text, Some(Grapheme(2)..Utf8(18)), None, || false)?;
    assert_eq!(spans(&hits), [(2, 2)]);
    Ok(())
}

#[test]
fn mixed_matches_follow_regex_iteration_without_duplicate_end_insertions() -> Result {
    let hits = regex("a*")?.scan("aβaγ", None, Some("$0!"), || false)?;
    assert_eq!(spans(&hits), [(0, 1), (2, 3), (4, 4)]);
    assert_eq!(hits[0].replacement.as_deref(), Some("a!"));
    assert_eq!(hits[2].replacement.as_deref(), Some("!"));
    let hits = regex("^|中|$")?.scan("甲中乙", None, None, || false)?;
    assert_eq!(spans(&hits), [(0, 0), (1, 2), (3, 3)]);
    Ok(())
}

#[test]
fn invalid_patterns_and_ranges_are_distinct_from_no_matches() -> Result {
    assert!(matches!(regex("["), Err(SearchError::InvalidPattern)));
    assert!(matches!(
        Search::new("", SearchOptions::default()),
        Err(SearchError::InvalidPattern)
    ));
    let text = "e\u{301}😀x";
    let search = regex("absent")?;
    assert!(search.scan(text, None, None, || false)?.is_empty());
    for range in [
        Utf8(1)..Utf8(8),
        Utf8(2)..Utf8(8),
        Utf8(3)..Utf8(4),
        Utf16(0)..Utf16(3),
        Grapheme(2)..Utf16(2),
        Grapheme(0)..Grapheme(4),
        Utf8(usize::MAX)..Utf8(usize::MAX),
    ] {
        assert_eq!(
            search.scan(text, Some(range), None, || false),
            Err(SearchError::InvalidRange)
        );
    }
    Ok(())
}

#[test]
fn cancellation_discards_partial_hits_and_does_not_poison_the_search() -> Result {
    let text = "a".repeat(8192);
    let search = regex("a")?;
    assert_eq!(
        search.scan(&text, None, None, || true),
        Err(SearchError::Cancelled)
    );
    let mut calls = 0;
    let result = search.scan(&text, None, Some("x"), || {
        calls += 1;
        calls > 16
    });
    assert_eq!(result, Err(SearchError::Cancelled));
    assert_eq!(search.scan(&text, None, None, || false)?.len(), text.len());
    let mut calls = 0;
    let result = search.scan(&text, Some(Grapheme(6000)..Grapheme(8000)), None, || {
        calls += 1;
        calls > 3
    });
    assert_eq!(result, Err(SearchError::Cancelled));
    Ok(())
}
