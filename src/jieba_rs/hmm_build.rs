// Shared by the crate build script and the maintainer's dictionary generator.
use std::collections::BTreeMap;

pub const HMM_HAN_MIN: u32 = 0x4E00;
pub const HMM_HAN_MAX: u32 = 0x9FD5;

pub fn emissions(model: &str) -> BTreeMap<char, [String; 4]> {
    let lines = model
        .lines()
        .skip_while(|line| !line.starts_with("#prob_emit"))
        .filter(|line| !line.starts_with('#'));
    let mut emit_probs: BTreeMap<char, [String; 4]> = BTreeMap::new();
    for (i, line) in lines.enumerate() {
        for word_prob in line.split(',') {
            let mut parts = word_prob.split(':');
            let word = parts.next().unwrap();
            let prob = parts.next().unwrap();
            // All emit keys are single characters
            let ch = word.chars().next().unwrap();
            let probs = emit_probs
                .entry(ch)
                .or_insert_with(|| std::array::from_fn(|_| "MIN_FLOAT".to_string()));
            probs[i] = prob.to_string();
        }
    }

    assert!(!emit_probs.is_empty(), "missing HMM emissions");
    emit_probs
}
