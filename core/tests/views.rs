use homework_core::views::{NormalizedView, VIEW_ID, VIEW_VERSION};

#[test]
fn constants_and_empty_or_whitespace_only_views() {
    assert_eq!(VIEW_ID, "nfkc-casefold-whitespace");
    assert_eq!(VIEW_VERSION, "v1");

    for input in ["", " \t\u{00A0}\u{2003}\u{3000}\n"] {
        let view = NormalizedView::new(input);
        assert_eq!(view.text(), "");
        assert_eq!(view.raw_range(0..0), None);
        assert_eq!(view.raw_range(0..1), None);
    }
}

#[test]
fn reordered_combining_marks_preserve_raw_envelope() {
    // x + acute (ccc 230) + ogonek (ccc 202) reorders to ogonek then acute.
    let input = "x\u{0301}\u{0328}";
    let view = NormalizedView::new(input);

    assert_eq!(view.text(), "x\u{0328}\u{0301}");
    assert_eq!(view.raw_range(0..1), Some(0..1));
    assert_eq!(view.raw_range(1..3), Some(3..5));
    assert_eq!(view.raw_range(3..5), Some(1..3));
    assert_eq!(view.raw_range(1..5), Some(1..5));
    assert_eq!(view.raw_range(0..5), Some(0..5));
}

#[test]
fn composition_and_reordering_use_full_raw_envelope() {
    let precomposed = NormalizedView::new("e\u{0301}");
    assert_eq!(precomposed.text(), "é");
    assert_eq!(precomposed.raw_range(0..2), Some(0..3));

    // a + acute + ogonek reorders to a + ogonek + acute, composes a + ogonek
    // to ą (envelope 0..5), and leaves acute mapped back to raw bytes 1..3.
    let reordered = NormalizedView::new("a\u{0301}\u{0328}");
    assert_eq!(reordered.text(), "ą\u{0301}");
    assert_eq!(reordered.raw_range(0..2), Some(0..5));
    assert_eq!(reordered.raw_range(2..4), Some(1..3));
    assert_eq!(reordered.raw_range(0..4), Some(0..5));

    let hangul = NormalizedView::new("\u{1100}\u{1161}");
    assert_eq!(hangul.text(), "가");
    assert_eq!(hangul.raw_range(0..3), Some(0..6));
}

#[test]
fn compatibility_and_casefold_expansions_share_raw_envelope() {
    // U+FB01 LATIN SMALL LIGATURE FI expands under NFKC to "fi".
    let ligature = NormalizedView::new("ﬁle");
    assert_eq!(ligature.text(), "file");
    assert_eq!(ligature.raw_range(0..1), Some(0..3));
    assert_eq!(ligature.raw_range(0..2), Some(0..3));
    assert_eq!(ligature.raw_range(2..3), Some(3..4));
    assert_eq!(ligature.raw_range(3..4), Some(4..5));

    // ß expands under full default case folding to "ss".
    let sharp_s = NormalizedView::new("Straße");
    assert_eq!(sharp_s.text(), "strasse");
    assert_eq!(sharp_s.raw_range(0..7), Some(0..7));
    assert_eq!(sharp_s.raw_range(4..5), Some(4..6));
    assert_eq!(sharp_s.raw_range(5..6), Some(4..6));
    assert_eq!(sharp_s.raw_range(4..6), Some(4..6));
    assert_eq!(sharp_s.raw_range(6..7), Some(6..7));

    // U+0130 expands under full default case folding to "i" + U+0307.
    let dotted_i = NormalizedView::new("\u{0130}");
    assert_eq!(dotted_i.text(), "i\u{0307}");
    assert_eq!(dotted_i.raw_range(0..1), Some(0..2));
    assert_eq!(dotted_i.raw_range(1..3), Some(0..2));
    assert_eq!(dotted_i.raw_range(0..3), Some(0..2));
}

#[test]
fn whitespace_collapse_and_trim_map_raw_runs() {
    let input = " \tAlpha\u{00A0}\u{2003}\n\nBeta \u{3000}";
    let view = NormalizedView::new(input);

    assert_eq!(view.text(), "alpha beta");
    assert_eq!(view.raw_range(0..5), Some(2..7));
    assert_eq!(view.raw_range(5..6), Some(7..14));
    assert_eq!(view.raw_range(6..10), Some(14..18));
    assert_eq!(view.raw_range(0..10), Some(2..18));
}

