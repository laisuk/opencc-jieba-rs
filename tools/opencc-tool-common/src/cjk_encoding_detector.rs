/*
 * cjk_encoding_detector.rs
 *
 * Pure Rust CJK/Unicode encoding detector.
 *
 * Unicode/BOM/UTF-16 detection: project code.
 * Big5/GB18030/Shift-JIS statistical fallback: adapted from uchardet 0.0.5 /
 * Mozilla Universal Charset Detector.
 *
 * This module is intentionally dependency-free and platform-independent.
 * It operates only on &[u8], performs no file I/O, and does not depend on
 * Tauri, serde, encoding libraries, or OS APIs.
 *
 * ***** BEGIN LICENSE BLOCK *****
 * Version: MPL 1.1/GPL 2.0/LGPL 2.1
 *
 * The contents of this file derived from Mozilla charset detector code are
 * subject to the Mozilla Public License Version 1.1 (the "License"); you may
 * not use those portions except in compliance with the License. You may obtain
 * a copy of the License at http://www.mozilla.org/MPL/
 *
 * Software distributed under the License is distributed on an "AS IS" basis,
 * WITHOUT WARRANTY OF ANY KIND, either express or implied. See the License
 * for the specific language governing rights and limitations under the License.
 *
 * The Original Code is Mozilla charset detector code.
 *
 * The Initial Developer of the Original Code is
 * Netscape Communications Corporation.
 * Portions created by the Initial Developer are Copyright (C) 1998-2001
 * the Initial Developer. All Rights Reserved.
 *
 * Alternatively, the contents derived from Mozilla code may be used under the
 * terms of either the GNU General Public License Version 2 or later (the
 * "GPL"), or the GNU Lesser General Public License Version 2.1 or later
 * (the "LGPL"), in which case the provisions of the GPL or LGPL are applicable
 * instead of those above.
 *
 * ***** END LICENSE BLOCK *****
 */

const MAX_HEURISTIC_SAMPLE_SIZE: usize = 128 * 1024;
const MAX_LEGACY_SAMPLE_SIZE: usize = 128 * 1024;
const MIN_LEGACY_CONFIDENCE: f32 = 0.20;
const MIN_LEGACY_MARGIN: f32 = 0.05;

const STATE_START: usize = 0;
const STATE_ERROR: usize = 1;
const STATE_ITS_ME: usize = 2;

/// Encodings recognized by the detector.
///
/// GB2312 and GBK are intentionally reported as [`EncodingKind::Gb18030`],
/// because GB18030 is the superset decoder expected by callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EncodingKind {
    Unknown,
    Ascii,
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16LeBom,
    Utf16Be,
    Utf16BeBom,
    Utf32LeBom,
    Utf32BeBom,
    Big5,
    Gb18030,
    ShiftJis,
}

impl EncodingKind {
    /// Stable human-readable encoding name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Ascii => "ASCII",
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16LeBom => "UTF-16 LE BOM",
            Self::Utf16Be => "UTF-16 BE",
            Self::Utf16BeBom => "UTF-16 BE BOM",
            Self::Utf32LeBom => "UTF-32 LE BOM",
            Self::Utf32BeBom => "UTF-32 BE BOM",
            Self::Big5 => "Big5",
            Self::Gb18030 => "GB18030",
            Self::ShiftJis => "Shift-JIS",
        }
    }

    #[allow(dead_code)]
    pub const fn is_unicode(self) -> bool {
        matches!(
            self,
            Self::Ascii
                | Self::Utf8
                | Self::Utf8Bom
                | Self::Utf16Le
                | Self::Utf16LeBom
                | Self::Utf16Be
                | Self::Utf16BeBom
                | Self::Utf32LeBom
                | Self::Utf32BeBom
        )
    }
}

/// Encoding detection result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetectionResult {
    pub encoding: EncodingKind,
    pub bom_size: usize,
    pub confidence: f32,
}

impl DetectionResult {
    pub const fn new(encoding: EncodingKind, bom_size: usize, confidence: f32) -> Self {
        Self {
            encoding,
            bom_size,
            confidence,
        }
    }

    #[allow(dead_code)]
    pub const fn detected(self) -> bool {
        !matches!(self.encoding, EncodingKind::Unknown)
    }

    #[allow(dead_code)]
    pub const fn has_bom(self) -> bool {
        self.bom_size != 0
    }

    #[allow(dead_code)]
    pub const fn is_unicode(self) -> bool {
        self.encoding.is_unicode()
    }

    #[allow(dead_code)]
    pub const fn encoding_name(self) -> &'static str {
        self.encoding.name()
    }
}

impl core::fmt::Display for DetectionResult {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.encoding.name())
    }
}

/// Detect an encoding from a byte slice.
///
/// Detection order:
/// UTF-32/UTF-8/UTF-16 BOM -> BOM-less UTF-16 heuristic -> ASCII/strict UTF-8 ->
/// Big5/GB18030/Shift-JIS statistical fallback -> Unknown.
///
/// This function allocates nothing and performs no I/O.
pub fn detect(data: &[u8]) -> DetectionResult {
    if data.is_empty() {
        return unknown();
    }

    // 1. BOM (UTF-32 must precede UTF-16).
    if data.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
        return DetectionResult::new(EncodingKind::Utf32LeBom, 4, 1.0);
    }
    if data.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        return DetectionResult::new(EncodingKind::Utf32BeBom, 4, 1.0);
    }
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return DetectionResult::new(EncodingKind::Utf8Bom, 3, 1.0);
    }
    if data.starts_with(&[0xFF, 0xFE]) {
        return DetectionResult::new(EncodingKind::Utf16LeBom, 2, 1.0);
    }
    if data.starts_with(&[0xFE, 0xFF]) {
        return DetectionResult::new(EncodingKind::Utf16BeBom, 2, 1.0);
    }

    // 2. BOM-less UTF-16, before ASCII/UTF-8 (NUL is valid UTF-8).
    if looks_like_utf16_le(data) {
        return DetectionResult::new(EncodingKind::Utf16Le, 0, 0.90);
    }
    if looks_like_utf16_be(data) {
        return DetectionResult::new(EncodingKind::Utf16Be, 0, 0.90);
    }

    // 3. Strict UTF-8, with ASCII classified in the same pass.
    if let Some(encoding) = classify_utf8(data) {
        return DetectionResult::new(encoding, 0, 1.0);
    }

    // 5. CJK legacy fallback.
    detect_cjk_legacy(data)
}

/// Detect a subrange without allocating a new buffer.
///
/// Returns `None` when `offset/count` is outside `data`.
#[allow(dead_code)]
pub fn detect_range(data: &[u8], offset: usize, count: usize) -> Option<DetectionResult> {
    let end = offset.checked_add(count)?;
    let slice = data.get(offset..end)?;
    Some(detect(slice))
}

const fn unknown() -> DetectionResult {
    DetectionResult::new(EncodingKind::Unknown, 0, 0.0)
}

fn classify_utf8(data: &[u8]) -> Option<EncodingKind> {
    let mut i = 0usize;
    let mut saw_non_ascii = false;

    while i < data.len() {
        let c0 = data[i];

        if c0 <= 0x7F {
            i += 1;
            continue;
        }

        saw_non_ascii = true;

        if (0xC2..=0xDF).contains(&c0) {
            if i + 1 >= data.len() || data[i + 1] & 0xC0 != 0x80 {
                return None;
            }
            i += 2;
            continue;
        }

        if (0xE0..=0xEF).contains(&c0) {
            if i + 2 >= data.len() {
                return None;
            }

            let c1 = data[i + 1];
            let c2 = data[i + 2];
            if c2 & 0xC0 != 0x80 {
                return None;
            }

            let valid_c1 = match c0 {
                0xE0 => (0xA0..=0xBF).contains(&c1),
                0xED => (0x80..=0x9F).contains(&c1),
                _ => c1 & 0xC0 == 0x80,
            };
            if !valid_c1 {
                return None;
            }

            i += 3;
            continue;
        }

        if (0xF0..=0xF4).contains(&c0) {
            if i + 3 >= data.len() {
                return None;
            }

            let c1 = data[i + 1];
            let c2 = data[i + 2];
            let c3 = data[i + 3];
            if c2 & 0xC0 != 0x80 || c3 & 0xC0 != 0x80 {
                return None;
            }

            let valid_c1 = match c0 {
                0xF0 => (0x90..=0xBF).contains(&c1),
                0xF4 => (0x80..=0x8F).contains(&c1),
                _ => c1 & 0xC0 == 0x80,
            };
            if !valid_c1 {
                return None;
            }

            i += 4;
            continue;
        }

        return None;
    }

    Some(if saw_non_ascii {
        EncodingKind::Utf8
    } else {
        EncodingKind::Ascii
    })
}

/// Strict whole-slice UTF-8 validation used by tests and callers that only
/// need validity rather than ASCII/UTF-8 classification.
#[allow(dead_code)]
fn is_valid_utf8(data: &[u8]) -> bool {
    classify_utf8(data).is_some()
}

fn looks_like_utf16(data: &[u8], zero_byte_index: usize) -> bool {
    // Preserve the whole-slice structural check, but bound the statistical
    // zero-byte heuristic so very large files do not require another O(N) pass.
    if data.len() < 4 || data.len() & 1 != 0 {
        return false;
    }

    let sample_len = data.len().min(MAX_HEURISTIC_SAMPLE_SIZE) & !1;
    let sample = &data[..sample_len];
    let mut zero_bytes = 0usize;
    let mut pairs = 0usize;

    for pair in sample.chunks_exact(2) {
        let zero_byte = pair[zero_byte_index];
        let other_byte = pair[1 - zero_byte_index];

        if zero_byte == 0 && other_byte != 0 {
            zero_bytes += 1;
        }

        pairs += 1;
    }

    pairs != 0 && zero_bytes * 100 / pairs >= 60
}

fn looks_like_utf16_le(data: &[u8]) -> bool {
    looks_like_utf16(data, 1)
}

fn looks_like_utf16_be(data: &[u8]) -> bool {
    looks_like_utf16(data, 0)
}

