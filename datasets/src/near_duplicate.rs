//! Content-only near-duplicate detection for split hygiene.
//!
//! Version: `homework-datasets/near-duplicate/v1`.

use std::collections::{BTreeMap, BTreeSet};

use crate::sha256::sha256_hex;
use crate::unicode_tables::{CASEFOLD, CCC, COMPOSE, NFKD};
use crate::{DatasetError, IngestedDataset, LeakageUnit, LeakageUnitKind};

const SHINGLE_WIDTH: usize = 5;

fn nfkd_decompose(input: &str, output: &mut Vec<char>) {
    for character in input.chars() {
        let code = character as u32;
        if (0xAC00..=0xD7A3).contains(&code) {
            let syllable = code - 0xAC00;
            let leading = 0x1100 + syllable / 588;
            let vowel = 0x1161 + (syllable % 588) / 28;
            let trailing = 0x11A7 + syllable % 28;
            output.push(char::from_u32(leading).expect("valid Hangul leading"));
            output.push(char::from_u32(vowel).expect("valid Hangul vowel"));
            if trailing != 0x11A7 {
                output.push(char::from_u32(trailing).expect("valid Hangul trailing"));
            }
        } else if let Ok(index) = NFKD.binary_search_by_key(&code, |(key, _)| *key) {
            for scalar in NFKD[index].1 {
                output.push(char::from_u32(*scalar).expect("valid NFKD scalar"));
            }
        } else {
            output.push(character);
        }
    }
}

fn combining_class(character: char) -> u8 {
    match CCC.binary_search_by_key(&(character as u32), |(key, _)| *key) {
        Ok(index) => CCC[index].1,
        Err(_) => 0,
    }
}

fn canonical_order(characters: &mut [char]) {
    for index in 1..characters.len() {
        let class = combining_class(characters[index]);
        if class == 0 {
            continue;
        }
        let mut position = index;
        while position > 0 {
            let previous = combining_class(characters[position - 1]);
            if previous == 0 || previous <= class {
                break;
            }
            characters.swap(position - 1, position);
            position -= 1;
        }
    }
}

fn compose_pair(left: char, right: char) -> Option<char> {
    let left_code = left as u32;
    let right_code = right as u32;
    if (0x1100..=0x1112).contains(&left_code) && (0x1161..=0x1175).contains(&right_code) {
        let syllable = 0xAC00 + (left_code - 0x1100) * 588 + (right_code - 0x1161) * 28;
        return char::from_u32(syllable);
    }
    if (0xAC00..=0xD7A3).contains(&left_code)
        && (left_code - 0xAC00).is_multiple_of(28)
        && (0x11A8..=0x11C2).contains(&right_code)
    {
        return char::from_u32(left_code + (right_code - 0x11A7));
    }
    let index = COMPOSE
        .binary_search_by_key(&(left_code, right_code), |(first, second, _)| {
            (*first, *second)
        })
        .ok()?;
    char::from_u32(COMPOSE[index].2)
}

fn compose(characters: &mut Vec<char>) {
    if characters.is_empty() {
        return;
    }
    let mut output = Vec::with_capacity(characters.len());
    let mut starter_index = 0usize;
    let mut last_class = 0u8;
    for &character in characters.iter() {
        let class = combining_class(character);
        if !output.is_empty()
            && (last_class == 0 || last_class < class)
            && let Some(composed) = compose_pair(output[starter_index], character)
        {
            output[starter_index] = composed;
            continue;
        }
        if class == 0 {
            starter_index = output.len();
            last_class = 0;
        } else {
            last_class = class;
        }
        output.push(character);
    }
    *characters = output;
}

fn nfkc(input: &str) -> String {
    let mut characters = Vec::new();
    nfkd_decompose(input, &mut characters);
    canonical_order(&mut characters);
    compose(&mut characters);
    characters.into_iter().collect()
}

fn casefold(input: &str) -> String {
    let mut output = String::new();
    for character in input.chars() {
        let code = character as u32;
        if let Ok(index) = CASEFOLD.binary_search_by_key(&code, |(key, _)| *key) {
            for scalar in CASEFOLD[index].1 {
                output.push(char::from_u32(*scalar).expect("valid casefold scalar"));
            }
        } else {
            output.push(character);
        }
    }
    output
}

