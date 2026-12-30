//! Private Jieba implementation maintained as part of opencc-jieba-rs.
//!
//! Use the parent crate's `OpenCC` wrappers. This module is not an external
//! jieba-rs replacement; see VENDOR_NOTES.md for integration and provenance.
//! The parent `keywords` feature enables TF-IDF and TextRank. Segmentation
//! and POS tagging are available without it.

use std::collections::HashMap;
#[cfg(feature = "keywords")]
use std::collections::HashSet;
use std::fmt;
use std::io::BufRead;

pub(crate) type FxHashMap<K, V> = HashMap<K, V, crate::rustc_hash::FxBuildHasher>;
#[cfg(feature = "keywords")]
pub(crate) type FxHashSet<K> = HashSet<K, crate::rustc_hash::FxBuildHasher>;

pub use crate::jieba_rs::errors::Error;
pub use crate::jieba_rs::hmm::HmmModel;
#[cfg(feature = "keywords")]
pub use crate::jieba_rs::keywords::textrank::TextRank;
#[cfg(feature = "keywords")]
pub use crate::jieba_rs::keywords::tfidf::TfIdf;
#[cfg(feature = "keywords")]
pub use crate::jieba_rs::keywords::{Keyword, KeywordExtract};

mod errors;
mod hmm;
#[cfg(feature = "keywords")]
mod keywords;
mod posseg;
mod trie;

// Jieba::new and `OpenCC` share the parent's embedded Hans/Hant dictionary.

use trie::CharTrie;

/// Word id sentinel for an emitted token that needs a dictionary lookup.
const NO_MATCH: i32 = i32::MIN;

/// One step of the best segmentation of a block.
#[derive(Clone, Copy)]
struct RouteEntry {
    /// Log-probability of the rest of the block from this character.
    prob: f64,
    /// Index of the character after the chosen word.
    end: usize,
    /// The chosen word's dictionary id, `NO_MATCH` for a character not in
    /// the dictionary.
    word_id: i32,
}

/// Where a token sits in its block, giving callers decoded characters and
/// byte offsets for exact dictionary lookups.
struct BlockRef<'b> {
    chars: &'b [(u32, char)],
    /// Index in `chars` of the token's first character.
    start: usize,
}

/// Initial capacity for a result vector over `sentence`: generous for a
/// short input, so that segmenting a sentence allocates once, but bounded,
/// so that a long input with few tokens does not hand back a mostly empty
/// allocation.
fn output_capacity(sentence: &str) -> usize {
    const MAX_INITIAL_CAPACITY: usize = 1 << 12;
    (sentence.len() / 2).min(MAX_INITIAL_CAPACITY)
}

/// Per-thread buffers reused across `cut` calls, so segmenting a sentence
/// allocates only its output.
#[derive(Default)]
struct Scratch {
    route: Vec<RouteEntry>,
    /// The characters of the block being segmented: byte offset within the
    /// block and value. Decoded once by the splitter and used by every
    /// later pass.
    chars: Vec<(u32, char)>,
    hmm: hmm::HmmContext,
}

/// How much of a per-thread scratch buffer is worth keeping between calls.
pub(crate) const SCRATCH_BUDGET: usize = 4 << 20;

/// Drop `buf` if it grew past `max_bytes`, so a thread that once handled a
/// huge input does not pin that memory forever.
#[inline(always)]
pub(crate) fn release_if_huge<T>(buf: &mut Vec<T>, max_bytes: usize) {
    if buf.capacity() * std::mem::size_of::<T>() > max_bytes {
        *buf = Vec::new();
    }
}

impl Scratch {
    fn release_if_huge(&mut self) {
        release_if_huge(&mut self.route, SCRATCH_BUDGET);
        release_if_huge(&mut self.chars, SCRATCH_BUDGET);
        self.hmm.release_if_huge();
    }
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
}

/// The CJK Unified Ideographs ranges other than the main block.
#[inline]
fn is_cjk_extension(c: char) -> bool {
    matches!(c,
        '\u{3400}'..='\u{4DBF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{2A6DF}'
        | '\u{2A700}'..='\u{2B73F}'
        | '\u{2B740}'..='\u{2B81F}'
        | '\u{2B820}'..='\u{2CEAF}'
        | '\u{2CEB0}'..='\u{2EBEF}'
        | '\u{2F800}'..='\u{2FA1F}'
    )
}

/// The main CJK Unified Ideographs block, tested on its own before the
/// extensions: nearly every character of ordinary text falls in it, and a
/// single range check is much cheaper than the vectorized nine-range test
/// the compiler otherwise emits.
#[inline(always)]
fn is_cjk_main(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FFF}')
}

/// Check if a character is in a CJK Unified Ideographs range.
#[inline]
fn is_cjk(c: char) -> bool {
    is_cjk_main(c) || is_cjk_extension(c)
}

/// RE_HAN_DEFAULT character class: CJK + ASCII alphanumeric + `+#&._%\-`
#[inline]
fn is_han_default(c: char) -> bool {
    if is_cjk_main(c) {
        true
    } else if c.is_ascii() {
        c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '&' | '.' | '_' | '%' | '-')
    } else {
        is_cjk_extension(c)
    }
}

/// Full mode also keeps legacy LF groups intact across chunk boundaries.
#[inline]
fn is_han_cut_all(c: char) -> bool {
    is_han_default(c) || c == '\n'
}

/// RE_SKIP_CUT_ALL: anything not in `[a-zA-Z0-9+#\n]`
#[inline]
fn is_skip_cut_all(c: char) -> bool {
    !c.is_ascii_alphanumeric() && c != '+' && c != '#' && c != '\n'
}

#[inline]
fn char_count(s: &str) -> usize {
    if s.len() >= 16 {
        bytecount::num_chars(s.as_bytes())
    } else {
        s.as_bytes().iter().filter(|&&b| (b as i8) >= -0x40).count()
    }
}

/// Iterator that splits text into matched/unmatched regions by a character classifier.
/// Matched = maximal runs where `classify(c)` is true.
/// Unmatched = everything between matched runs.
pub(crate) struct SplitByCharacterClass<'t, F> {
    text: &'t str,
    pos: usize,
    classify: F,
}

impl<'t, F: Fn(char) -> bool> SplitByCharacterClass<'t, F> {
    #[inline]
    fn new(text: &'t str, classify: F) -> Self {
        SplitByCharacterClass {
            text,
            pos: 0,
            classify,
        }
    }