fn detect_cjk_legacy(data: &[u8]) -> DetectionResult {
    let sample_len = data.len().min(MAX_LEGACY_SAMPLE_SIZE);
    let sample = &data[..sample_len];
    let sample_clipped = sample_len < data.len();

    let candidates = [
        (EncodingKind::Big5, probe_big5(sample, sample_clipped)),
        (EncodingKind::Gb18030, probe_gb18030(sample, sample_clipped)),
        (
            EncodingKind::ShiftJis,
            probe_shift_jis(sample, sample_clipped),
        ),
    ];

    let mut best = candidates[0];
    let mut second_confidence = 0.0_f32;

    for &candidate in &candidates[1..] {
        if candidate.1 > best.1 {
            second_confidence = best.1;
            best = candidate;
        } else if candidate.1 > second_confidence {
            second_confidence = candidate.1;
        }
    }

    if best.1 < MIN_LEGACY_CONFIDENCE || best.1 - second_confidence < MIN_LEGACY_MARGIN {
        return unknown();
    }

    DetectionResult::new(best.0, 0, best.1)
}

fn probe_big5(data: &[u8], sample_clipped: bool) -> f32 {
    let mut state_machine = CodingStateMachine::new(
        &BIG5_CLASS_TABLE,
        5,
        &BIG5_STATE_TABLE,
        &BIG5_CHAR_LEN_TABLE,
    );

    let mut distribution =
        DistributionAnalysis::new(&BIG5_FREQUENT_BITS, 5376, 0.75, get_big5_order);

    if feed_prober(data, sample_clipped, &mut state_machine, &mut distribution).is_some() {
        distribution.confidence()
    } else {
        0.01
    }
}

fn probe_gb18030(data: &[u8], sample_clipped: bool) -> f32 {
    let mut state_machine = CodingStateMachine::new(
        &GB18030_CLASS_TABLE,
        7,
        &GB18030_STATE_TABLE,
        &GB18030_CHAR_LEN_TABLE,
    );

    let mut distribution =
        DistributionAnalysis::new(&GB2312_FREQUENT_BITS, 3760, 0.90, get_gb2312_order);

    // A four-byte signature does not change the existing distribution score.
    if feed_prober(data, sample_clipped, &mut state_machine, &mut distribution).is_some() {
        distribution.confidence()
    } else {
        0.01
    }
}

fn probe_shift_jis(data: &[u8], sample_clipped: bool) -> f32 {
    let mut state_machine = CodingStateMachine::new(
        &SHIFT_JIS_CLASS_TABLE,
        6,
        &SHIFT_JIS_STATE_TABLE,
        &SHIFT_JIS_CHAR_LEN_TABLE,
    );

    let mut distribution =
        DistributionAnalysis::new(&JIS_FREQUENT_BITS, 4368, 3.0, get_shift_jis_order);
    let mut context = JapaneseContextAnalysis::new();

    let mut i = 0;
    while i < data.len() {
        let byte = data[i];
        if state_machine.current_state == STATE_START && is_cp932_extension_lead(byte) {
            if i + 1 == data.len() {
                if !sample_clipped {
                    return 0.01;
                }
                break;
            }
            if !is_assigned_cp932_extension(byte, data[i + 1]) {
                return 0.01;
            }
            // Extensions are outside the JIS model and break hiragana context.
            context.handle_non_hiragana();
            i += 2;
            continue;
        }
        let state = state_machine.next_state(byte);
        if state == STATE_ERROR {
            return 0.01;
        }
        if state == STATE_ITS_ME {
            break;
        }
        if state == STATE_START {
            let char_len = state_machine.current_char_len;
            if char_len == 2 && i > 0 {
                context.handle_one_char(data[i - 1], byte);
                distribution.handle_one_char(data[i - 1], byte);
            } else {
                context.handle_non_hiragana();
            }
        }
        i += 1;
    }
    if !valid_final_state(state_machine.current_state, sample_clipped) {
        return 0.01;
    }
    context.confidence().max(distribution.confidence())
}

/// A partial character is allowed only at an artificial sample boundary.
fn valid_final_state(state: usize, sample_clipped: bool) -> bool {
    state != STATE_ERROR && (sample_clipped || state == STATE_START || state == STATE_ITS_ME)
}

fn feed_prober(
    data: &[u8],
    sample_clipped: bool,
    state_machine: &mut CodingStateMachine<'_>,
    distribution: &mut DistributionAnalysis<'_>,
) -> Option<usize> {
    let mut four_byte_signatures = 0;
    for (i, &byte) in data.iter().enumerate() {
        let state = state_machine.next_state(byte);
        if state == STATE_ERROR {
            return None;
        }
        // Only the GB18030 table reaches ITS_ME, after a four-byte sequence.
        if state == STATE_ITS_ME {
            let sequence = &data[i - 3..=i];
            let pointer = (sequence[0] - 0x81) as usize * 12_600
                + (sequence[1] - 0x30) as usize * 1_260
                + (sequence[2] - 0x81) as usize * 10
                + (sequence[3] - 0x30) as usize;
            // The byte pattern also matches unassigned pointers. Use the same
            // assigned ranges as the GB18030 decoder.
            if !matches!(pointer, 0..=39_419 | 189_000..=1_237_575) {
                return None;
            }
            four_byte_signatures += 1;
            state_machine.current_state = STATE_START;
            state_machine.current_char_len = 0;
            continue;
        }
        if state == STATE_START && state_machine.current_char_len == 2 && i > 0 {
            distribution.handle_one_char(data[i - 1], byte);
        }
    }
    valid_final_state(state_machine.current_state, sample_clipped).then_some(four_byte_signatures)
}

fn is_cp932_extension_lead(lead: u8) -> bool {
    matches!(lead, 0x87 | 0xED | 0xEE | 0xF0..=0xFC)
}

/// Checks assigned extension pairs using a static snapshot of the JS decoder.
fn is_assigned_cp932_extension(lead: u8, trail: u8) -> bool {
    if !(0x40..=0xFC).contains(&trail) || trail == 0x7F {
        return false;
    }
    let row = match lead {
        0x87 => 0,
        0xED => 1,
        0xEE => 2,
        0xF0..=0xFC => (lead - 0xF0) as usize + 3,
        _ => return false,
    };
    let bit = (trail - 0x40) as usize;
    CP932_EXTENSION_BITS[row][bit / 32] & (1u32 << (bit % 32)) != 0
}

// Generated using Node.js 22 TextDecoder("shift_jis", { fatal: true }).
// 16 lead rows, 189 trail positions each; 384 bytes, no runtime allocation.
const CP932_EXTENSION_BITS: [[u32; 6]; 16] = [
    [
        0xbfffffff, 0x403fffff, 0x1fffffff, 0x00000000, 0x00000000, 0x00000000,
    ], // 0x87
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xED
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fff9fff,
    ], // 0xEE
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF0
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF1
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF2
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF3
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF4
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF5
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF6
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF7
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF8
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xF9
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xFA
    [
        0xffffffff, 0x7fffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0x1fffffff,
    ], // 0xFB
    [
        0x00000fff, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    ], // 0xFC
];

type OrderGetter = fn(u8, u8) -> i32;

struct DistributionAnalysis<'a> {
    frequent_bits: &'a [u32],
    table_size: usize,
    typical_distribution_ratio: f32,
    get_order: OrderGetter,
    total_chars: usize,
    freq_chars: usize,
}

impl<'a> DistributionAnalysis<'a> {
    const MINIMUM_DATA_THRESHOLD: usize = 4;

    fn new(
        frequent_bits: &'a [u32],
        table_size: usize,
        typical_distribution_ratio: f32,
        get_order: OrderGetter,
    ) -> Self {
        Self {
            frequent_bits,
            table_size,
            typical_distribution_ratio,
            get_order,
            total_chars: 0,
            freq_chars: 0,
        }
    }

    fn handle_one_char(&mut self, first: u8, second: u8) {
        let order = (self.get_order)(first, second);
        if order < 0 {
            return;
        }

        self.total_chars += 1;
        let order = order as usize;

        if order < self.table_size && is_frequent(self.frequent_bits, order) {
            self.freq_chars += 1;
        }
    }

    fn confidence(&self) -> f32 {
        if self.total_chars == 0 || self.freq_chars <= Self::MINIMUM_DATA_THRESHOLD {
            return 0.01;
        }

        if self.total_chars == self.freq_chars {
            return 0.99;
        }

        let ratio = self.freq_chars as f32
            / ((self.total_chars - self.freq_chars) as f32 * self.typical_distribution_ratio);

        ratio.min(0.99)
    }
}

struct JapaneseContextAnalysis {
    relation_samples: [usize; 6],
    total_relations: usize,
    last_char_order: i32,
    done: bool,
}

impl JapaneseContextAnalysis {
    const MINIMUM_DATA_THRESHOLD: usize = 4;
    const MAX_RELATION_THRESHOLD: usize = 1000;

    fn new() -> Self {
        Self {
            relation_samples: [0; 6],
            total_relations: 0,
            last_char_order: -1,
            done: false,
        }
    }

    fn handle_one_char(&mut self, first: u8, second: u8) {
        if self.total_relations > Self::MAX_RELATION_THRESHOLD {
            self.done = true;
        }
        if self.done {
            return;
        }

        let order = get_shift_jis_hiragana_order(first, second);
        if order >= 0 && self.last_char_order >= 0 {
            self.total_relations += 1;
            let relation = JAPANESE_CONTEXT[self.last_char_order as usize * 83 + order as usize];
            self.relation_samples[relation as usize] += 1;
        }
        self.last_char_order = order;
    }

    fn handle_non_hiragana(&mut self) {
        self.last_char_order = -1;
    }

    fn confidence(&self) -> f32 {
        if self.total_relations <= Self::MINIMUM_DATA_THRESHOLD {
            return -1.0;
        }
        (self.total_relations - self.relation_samples[0]) as f32 / self.total_relations as f32
    }
}

struct CodingStateMachine<'a> {
    class_table: &'a [u8],
    class_factor: usize,
    state_table: &'a [u8],
    char_len_table: &'a [u8],
    current_state: usize,
    current_char_len: usize,
}

impl<'a> CodingStateMachine<'a> {
    fn new(
        class_table: &'a [u8],
        class_factor: usize,
        state_table: &'a [u8],
        char_len_table: &'a [u8],
    ) -> Self {
        Self {
            class_table,
            class_factor,
            state_table,
            char_len_table,
            current_state: STATE_START,
            current_char_len: 0,
        }
    }

    fn next_state(&mut self, value: u8) -> usize {
        let byte_class = self.class_table[value as usize] as usize;

        if self.current_state == STATE_START {
            self.current_char_len = self.char_len_table[byte_class] as usize;
        }

        self.current_state =
            self.state_table[self.current_state * self.class_factor + byte_class] as usize;

        self.current_state
    }
}

fn get_shift_jis_order(first: u8, second: u8) -> i32 {
    let mut order = if (0x81..=0x9F).contains(&first) {
        188 * (first as i32 - 0x81)
    } else if (0xE0..=0xEF).contains(&first) {
        188 * (first as i32 - 0xE0 + 31)
    } else {
        return -1;
    };

    order += second as i32 - 0x40;
    if second > 0x7F {
        order -= 1;
    }
    order
}