fn stripped_normal_form(input: &str) -> String {
    casefold(&nfkc(input))
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

/// Normalize, full-casefold, and strip Unicode whitespace to the scalar
/// sequence used by near-duplicate comparison.
pub fn normalized_stripped_sequence(input: &str) -> String {
    stripped_normal_form(input)
}

fn shingles(sequence: &str) -> BTreeSet<[u32; SHINGLE_WIDTH]> {
    let characters: Vec<u32> = sequence.chars().map(|character| character as u32).collect();
    let mut set = BTreeSet::new();
    for window in characters.windows(SHINGLE_WIDTH) {
        let mut key = [0u32; SHINGLE_WIDTH];
        key.copy_from_slice(window);
        set.insert(key);
    }
    set
}

type NormalizedVariant = (String, BTreeSet<[u32; SHINGLE_WIDTH]>);

fn pairs_are_near(left: &[NormalizedVariant], right: &[NormalizedVariant]) -> bool {
    for (left_sequence, left_grams) in left {
        for (right_sequence, right_grams) in right {
            if left_grams.is_empty() && right_grams.is_empty() {
                if left_sequence == right_sequence {
                    return true;
                }
                continue;
            }
            let intersection = left_grams.intersection(right_grams).count() as u64;
            let union = (left_grams.len() + right_grams.len()) as u64 - intersection;
            if intersection * 10 >= union * 9 {
                return true;
            }
        }
    }
    false
}

/// One near-duplicate edge between distinct examples.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NearDuplicateEdge {
    pub left_example_id: String,
    pub right_example_id: String,
}

/// Deterministic near-duplicate edges and cluster leakage units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NearDuplicateResult {
    pub edges: Vec<NearDuplicateEdge>,
    pub units: Vec<LeakageUnit>,
    pub memberships: BTreeMap<String, String>,
}

impl NearDuplicateResult {
    /// Attach each detected cluster as a `NearDuplicateCluster` leakage unit on
    /// its member examples before split assignment.
    pub fn attach_to_dataset(&self, dataset: &mut IngestedDataset) {
        for example in &mut dataset.examples {
            if let Some(unit_id) = self.memberships.get(&example.example_id) {
                let unit = LeakageUnit {
                    kind: LeakageUnitKind::NearDuplicateCluster,
                    id: unit_id.clone(),
                };
                if !example.leakage_units.contains(&unit) {
                    example.leakage_units.push(unit);
                }
            }
        }
    }
}

/// Detect content-only near-duplicate edges and clusters over raw UTF-8 files.
pub fn detect_near_duplicates(
    documents: &BTreeMap<String, Vec<Vec<u8>>>,
) -> Result<NearDuplicateResult, DatasetError> {
    let mut normalized: BTreeMap<&str, Vec<NormalizedVariant>> = BTreeMap::new();
    for (example_id, files) in documents {
        if files.is_empty() {
            return Err(DatasetError::InvalidInput("missing_example_files"));
        }
        let mut variants = Vec::new();
        for bytes in files {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| DatasetError::InvalidInput("invalid_utf8"))?;
            let stripped = stripped_normal_form(text);
            variants.push((stripped.clone(), shingles(&stripped)));
        }
        normalized.insert(example_id, variants);
    }
    let ids: Vec<&str> = normalized.keys().copied().collect();
    let mut adjacency: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut edges = Vec::new();
    for (left_index, &left_id) in ids.iter().enumerate() {
        for &right_id in &ids[left_index + 1..] {
            if pairs_are_near(&normalized[left_id], &normalized[right_id]) {
                edges.push(NearDuplicateEdge {
                    left_example_id: left_id.to_owned(),
                    right_example_id: right_id.to_owned(),
                });
                adjacency.entry(left_id).or_default().insert(right_id);
                adjacency.entry(right_id).or_default().insert(left_id);
            }
        }
    }
    let mut visited = BTreeSet::new();
    let mut units = Vec::new();
    let mut memberships = BTreeMap::new();
    for &id in &ids {
        if visited.contains(id) || !adjacency.contains_key(id) {
            continue;
        }
        let mut stack = vec![id];
        let mut members = BTreeSet::new();
        while let Some(current) = stack.pop() {
            if !members.insert(current) {
                continue;
            }
            if let Some(neighbors) = adjacency.get(current) {
                stack.extend(neighbors.iter().copied());
            }
        }
        visited.extend(members.iter().copied());
        let mut bytes = b"homework-datasets/near-duplicate-cluster-id/v1\n".to_vec();
        for member in &members {
            bytes.extend_from_slice(member.len().to_string().as_bytes());
            bytes.push(b':');
            bytes.extend_from_slice(member.as_bytes());
            bytes.push(b'\n');
        }
        units.push(LeakageUnit {
            kind: LeakageUnitKind::NearDuplicateCluster,
            id: {
                let unit_id = format!("near-duplicate-cluster-{}", sha256_hex(&bytes));
                for member in &members {
                    memberships.insert((*member).to_owned(), unit_id.clone());
                }
                unit_id
            },
        });
    }
    units.sort();
    Ok(NearDuplicateResult {
        edges,
        units,
        memberships,
    })
}
