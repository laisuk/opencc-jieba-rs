use std::collections::BTreeMap;
use std::fmt::Write;

#[path = "../../../src/jieba_rs/hmm_build.rs"]
mod model;
use model::{HMM_HAN_MAX, HMM_HAN_MIN};

// Read only original vectors. A conflict stays unresolved even if a later
// mapping repeats one of its parents.
pub(crate) fn inherited_parents(
    originals: &BTreeMap<char, [String; 4]>,
    dictionary: &str,
) -> BTreeMap<char, char> {
    let in_range = |c: char| (HMM_HAN_MIN..=HMM_HAN_MAX).contains(&(c as u32));
    let mut parents = BTreeMap::new();
    for line in dictionary.lines() {
        let mut fields = line.split_whitespace();
        let Some(key) = fields.next() else { continue };
        let mut chars = key.chars();
        let parent = chars.next().unwrap();
        if chars.next().is_some() || !in_range(parent) || !originals.contains_key(&parent) {
            continue;
        }
        for word in fields {
            let mut chars = word.chars();
            let child = chars.next().unwrap();
            if chars.next().is_some()
                || child == parent
                || !in_range(child)
                || originals.contains_key(&child)
            {
                continue;
            }
            parents
                .entry(child)
                .and_modify(|previous: &mut Option<char>| {
                    if let Some(other) = *previous {
                        if originals[&other] != originals[&parent] {
                            *previous = None;
                        } else {
                            *previous = Some(other.min(parent));
                        }
                    }
                })
                .or_insert(Some(parent));
        }
    }
    parents
        .into_iter()
        .filter_map(|(c, p)| p.map(|s| (c, s)))
        .collect()
}

// STCharacters format (parent then child). Supported by 12 STPhrases
// entries and 82 occurrences in the 56-books parallel corpus.
const SUPPLEMENTAL: &str = "径 逕";

fn render(model: &str, dictionary: &str) -> String {
    let originals = model::emissions(model);
    let mut aliases = inherited_parents(&originals, dictionary);
    for (child, parent) in inherited_parents(&originals, SUPPLEMENTAL) {
        assert!(aliases.insert(child, parent).is_none(), "duplicate alias {child}");
    }
    let mut data = String::new();
    for (child, parent) in aliases {
        writeln!(data, "{child}\t{parent}").unwrap();
    }
    data
}

pub fn regenerate() -> std::io::Result<()> {
    let model = std::fs::read_to_string("src/jieba_rs/hmm.model")?;
    let dictionary = std::fs::read_to_string("dicts/STCharacters.txt")?;
    let path = "src/jieba_rs/hmm_aliases.data";
    let data = render(&model, &dictionary);
    if std::fs::read_to_string(path).ok().as_ref() != Some(&data) {
        std::fs::write(path, data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_in_aliases_are_current() {
        let model = include_str!("../../../src/jieba_rs/hmm.model");
        let dictionary = include_str!("../../../dicts/STCharacters.txt");
        let expected = include_str!("../../../src/jieba_rs/hmm_aliases.data");
        assert_eq!(render(model, dictionary), expected);
        let reversed = dictionary.lines().rev().collect::<Vec<_>>().join("\n");
        assert_eq!(render(model, &reversed), expected);
    }

    #[test]
    fn inheritance_is_order_independent_and_nonrecursive() {
        let row = |value: &str| [value, "MIN_FLOAT", "MIN_FLOAT", "MIN_FLOAT"].map(String::from);
        let model = BTreeMap::from([
            ('甲', row("-1")),
            ('乙', row("-2")),
            ('丙', row("-1")),
            ('∶', row("-3")),
            ('𠀀', row("-4")),
        ]);
        let lines = [
            "甲 甲 乙 丁 戊 己 庚 辛壬 〇",
            "乙 己",
            "甲 己",
            "丙 己",
            "∶ 子",
            "𠀀 癸",
            "丁 壬",
            "丙 庚",
        ];
        let expected = BTreeMap::from([('丁', '甲'), ('戊', '甲'), ('庚', '丙'.min('甲'))]);
        assert_eq!(inherited_parents(&model, &lines.join("\n")), expected);
        assert_eq!(
            inherited_parents(
                &model,
                &lines.into_iter().rev().collect::<Vec<_>>().join("\n")
            ),
            expected
        );
    }
}