fn get_shift_jis_hiragana_order(first: u8, second: u8) -> i32 {
    if first == 0x82 && (0x9F..=0xF1).contains(&second) {
        second as i32 - 0x9F
    } else {
        -1
    }
}

fn get_gb2312_order(first: u8, second: u8) -> i32 {
    if first >= 0xB0 && second >= 0xA1 {
        94 * (first as i32 - 0xB0) + second as i32 - 0xA1
    } else {
        -1
    }
}

fn get_big5_order(first: u8, second: u8) -> i32 {
    if first < 0xA4 {
        return -1;
    }

    if second >= 0xA1 {
        157 * (first as i32 - 0xA4) + second as i32 - 0xA1 + 63
    } else {
        157 * (first as i32 - 0xA4) + second as i32 - 0x40
    }
}

fn is_frequent(bits: &[u32], order: usize) -> bool {
    (bits[order >> 5] & (1u32 << (order & 31))) != 0
}

// These state-machine/statistical tables are adapted from uchardet 0.0.5.
const SHIFT_JIS_CLASS_TABLE: [u8; 256] = [
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1,
    3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
    3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 0, 0, 0,
];

const SHIFT_JIS_STATE_TABLE: [u8; 24] = [
    1, 0, 0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 1, 1, 0, 0, 0, 0,
];

const SHIFT_JIS_CHAR_LEN_TABLE: [u8; 6] = [0, 1, 1, 2, 0, 0];

const JIS_FREQUENT_BITS: [u32; 137] = [
    0x1900037F, 0x01F86608, 0x00080000, 0x00000020, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0xA8000000, 0xF7FFFFFA, 0xBFB6DBFF, 0xEF001B7F, 0xEDD7F5D7, 0x77FF7DD7, 0x0000045F, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x20040000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00004080, 0x30402808, 0x08002010, 0x20000020,
    0x00000000, 0x28000000, 0x1F002000, 0x40000223, 0x0001C020, 0x00000840, 0x80280A02, 0x00000008,
    0x00048000, 0x10828008, 0x0B200204, 0x01000050, 0x00000000, 0x08602040, 0x20000414, 0x00C00000,
    0x00000402, 0x00104004, 0x48000408, 0x100C0002, 0x00CA40C0, 0x20C08000, 0x0010C900, 0x10001100,
    0x00620008, 0x00012001, 0x00188000, 0x08001440, 0x68000000, 0x25098000, 0x0002880C, 0x06120722,
    0xA8000C08, 0x410B0000, 0x80020000, 0x02801010, 0x41038080, 0x00180008, 0x00202100, 0x04320402,
    0x04821400, 0x00012A0D, 0x00800100, 0x2240C420, 0x28000020, 0x80000209, 0x000C8210, 0x04020080,
    0x00400201, 0x18210C02, 0x000A2810, 0x400000BC, 0x00801400, 0x00020760, 0x40080103, 0x00842010,
    0x00000024, 0x00001008, 0x1880400A, 0x40010000, 0x00032008, 0x41210062, 0x00800004, 0x040A0100,
    0x00010004, 0x00004004, 0x00000020, 0x01000001, 0x00020080, 0x08000010, 0x02021080, 0x00040458,
    0x02810048, 0x42001060, 0x02008408, 0x00001401, 0x01000001, 0x00000080, 0x40001002, 0x00200380,
    0x40912028, 0x04100000, 0x51102020, 0xC0208000, 0x00084010, 0x00104008, 0x00000120, 0x20000020,
    0x00000048,
];

