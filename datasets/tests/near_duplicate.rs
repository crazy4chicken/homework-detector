use std::collections::BTreeMap;

use homework_datasets::{LeakageUnitKind, detect_near_duplicates};

fn documents(items: &[(&str, &str)]) -> BTreeMap<String, Vec<Vec<u8>>> {
    items
        .iter()
        .map(|(id, content)| ((*id).to_owned(), vec![content.as_bytes().to_vec()]))
        .collect()
}

#[test]
fn near_duplicate_normalization_and_cluster_id_are_deterministic() {
    let result = detect_near_duplicates(&documents(&[
        ("b-example", "Straße"),
        ("a-example", "STRASSE"),
        ("c-example", "unrelated content"),
    ]))
    .expect("valid UTF-8 documents should be detected");
    assert_eq!(result.edges.len(), 1);
    assert_eq!(result.edges[0].left_example_id, "a-example");
    assert_eq!(result.edges[0].right_example_id, "b-example");
    assert_eq!(result.units.len(), 1);
    assert_eq!(result.units[0].kind, LeakageUnitKind::NearDuplicateCluster);
    assert_eq!(
        result.units[0].id,
        "near-duplicate-cluster-3da4c9953d8d09c81b41b136e00192cad22164170bb4c48aaa8401eed4bf5316"
    );
    assert_eq!(
        result.memberships.get("a-example"),
        Some(&result.units[0].id)
    );
    assert_eq!(
        result.memberships.get("b-example"),
        Some(&result.units[0].id)
    );
    assert!(!result.memberships.contains_key("c-example"));
}

#[test]
fn near_duplicate_uses_nfkc_casefold_and_whitespace_stripping() {
    let cases = [
        ("Ｈｅｌｌｏ　Ｗｏｒｌｄ", "helloworld"),
        ("Cafe\u{0301} au lait", "CAFÉ AU LAIT"),
        ("alpha \n beta\tgamma", "alphabeta gamma"),
        (
            "\u{D55C}\u{AE00}",
            "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}",
        ),
        ("\u{FB03}le", "ffile"),
    ];
    for (left, right) in cases {
        let result = detect_near_duplicates(&documents(&[("left", left), ("right", right)]))
            .expect("valid text should normalize");
        assert_eq!(
            result.edges.len(),
            1,
            "expected near-duplicate edge for {left:?}"
        );
    }
    let short_equal = detect_near_duplicates(&documents(&[("x", "abc"), ("y", "abc")]))
        .expect("short equal sequences");
    assert_eq!(short_equal.edges.len(), 1);
    let short_unequal = detect_near_duplicates(&documents(&[("x", "abc"), ("y", "abd")]))
        .expect("short unequal sequences");
    assert!(short_unequal.edges.is_empty());
}

#[test]
fn near_duplicate_applies_exact_ninety_percent_threshold_and_cross_file_maximum() {
    // A has 10 distinct 5-grams; B shares exactly 9, so 10*9 >= 9*10.
    let at_threshold = detect_near_duplicates(&documents(&[
        ("a", "abcdefghijklmn"),
        ("b", "bcdefghijklmn"),
    ]))
    .unwrap();
    assert_eq!(at_threshold.edges.len(), 1);
    // C shares only 8 of A's 10 grams, so it must not be an edge with A.
    let below = detect_near_duplicates(&documents(&[
        ("a", "abcdefghijklmn"),
        ("c", "cdefghijklmn"),
    ]))
    .unwrap();
    assert!(below.edges.is_empty());

    let mut multi = documents(&[("left", "alpha beta gamma delta epsilon")]);
    multi.insert(
        "right".to_owned(),
        vec![
            b"completely unrelated".to_vec(),
            b"alpha beta gamma delta epsilon".to_vec(),
        ],
    );
    let result = detect_near_duplicates(&multi).unwrap();
    assert_eq!(result.edges.len(), 1);
}
