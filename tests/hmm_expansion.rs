#[allow(dead_code)]
#[path = "../build.rs"]
mod generator;

use generator::validated_aliases;
use opencc_jieba_rs::OpenCC;
use std::collections::BTreeMap;

const MIN_FLOAT: f64 = -3.14e100;
include!(concat!(env!("OUT_DIR"), "/hmm_data.rs"));

#[test]
fn invalid_aliases_are_rejected() {
    let model = ['甲', '∶', '𠀀'].map(|key| (key, std::array::from_fn(|_| String::new())));
    let model = BTreeMap::from(model);
    for invalid in [
        "",
        "乙甲\n",
        "乙\t甲",
        "乙\t甲\r\n",
        "\u{feff}乙\t甲\n",
        "乙\t甲\t甲\n",
        "乙丙\t甲\n",
        "乙\t甲甲\n",
        "乙\t甲\n乙\t甲\n",
        "甲\t甲\n",
        "〇\t甲\n",
        "乙\t𠀀\n",
        "乙\t丙\n",
        "乙\t甲\n丙\t乙\n",
        "乙\t甲\n丙\t甲\n",
    ] {
        assert!(
            std::panic::catch_unwind(|| validated_aliases(&model, invalid)).is_err(),
            "{invalid:?}"
        );
    }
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
    let aliases = validated_aliases(&model, include_str!("../src/jieba_rs/hmm_aliases.data"));
    let row = |c: char| EMIT_INDEX[(c as u32 - EMIT_MIN_CHAR) as usize];
    assert_eq!(row('瀋'), EMIT_NONE);
    assert_eq!(aliases[&'逕'], '径');
    assert_ne!(row('径'), EMIT_NONE);
    assert_eq!(row('逕'), row('径'));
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
    assert_eq!(aliases.len(), 143);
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