const JAPANESE_CONTEXT: [u8; 6889] = [
    0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 4, 0, 4, 0, 3, 0, 4, 0, 3, 4, 4, 4,
    2, 4, 3, 3, 4, 3, 2, 3, 3, 4, 2, 3, 3, 3, 2, 4, 1, 4, 3, 3, 1, 5, 4, 3, 4, 3, 4, 3, 5, 3, 0, 3,
    5, 4, 2, 0, 3, 1, 0, 3, 3, 0, 3, 3, 0, 1, 1, 0, 4, 3, 0, 3, 3, 0, 4, 0, 2, 0, 3, 5, 5, 5, 5, 4,
    0, 4, 1, 0, 3, 4, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 4, 0, 5, 0, 5, 0,
    4, 0, 4, 5, 4, 4, 3, 5, 3, 5, 1, 5, 3, 4, 3, 4, 4, 3, 4, 3, 3, 4, 3, 5, 4, 4, 3, 5, 5, 3, 5, 5,
    5, 3, 5, 5, 3, 4, 5, 5, 3, 1, 3, 2, 0, 3, 4, 0, 4, 2, 0, 4, 2, 1, 5, 3, 2, 3, 5, 0, 4, 0, 2, 0,
    5, 4, 4, 5, 4, 5, 0, 4, 0, 0, 4, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    3, 0, 4, 0, 3, 0, 3, 0, 4, 5, 4, 3, 3, 3, 3, 4, 3, 5, 4, 4, 3, 5, 4, 4, 3, 4, 3, 4, 4, 4, 4, 5,
    3, 4, 4, 3, 4, 5, 5, 4, 5, 5, 1, 4, 5, 4, 3, 0, 3, 3, 1, 3, 3, 0, 4, 4, 0, 3, 3, 1, 5, 3, 3, 3,
    5, 0, 4, 0, 3, 0, 4, 4, 3, 4, 3, 3, 0, 4, 1, 1, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 4, 0, 3, 0, 3, 0, 4, 0, 3, 4, 4, 3, 2, 2, 1, 2, 1, 3, 1, 3, 3, 3, 3, 3, 4, 3,
    1, 3, 3, 5, 3, 3, 0, 4, 3, 0, 5, 4, 3, 3, 5, 4, 4, 3, 4, 4, 5, 0, 1, 2, 0, 1, 2, 0, 2, 2, 0, 1,
    0, 0, 5, 2, 2, 1, 4, 0, 3, 0, 1, 0, 4, 4, 3, 5, 4, 3, 0, 2, 1, 0, 4, 3, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 5, 0, 4, 0, 2, 1, 4, 4, 2, 4, 1, 4, 2, 4, 2, 4, 3, 3,
    3, 4, 3, 3, 3, 3, 1, 4, 2, 3, 3, 3, 1, 4, 4, 1, 1, 1, 4, 3, 3, 2, 0, 2, 4, 3, 2, 0, 3, 3, 0, 3,
    1, 1, 0, 0, 0, 3, 3, 0, 4, 2, 2, 3, 4, 0, 4, 0, 3, 0, 4, 4, 5, 3, 4, 4, 0, 3, 0, 0, 1, 4, 1, 4,
    0, 4, 0, 4, 0, 4, 0, 3, 5, 4, 4, 3, 4, 3, 5, 4, 3, 3, 4, 3, 5, 4, 4, 4, 4, 3, 4, 2, 4, 3, 3, 1,
    5, 4, 3, 2, 4, 5, 4, 5, 5, 4, 4, 5, 4, 4, 0, 3, 2, 2, 3, 3, 0, 4, 3, 1, 3, 2, 1, 4, 3, 3, 4, 5,
    0, 3, 0, 2, 0, 4, 5, 5, 4, 5, 4, 0, 4, 0, 0, 5, 4, 0, 5, 0, 5, 0, 4, 0, 3, 0, 4, 4, 3, 4, 3, 3,
    3, 4, 0, 4, 4, 4, 3, 4, 3, 4, 3, 3, 1, 4, 2, 4, 3, 4, 0, 5, 4, 1, 4, 5, 4, 4, 5, 3, 2, 4, 3, 4,
    3, 2, 4, 1, 3, 3, 3, 2, 3, 2, 0, 4, 3, 3, 4, 3, 3, 3, 4, 0, 4, 0, 3, 0, 4, 5, 4, 4, 4, 3, 0, 4,
    1, 0, 1, 3, 0, 3, 1, 4, 0, 3, 0, 2, 0, 3, 4, 4, 3, 1, 4, 2, 3, 3, 4, 3, 4, 3, 4, 3, 4, 4, 3, 2,
    3, 1, 5, 4, 4, 1, 4, 4, 3, 5, 4, 4, 3, 5, 5, 4, 3, 4, 4, 3, 1, 2, 3, 1, 2, 2, 0, 3, 2, 0, 3, 1,
    0, 5, 3, 3, 3, 4, 3, 3, 3, 3, 4, 4, 4, 4, 5, 4, 2, 0, 3, 3, 2, 4, 3, 0, 2, 0, 3, 0, 1, 0, 1, 0,
    0, 3, 2, 0, 0, 2, 0, 1, 0, 2, 1, 3, 3, 3, 1, 2, 3, 1, 0, 1, 0, 4, 2, 1, 1, 3, 3, 0, 4, 3, 3, 1,
    4, 3, 3, 0, 3, 3, 2, 0, 0, 0, 0, 1, 0, 0, 2, 0, 0, 0, 0, 0, 4, 1, 0, 2, 3, 2, 2, 2, 1, 3, 3, 3,
    4, 4, 3, 2, 0, 3, 1, 0, 3, 3, 0, 4, 0, 4, 0, 3, 0, 3, 0, 4, 4, 4, 3, 3, 3, 3, 3, 3, 4, 3, 4, 2,
    4, 3, 4, 3, 3, 2, 4, 3, 4, 5, 4, 1, 4, 5, 3, 5, 4, 5, 3, 5, 4, 0, 3, 5, 5, 3, 1, 3, 3, 2, 2, 3,
    0, 3, 4, 1, 3, 3, 2, 4, 3, 3, 3, 4, 0, 4, 0, 3, 0, 4, 5, 4, 4, 5, 3, 0, 4, 1, 0, 3, 4, 0, 2, 0,
    3, 0, 3, 0, 0, 0, 2, 2, 2, 1, 0, 1, 0, 0, 0, 3, 0, 3, 0, 3, 0, 1, 3, 1, 0, 3, 1, 3, 3, 3, 1, 3,
    3, 3, 0, 1, 3, 1, 3, 4, 0, 0, 3, 1, 1, 0, 3, 2, 0, 0, 0, 0, 1, 3, 0, 1, 0, 0, 3, 3, 2, 0, 3, 0,
    0, 0, 0, 0, 3, 4, 3, 4, 3, 3, 0, 3, 0, 0, 2, 3, 2, 3, 0, 3, 0, 2, 0, 1, 0, 3, 3, 4, 3, 1, 3, 1,
    1, 1, 3, 1, 4, 3, 4, 3, 3, 3, 0, 0, 3, 1, 5, 4, 3, 1, 4, 3, 2, 5, 5, 4, 4, 4, 4, 3, 3, 4, 4, 4,
    0, 2, 1, 1, 3, 2, 0, 1, 2, 0, 0, 1, 0, 4, 1, 3, 3, 3, 0, 3, 0, 1, 0, 4, 4, 4, 5, 5, 3, 0, 2, 0,
    0, 4, 4, 0, 2, 0, 1, 0, 3, 1, 3, 0, 2, 3, 3, 3, 0, 3, 1, 0, 0, 3, 0, 3, 2, 3, 1, 3, 2, 1, 1, 0,
    0, 4, 2, 1, 0, 2, 3, 1, 4, 3, 2, 0, 4, 4, 3, 1, 3, 1, 3, 0, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0,
    4, 1, 1, 1, 2, 0, 3, 0, 0, 0, 3, 4, 2, 4, 3, 2, 0, 1, 0, 0, 3, 3, 0, 1, 0, 4, 0, 5, 0, 4, 0, 2,
    4, 4, 2, 3, 3, 2, 3, 3, 5, 3, 3, 3, 4, 3, 4, 2, 3, 0, 4, 3, 3, 3, 4, 1, 4, 3, 2, 1, 5, 5, 3, 4,
    5, 1, 3, 5, 4, 2, 0, 3, 3, 0, 1, 3, 0, 4, 2, 0, 1, 3, 1, 4, 3, 3, 3, 3, 0, 3, 0, 1, 0, 3, 4, 4,
    4, 5, 5, 0, 3, 0, 1, 4, 5, 0, 2, 0, 3, 0, 3, 0, 0, 0, 2, 3, 1, 3, 0, 4, 0, 1, 1, 3, 0, 3, 4, 3,
    2, 3, 1, 0, 3, 3, 2, 3, 1, 3, 0, 2, 3, 0, 2, 1, 4, 1, 2, 2, 0, 0, 3, 3, 0, 0, 2, 0, 0, 0, 1, 0,
    0, 0, 0, 2, 2, 0, 3, 2, 1, 3, 3, 0, 2, 0, 2, 0, 0, 3, 3, 1, 2, 4, 0, 3, 0, 2, 2, 3, 2, 4, 0, 5,
    0, 4, 0, 4, 0, 2, 4, 4, 4, 3, 4, 3, 3, 3, 1, 2, 4, 3, 4, 3, 4, 4, 5, 0, 3, 3, 3, 3, 2, 0, 4, 3,
    1, 4, 3, 4, 1, 4, 4, 3, 3, 4, 4, 3, 1, 2, 3, 0, 4, 2, 0, 4, 1, 0, 3, 3, 0, 4, 3, 3, 3, 4, 0, 4,
    0, 2, 0, 3, 5, 3, 4, 5, 2, 0, 3, 0, 0, 4, 5, 0, 3, 0, 4, 0, 1, 0, 1, 0, 1, 3, 2, 2, 1, 3, 0, 3,
    0, 2, 0, 2, 0, 3, 0, 2, 0, 0, 0, 1, 0, 1, 1, 0, 0, 3, 1, 0, 0, 0, 4, 0, 3, 1, 0, 2, 1, 3, 0, 0,
    0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 4, 2, 2, 3, 1, 0, 3, 0, 0, 0, 1, 4, 4, 4, 3, 0, 0, 4, 0, 0,
    1, 4, 1, 4, 1, 5, 0, 3, 0, 3, 0, 4, 5, 4, 4, 3, 5, 3, 3, 4, 4, 3, 4, 1, 3, 3, 3, 3, 2, 1, 4, 1,
    5, 4, 3, 1, 4, 4, 3, 5, 4, 4, 3, 5, 4, 3, 3, 4, 4, 4, 0, 3, 3, 1, 2, 3, 0, 3, 1, 0, 3, 3, 0, 5,
    4, 4, 4, 4, 4, 4, 3, 3, 5, 4, 4, 3, 3, 5, 4, 0, 3, 2, 0, 4, 4, 0, 2, 0, 3, 0, 1, 0, 0, 0, 1, 3,
    3, 3, 2, 4, 1, 3, 0, 3, 1, 3, 0, 2, 2, 1, 1, 0, 0, 2, 0, 4, 3, 1, 0, 4, 3, 0, 4, 4, 4, 1, 4, 3,
    1, 1, 3, 3, 1, 0, 2, 0, 0, 1, 3, 0, 0, 0, 0, 2, 0, 0, 4, 3, 2, 4, 3, 5, 4, 3, 3, 3, 4, 3, 3, 4,
    3, 3, 0, 2, 1, 0, 3, 3, 0, 2, 0, 4, 0, 3, 0, 2, 0, 2, 5, 5, 3, 4, 4, 4, 4, 1, 4, 3, 3, 0, 4, 3,
    4, 3, 1, 3, 3, 2, 4, 3, 0, 3, 4, 3, 0, 3, 4, 4, 2, 4, 4, 0, 4, 5, 3, 3, 2, 2, 1, 1, 1, 2, 0, 1,
    5, 0, 3, 3, 2, 4, 3, 3, 3, 4, 0, 3, 0, 2, 0, 4, 4, 3, 5, 5, 0, 0, 3, 0, 2, 3, 3, 0, 3, 0, 4, 0,
    3, 0, 1, 0, 3, 4, 3, 3, 1, 3, 3, 3, 0, 3, 1, 3, 0, 4, 3, 3, 1, 1, 0, 3, 0, 3, 3, 0, 0, 4, 4, 0,
    1, 5, 4, 3, 3, 5, 0, 3, 3, 4, 3, 0, 2, 0, 1, 1, 1, 0, 1, 3, 0, 1, 2, 1, 3, 3, 2, 3, 3, 0, 3, 0,
    1, 0, 1, 3, 3, 4, 4, 1, 0, 1, 2, 2, 1, 3, 0, 1, 0, 4, 0, 4, 0, 3, 0, 1, 3, 3, 3, 2, 3, 1, 1, 0,
    3, 0, 3, 3, 4, 3, 2, 4, 2, 0, 1, 0, 4, 3, 2, 0, 4, 3, 0, 5, 3, 3, 2, 4, 4, 4, 3, 3, 3, 4, 0, 1,
    3, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 4, 2, 3, 3, 3, 0, 3, 0, 0, 0, 4, 4, 4, 5, 3, 2, 0, 3, 3, 0, 3,
    5, 0, 2, 0, 3, 0, 0, 0, 3, 0, 1, 3, 0, 2, 0, 0, 0, 1, 0, 3, 1, 1, 3, 3, 0, 0, 3, 0, 0, 3, 0, 2,
    3, 1, 0, 3, 1, 0, 3, 3, 2, 0, 4, 2, 2, 0, 2, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 1,
    2, 0, 1, 0, 1, 0, 0, 0, 1, 3, 1, 2, 0, 0, 0, 1, 0, 0, 1, 4, 0, 3, 0, 3, 0, 5, 0, 1, 0, 2, 4, 3,
    1, 3, 3, 2, 1, 1, 5, 2, 1, 0, 5, 1, 2, 0, 0, 0, 3, 3, 2, 2, 3, 2, 4, 3, 0, 0, 3, 3, 1, 3, 3, 0,
    2, 5, 3, 4, 0, 3, 3, 0, 1, 2, 0, 2, 2, 0, 3, 2, 0, 2, 2, 3, 3, 3, 0, 2, 0, 1, 0, 3, 4, 4, 2, 5,
    4, 0, 3, 0, 0, 3, 5, 0, 3, 0, 3, 0, 3, 0, 1, 0, 3, 3, 3, 3, 0, 3, 0, 2, 0, 2, 1, 1, 0, 2, 0, 1,
    0, 0, 0, 2, 1, 0, 0, 1, 0, 3, 2, 0, 0, 3, 3, 1, 2, 3, 1, 0, 3, 3, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0,
    0, 0, 0, 0, 2, 3, 1, 2, 3, 0, 3, 0, 1, 0, 3, 2, 1, 0, 4, 3, 0, 1, 1, 0, 3, 3, 0, 4, 0, 5, 0, 3,
    0, 3, 0, 4, 5, 5, 4, 3, 5, 3, 4, 3, 5, 3, 3, 2, 5, 3, 4, 4, 4, 3, 4, 3, 4, 5, 5, 3, 4, 4, 3, 4,
    4, 5, 4, 4, 4, 3, 4, 5, 5, 4, 2, 3, 4, 2, 3, 4, 0, 3, 3, 1, 4, 3, 2, 4, 3, 3, 5, 5, 0, 3, 0, 3,
    0, 5, 5, 5, 5, 4, 4, 0, 4, 0, 1, 4, 4, 0, 4, 0, 4, 0, 3, 0, 3, 0, 3, 5, 4, 4, 2, 3, 2, 5, 1, 3,
    2, 5, 1, 4, 2, 3, 2, 3, 3, 4, 3, 3, 3, 3, 2, 5, 4, 1, 3, 3, 5, 3, 4, 4, 0, 4, 4, 3, 1, 1, 3, 1,
    0, 2, 3, 0, 2, 3, 0, 3, 0, 0, 4, 3, 1, 3, 4, 0, 3, 0, 2, 0, 4, 4, 4, 3, 4, 5, 0, 4, 0, 0, 3, 4,
    0, 3, 0, 3, 0, 3, 1, 2, 0, 3, 4, 4, 3, 3, 3, 0, 2, 2, 4, 3, 3, 1, 3, 3, 3, 1, 1, 0, 3, 1, 4, 3,
    2, 3, 4, 4, 2, 4, 4, 4, 3, 4, 4, 3, 2, 4, 4, 3, 1, 3, 3, 1, 3, 3, 0, 4, 1, 0, 2, 2, 1, 4, 3, 2,
    3, 3, 5, 4, 3, 3, 5, 4, 4, 3, 3, 0, 4, 0, 3, 2, 2, 4, 4, 0, 2, 0, 1, 0, 0, 0, 0, 0, 1, 2, 1, 3,
    0, 0, 0, 0, 0, 2, 0, 1, 2, 1, 0, 0, 1, 0, 0, 0, 0, 3, 0, 0, 1, 0, 1, 1, 3, 1, 0, 0, 0, 1, 1, 0,
    1, 1, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 0, 3, 4, 0, 0, 0, 1, 1, 0, 0, 1, 0,
    0, 0, 0, 0, 1, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 4, 0, 4, 1, 4, 0, 3, 0, 4, 0, 3, 0, 4, 0, 3, 0,
    3, 0, 4, 1, 5, 1, 4, 0, 0, 3, 0, 5, 0, 5, 2, 0, 1, 0, 0, 0, 2, 1, 4, 0, 1, 3, 0, 0, 3, 0, 0, 3,
    1, 1, 4, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 4, 0, 5, 0, 3, 0,
    2, 0, 3, 5, 4, 4, 3, 4, 3, 5, 3, 4, 3, 3, 0, 4, 3, 3, 3, 3, 3, 3, 2, 4, 4, 3, 1, 3, 4, 4, 5, 4,
    4, 3, 4, 4, 1, 3, 5, 4, 3, 3, 3, 1, 2, 2, 3, 3, 1, 3, 1, 3, 3, 3, 5, 3, 3, 4, 5, 0, 3, 0, 3, 0,
    3, 4, 3, 4, 4, 3, 0, 3, 0, 2, 4, 3, 0, 1, 0, 4, 0, 0, 0, 0, 0, 1, 4, 0, 4, 1, 4, 2, 4, 0, 3, 0,
    1, 0, 1, 0, 0, 0, 0, 0, 2, 0, 3, 1, 1, 1, 0, 3, 0, 0, 0, 1, 2, 1, 0, 0, 1, 1, 1, 1, 0, 1, 0, 0,
    0, 1, 0, 0, 3, 0, 0, 0, 0, 3, 2, 0, 2, 2, 0, 1, 0, 0, 0, 2, 3, 2, 3, 3, 0, 0, 0, 0, 2, 1, 0, 0,
    5, 1, 5, 0, 3, 0, 3, 0, 5, 4, 4, 5, 1, 5, 3, 3, 0, 4, 3, 4, 3, 5, 3, 4, 3, 3, 2, 4, 3, 4, 3, 3,
    0, 3, 3, 1, 4, 4, 3, 4, 4, 4, 3, 4, 5, 5, 3, 2, 3, 1, 1, 3, 3, 1, 3, 1, 1, 3, 3, 2, 4, 5, 3, 3,
    5, 0, 4, 0, 3, 0, 4, 4, 3, 5, 3, 3, 0, 3, 4, 0, 4, 3, 0, 5, 0, 5, 0, 3, 0, 2, 0, 4, 4, 3, 5, 2,
    4, 3, 3, 3, 4, 4, 4, 3, 5, 3, 5, 3, 3, 1, 4, 0, 4, 3, 3, 0, 3, 3, 0, 4, 4, 4, 4, 5, 4, 3, 3, 5,
    5, 3, 2, 3, 1, 2, 3, 2, 0, 1, 0, 0, 3, 2, 2, 4, 4, 3, 1, 5, 0, 4, 0, 3, 0, 4, 3, 1, 3, 2, 1, 0,
    3, 3, 0, 3, 3, 0, 4, 0, 5, 0, 5, 0, 4, 0, 4, 5, 5, 5, 3, 4, 3, 3, 2, 5, 4, 4, 3, 5, 3, 5, 3, 4,
    0, 4, 3, 4, 4, 3, 2, 4, 4, 3, 4, 5, 4, 4, 5, 5, 0, 3, 5, 5, 4, 1, 3, 3, 2, 3, 3, 1, 3, 1, 0, 4,
    3, 1, 4, 4, 3, 4, 5, 0, 4, 0, 2, 0, 4, 3, 4, 4, 3, 3, 0, 4, 0, 0, 5, 5, 0, 4, 0, 4, 0, 5, 0, 1,
    1, 3, 3, 4, 4, 3, 4, 1, 3, 0, 5, 1, 3, 0, 3, 1, 3, 1, 1, 0, 3, 0, 3, 3, 4, 0, 4, 3, 0, 4, 4, 4,
    3, 4, 4, 0, 3, 5, 4, 1, 0, 3, 0, 0, 2, 3, 0, 3, 1, 0, 3, 1, 0, 3, 2, 1, 3, 5, 0, 3, 0, 1, 0, 3,
    2, 3, 3, 4, 4, 0, 2, 2, 0, 4, 4, 2, 4, 0, 5, 0, 4, 0, 3, 0, 4, 5, 5, 4, 3, 5, 3, 5, 3, 5, 3, 5,
    2, 5, 3, 4, 3, 3, 4, 3, 4, 5, 3, 2, 1, 5, 4, 3, 2, 3, 4, 5, 3, 4, 1, 2, 5, 4, 3, 0, 3, 3, 0, 3,
    2, 0, 2, 3, 0, 4, 1, 0, 3, 4, 3, 3, 5, 0, 3, 0, 1, 0, 4, 5, 5, 5, 4, 3, 0, 4, 2, 0, 3, 5, 0, 5,
    0, 4, 0, 4, 0, 2, 0, 5, 4, 3, 4, 3, 4, 3, 3, 3, 4, 3, 4, 2, 5, 3, 5, 3, 4, 1, 4, 3, 4, 4, 4, 0,
    3, 5, 0, 4, 4, 4, 4, 5, 3, 1, 3, 4, 5, 3, 3, 3, 3, 3, 3, 3, 0, 2, 2, 0, 3, 3, 2, 4, 3, 3, 3, 5,
    3, 4, 1, 3, 3, 5, 3, 2, 0, 0, 0, 0, 4, 3, 1, 3, 3, 0, 1, 0, 3, 0, 3, 0, 1, 0, 1, 3, 3, 3, 2, 3,
    3, 3, 0, 3, 0, 0, 0, 3, 1, 3, 0, 0, 0, 2, 2, 2, 3, 0, 0, 3, 2, 0, 1, 2, 4, 1, 3, 3, 0, 0, 3, 3,
    3, 0, 1, 0, 0, 2, 1, 0, 0, 3, 0, 3, 1, 0, 3, 0, 0, 1, 3, 0, 2, 0, 1, 0, 3, 3, 1, 3, 3, 0, 0, 1,
    1, 0, 3, 3, 0, 2, 0, 3, 0, 2, 1, 4, 0, 2, 2, 3, 1, 1, 3, 1, 1, 0, 2, 0, 3, 1, 2, 3, 1, 3, 0, 0,
    1, 0, 4, 3, 2, 3, 3, 3, 1, 4, 2, 3, 3, 3, 3, 1, 0, 3, 1, 4, 0, 1, 1, 0, 1, 2, 0, 1, 1, 0, 1, 1,
    0, 3, 1, 3, 2, 2, 0, 1, 0, 0, 0, 2, 3, 3, 3, 1, 0, 0, 0, 0, 0, 2, 3, 0, 5, 0, 4, 0, 5, 0, 2, 0,
    4, 5, 5, 3, 3, 4, 3, 3, 1, 5, 4, 4, 2, 4, 4, 4, 3, 4, 2, 4, 3, 5, 5, 4, 3, 3, 4, 3, 3, 5, 5, 4,
    5, 5, 1, 3, 4, 5, 3, 1, 4, 3, 1, 3, 3, 0, 3, 3, 1, 4, 3, 1, 4, 5, 3, 3, 5, 0, 4, 0, 3, 0, 5, 3,
    3, 1, 4, 3, 0, 4, 0, 1, 5, 3, 0, 5, 0, 5, 0, 4, 0, 2, 0, 4, 4, 3, 4, 3, 3, 3, 3, 3, 5, 4, 4, 4,
    4, 4, 4, 5, 3, 3, 5, 2, 4, 4, 4, 3, 4, 4, 3, 3, 4, 4, 5, 5, 3, 3, 4, 3, 4, 3, 3, 4, 3, 3, 3, 3,
    1, 2, 2, 1, 4, 3, 3, 5, 4, 4, 3, 4, 0, 4, 0, 3, 0, 4, 4, 4, 4, 4, 1, 0, 4, 2, 0, 2, 4, 0, 4, 0,
    4, 0, 3, 0, 1, 0, 3, 5, 2, 3, 0, 3, 0, 2, 1, 4, 2, 3, 3, 4, 1, 4, 3, 3, 2, 4, 1, 3, 3, 3, 0, 3,
    3, 0, 0, 3, 3, 3, 5, 3, 3, 3, 3, 3, 2, 0, 2, 0, 0, 2, 0, 0, 2, 0, 0, 1, 0, 0, 3, 1, 2, 2, 3, 0,
    3, 0, 2, 0, 4, 4, 3, 3, 4, 1, 0, 3, 0, 0, 2, 4, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 2, 0,
    0, 0, 0, 0, 1, 0, 2, 0, 1, 0, 0, 0, 0, 0, 3, 1, 3, 0, 3, 2, 0, 0, 0, 1, 0, 3, 2, 0, 0, 2, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 4, 0, 2, 0, 0, 0, 0,
    0, 0, 2, 0, 2, 1, 3, 0, 2, 0, 2, 0, 3, 3, 3, 3, 1, 3, 1, 3, 3, 3, 3, 3, 3, 4, 2, 2, 1, 2, 1, 4,
    0, 4, 3, 1, 3, 3, 3, 2, 4, 3, 5, 4, 3, 3, 3, 3, 3, 3, 3, 0, 1, 3, 0, 2, 0, 0, 1, 0, 0, 1, 0, 0,
    4, 2, 0, 2, 3, 0, 3, 3, 0, 3, 3, 4, 2, 3, 1, 4, 0, 1, 2, 0, 2, 3, 0, 3, 0, 3, 0, 1, 0, 3, 0, 2,
    3, 3, 3, 0, 3, 1, 2, 0, 3, 3, 2, 3, 3, 2, 3, 2, 3, 1, 3, 0, 4, 3, 2, 0, 3, 3, 1, 4, 3, 3, 2, 3,
    4, 3, 1, 3, 3, 1, 1, 0, 1, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 4, 1, 1, 0, 3, 0, 3, 1, 0, 2, 3, 3, 3,
    3, 3, 1, 0, 0, 2, 0, 3, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 2, 0, 3, 0, 0, 0, 0, 0, 0, 0, 3,
    0, 0, 0, 0, 0, 0, 0, 3, 0, 3, 0, 3, 1, 0, 1, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 2, 0, 2, 3, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 2, 0, 3,
    1, 3, 0, 3, 0, 2, 3, 3, 3, 1, 3, 1, 3, 1, 3, 1, 3, 3, 3, 1, 3, 0, 2, 3, 1, 1, 4, 3, 3, 2, 3, 3,
    1, 2, 2, 4, 1, 3, 3, 0, 1, 4, 2, 3, 0, 1, 3, 0, 3, 0, 0, 1, 3, 0, 2, 0, 0, 3, 3, 2, 1, 3, 0, 3,
    0, 2, 0, 3, 4, 4, 4, 3, 1, 0, 3, 0, 0, 3, 3, 0, 2, 0, 1, 0, 2, 0, 0, 0, 1, 3, 2, 2, 1, 3, 0, 1,
    1, 3, 0, 3, 2, 3, 1, 2, 0, 2, 0, 1, 1, 3, 3, 3, 0, 3, 3, 1, 1, 2, 3, 2, 3, 3, 1, 2, 3, 2, 0, 0,
    1, 0, 0, 0, 0, 0, 0, 3, 0, 1, 0, 0, 2, 1, 2, 1, 3, 0, 3, 0, 0, 0, 3, 4, 4, 4, 3, 2, 0, 2, 0, 0,
    2, 4, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 2, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 3, 1, 0, 0, 0, 0, 0, 0, 0, 3, 0, 3, 0, 3, 0, 2, 0, 3, 0, 3, 3,
    3, 2, 3, 2, 2, 2, 0, 3, 1, 3, 3, 3, 2, 3, 3, 0, 0, 3, 0, 3, 2, 2, 0, 2, 3, 1, 4, 3, 4, 3, 3, 2,
    3, 1, 5, 4, 4, 0, 3, 1, 2, 1, 3, 0, 3, 1, 1, 2, 0, 2, 3, 1, 3, 1, 3, 0, 3, 0, 1, 0, 3, 3, 4, 4,
    2, 1, 0, 2, 1, 0, 2, 4, 0, 1, 0, 3, 0, 1, 0, 2, 0, 1, 4, 2, 5, 1, 4, 0, 2, 0, 2, 1, 3, 1, 4, 0,
    2, 1, 0, 0, 2, 1, 4, 1, 1, 0, 3, 3, 0, 5, 1, 3, 2, 3, 3, 1, 0, 3, 2, 3, 0, 1, 0, 0, 0, 0, 0, 0,
    1, 0, 0, 0, 0, 4, 0, 1, 0, 3, 0, 2, 0, 1, 0, 3, 3, 3, 4, 3, 3, 0, 0, 0, 0, 2, 3, 0, 0, 0, 1, 0,
    0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0,
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 2, 1, 0, 0, 1, 0, 0, 0, 0, 0, 3, 0, 1, 0, 3, 0, 4, 0, 3, 0, 2, 4, 3, 1, 0, 3, 2, 2, 1,
    3, 1, 2, 2, 3, 1, 1, 1, 2, 1, 3, 0, 1, 2, 0, 1, 3, 2, 1, 3, 0, 5, 5, 1, 0, 0, 1, 3, 2, 1, 0, 3,
    0, 0, 1, 0, 0, 0, 0, 0, 3, 4, 0, 1, 1, 1, 3, 2, 0, 2, 0, 1, 0, 2, 3, 3, 1, 2, 3, 0, 1, 0, 1, 0,
    4, 0, 0, 0, 1, 0, 3, 0, 3, 0, 2, 2, 1, 0, 0, 4, 0, 3, 0, 3, 1, 3, 0, 3, 0, 3, 0, 1, 0, 3, 0, 3,
    1, 3, 0, 3, 3, 0, 0, 1, 2, 1, 1, 1, 0, 1, 2, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2,
    1, 2, 0, 0, 2, 0, 0, 0, 0, 2, 3, 3, 3, 3, 0, 0, 0, 0, 1, 4, 0, 0, 0, 3, 0, 3, 0, 0, 0, 0, 3, 1,
    1, 0, 3, 0, 1, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 3, 0, 2, 0, 2, 3, 0, 0, 2, 2, 3, 1, 2, 0,
    0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0,
    2, 0, 0, 0, 0, 2, 3, 2, 4, 0, 5, 0, 5, 0, 4, 0, 3, 4, 3, 3, 3, 4, 3, 3, 3, 4, 3, 4, 4, 5, 4, 5,
    5, 5, 2, 3, 0, 5, 5, 4, 1, 5, 4, 3, 1, 5, 4, 3, 4, 4, 3, 3, 4, 3, 3, 0, 3, 2, 0, 2, 3, 0, 3, 0,
    0, 3, 3, 0, 5, 3, 2, 3, 3, 0, 3, 0, 3, 0, 3, 4, 5, 4, 5, 3, 0, 4, 3, 0, 3, 4, 0, 3, 0, 3, 0, 3,
    0, 3, 0, 3, 3, 4, 3, 2, 3, 2, 3, 0, 4, 3, 3, 3, 3, 3, 3, 3, 3, 0, 3, 2, 4, 3, 3, 1, 3, 4, 3, 4,
    4, 4, 3, 4, 4, 3, 2, 4, 4, 1, 0, 2, 0, 0, 1, 1, 0, 2, 0, 0, 3, 1, 0, 5, 3, 2, 1, 3, 0, 3, 0, 1,
    2, 4, 3, 2, 4, 3, 3, 0, 3, 2, 0, 4, 4, 0, 3, 0, 3, 0, 1, 0, 0, 0, 1, 4, 3, 3, 2, 3, 1, 3, 1, 4,
    2, 3, 2, 4, 2, 3, 4, 3, 0, 2, 2, 3, 3, 3, 0, 3, 3, 3, 0, 3, 4, 1, 3, 3, 0, 3, 4, 3, 3, 0, 1, 1,
    0, 1, 0, 0, 0, 4, 0, 3, 0, 0, 3, 1, 2, 1, 3, 0, 4, 0, 1, 0, 4, 3, 3, 4, 3, 3, 0, 2, 0, 0, 3, 3,
    0, 3, 0, 4, 0, 1, 0, 3, 0, 3, 4, 3, 3, 0, 3, 3, 3, 1, 3, 1, 3, 3, 4, 3, 3, 3, 0, 0, 3, 1, 5, 3,
    3, 1, 3, 3, 2, 5, 4, 3, 3, 4, 5, 3, 2, 5, 3, 4, 0, 1, 0, 0, 0, 0, 0, 2, 0, 0, 1, 1, 0, 4, 2, 2,
    1, 3, 0, 3, 0, 2, 0, 4, 4, 3, 5, 3, 2, 0, 1, 1, 0, 3, 4, 0, 5, 0, 4, 0, 5, 0, 2, 0, 4, 4, 3, 3,
    2, 3, 3, 3, 1, 4, 3, 4, 1, 5, 3, 4, 3, 4, 0, 4, 2, 4, 3, 4, 1, 5, 4, 0, 4, 4, 4, 4, 5, 4, 1, 3,
    5, 4, 2, 1, 4, 1, 1, 3, 2, 0, 3, 1, 0, 3, 2, 1, 4, 3, 3, 3, 4, 0, 4, 0, 3, 0, 4, 4, 4, 3, 3, 3,
    0, 4, 2, 0, 3, 4, 1, 4, 0, 4, 0, 3, 0, 1, 0, 3, 3, 3, 1, 1, 3, 3, 2, 2, 3, 3, 1, 0, 3, 2, 2, 1,
    2, 0, 3, 1, 2, 1, 2, 0, 3, 2, 0, 2, 2, 3, 3, 4, 3, 0, 3, 3, 1, 2, 0, 1, 1, 3, 1, 2, 0, 0, 3, 0,
    1, 1, 0, 3, 2, 2, 3, 3, 0, 3, 0, 0, 0, 2, 3, 3, 4, 3, 3, 0, 1, 0, 0, 1, 4, 0, 4, 0, 4, 0, 4, 0,
    0, 0, 3, 4, 4, 3, 1, 4, 2, 3, 2, 3, 3, 3, 1, 4, 3, 4, 0, 3, 0, 4, 2, 3, 3, 2, 2, 5, 4, 2, 1, 3,
    4, 3, 4, 3, 1, 3, 3, 4, 2, 0, 2, 1, 0, 3, 3, 0, 0, 2, 0, 3, 1, 0, 4, 4, 3, 4, 3, 0, 4, 0, 1, 0,
    2, 4, 4, 4, 4, 4, 0, 3, 2, 0, 3, 3, 0, 0, 0, 1, 0, 4, 0, 0, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 3, 2, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0,
    2, 0, 3, 0, 4, 0, 4, 0, 1, 3, 3, 3, 0, 4, 0, 2, 1, 2, 1, 1, 1, 2, 0, 3, 1, 1, 0, 1, 0, 3, 1, 0,
    0, 3, 3, 2, 0, 1, 1, 0, 0, 0, 0, 0, 1, 0, 2, 0, 2, 2, 0, 3, 1, 0, 0, 1, 0, 1, 1, 0, 1, 2, 0, 3,
    0, 0, 0, 0, 1, 0, 0, 3, 3, 4, 3, 1, 0, 1, 0, 3, 0, 2, 0, 0, 0, 3, 0, 5, 0, 0, 0, 0, 1, 0, 2, 0,
    3, 1, 0, 1, 3, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 4, 0, 0, 0, 2, 3, 0, 1, 4, 1, 0, 2,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 3, 0,
    0, 0, 0, 0, 3, 0, 2, 0, 5, 0, 5, 0, 1, 0, 2, 4, 3, 3, 2, 5, 1, 3, 2, 3, 3, 3, 0, 4, 1, 2, 0, 3,
    0, 4, 0, 2, 2, 1, 1, 5, 3, 0, 0, 1, 4, 2, 3, 2, 0, 3, 3, 3, 2, 0, 2, 4, 1, 1, 2, 0, 1, 1, 0, 3,
    1, 0, 1, 3, 1, 2, 3, 0, 2, 0, 0, 0, 1, 3, 5, 4, 4, 4, 0, 3, 0, 0, 1, 3, 0, 4, 0, 5, 0, 4, 0, 4,
    0, 4, 5, 4, 3, 3, 4, 3, 3, 3, 4, 3, 4, 4, 5, 3, 4, 5, 4, 2, 4, 2, 3, 4, 3, 1, 4, 4, 1, 3, 5, 4,
    4, 5, 5, 4, 4, 5, 5, 5, 2, 3, 3, 1, 4, 3, 1, 3, 3, 0, 3, 3, 1, 4, 3, 4, 4, 4, 0, 3, 0, 4, 0, 3,
    3, 4, 4, 5, 0, 0, 4, 3, 0, 4, 5, 0, 4, 0, 4, 0, 3, 0, 3, 0, 3, 4, 4, 4, 3, 3, 2, 4, 3, 4, 3, 4,
    3, 5, 3, 4, 3, 2, 1, 4, 2, 4, 4, 3, 1, 3, 4, 2, 4, 5, 5, 3, 4, 5, 4, 1, 5, 4, 3, 0, 3, 2, 2, 3,
    2, 1, 3, 1, 0, 3, 3, 3, 5, 3, 3, 3, 5, 4, 4, 2, 3, 3, 4, 3, 3, 3, 2, 1, 0, 3, 2, 1, 4, 3, 0, 4,
    0, 5, 0, 4, 0, 3, 0, 3, 5, 5, 3, 2, 4, 3, 4, 0, 5, 4, 4, 1, 4, 4, 4, 3, 3, 3, 4, 3, 5, 5, 2, 3,
    3, 4, 1, 2, 5, 5, 3, 5, 5, 2, 3, 5, 5, 4, 0, 3, 2, 0, 3, 3, 1, 1, 5, 1, 4, 1, 0, 4, 3, 2, 3, 5,
    0, 4, 0, 3, 0, 5, 4, 3, 4, 3, 0, 0, 4, 1, 0, 4, 4, 1, 3, 0, 4, 0, 2, 0, 2, 0, 2, 5, 5, 3, 3, 3,
    3, 3, 0, 4, 2, 3, 4, 4, 4, 3, 4, 0, 0, 3, 4, 5, 4, 3, 3, 3, 3, 2, 5, 5, 4, 5, 5, 5, 4, 3, 5, 5,
    5, 1, 3, 1, 0, 1, 0, 0, 3, 2, 0, 4, 2, 0, 5, 2, 3, 2, 4, 1, 3, 0, 3, 0, 4, 5, 4, 5, 4, 3, 0, 4,
    2, 0, 5, 4, 0, 3, 0, 4, 0, 5, 0, 3, 0, 3, 4, 4, 3, 2, 3, 2, 3, 3, 3, 3, 3, 2, 4, 3, 3, 2, 2, 0,
    3, 3, 3, 3, 3, 1, 3, 3, 3, 0, 4, 4, 3, 4, 4, 1, 1, 4, 4, 2, 0, 3, 1, 0, 1, 1, 0, 4, 1, 0, 2, 3,
    1, 3, 3, 1, 3, 4, 0, 3, 0, 1, 0, 3, 1, 3, 0, 0, 1, 0, 2, 0, 0, 4, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 3, 0, 2, 0, 3, 0, 1, 5, 4, 3, 3, 3, 1, 4, 2, 1, 2, 3, 4,
    4, 2, 4, 4, 5, 0, 3, 1, 4, 3, 4, 0, 4, 3, 3, 3, 2, 3, 2, 5, 3, 4, 3, 2, 2, 3, 0, 0, 3, 0, 2, 1,
    0, 1, 2, 0, 0, 0, 0, 2, 1, 1, 3, 1, 0, 2, 0, 4, 0, 3, 4, 4, 4, 5, 2, 0, 2, 0, 0, 1, 3, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 1, 1, 0, 0, 1, 1, 0, 0, 0, 4, 2, 1, 1, 0,
    1, 0, 3, 2, 0, 0, 3, 1, 1, 1, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 1, 0, 0, 0,
    2, 0, 0, 0, 1, 4, 0, 4, 2, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0,
    1, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0, 3, 1, 0, 0, 0, 2, 0, 2, 1, 0, 0, 1, 2, 1, 0, 1, 1, 0,
    0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 3, 1, 0, 0, 0, 0, 0, 1, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0,
    0, 0, 2, 0, 4, 0, 4, 0, 4, 0, 3, 0, 4, 4, 3, 4, 2, 4, 3, 2, 0, 4, 4, 4, 3, 5, 3, 5, 3, 3, 2, 4,
    2, 4, 3, 4, 3, 1, 4, 0, 2, 3, 4, 4, 4, 3, 3, 3, 4, 4, 4, 3, 4, 1, 3, 4, 3, 2, 1, 2, 1, 3, 3, 3,
    4, 4, 3, 3, 5, 0, 4, 0, 3, 0, 4, 3, 3, 3, 2, 1, 0, 3, 0, 0, 3, 3, 0, 4, 0, 3, 0, 3, 0, 3, 0, 3,
    5, 5, 3, 3, 3, 3, 4, 3, 4, 3, 3, 3, 4, 4, 4, 3, 3, 3, 3, 4, 3, 5, 3, 3, 1, 3, 2, 4, 5, 5, 5, 5,
    4, 3, 4, 5, 5, 3, 2, 2, 3, 3, 3, 3, 2, 3, 3, 1, 2, 3, 2, 4, 3, 3, 3, 4, 0, 4, 0, 2, 0, 4, 3, 2,
    2, 1, 2, 0, 3, 0, 0, 4, 1,
];