#[test]
fn contributing_ranges_preserve_disjoint_contributors() {
    let composed = NormalizedView::new("a\u{0301}\u{0328}");
    assert_eq!(composed.text(), "ą\u{0301}");
    // Composed ą derives from raw 'a' (0..1) and ogonek (3..5); the acute
    // bytes (1..3) belong only to the separate normalized acute scalar.
    assert_eq!(composed.contributing_ranges(0..2), Some(vec![0..1, 3..5]));
    assert_eq!(composed.raw_range(0..2), Some(0..5));
    assert_eq!(composed.contributing_ranges(2..4), Some(vec![1..3]));
    assert_eq!(composed.contributing_ranges(0..4), Some(vec![0..5]));
    assert_eq!(composed.raw_range(0..4), Some(0..5));

    let reordered = NormalizedView::new("x\u{0301}\u{0328}");
    assert_eq!(reordered.text(), "x\u{0328}\u{0301}");
    assert_eq!(reordered.contributing_ranges(0..1), Some(vec![0..1]));
    assert_eq!(reordered.contributing_ranges(1..3), Some(vec![3..5]));
    assert_eq!(reordered.contributing_ranges(3..5), Some(vec![1..3]));
    assert_eq!(reordered.contributing_ranges(1..5), Some(vec![1..5]));
    assert_eq!(reordered.contributing_ranges(0..5), Some(vec![0..5]));
    assert_eq!(reordered.raw_range(1..5), Some(1..5));
}

#[test]
fn contributing_ranges_coalesce_shared_and_contiguous_contributors() {
    let ligature = NormalizedView::new("ﬁle");
    assert_eq!(ligature.text(), "file");
    assert_eq!(ligature.contributing_ranges(0..1), Some(vec![0..3]));
    assert_eq!(ligature.contributing_ranges(0..2), Some(vec![0..3]));
    assert_eq!(ligature.contributing_ranges(2..3), Some(vec![3..4]));
    assert_eq!(ligature.contributing_ranges(0..4), Some(vec![0..5]));

    let sharp_s = NormalizedView::new("Straße");
    assert_eq!(sharp_s.text(), "strasse");
    assert_eq!(sharp_s.contributing_ranges(4..5), Some(vec![4..6]));
    assert_eq!(sharp_s.contributing_ranges(5..6), Some(vec![4..6]));
    assert_eq!(sharp_s.contributing_ranges(4..6), Some(vec![4..6]));

    let input = " \tAlpha\u{00A0}\u{2003}\n\nBeta \u{3000}";
    let whitespace = NormalizedView::new(input);
    assert_eq!(whitespace.text(), "alpha beta");
    assert_eq!(whitespace.contributing_ranges(0..5), Some(vec![2..7]));
    assert_eq!(whitespace.contributing_ranges(5..6), Some(vec![7..14]));
    assert_eq!(whitespace.contributing_ranges(6..10), Some(vec![14..18]));

    let composed = NormalizedView::new("e\u{0301}");
    assert_eq!(composed.contributing_ranges(0..2), Some(vec![0..3]));
    assert_eq!(composed.contributing_ranges(0..0), None);
    assert_eq!(composed.contributing_ranges(1..1), None);
    assert_eq!(composed.contributing_ranges(1..2), None);
    assert_eq!(composed.contributing_ranges(0..3), None);
    assert_eq!(composed.contributing_ranges(2..1), None);
}

#[test]
fn raw_range_rejects_empty_invalid_and_unaligned_spans() {
    let view = NormalizedView::new("e\u{0301}");
    assert_eq!(view.text(), "é");
    assert_eq!(view.raw_range(0..2), Some(0..3));
    assert_eq!(view.raw_range(0..0), None);
    assert_eq!(view.raw_range(1..1), None);
    assert_eq!(view.raw_range(1..2), None);
    assert_eq!(view.raw_range(0..3), None);
    assert_eq!(view.raw_range(2..1), None);
    assert_eq!(view.raw_range(2..2), None);
}

#[test]
fn multilingual_full_casefold_and_compatibility_forms() {
    let cases = [
        ("Привет, МИР!", "привет, мир!"),
        ("Γειά σου Κόσμε", "γειά σου κόσμε"),
        ("ΟΔΟΣ", "οδοσ"),
        ("Straße", "strasse"),
        ("ＡＢＣ", "abc"),
        ("İstanbul", "i\u{0307}stanbul"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            NormalizedView::new(input).text(),
            expected,
            "input {input:?}"
        );
    }

    let fullwidth = NormalizedView::new("ＡＢＣ");
    assert_eq!(fullwidth.raw_range(0..3), Some(0..9));
}

#[test]
fn debug_redacts_raw_and_normalized_content() {
    let view = NormalizedView::new("TopSecret Passage");
    let debug = format!("{view:?}");

    assert!(debug.contains("NormalizedView"));
    assert!(debug.contains("text_bytes"));
    assert!(debug.contains("scalar_count"));
    assert!(!debug.contains("TopSecret"));
    assert!(!debug.contains("topsecret"));
    assert!(!debug.contains("Passage"));
    assert!(!debug.contains("passage"));
}
