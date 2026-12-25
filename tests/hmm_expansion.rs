#[allow(dead_code)]
#[path = "../build.rs"]
mod generator;

use generator::inherited_parents;
use opencc_jieba_rs::OpenCC;
use std::collections::BTreeMap;

const MIN_FLOAT: f64 = -3.14e100;
include!(concat!(env!("OUT_DIR"), "/hmm_data.rs"));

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

#[test]
fn original_and_shared_rows_match_model_bits() {
    let mut model = BTreeMap::new();
    let lines = include_str!("../src/jieba_rs/hmm.model")
        .lines()
        .filter(|l| !l.starts_with('#'));
    for (state, line) in lines.skip(5).enumerate() {
        for pair in line.split(',') {
            let (key, prob) = pair.split_once(':').unwrap();
            model
                .entry(key.chars().next().unwrap())
                .or_insert_with(|| std::array::from_fn(|_| String::from("MIN_FLOAT")))[state] =
                prob.to_owned();
        }
    }
    let dictionary = include_str!("../dicts/STCharacters.txt");
    let aliases = inherited_parents(&model, dictionary);
    let reversed = dictionary.lines().rev().collect::<Vec<_>>().join("\n");
    assert_eq!(aliases, inherited_parents(&model, &reversed));
    let row = |c: char| EMIT_INDEX[(c as u32 - EMIT_MIN_CHAR) as usize];
    for c in ['逕', '瀋'] {
        assert_eq!(row(c), EMIT_NONE);
    }
    let mut count = 0;
    for (&c, probs) in &model {
        if !(HMM_HAN_MIN..=HMM_HAN_MAX).contains(&c) {
            continue;
        }
        assert_eq!(row(c) as usize, count);
        let bits = probs.clone().map(|v| {
            if v == "MIN_FLOAT" {
                MIN_FLOAT.to_bits()
            } else {
                v.parse::<f64>().unwrap().to_bits()
            }
        });
        assert_eq!(EMIT_PROBS[count].map(f64::to_bits), bits, "{c}");
        count += 1;
    }
    assert_eq!(count, EMIT_PROBS.len());
    for (&child, &parent) in &aliases {
        assert!(!model.contains_key(&child));
        assert_eq!(row(child), row(parent), "{child}");
    }
    assert_eq!(aliases.len(), 142);
    assert_eq!(
        EMIT_INDEX.iter().filter(|&&i| i != EMIT_NONE).count(),
        count + aliases.len()
    );
    assert_eq!(
        std::mem::size_of_val(&EMIT_INDEX) + std::mem::size_of_val(&EMIT_PROBS),
        509_990
    );
}

#[test]
fn inherited_phrase_boundaries_and_conversions() {
    let cc = OpenCC::new();
    for key in ["凶燄", "製坏", "繫結"] {
        assert_eq!(cc.jieba_cut(key, true), [key]);
        assert_eq!(cc.jieba_cut(key, false).len(), 2);
    }
    assert_eq!(cc.s2t("凶燄", false), "凶燄");
    assert_eq!(cc.t2s("製坏", false), "制坯");
}