const BIG5_CLASS_TABLE: [u8; 256] = [
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1,
    4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4,
    4, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
    3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
    3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 0,
];

const BIG5_STATE_TABLE: [u8; 24] = [
    1, 0, 0, 3, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 1, 1, 0, 0, 0, 0, 0, 0, 0,
];

const BIG5_CHAR_LEN_TABLE: [u8; 5] = [0, 1, 1, 2, 0];

const GB18030_CLASS_TABLE: [u8; 256] = [
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 1, 1, 1, 1, 1, 1,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 4,
    5, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6,
    6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6,
    6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6,
    6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 0,
];

const GB18030_STATE_TABLE: [u8; 48] = [
    1, 0, 0, 0, 0, 0, 3, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 1, 1, 0, 4, 1, 0, 0, 1, 1, 1, 1,
    1, 1, 5, 1, 1, 1, 2, 1, 1, 1, 0, 0, 0, 0, 0, 0,
];

const GB18030_CHAR_LEN_TABLE: [u8; 7] = [0, 1, 1, 1, 1, 1, 2];

const BIG5_FREQUENT_BITS: [u32; 168] = [
    0x20BA8DE9, 0x40E91D50, 0x4B4C4826, 0x3012B810, 0xA08482CD, 0x17200A22, 0x2A264062, 0x14C0A142,
    0x04891300, 0x0F2CC002, 0x198F8400, 0x03022704, 0x00070831, 0x44180E04, 0x05A00831, 0x00011142,
    0x00000001, 0x00044000, 0x00888808, 0x01C00511, 0x80000082, 0xA0A10180, 0x07201001, 0x4074002A,
    0x40005021, 0x20400008, 0x00000100, 0xA2000102, 0x00000002, 0x04308225, 0x02000000, 0x00800010,
    0x21021640, 0x22002000, 0x04488038, 0x06090000, 0x00200200, 0x00022000, 0x00000423, 0x01804024,
    0x02001000, 0x00400082, 0x00008000, 0x8004020A, 0x00000004, 0x20280008, 0x6D104000, 0x00C08000,
    0x40008000, 0x00000000, 0x01000888, 0x00000000, 0x00A20250, 0x11010040, 0x00040000, 0x00100020,
    0x00200100, 0x20000000, 0x00000020, 0x08010800, 0x21010000, 0x00008014, 0x00802A14, 0x00001010,
    0x060000C0, 0x0108050C, 0x20801000, 0x20000080, 0x00008000, 0x00400008, 0x00839000, 0x01010180,
    0x00000204, 0x00200000, 0x00018412, 0x001410D4, 0x20800003, 0x00810002, 0x40000240, 0x00000100,
    0x00020000, 0x0000A008, 0x00000000, 0x06000000, 0x10040000, 0x20010100, 0x00000010, 0x00000048,
    0x12040008, 0x08080000, 0xA1000280, 0x00008000, 0x00000010, 0x03A00000, 0x04000000, 0x00000028,
    0x01001000, 0x00040000, 0x02000000, 0x00200810, 0x08000020, 0x40A86000, 0x20401000, 0x000020B8,
    0x01040000, 0x00040000, 0x00026000, 0x00004200, 0x00000000, 0x20040000, 0x00000000, 0x04100000,
    0x00010080, 0x00002C00, 0x04404000, 0x00012000, 0x00480000, 0x00040800, 0x00008000, 0x0000D800,
    0x10000000, 0x00001042, 0x00001000, 0x00000000, 0x00000400, 0x00000000, 0x08000508, 0x00000000,
    0x00000000, 0x00000000, 0x02800200, 0x00080410, 0x00000080, 0x00000000, 0x00000000, 0x01000000,
    0x12000000, 0x00000080, 0x00000020, 0x20000000, 0x00000000, 0x50020008, 0x00000000, 0x02800200,
    0x00000020, 0x00010000, 0x00000001, 0x00008000, 0x00000000, 0x00000000, 0x00000000, 0x00000210,
    0x00000080, 0x00000000, 0x00000000, 0x00080000, 0x82800020, 0x00000000, 0x00000000, 0x000A8000,
    0x00010000, 0x00010000, 0x00000000, 0x00180000, 0x00000001, 0x40800000, 0x01000010, 0x00220000,
];