    /// The next run, with each of its characters recorded in `chars` as
    /// `(byte offset within the run, char)`, so later passes over the run
    /// need not decode it again.
    #[inline]
    fn next_recording(&mut self, chars: &mut Vec<(u32, char)>) -> Option<SplitState<'t>> {
        chars.clear();
        self.advance(|offset, c| chars.push((offset as u32, c)))
    }

    #[inline]
    fn advance(&mut self, mut record: impl FnMut(usize, char)) -> Option<SplitState<'t>> {
        let text = self.text;
        if self.pos >= text.len() {
            return None;
        }

        let start = self.pos;
        let mut iter = text[start..].char_indices();
        let (_, first) = iter.next().unwrap();
        let matched = (self.classify)(first);
        record(0, first);
        let mut end = start + first.len_utf8();
        for (i, c) in iter {
            if (self.classify)(c) != matched {
                break;
            }
            record(i, c);
            end = start + i + c.len_utf8();
        }
        self.pos = end;
        let run = &text[start..end];
        Some(if matched {
            SplitState::Matched(run)
        } else {
            SplitState::Unmatched(run)
        })
    }
}

impl<'t, F: Fn(char) -> bool> Iterator for SplitByCharacterClass<'t, F> {
    type Item = SplitState<'t>;

    fn next(&mut self) -> Option<SplitState<'t>> {
        self.advance(|_, _| {})
    }
}

#[derive(Clone, Copy)]
pub(crate) enum BoundaryPolicy {
    Default,
    Full,
}

pub(crate) struct SegmentationChunk {
    pub(crate) bytes: std::ops::Range<usize>,
    pub(crate) scalar_start: usize,
}

/// Group complete tokenizer runs into chunks without changing segmentation.
pub(crate) fn segmentation_chunks(
    input: &str,
    policy: BoundaryPolicy,
    target_bytes: usize,
) -> Vec<SegmentationChunk> {
    let classify: fn(char) -> bool = match policy {
        BoundaryPolicy::Default => is_han_default,
        BoundaryPolicy::Full => is_han_cut_all,
    };
    let mut splitter = SplitByCharacterClass::new(input, classify);
    let mut chunks = Vec::new();
    let mut byte_start = 0;
    let mut scalar_start = 0;
    let mut scalar_end = 0;

    while splitter.advance(|_, _| scalar_end += 1).is_some() {
        let byte_end = splitter.pos;
        if byte_end - byte_start >= target_bytes || byte_end == input.len() {
            chunks.push(SegmentationChunk {
                bytes: byte_start..byte_end,
                scalar_start,
            });
            byte_start = byte_end;
            scalar_start = scalar_end;
        }
    }
    chunks
}

#[cfg(test)]
#[test]
fn segmentation_chunks_keep_complete_runs_and_scalar_bases() {
    let input = "甲-乙\r\n𠀀🙂C++\nabc";
    for (policy, expected) in [
        (
            BoundaryPolicy::Default,
            vec!["甲-乙", "\r\n", "𠀀", "🙂", "C++", "\n", "abc"],
        ),
        (
            BoundaryPolicy::Full,
            vec!["甲-乙", "\r", "\n𠀀", "🙂", "C++\nabc"],
        ),
    ] {
        let chunks = segmentation_chunks(input, policy, 1);
        let mut byte_start = 0;
        let mut scalar_start = 0;
        for (chunk, word) in chunks.iter().zip(&expected) {
            assert_eq!(chunk.bytes.start, byte_start);
            assert_eq!(chunk.scalar_start, scalar_start);
            assert_eq!(&input[chunk.bytes.clone()], *word);
            byte_start += word.len();
            scalar_start += word.chars().count();
        }
        assert_eq!(chunks.len(), expected.len());
        assert_eq!(byte_start, input.len());

        let coalesced = segmentation_chunks(input, policy, 8);
        assert!(coalesced.len() < chunks.len());
        assert_eq!(coalesced.last().unwrap().bytes.end, input.len());
        assert!(segmentation_chunks("", policy, 8).is_empty());
        assert_eq!(segmentation_chunks("甲乙丙丁", policy, 1).len(), 1);
    }
}

#[derive(Debug)]
pub(crate) enum SplitState<'t> {
    Unmatched(&'t str),
    Matched(&'t str),
}

#[cfg(test)]
impl<'t> SplitState<'t> {
    #[allow(dead_code)]
    fn as_str(&self) -> &'t str {
        match self {
            SplitState::Unmatched(t) => t,
            SplitState::Matched(t) => t,
        }
    }
}

/// Segmentation mode for [`Jieba::tokenize`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenizeMode {
    /// Accurate segmentation using [`Jieba::cut`].
    Default,
    /// Search mode can emit overlapping subwords before the original token.
    Search,
}

/// Borrowed token with zero-based, end-exclusive scalar and UTF-8 byte ranges.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Token<'a> {
    /// Word of the token
    pub word: &'a str,
    /// Starting Unicode scalar index of the token
    pub start: usize,
    /// Exclusive Unicode scalar end index of the token
    pub end: usize,
    /// Byte start position of the token in the original input
    pub byte_start: usize,
    /// Byte end position of the token in the original input
    pub byte_end: usize,
}

/// Tagged token with zero-based, end-exclusive scalar and UTF-8 byte ranges.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tag<'a> {
    /// Word
    pub word: &'a str,
    /// Dictionary POS tag (possibly empty) or a guess for an unknown word.
    pub tag: &'a str,
    /// Starting Unicode scalar index of the word in the original input
    pub start: usize,
    /// Exclusive Unicode scalar end index of the word in the original input
    pub end: usize,
    /// Byte start position of the word in the original input
    pub byte_start: usize,
    /// Byte end position of the word in the original input
    pub byte_end: usize,
}

#[derive(Debug, Clone, Copy)]
struct Record {
    freq: usize,
    /// Index into `Jieba::tags`.
    tag: u32,
}

/// Jieba segmentation
#[derive(Clone)]
pub struct Jieba {
    records: Vec<Record>,
    /// `ln(freq)` of each record, kept apart from `records` so the route
    /// calculation touches a dense `f64` array rather than whole records.
    log_freqs: Vec<f64>,
    /// Distinct POS tags; records refer to them by index. A dictionary has
    /// only a few dozen tags, so this replaces one heap string per word.
    tags: Vec<Box<str>>,
    tag_ids: FxHashMap<Box<str>, u32>,
    trie: CharTrie,
    total: u128,
    log_total: f64,
    hmm_model: Option<HmmModel>,
}

impl fmt::Debug for Jieba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Jieba")
            .field("records_len", &self.records.len())
            .field("total_freq", &self.total)
            .finish()
    }
}

impl Default for Jieba {
    fn default() -> Self {
        Jieba::new()
    }
}

impl Jieba {
    /// Creates a tokenizer with an empty dictionary and the built-in HMM.
    pub fn empty() -> Self {
        Jieba {
            records: Vec::new(),
            log_freqs: Vec::new(),
            tags: Vec::new(),
            tag_ids: FxHashMap::default(),
            trie: CharTrie::new(),
            total: 0,
            log_total: 0.0f64.ln(),
            hmm_model: None,
        }
    }

