use std::collections::BTreeMap;
use std::{fs, path::PathBuf};

#[path = "src/jieba_rs/hmm_build.rs"]
mod model;
use model::{HMM_HAN_MAX, HMM_HAN_MIN};

pub(crate) fn validated_aliases(
    originals: &BTreeMap<char, [String; 4]>,
    data: &str,
) -> BTreeMap<char, char> {
    let mut aliases = BTreeMap::new();
    let scalar = |s: &str| {
        let mut chars = s.chars();
        chars.next().filter(|&c| {
            chars.next().is_none() && (HMM_HAN_MIN..=HMM_HAN_MAX).contains(&(c as u32))
        })
    };
    assert!(data.ends_with('\n'), "hmm_aliases.data must end with LF");
    for (i, line) in data.split_terminator('\n').enumerate() {
        let (child, parent) = line
            .split_once('\t')
            .and_then(|(c, p)| scalar(c).zip(scalar(p)))
            .unwrap_or_else(|| panic!("invalid hmm_aliases.data entry on line {}", i + 1));
        assert!(
            !originals.contains_key(&child),
            "existing HMM child {child}"
        );
        assert!(
            originals.contains_key(&parent),
            "missing original HMM parent {parent}"
        );
        if let Some((&last, _)) = aliases.last_key_value() {
            assert!(child > last, "duplicate or unsorted HMM child {child}");
        }
        aliases.insert(child, parent);
    }
    aliases
}

fn generate_hmm_data() {
    let hmm_data = include_str!("src/jieba_rs/hmm.model");
    let mut output = String::new();
    let mut lines = hmm_data.lines().skip_while(|x| x.starts_with('#'));

    // Initial probabilities
    let init_probs = lines
        .next()
        .expect("Failed to read initial probabilities from hmm.model");

    output.push_str("#[allow(clippy::style)]\n");
    output.push_str("pub static INITIAL_PROBS: [f64; 4] = [");
    output.push_str(&init_probs.replace(' ', ", "));
    output.push_str("];\n\n");

    // Transition probabilities
    output.push_str("#[allow(clippy::style)]\n");
    output.push_str("pub static TRANS_PROBS: [[f64; 4]; 4] = [");
    for line in lines
        .by_ref()
        .skip_while(|x| x.starts_with('#'))
        .take_while(|x| !x.starts_with('#'))
    {
        output.push('[');
        output.push_str(&line.replace(' ', ", "));
        output.push_str("],\n");
    }
    output.push_str("];\n\n");

    // Emission probabilities
    let emit_probs = model::emissions(hmm_data);

    // The segmenter only runs the HMM over `[HMM_HAN_MIN-HMM_HAN_MAX]`
    // blocks (the range is emitted for it to use), so the emission table is
    // a direct index over that range: `EMIT_INDEX` maps `ch - EMIT_MIN_CHAR`
    // to a row of `EMIT_PROBS`, or `EMIT_NONE`. Keys outside the range can
    // never be looked up and are dropped.
    let in_range: Vec<(u32, &[String; 4])> = emit_probs
        .iter()
        .map(|(ch, probs)| (*ch as u32, probs))
        .filter(|(ch, _)| (HMM_HAN_MIN..=HMM_HAN_MAX).contains(ch))
        .collect();
    let inherited = validated_aliases(&emit_probs, include_str!("src/jieba_rs/hmm_aliases.data"));
    let characters = in_range
        .iter()
        .map(|(ch, _)| *ch)
        .chain(inherited.keys().map(|&c| c as u32));
    let min_char = characters.clone().min().unwrap_or(HMM_HAN_MIN);
    let max_char = characters.max().unwrap_or(HMM_HAN_MIN);
    let index_len = (max_char - min_char + 1) as usize;
    assert!(
        in_range.len() < u16::MAX as usize,
        "too many HMM emission entries for a u16 index"
    );

    let mut index = vec![u16::MAX; index_len];
    for (row, (ch, _)) in in_range.iter().enumerate() {
        index[(ch - min_char) as usize] = row as u16;
    }

    // Original rows are fixed before aliases are installed.
    for (child, parent) in inherited {
        let row = index[(parent as u32 - min_char) as usize];
        assert_ne!(row, u16::MAX);
        index[(child as u32 - min_char) as usize] = row;
    }

    output.push_str(&format!(
        "pub const HMM_HAN_MIN: char = '\\u{{{HMM_HAN_MIN:X}}}';\n"
    ));
    output.push_str(&format!(
        "pub const HMM_HAN_MAX: char = '\\u{{{HMM_HAN_MAX:X}}}';\n"
    ));
    output.push_str(&format!("pub const EMIT_MIN_CHAR: u32 = {min_char:#x};\n"));
    output.push_str("pub const EMIT_NONE: u16 = u16::MAX;\n\n");

    output.push_str("#[allow(clippy::style)]\n");
    output.push_str(&format!("pub static EMIT_INDEX: [u16; {index_len}] = ["));
    for (i, row) in index.iter().enumerate() {
        if i % 32 == 0 {
            output.push('\n');
        }
        output.push_str(&row.to_string());
        output.push(',');
    }
    output.push_str("\n];\n\n");

    output.push_str("#[allow(clippy::style)]\n");
    output.push_str(&format!(
        "pub static EMIT_PROBS: [[f64; 4]; {}] = [\n",
        in_range.len()
    ));
    for (_, probs) in &in_range {
        output.push_str(&format!(
            "[{}, {}, {}, {}],\n",
            probs[0], probs[1], probs[2], probs[3]
        ));
    }
    output.push_str("];\n\n");

    let path = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR missing"));
    fs::write(path.join("hmm_data.rs"), output).expect("write HMM data");
}

fn main() {
    println!("cargo:rerun-if-changed=src/jieba_rs/hmm.model");
    println!("cargo:rerun-if-changed=src/jieba_rs/hmm_aliases.data");
    generate_hmm_data();
}