const GB2312_FREQUENT_BITS: [u32; 118] = [
    0x008A0000, 0x01010000, 0x08000800, 0x09204021, 0x00200020, 0x20002482, 0x05C00000, 0x04000213,
    0x34200010, 0x00004001, 0x00008025, 0x20008000, 0x00000804, 0x10000424, 0x04028640, 0x23A60141,
    0x1100A000, 0x48001000, 0x08008004, 0x000800C0, 0x020A0800, 0x01414020, 0x01004084, 0x20008000,
    0x810C0601, 0x40204400, 0x814A09E1, 0x00400040, 0x00098320, 0x00004580, 0x47004000, 0x40000080,
    0x038B2000, 0x00000005, 0x4C800402, 0xA0C4004C, 0x0612640A, 0x00000904, 0x00052024, 0x81120001,
    0x286010C0, 0x00415002, 0x12010004, 0x92000005, 0x00200800, 0x08005480, 0x0080A000, 0x00081000,
    0x80005000, 0x86007000, 0x14000288, 0x00083100, 0x00100200, 0x00040000, 0x00400030, 0x00000100,
    0x43103000, 0x80010001, 0x04110400, 0x40400000, 0x000A0140, 0x40000002, 0x00000008, 0x00000000,
    0x00008000, 0x00010400, 0x00802000, 0x00000848, 0x00010002, 0x04420000, 0x04910210, 0x64800640,
    0x04400010, 0x01001800, 0x12000400, 0x4C300040, 0x56121080, 0x48062F97, 0x001000C7, 0x42800101,
    0x000020A4, 0x00000004, 0x80008074, 0x80000000, 0x10081300, 0x19022000, 0x00000C40, 0x04808080,
    0x40042001, 0x00202180, 0x04140102, 0x00410008, 0x82800208, 0x18189103, 0x00001145, 0x0008B41A,
    0x40801080, 0x00080010, 0x00003010, 0x00600140, 0x01412020, 0x20259000, 0x81082013, 0x50000208,
    0x00088284, 0x00400010, 0x021A0912, 0x00030004, 0x00002288, 0x04064000, 0x08900000, 0x248D4080,
    0x2212491E, 0x0001AA0A, 0x0A440400, 0x08402002, 0x84412030, 0x00000180,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_ascii() {
        let result = detect(b"plain ASCII text");
        assert_eq!(result.encoding, EncodingKind::Ascii);
        assert_eq!(result.confidence, 1.0);
    }

    #[test]
    fn detects_utf8_bom() {
        let result = detect(&[0xEF, 0xBB, 0xBF, 0xE4, 0xB8, 0xAD]);
        assert_eq!(result.encoding, EncodingKind::Utf8Bom);
        assert_eq!(result.bom_size, 3);
    }

    #[test]
    fn detects_utf8_without_bom() {
        let result = detect("繁體中文".as_bytes());
        assert_eq!(result.encoding, EncodingKind::Utf8);
        assert_eq!(result.bom_size, 0);
    }

    #[test]
    fn detects_utf16le_without_bom() {
        // Repeated U+00E9 (é).
        let data = [0xE9, 0x00, 0xE9, 0x00, 0xE9, 0x00, 0xE9, 0x00];
        assert_eq!(detect(&data).encoding, EncodingKind::Utf16Le);
    }

    #[test]
    fn detects_utf16be_without_bom() {
        // Repeated U+00E9 (é).
        let data = [0x00, 0xE9, 0x00, 0xE9, 0x00, 0xE9, 0x00, 0xE9];
        assert_eq!(detect(&data).encoding, EncodingKind::Utf16Be);
    }

    #[test]
    fn detects_big5() {
        let data = [
            0xC1, 0x63, 0xC5, 0xE9, 0xA4, 0xA4, 0xA4, 0xE5, 0xB4, 0xFA, 0xB8, 0xD5, 0xA1, 0x41,
            0xB3, 0x6F, 0xAC, 0x4F, 0xA4, 0x40, 0xAC, 0x71, 0xA5, 0xCE, 0xA8, 0xD3, 0xC0, 0xCB,
            0xAC, 0x64, 0xBD, 0x73, 0xBD, 0x58, 0xB0, 0xBB, 0xB4, 0xFA, 0xAA, 0xBA, 0xA4, 0xE5,
            0xA6, 0x72, 0xA1, 0x43, 0xA4, 0xA4, 0xA4, 0xE5, 0xA6, 0x72, 0xB2, 0xC5, 0xC0, 0xB3,
            0xB8, 0xD3, 0xA8, 0xAC, 0xB0, 0xF7, 0xA6, 0x68, 0xA1, 0x43,
        ];
        let result = detect(&data);
        assert_eq!(result.encoding, EncodingKind::Big5);
        assert!(result.confidence >= MIN_LEGACY_CONFIDENCE);
    }

    #[test]
    fn detects_gb_family_as_gb18030() {
        let data = [
            0xBC, 0xF2, 0xCC, 0xE5, 0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4, 0xA3, 0xAC,
            0xD5, 0xE2, 0xCA, 0xC7, 0xD2, 0xBB, 0xB6, 0xCE, 0xD3, 0xC3, 0xC0, 0xB4, 0xBC, 0xEC,
            0xB2, 0xE9, 0xB1, 0xE0, 0xC2, 0xEB, 0xBC, 0xEC, 0xB2, 0xE2, 0xB5, 0xC4, 0xCE, 0xC4,
            0xD7, 0xD6, 0xA1, 0xA3, 0xD6, 0xD0, 0xCE, 0xC4, 0xD7, 0xD6, 0xB7, 0xFB, 0xD3, 0xA6,
            0xB8, 0xC3, 0xD7, 0xE3, 0xB9, 0xBB, 0xB6, 0xE0, 0xA1, 0xA3,
        ];
        let result = detect(&data);
        assert_eq!(result.encoding, EncodingKind::Gb18030);
        assert!(result.confidence >= MIN_LEGACY_CONFIDENCE);
    }

    #[test]
    fn detects_shift_jis() {
        let data = [
            0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA, 0x82, 0xCC, 0x95, 0xB6, 0x8F, 0xCD, 0x82, 0xC5,
            0x82, 0xB7, 0x81, 0x42, 0x95, 0xB6, 0x8E, 0x9A, 0x83, 0x52, 0x81, 0x5B, 0x83, 0x68,
            0x82, 0xCC, 0x8C, 0x9F, 0x8F, 0x6F, 0x83, 0x65, 0x83, 0x58, 0x83, 0x67, 0x82, 0xF0,
            0x8D, 0x73, 0x82, 0xA2, 0x82, 0xDC, 0x82, 0xB7, 0x81, 0x42, 0x82, 0xB1, 0x82, 0xEA,
            0x82, 0xCD, 0x53, 0x68, 0x69, 0x66, 0x74, 0x2D, 0x4A, 0x49, 0x53, 0x82, 0xC5, 0x82,
            0xB7, 0x81, 0x42,
        ];
        assert_eq!(detect(&data).encoding, EncodingKind::ShiftJis);
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        // Overlong encoding.
        assert!(!is_valid_utf8(&[0xC0, 0xAF]));
        // UTF-16 surrogate U+D800 encoded as UTF-8.
        assert!(!is_valid_utf8(&[0xED, 0xA0, 0x80]));
        // > U+10FFFF.
        assert!(!is_valid_utf8(&[0xF4, 0x90, 0x80, 0x80]));
    }

    #[test]
    fn range_detection_is_allocation_free_and_checked() {
        let data = b"xx\xEF\xBB\xBFabc";
        let result = detect_range(data, 2, 6).unwrap();
        assert_eq!(result.encoding, EncodingKind::Utf8Bom);
        assert!(detect_range(data, usize::MAX, 1).is_none());
    }
    #[test]
    fn detects_ascii_heavy_utf16_and_utf32_boms() {
        assert_eq!(detect(b"a\0b\0c\0").encoding, EncodingKind::Utf16Le);
        assert_eq!(detect(b"\0a\0b\0c").encoding, EncodingKind::Utf16Be);
        assert_eq!(
            detect(&[0xff, 0xfe, 0, 0]).encoding,
            EncodingKind::Utf32LeBom
        );
        assert_eq!(detect(&[0, 0, 0xfe, 0xff]).bom_size, 4);
    }

    #[test]
    fn rejects_invalid_and_incomplete_legacy_sequences() {
        for (probe, lead) in [
            (probe_big5 as fn(&[u8], bool) -> f32, 0xa4),
            (probe_gb18030, 0xd6),
            (probe_shift_jis, 0x82),
        ] {
            assert_eq!(probe(&[lead], false), 0.01);
            assert_eq!(probe(&[lead, 0xff], true), 0.01);
        }
        assert!(!valid_final_state(3, false));
        assert!(valid_final_state(3, true));
        assert!(!valid_final_state(STATE_ERROR, true));
    }

    const GB_FOUR_BYTE: [u8; 4] = [0x90, 0x30, 0x81, 0x30];

    fn gb_sample(data: &[u8]) -> Option<(usize, f32)> {
        let count = data.len().min(MAX_LEGACY_SAMPLE_SIZE);
        let mut machine = CodingStateMachine::new(
            &GB18030_CLASS_TABLE,
            7,
            &GB18030_STATE_TABLE,
            &GB18030_CHAR_LEN_TABLE,
        );
        let mut distribution =
            DistributionAnalysis::new(&GB2312_FREQUENT_BITS, 3760, 0.90, get_gb2312_order);
        let signatures = feed_prober(
            &data[..count],
            count < data.len(),
            &mut machine,
            &mut distribution,
        )?;
        Some((signatures, distribution.confidence()))
    }

    #[test]
    fn gb18030_resumes_after_four_byte_signatures() {
        assert_eq!(gb_sample(&GB_FOUR_BYTE.repeat(2)), Some((2, 0.01)));
        let pairs = [0xd6, 0xd0, 0xce, 0xc4].repeat(8);
        let confidence = probe_gb18030(&pairs, false);
        assert!(confidence >= MIN_LEGACY_CONFIDENCE);
        let mixed = [&GB_FOUR_BYTE[..], &pairs, &GB_FOUR_BYTE, &pairs].concat();
        assert_eq!(gb_sample(&mixed), Some((2, confidence)));
        assert_eq!(detect(&mixed).encoding, EncodingKind::Gb18030);
        for invalid in [
            [0x81, 0x30, 0x80, 0x30],
            [0x84, 0x31, 0xa5, 0x30],
            [0xfe, 0x39, 0xfe, 0x39],
        ] {
            assert_eq!(gb_sample(&[GB_FOUR_BYTE, invalid].concat()), None);
        }
        assert_eq!(gb_sample(&[&mixed[..], &[0xff]].concat()), None);
    }

    #[test]
    fn gb18030_distinguishes_clipped_samples_from_eof() {
        for prefix_len in 1..4 {
            let mut data = vec![b'a'; MAX_LEGACY_SAMPLE_SIZE - prefix_len];
            data[..4].copy_from_slice(&GB_FOUR_BYTE);
            data.extend_from_slice(&GB_FOUR_BYTE[..prefix_len]);
            assert_eq!(gb_sample(&data), None);
            data.extend_from_slice(&GB_FOUR_BYTE[prefix_len..]);
            assert_eq!(gb_sample(&data), Some((1, 0.01)));
            data[MAX_LEGACY_SAMPLE_SIZE - 1] = 0xff;
            assert_eq!(gb_sample(&data), None);
        }
    }

    #[test]
    fn cp932_extensions_and_sample_boundary() {
        assert!(is_assigned_cp932_extension(0x87, 0x40));
        assert!(is_assigned_cp932_extension(0xfa, 0x40));
        assert!(!is_assigned_cp932_extension(0xfc, 0xfc));
        assert!(!is_assigned_cp932_extension(0x87, 0x7f));

        let mut text = [0x82, 0xb1, 0x82, 0xea, 0x82, 0xcd, 0x82, 0xc5, 0x82, 0xb7].repeat(20);

        let baseline = probe_shift_jis(&text, false);
        assert!(baseline > 0.20);

        text.extend_from_slice(&[0x87, 0x40]);
        assert_eq!(probe_shift_jis(&text, false), baseline);

        text.push(0xfa);
        assert_eq!(probe_shift_jis(&text, false), 0.01);
        assert_eq!(probe_shift_jis(&text, true), baseline);

        text.push(0x7f);
        assert_eq!(probe_shift_jis(&text, true), 0.01);
    }
}