    // pub fn new() -> Self { Self::empty() }
    /// Creates a Jieba instance using `OpenCC`'s embedded Chinese dictionary.
    ///
    /// Uses the same embedded data as [`crate::OpenCC::new`] to build an independent tokenizer.
    /// No separate `jieba.dict` is embedded.
    ///
    /// Available in every feature configuration.
    ///
    /// # Panics
    ///
    /// Panics if decoding or loading the embedded dictionary fails.
    pub fn new() -> Self {
        let bytes = crate::zstd::decompress(crate::opencc::DICT_HANS_HANT_ZSTD)
            .expect("failed to decompress embedded OpenCC dictionary");

        let mut reader = std::io::Cursor::new(bytes);

        Self::with_dict(&mut reader)
            .expect("failed to initialize Jieba with embedded OpenCC dictionary")
    }

    /// Creates a tokenizer from `dict` using the format and errors of [`Self::load_dict`].
    pub fn with_dict<R: BufRead>(dict: &mut R) -> Result<Self, Error> {
        let mut instance = Self::empty();
        // A failed constructor drops its private instance, so it can stream
        // entries directly without staging the embedded lexicon.
        Self::read_dict(dict, |word, freq, tag| {
            instance.load_entry(word, freq, tag);
        })?;
        instance.finish_load();
        Ok(instance)
    }

    /// Sets a custom [`HmmModel`] for segmentation.
    ///
    /// When set, the custom model is used instead of the compile-time embedded model
    /// for HMM-based segmentation of out-of-vocabulary words.
    ///
    /// This setting affects segmentation. POS guesses use a separate model.
    pub fn set_hmm_model(&mut self, model: HmmModel) {
        self.hmm_model = Some(model);
    }

    /// Clears dictionary entries and tags, retaining the configured HMM model.
    ///
    /// The trie and total frequency reset to their empty state.
    pub fn clear(&mut self) {
        self.records.clear();
        self.log_freqs.clear();
        self.tags.clear();
        self.tag_ids.clear();
        self.trie = CharTrie::new();
        self.total = 0;
        self.update_log_total();
    }

    /// Registers a new word or updates an existing frequency, returning the frequency used.
    /// An empty word returns zero. Omitting the tag preserves it. An explicit empty tag clears it.
    ///
    /// An omitted `freq` uses [`Self::suggest_freq`].
    ///
    /// `tag` defaults to `""` for new words.
    pub fn add_word(&mut self, word: &str, freq: Option<usize>, tag: Option<&str>) -> usize {
        if word.is_empty() {
            return 0;
        }
        let freq = freq.unwrap_or_else(|| self.suggest_freq(word));

        match self.trie.get(word) {
            Some(word_id) => {
                let old_freq = self.records[word_id as usize].freq;
                self.update_record(word_id as usize, freq, tag);

                self.total += freq as u128;
                self.total -= old_freq as u128;
            }
            None => {
                self.push_record(word, freq, tag.unwrap_or(""));
                self.total += freq as u128;
            }
        };
        self.update_log_total();

        freq
    }

    #[inline]
    fn update_record(&mut self, word_id: usize, freq: usize, tag: Option<&str>) {
        if let Some(tag) = tag {
            self.records[word_id].tag = self.intern_tag(tag);
        }
        self.records[word_id].freq = freq;
        self.log_freqs[word_id] = (freq as f64).ln();
    }

    #[inline]
    fn intern_tag(&mut self, tag: &str) -> u32 {
        if let Some(&id) = self.tag_ids.get(tag) {
            return id;
        }
        let id = self.tags.len() as u32;
        self.tags.push(tag.into());
        self.tag_ids.insert(tag.into(), id);
        id
    }

    /// Append a word the dictionary does not contain yet.
    #[inline]
    fn push_record(&mut self, word: &str, freq: usize, tag: &str) {
        let word_id = self.records.len() as i32;
        let tag = self.intern_tag(tag);
        self.records.push(Record { freq, tag });
        self.log_freqs.push((freq as f64).ln());
        self.trie.insert(word, word_id);
    }

    fn load_entry(&mut self, word: &str, freq: usize, tag: Option<&str>) {
        match self.trie.get(word) {
            Some(id) => self.update_record(id as usize, freq, tag),
            None => self.push_record(word, freq, tag.unwrap_or("")),
        }
    }

    fn finish_load(&mut self) {
        self.total = self.records.iter().map(|n| n.freq as u128).sum();
        self.update_log_total();
    }

    /// Checks for an exact dictionary entry, including zero-frequency entries.
    ///
    /// # Arguments
    ///
    /// * `word` - The word to check.
    ///
    /// # Returns
    ///
    /// * `bool` - Whether the word exists in the dictionary.
    pub fn has_word(&self, word: &str) -> bool {
        self.trie.get(word).is_some()
    }

    /// Loads a dictionary by adding entries to the existing dictionary rather than resetting it.
    ///
    /// This function reads from a `BufRead` source, parsing each line as a dictionary entry. Each entry
    /// uses whitespace-separated `word freq [tag]` fields. Explicit zero is valid.
    /// Duplicate words take the last frequency and last supplied tag.
    /// Blank lines and extra fields are ignored.
    /// A read or parse error leaves the dictionary unchanged.
    ///
    /// # Type Parameters
    ///
    /// * `R`: A type that implements the `BufRead` trait, used for reading lines from the dictionary.
    ///
    /// # Arguments
    ///
    /// * `dict` - A mutable reference to a `BufRead` source containing the dictionary entries.
    ///
    /// # Returns
    ///
    /// * `Result<(), Error>` - Returns `Ok(())` if the dictionary is successfully loaded; otherwise,
    ///   returns an error describing what went wrong.
    ///
    /// # Errors
    ///
    /// This function will return an error if:
    /// * There is an issue reading from the provided `BufRead` source.
    /// * The second field is missing or fails to parse as `usize`.
    pub fn load_dict<R: BufRead>(&mut self, dict: &mut R) -> Result<(), Error> {
        // Store pending words and tags together to avoid allocating per entry.
        let mut text = String::new();
        let mut entries = Vec::new();
        Self::read_dict(dict, |word, freq, tag| {
            let word_start = text.len();
            text.push_str(word);
            let tag_start = text.len();
            let tag_range = tag.map(|tag| {
                text.push_str(tag);
                tag_start..text.len()
            });
            entries.push((word_start..tag_start, tag_range, freq));
        })?;
        for (word, tag, freq) in entries {
            self.load_entry(&text[word], freq, tag.map(|range| &text[range]));
        }
        self.finish_load();
        Ok(())
    }

    fn read_dict(
        dict: &mut impl BufRead,
        mut entry: impl FnMut(&str, usize, Option<&str>),
    ) -> Result<(), Error> {
        let mut buf = String::new();
        let mut line_no = 0;
        while dict.read_line(&mut buf)? > 0 {
            line_no += 1;
            let mut iter = buf.split_whitespace();
            if let Some(word) = iter.next() {
                let x = iter.next().ok_or_else(|| {
                    Error::InvalidDictEntry(format!("line {line_no} `{buf}` missing frequency"))
                })?;
                let freq = x.parse::<usize>().map_err(|e| {
                    Error::InvalidDictEntry(format!(
                        "line {line_no} `{buf}` frequency {x} is not a valid integer: {e}"
                    ))
                })?;
                entry(word, freq, iter.next());
            }
            buf.clear();
        }
        Ok(())
    }

    #[inline]
    fn update_log_total(&mut self) {
        self.log_total = (self.total as f64).ln();
    }

    fn get_word_freq(&self, word: &str, default: usize) -> usize {
        match self.trie.get(word) {
            Some(word_id) => self.records[word_id as usize].freq,
            None => default,
        }
    }

    /// Estimates a frequency for `segment` from its segmentation with HMM disabled.
    pub fn suggest_freq(&self, segment: &str) -> usize {
        let logtotal = self.log_total;
        let logfreq = self.cut(segment, false).iter().fold(0f64, |freq, token| {
            freq + (self.get_word_freq(token.word, 1) as f64).ln() - logtotal
        });
        std::cmp::max(
            ((logfreq + logtotal).exp() as usize).saturating_add(1),
            self.get_word_freq(segment, 1),
        )
    }

    /// Byte offset of character `idx` of `block`, or the block's length
    /// for the index past its last character.
    #[inline(always)]
    fn byte_at(block: &str, chars: &[(u32, char)], idx: usize) -> usize {
        chars
            .get(idx)
            .map_or(block.len(), |&(offset, _)| offset as usize)
    }

    /// Score Trie matches from the last position to the first so each match
    /// leads to a suffix whose best route is already known.
    fn calc(&self, chars: &[(u32, char)], route: &mut Vec<RouteEntry>) {
        let n = chars.len();

        // Every entry read below is either written first (the loop runs from
        // the end) or is the sentinel at `n`, so stale contents from a
        // previous block are never observed and need not be cleared.
        let end_entry = |end| RouteEntry {
            prob: 0.0,
            end,
            word_id: NO_MATCH,
        };
        if n + 1 > route.len() {
            route.resize(n + 1, end_entry(0));
        }
        route[n] = end_entry(n);

        // An empty or all-zero dictionary uses only frequency-1 fallbacks.
        let logtotal = self.log_total.max(0.0);
        let log1 = 0.0f64 - logtotal; // ln(1) - logtotal, precomputed for freq=1 case
        for idx in (0..n).rev() {
            if let Some(ahead) = idx.checked_sub(trie::LOOKAHEAD) {
                self.trie.prefetch_second_step(chars, ahead);
            }
            let mut best: Option<RouteEntry> = None;
            self.trie.for_each_prefix_at(chars, idx, |end, word_id| {
                let log_freq = self.log_freqs[word_id as usize];
                if log_freq == f64::NEG_INFINITY {
                    return;
                }
                let prob = log_freq - logtotal + route[end].prob;

                if let Some(b) = best {
                    if prob > b.prob || (prob == b.prob && end > b.end) {
                        best = Some(RouteEntry { prob, end, word_id });
                    }
                } else {
                    best = Some(RouteEntry { prob, end, word_id });
                }
            });

            route[idx] = best.unwrap_or_else(|| RouteEntry {
                prob: log1 + route[idx + 1].prob,
                end: idx + 1,
                word_id: NO_MATCH,
            });
        }
    }

    /// Push dictionary matches and uncovered scalars in position order.
    fn cut_all_tokens<'a, const ASCII: bool>(
        &self,
        block: &'a str,
        chars: &[(u32, char)],
        base: usize,
        block_unicode_start: usize,
        tokens: &mut Vec<Token<'a>>,
    ) {
        let byte_offset_in_sentence = block.as_ptr() as usize - base;
        let emit = |tokens: &mut Vec<Token<'a>>, start, end| {
            let from = Self::byte_at(block, chars, start);
            let to = Self::byte_at(block, chars, end);
            tokens.push(Token {
                word: &block[from..to],
                start: block_unicode_start + start,
                end: block_unicode_start + end,
                byte_start: byte_offset_in_sentence + from,
                byte_end: byte_offset_in_sentence + to,
            });
        };
        // Uncovered ASCII groups wait until the next match or separator.
        let mut covered = 0;
        let mut pos = 0;
        while pos < chars.len() {
            self.trie.prefetch_second_step(chars, pos + trie::LOOKAHEAD);
            let ch = chars[pos].1;
            let mut longest = pos;
            self.trie.for_each_prefix_at(chars, pos, |end, _| {
                if ASCII
                    && chars[end - 1].1.is_ascii_alphanumeric()
                    && end < chars.len()
                    && chars[end].1.is_ascii_alphanumeric()
                {
                    return;
                }
                if ASCII && pos > covered {
                    emit(tokens, covered, pos);
                    covered = pos;
                }
                emit(tokens, pos, end);
                longest = end;
            });
            if longest > pos {
                covered = covered.max(longest);
            } else if pos >= covered && (!ASCII || is_skip_cut_all(ch)) {
                if ASCII && pos > covered {
                    emit(tokens, covered, pos);
                }
                emit(tokens, pos, pos + 1);
                covered = pos + 1;
            }
            pos += 1;
            if ASCII && ch.is_ascii_alphanumeric() {
                while pos < chars.len() && chars[pos].1.is_ascii_alphanumeric() {
                    pos += 1;
                }
            }
        }
        if ASCII && covered < chars.len() {
            emit(tokens, covered, chars.len());
        }
    }

    /// Emit the word spanning characters `x..y` of `block` with `word_id`.
    #[inline(always)]
    fn emit_span<'a>(
        block: &'a str,
        chars: &[(u32, char)],
        x: usize,
        y: usize,
        word_id: i32,
        words: &mut impl FnMut(&'a str, i32, usize, usize),
    ) {
        let word = &block[Self::byte_at(block, chars, x)..Self::byte_at(block, chars, y)];
        words(word, word_id, y - x, x);
    }

    /// Segment `block` and emit its words. What the best route leaves as
    /// single characters is joined: a run of ASCII alphanumerics into one
    /// word, and with `HMM` any other run through `cut_unjoined_run`.
    fn cut_route<'a, const HMM: bool>(
        &self,
        block: &'a str,
        chars: &[(u32, char)],
        words: &mut impl FnMut(&'a str, i32, usize, usize),
        route: &mut Vec<RouteEntry>,
        hmm_context: &mut hmm::HmmContext,
    ) {
        self.calc(chars, route);
        let n = chars.len();
        let mut x = 0;
        let mut left: Option<usize> = None;

        while x < n {
            let RouteEntry {
                end: y, word_id, ..
            } = route[x];

            if y - x == 1 && (HMM || chars[x].1.is_ascii_alphanumeric()) {
                if left.is_none() {
                    left = Some(x);
                }
            } else {
                if let Some(start) = left {
                    self.cut_run::<HMM>(block, chars, route, start, x, words, hmm_context);
                    left = None;
                }
                Self::emit_span(block, chars, x, y, word_id, words);
            }
            x = y;
        }

        if let Some(start) = left {
            self.cut_run::<HMM>(block, chars, route, start, n, words, hmm_context);
        }
    }

    /// Emit the run of single characters the route left unjoined at
    /// characters `x..y` of `block`: without `HMM` it is a run of ASCII
    /// alphanumerics and becomes one word, whose id is known only when it
    /// is a single character the route looked up.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn cut_run<'a, const HMM: bool>(
        &self,
        block: &'a str,
        chars: &[(u32, char)],
        route: &[RouteEntry],
        x: usize,
        y: usize,
        words: &mut impl FnMut(&'a str, i32, usize, usize),
        hmm_context: &mut hmm::HmmContext,
    ) {
        if HMM {
            self.cut_unjoined_run(block, chars, route, x, y, words, hmm_context);
        } else {
            let id = if y - x == 1 {
                route[x].word_id
            } else {
                NO_MATCH
            };
            Self::emit_span(block, chars, x, y, id, words);
        }
    }

    /// For a multi-character run left unjoined by the route, use the HMM
    /// only if the whole run is absent from the dictionary.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn cut_unjoined_run<'a>(
        &self,
        block: &'a str,
        chars: &[(u32, char)],
        route: &[RouteEntry],
        x: usize,
        y: usize,
        words: &mut impl FnMut(&'a str, i32, usize, usize),
        hmm_context: &mut hmm::HmmContext,
    ) {
        if y - x == 1 {
            Self::emit_span(block, chars, x, y, route[x].word_id, words);
            return;
        }
        if self
            .trie
            .get_chars(chars[x..y].iter().map(|&(_, c)| c))
            .is_none()
        {
            self.hmm_cut(block, chars, x, y, words, hmm_context);
        } else {
            // Each character is a route step of its own, so its id is known.
            let mut x = x;
            while x < y {
                let RouteEntry {
                    end: next, word_id, ..
                } = route[x];
                Self::emit_span(block, chars, x, next, word_id, words);
                x = next;
            }
        }
    }

    /// Cut characters `x..y` of `block` with the HMM.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn hmm_cut<'a>(
        &self,
        block: &'a str,
        chars: &[(u32, char)],
        x: usize,
        y: usize,
        words: &mut impl FnMut(&'a str, i32, usize, usize),
        hmm_context: &mut hmm::HmmContext,
    ) {
        let run = &chars[x..y];
        let mut x = x;
        let mut words = |word: &'a str| {
            let count = char_count(word);
            words(word, NO_MATCH, count, x);
            x += count;
        };
        if let Some(ref model) = self.hmm_model {
            hmm::cut_with_allocated_memory(block, run, &mut words, model, hmm_context);
        } else {
            hmm::cut_with_allocated_memory(
                block,
                run,
                &mut words,
                &hmm::builtin_hmm(),
                hmm_context,
            );
        }
    }

    /// Create a Token for a word of `char_count` characters, advancing the
    /// tracked Unicode offset past it.
    #[inline]
    fn make_token_incremental<'a>(
        word: &'a str,
        base: usize,
        unicode_offset: &mut usize,
        char_count: usize,
    ) -> Token<'a> {
        let ptr = word.as_ptr() as usize;
        debug_assert!(ptr >= base, "word is not a subslice of sentence");
        let byte_start = ptr - base;
        let byte_end = byte_start + word.len();
        let start = *unicode_offset;
        *unicode_offset = start + char_count;
        Token {
            word,
            start,
            end: *unicode_offset,
            byte_start,
            byte_end,
        }
    }

    /// Segment `sentence` and hand each token to `emit` in order, along with
    /// its dictionary id when the segmentation looked the word up
    /// (`NO_MATCH` otherwise, which does not mean the word is unknown); and
    /// for a token cut from a dictionary block, where it sits in that block.
    fn cut_each<'a>(
        &self,
        sentence: &'a str,
        hmm: bool,
        mut emit: impl FnMut(Token<'a>, i32, Option<BlockRef<'_>>),
    ) {
        let base = sentence.as_ptr() as usize;
        let mut unicode_offset = 0;

        SCRATCH.with(|scratch| {
            let mut scratch = scratch.borrow_mut();
            let Scratch {
                route,
                chars,
                hmm: hmm_context,
            } = &mut *scratch;
            let mut splitter = SplitByCharacterClass::new(sentence, is_han_default);

            while let Some(state) = splitter.next_recording(chars) {
                match state {
                    SplitState::Matched(block) => {
                        assert!(!block.is_empty());

                        let chars: &[(u32, char)] = chars;
                        let mut sink =
                            |word: &'a str, word_id: i32, char_count: usize, start: usize| {
                                emit(
                                    Self::make_token_incremental(
                                        word,
                                        base,
                                        &mut unicode_offset,
                                        char_count,
                                    ),
                                    word_id,
                                    Some(BlockRef { chars, start }),
                                );
                            };
                        if hmm {
                            self.cut_route::<true>(block, chars, &mut sink, route, hmm_context);
                        } else {
                            self.cut_route::<false>(block, chars, &mut sink, route, hmm_context);
                        }
                    }
                    SplitState::Unmatched(block) => {
                        assert!(!block.is_empty());

                        let mut i = 0;
                        while let Some(&(offset, c)) = chars.get(i) {
                            let offset = offset as usize;
                            // Group \r\n as a single token, otherwise emit each char
                            let (word, count) =
                                if c == '\r' && matches!(chars.get(i + 1), Some(&(_, '\n'))) {
                                    (&block[offset..offset + 2], 2)
                                } else {
                                    (&block[offset..offset + c.len_utf8()], 1)
                                };
                            i += count;
                            emit(
                                Self::make_token_incremental(
                                    word,
                                    base,
                                    &mut unicode_offset,
                                    count,
                                ),
                                NO_MATCH,
                                None,
                            );
                        }
                    }
                }
            }
            scratch.release_if_huge();
        });
    }

    /// Emit each word and its Unicode length while segmentation scratch is borrowed.
    /// The callback must not call a segmentation method on this thread.
    // Keyword extractors retain borrowed words after the callback returns.
    //noinspection RsNeedlessLifetimes
    pub(crate) fn cut_words<'a>(
        &self,
        sentence: &'a str,
        hmm: bool,
        mut emit: impl FnMut(&'a str, usize),
    ) {
        self.cut_each(sentence, hmm, |token, _, _| {
            emit(token.word, token.end - token.start);
        });
    }

    /// Segments `sentence` into ordered borrowed tokens using dictionary frequencies.
    /// `hmm` enables model-based splitting of eligible unknown runs.
    ///
    /// # Arguments
    ///
    /// `sentence`: input text
    ///
    /// `hmm`: enable HMM or not
    pub fn cut<'a>(&self, sentence: &'a str, hmm: bool) -> Vec<Token<'a>> {
        let mut tokens = Vec::with_capacity(output_capacity(sentence));
        self.cut_each(sentence, hmm, |token, _, _| tokens.push(token));
        tokens
    }

    /// Emits overlapping dictionary matches, including mixed ASCII/CJK words.
    /// ASCII alphanumeric runs are indivisible. Uncovered CJK scalars stand alone.
    /// Other runs use full-mode grouping, with HMM disabled.
    ///
    /// # Arguments
    ///
    /// `sentence`: input text
    pub fn cut_all<'a>(&self, sentence: &'a str) -> Vec<Token<'a>> {
        let base = sentence.as_ptr() as usize;
        let mut unicode_offset = 0;

        let mut tokens = Vec::with_capacity(output_capacity(sentence));

        SCRATCH.with(|scratch| {
            let mut scratch = scratch.borrow_mut();
            let Scratch { chars, .. } = &mut *scratch;
            let mut splitter = SplitByCharacterClass::new(sentence, is_han_cut_all);

            loop {
                chars.clear();
                let mut has_ascii = false;
                let Some(state) = splitter.advance(|offset, ch| {
                    has_ascii |= ch.is_ascii();
                    chars.push((offset as u32, ch));
                }) else {
                    break;
                };
                match state {
                    SplitState::Matched(block) => {
                        assert!(!block.is_empty());
                        let block_unicode_start = unicode_offset;
                        unicode_offset += chars.len();
                        // Keep ASCII boundary checks out of the CJK-only trie walk.
                        if has_ascii {
                            self.cut_all_tokens::<true>(
                                block,
                                chars,
                                base,
                                block_unicode_start,
                                &mut tokens,
                            );
                        } else {
                            self.cut_all_tokens::<false>(
                                block,
                                chars,
                                base,
                                block_unicode_start,
                                &mut tokens,
                            );
                        }
                    }
                    SplitState::Unmatched(block) => {
                        assert!(!block.is_empty());
                        for i in 0..chars.len() {
                            let word = &block[Self::byte_at(block, chars, i)
                                ..Self::byte_at(block, chars, i + 1)];
                            tokens.push(Self::make_token_incremental(
                                word,
                                base,
                                &mut unicode_offset,
                                1,
                            ));
                        }
                    }
                }
            }
            scratch.release_if_huge();
        });
        tokens
    }

    /// Extends [`Self::cut`] with overlapping dictionary subwords and identifier parts.
    ///
    /// # Arguments
    ///
    /// `sentence`: input text
    ///
    /// `hmm`: enable HMM or not
    pub fn cut_for_search<'a>(&self, sentence: &'a str, hmm: bool) -> Vec<Token<'a>> {
        let mut new_words = Vec::with_capacity(output_capacity(sentence));
        self.cut_each(sentence, hmm, |token, _, block| {
            // An alphanumeric token joined by connectors is a compound in the
            // same sense as a multi-word Chinese term, so search mode offers
            // its parts too: `WES-5.4.5` is findable as `WES` and `5.4.5` as
            // well as whole. Without this, making `cut` keep such tokens whole
            // would cost the recall the parts used to provide.
            if token
                .word
                .as_bytes()
                .iter()
                .any(|&b| hmm::is_skip_connector(b))
            {
                let mut byte_start = token.byte_start;
                let mut start = token.start;
                for part in token.word.split(hmm::is_skip_connector_char) {
                    // Only parts that could be searched on their own: a purely
                    // numeric fragment of a version or part number (the `6` of
                    // `3.6.3`) is noise, and so is a single character.
                    let end = start + char_count(part);
                    if part.len() >= 2 && part.bytes().any(|b| b.is_ascii_alphabetic()) {
                        new_words.push(Token {
                            word: part,
                            start,
                            end,
                            byte_start,
                            byte_end: byte_start + part.len(),
                        });
                    }
                    byte_start += part.len() + 1;
                    start = end + 1;
                }
            }
            // Use the block's decoded characters and byte offsets for exact
            // dictionary lookups. Outside a dictionary block, a token is a
            // single character or `\r\n` and has no such substrings.
            let Some(BlockRef { chars, start: x }) = block else {
                new_words.push(token);
                return;
            };
            let word = token.word;
            let char_count = token.end - token.start;
            // Byte offset within `word` of its `k`th character.
            let rel = |k: usize| {
                if k == char_count {
                    word.len()
                } else {
                    (chars[x + k].0 - chars[x].0) as usize
                }
            };
            let mut push_gram = |i: usize, len: usize| {
                let gram_chars = chars[x + i..x + i + len].iter().map(|&(_, c)| c);
                if self.trie.get_chars(gram_chars).is_some() {
                    let gram = &word[rel(i)..rel(i + len)];
                    let byte_start = token.byte_start + rel(i);
                    new_words.push(Token {
                        word: gram,
                        start: token.start + i,
                        end: token.start + i + len,
                        byte_start,
                        byte_end: byte_start + gram.len(),
                    });
                }
            };
            if char_count > 2 {
                for i in 0..char_count - 1 {
                    push_gram(i, 2);
                }
            }
            if char_count > 3 {
                for i in 0..char_count - 2 {
                    push_gram(i, 3);
                }
            }
            new_words.push(token);
        });
        new_words
    }

    /// Returns borrowed [`Token`] records for [`Self::cut`] or [`Self::cut_for_search`].
    ///
    /// # Arguments
    ///
    /// `sentence`: input text
    ///
    /// `mode`: tokenize mode
    ///
    /// `hmm`: enable HMM or not
    pub fn tokenize<'a>(&self, sentence: &'a str, mode: TokenizeMode, hmm: bool) -> Vec<Token<'a>> {
        match mode {
            TokenizeMode::Default => self.cut(sentence, hmm),
            TokenizeMode::Search => self.cut_for_search(sentence, hmm),
        }
    }

    /// Returns [`Tag`] records with words borrowed from `sentence` and labels
    /// borrowed from the tokenizer or static fallback strings.
    /// `hmm` controls segmentation. Unknown words receive guessed tags.
    ///
    /// # Arguments
    ///
    /// `sentence`: input text
    ///
    /// `hmm`: enable HMM or not
    pub fn tag<'a>(&'a self, sentence: &'a str, hmm: bool) -> Vec<Tag<'a>> {
        let mut tags = Vec::with_capacity(output_capacity(sentence));
        self.tag_each(sentence, hmm, |tag| tags.push(tag));
        tags
    }

    /// Tag `sentence` and hand each tagged word to `emit` in order, for
    /// callers that consume the tags as they come. `emit` runs while the
    /// segmentation scratch is borrowed, so it must not segment.
    #[allow(dead_code)]
    pub(crate) fn tag_each<'a>(
        &'a self,
        sentence: &'a str,
        hmm: bool,
        mut emit: impl FnMut(Tag<'a>),
    ) {
        self.cut_each(sentence, hmm, |token, word_id, block| {
            let word = token.word;
            let word_id = if word_id != NO_MATCH {
                Some(word_id)
            } else if let Some(BlockRef { chars, start }) = block {
                let end = start + (token.end - token.start);
                self.trie
                    .get_chars(chars[start..end].iter().map(|&(_, c)| c))
            } else {
                self.trie.get(word)
            };
            let tag = match word_id {
                Some(word_id) => &self.tags[self.records[word_id as usize].tag as usize],
                None => self.guess_tag(word),
            };
            emit(Tag {
                word,
                tag,
                start: token.start,
                end: token.end,
                byte_start: token.byte_start,
                byte_end: token.byte_end,
            });
        });
    }

    /// Tag an emitted word using the same dictionary match or OOV guess as
    /// `tag_each`. This lookup does not borrow segmentation scratch.
    #[cfg(feature = "keywords")]
    pub(crate) fn tag_of(&self, word: &str) -> &str {
        match self.trie.get(word) {
            Some(id) => &self.tags[self.records[id as usize].tag as usize],
            None => self.guess_tag(word),
        }
    }

    /// Guess the POS tag for an OOV word.
    ///
    /// For CJK words, uses the posseg HMM model (when available) to predict the tag.
    /// For ASCII words, uses simple heuristics (digits → "m", alpha → "eng", else → "x").
    fn guess_tag(&self, word: &str) -> &'static str {
        let mut eng = 0;
        let mut m = 0;
        for chr in word.chars() {
            if chr.is_ascii_alphanumeric() {
                eng += 1;
                if chr.is_ascii_digit() {
                    m += 1;
                }
            }
        }
        if eng > 0 {
            return if eng == m { "m" } else { "eng" };
        }

        {
            // Only use posseg HMM for words containing CJK characters
            if word.chars().any(is_cjk) {
                return posseg::guess_tag(word);
            }
        }

        "x"
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn equal_scores_choose_the_longer_overlapping_word() {
        let lexicon = "和 2\n尚 5\n和尚 1\n";
        let mut jieba = Jieba::with_dict(&mut lexicon.as_bytes()).unwrap();
        // Use exactly representable scores to keep this a tie on all targets.
        jieba.log_total = 4.0;
        jieba.log_freqs.copy_from_slice(&[3.0, 3.0, 2.0]);
        assert_eq!(words(&jieba, "和尚", false), ["和尚"]);
    }

    #[test]
    fn zero_frequency_grams_keep_membership_in_search_and_exhaustive_cuts() {
        let lexicon = "𠀀中華國 100 whole\n中華 0 short\n𠀀中華 0 prefix\n";
        let jieba = Jieba::with_dict(&mut lexicon.as_bytes()).unwrap();
        let sentence = "𠀀中華國";
        assert_eq!(words(&jieba, sentence, false), [sentence]);
        let hits = |tokens: Vec<Token<'_>>| {
            tokens
                .into_iter()
                .map(|token| {
                    (
                        token.word.to_owned(),
                        token.start,
                        token.end,
                        token.byte_start,
                        token.byte_end,
                    )
                })
                .collect::<Vec<_>>()
        };
        let short = ("中華".into(), 1, 3, 4, 10);
        let prefix = ("𠀀中華".into(), 0, 3, 0, 10);
        let whole = (sentence.into(), 0, 4, 0, 13);
        assert_eq!(
            hits(jieba.cut_for_search(sentence, false)),
            [short.clone(), prefix.clone(), whole.clone()]
        );
        assert_eq!(hits(jieba.cut_all(sentence)), [prefix, whole, short]);
        assert_eq!(words(&jieba, "中華", true), ["中", "華"]);
    }

    fn words<'a>(jieba: &Jieba, text: &'a str, hmm: bool) -> Vec<&'a str> {
        jieba.cut(text, hmm).into_iter().map(|t| t.word).collect()
    }

    #[test]
    fn cut_all_fills_only_uncovered_cjk_scalars() {
        let lexicon = "中國人 9 n\n中國 8 n\n國 4 n\n𠀁華 7 n\n";
        let jieba = Jieba::with_dict(&mut lexicon.as_bytes()).unwrap();
        let actual: Vec<_> = jieba
            .cut_all("A𠀀中國人龘𠀁華𠀂!B")
            .into_iter()
            .map(|t| (t.word, t.start, t.end, t.byte_start, t.byte_end))
            .collect();
        assert_eq!(
            actual,
            [
                ("A", 0, 1, 0, 1),
                ("𠀀", 1, 2, 1, 5),
                ("中國", 2, 4, 5, 11),
                ("中國人", 2, 5, 5, 14),
                ("國", 3, 4, 8, 11),
                ("龘", 5, 6, 14, 17),
                ("𠀁華", 6, 8, 17, 24),
                ("𠀂", 8, 9, 24, 28),
                ("!", 9, 10, 28, 29),
                ("B", 10, 11, 29, 30),
            ]
        );
        let empty: Vec<_> = Jieba::empty()
            .cut_all("甲𠀀")
            .into_iter()
            .map(|t| t.word)
            .collect();
        assert_eq!(empty, ["甲", "𠀀"]);
    }

    #[test]
    fn dictionary_load_is_atomic_on_parse_and_read_errors() {
        use std::io::{BufReader, Read};

        let mut jieba = Jieba::with_dict(&mut "中國 10 ns\n華 4 n\n".as_bytes()).unwrap();
        let prefix = "中國 99 ignored\n華語 80 new_tag\n";
        let before = jieba.clone();
        let malformed = format!("{prefix}\n壞 nope\n");
        let error = jieba.load_dict(&mut malformed.as_bytes()).unwrap_err();
        assert!(matches!(error, Error::InvalidDictEntry(ref msg)
            if msg.starts_with("line 4 `壞 nope\n` frequency nope is not a valid integer: ")));

        let missing = format!("{prefix}壞\n");
        assert!(Jieba::with_dict(&mut missing.as_bytes()).is_err());
        assert!(jieba.load_dict(&mut missing.as_bytes()).is_err());

        struct FailingReader;
        impl Read for FailingReader {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("injected read failure"))
            }
        }
        let mut reader = BufReader::new(prefix.as_bytes().chain(FailingReader));
        let error = jieba.load_dict(&mut reader).unwrap_err();
        assert!(matches!(error, Error::Io(ref err) if err.to_string() == "injected read failure"));

        let invalid_utf8 = [prefix.as_bytes(), b"\xff\n"].concat();
        let error = jieba.load_dict(&mut invalid_utf8.as_slice()).unwrap_err();
        assert!(
            matches!(error, Error::Io(ref err) if err.kind() == std::io::ErrorKind::InvalidData)
        );

        assert_eq!(jieba.total, before.total);
        assert_eq!(jieba.log_total, before.log_total);
        assert_eq!(jieba.log_freqs, before.log_freqs);
        assert_eq!(jieba.tags, before.tags);
        assert_eq!(jieba.tag_ids, before.tag_ids);
        assert!(!jieba.has_word("華語"));
        assert_eq!(jieba.tag("中國華語", true), before.tag("中國華語", true));

        let valid = format!("{prefix}華語 40 ignored\n廣東 7 new_tag\n零 0\n");
        jieba.load_dict(&mut valid.as_bytes()).unwrap();
        assert_eq!(jieba.total, 150);
        assert_eq!(jieba.get_word_freq("華語", 0), 40);
        assert!(jieba.has_word("零"));
        assert_eq!(jieba.get_word_freq("零", 1), 0);
        assert_eq!(
            jieba
                .tag("中國華語廣東", false)
                .iter()
                .map(|t| t.tag)
                .collect::<Vec<_>>(),
            ["ignored", "ignored", "new_tag"]
        );
        assert!(jieba.tag_ids.contains_key("ignored"));
        jieba.add_word("中國", Some(1), None);
        assert_eq!(jieba.total, 52);
    }

    #[test]
    fn rare_hmm_offsets_and_dictionary() {
        let mut j = Jieba::empty();
        let input = "㐀𠀀豈𠀁";
        for hmm in [false, true] {
            let tokens = j.tokenize(input, TokenizeMode::Default, hmm);
            let mut streamed = Vec::new();
            j.cut_words(input, hmm, |w, n| streamed.push((w, n)));
            assert_eq!(streamed, [("㐀", 1), ("𠀀", 1), ("豈", 1), ("𠀁", 1)]);
            assert_eq!(tokens, j.cut(input, hmm));
            assert_eq!(tokens.len(), 4);
            for (i, token) in tokens.iter().enumerate() {
                assert_eq!((token.start, token.end), (i, i + 1));
                assert_eq!(
                    (token.byte_start, token.byte_end),
                    [(0, 3), (3, 7), (7, 10), (10, 14)][i]
                );
                assert_eq!(token.word, streamed[i].0);
            }
        }
        j.add_word("𠀀豈", Some(100), Some("nz"));
        for hmm in [false, true] {
            assert_eq!(words(&j, input, hmm), ["㐀", "𠀀豈", "𠀁"]);
        }
    }

    #[test]
    fn dictionary_large_frequency() {
        let max = usize::MAX;
        let mut j = Jieba::empty();
        j.add_word("甲", Some(max), Some("n"));
        j.add_word("乙", Some(max), None);
        j.add_word("甲", Some(max), Some("v"));
        assert_eq!(j.total, 2 * max as u128);
        assert_eq!(j.suggest_freq("甲"), max);
        assert_eq!(j.add_word("甲", None, None), max);
        let dict = format!("甲乙 {max}\n");
        j.load_dict(&mut dict.as_bytes()).unwrap();
        assert_eq!(j.total, 3 * max as u128);
        assert_eq!(words(&j, "甲乙", false), ["甲乙"]);
        let invalid = format!("甲乙 0 n\n乙 {}\n", max as u128 + 1);
        assert!(j.load_dict(&mut invalid.as_bytes()).is_err());
        assert_eq!(j.total, 3 * max as u128);
        assert_eq!(j.get_word_freq("甲乙", 0), max);
        assert_eq!(words(&j, "甲乙", false), ["甲乙"]);
    }

    #[test]
    fn dictionary_pos_updates() {
        let mut j = Jieba::with_dict(&mut "南京 2 n\n南京 3 ns\n南京 4\n".as_bytes()).unwrap();
        let tokens = j.cut("南京", false);
        assert_eq!(j.tag("南京", false)[0].tag, "ns");
        j.load_dict(&mut "南京 4 v extra\n南京 4\n".as_bytes())
            .unwrap();
        j.add_word("南京", Some(4), None);
        assert_eq!(j.tag("南京", false)[0].tag, "v");
        j.add_word("南京", Some(4), Some(""));
        assert_eq!(j.tag("南京", false)[0].tag, "");
        assert_eq!(tokens, j.cut("南京", false));
    }

    #[test]
    fn zero_frequency_does_not_change_the_embedded_dictionary_route() {
        let mut jieba = Jieba::new();
        let text = "结婚的和尚未结婚的";
        let before = words(&jieba, text, false);
        jieba.add_word("的", Some(0), None);
        assert_eq!(words(&jieba, text, false), before);
    }

    #[test]
    fn zero_frequency_suffix_does_not_poison_earlier_scores() {
        let lexicon = "和 50\n和尚 10\n尚未 100\n未 5\n龘龘 0\n龘 0\n";
        let jieba = Jieba::with_dict(&mut lexicon.as_bytes()).unwrap();
        assert_eq!(
            words(&jieba, "和尚未龘龘", false),
            ["和", "尚未", "龘", "龘"]
        );
    }

    #[test]
    fn zero_and_omitted_frequencies_keep_dictionary_membership() {
        let mut jieba = Jieba::with_dict(&mut "南京 10 ns\n".as_bytes()).unwrap();
        assert_eq!(words(&jieba, "南京", false), ["南京"]);
        jieba.load_dict(&mut "南京 0\n南 0\n".as_bytes()).unwrap();
        assert!(jieba.has_word("南京"));
        assert_eq!(words(&jieba, "南京", false), ["南", "京"]);
        assert_eq!(words(&jieba, "南京", true), ["南", "京"]);
        assert_eq!(jieba.cut_all("南京")[1].word, "南京");
        assert_eq!(jieba.add_word("南京", None, None), 1);
        assert_eq!(jieba.tag("南京", false)[0].tag, "ns");
        jieba.add_word("南京", Some(0), None);
        assert_eq!(words(&jieba, "南京", false), ["南", "京"]);
    }

    #[test]
    fn empty_and_all_zero_dictionaries_use_finite_fallbacks() {
        let empty = Jieba::empty();
        let zero = Jieba::with_dict(&mut "龘龘 0\n龘 0\n".as_bytes()).unwrap();
        for jieba in [&empty, &zero] {
            let chars = [(0, '龘'), (3, '龘')];
            let mut route = Vec::new();
            jieba.calc(&chars, &mut route);
            assert!(route.iter().all(|entry| entry.prob == 0.0));
            assert_eq!(words(jieba, "龘龘", false), ["龘", "龘"]);
        }
    }
}
