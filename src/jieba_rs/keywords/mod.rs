mod ordered_float;
use crate::jieba_rs::{FxHashSet, Jieba};

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::OnceLock;

pub mod textrank;
pub mod tfidf;

pub static DEFAULT_STOP_WORDS: OnceLock<BTreeSet<String>> = OnceLock::new();
static DEFAULT_STOP_WORDS_LOOKUP: OnceLock<FxHashSet<String>> = OnceLock::new();

fn default_stop_words() -> &'static BTreeSet<String> {
    DEFAULT_STOP_WORDS.get_or_init(|| {
        BTreeSet::from_iter(
            [
                "the", "of", "is", "and", "to", "in", "that", "we", "for", "an", "are", "by", "be",
                "as", "on", "with", "can", "if", "from", "which", "you", "it", "this", "then",
                "at", "have", "all", "not", "one", "has", "or",
            ]
            .into_iter()
            .map(ToString::to_string),
        )
    })
}

fn stop_words_lookup(stop_words: &BTreeSet<String>) -> FxHashSet<String> {
    let mut lookup =
        FxHashSet::with_capacity_and_hasher(stop_words.len(), crate::rustc_hash::FxBuildHasher);
    lookup.extend(stop_words.iter().cloned());
    lookup
}

/// A ranked result from [`OpenCC::keyword_weight_textrank`](crate::OpenCC::keyword_weight_textrank)
/// or [`OpenCC::keyword_weight_tfidf`](crate::OpenCC::keyword_weight_tfidf), including their POS-filtered variants.
///
/// Available with the default-enabled `keywords` feature. Weights are specific
/// to the selected algorithm and input; they are not probabilities.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyword {
    /// Extracted token text.
    pub keyword: String,
    /// TF-IDF or TextRank score. Compare scores within one extraction only.
    pub weight: f64,
    /// Jieba POS tag even when filtering is disabled. An untagged entry can yield an empty string.
    pub tag: String,
}

/// Creates a KeywordExtractConfig state that contains filter criteria as well as segmentation
/// configuration for use by keyword extraction implementations.
///
/// Use [`KeywordExtractConfigBuilder`] to change the defaults.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeywordExtractConfig {
    stop_words: Cow<'static, BTreeSet<String>>,
    stop_words_lookup: Cow<'static, FxHashSet<String>>,
    min_keyword_length: usize,
    use_hmm: bool,
}

impl Default for KeywordExtractConfig {
    fn default() -> KeywordExtractConfig {
        KeywordExtractConfig::builder().build()
    }
}

impl KeywordExtractConfig {
    /// Creates a new [`KeywordExtractConfigBuilder`] with default values.
    pub fn builder() -> KeywordExtractConfigBuilder {
        KeywordExtractConfigBuilder::default()
    }

    /// Gets the current set of stop words.
    #[allow(dead_code)]
    pub fn stop_words(&self) -> &BTreeSet<String> {
        &self.stop_words
    }

    /// Reports whether the extractor enables HMM segmentation.
    pub fn use_hmm(&self) -> bool {
        self.use_hmm
    }

    /// Gets the minimum number of Unicode Scalar Values required per keyword.
    pub fn min_keyword_length(&self) -> usize {
        self.min_keyword_length
    }

    #[inline]
    pub(crate) fn is_keyword(&self, s: &str) -> bool {
        let mut char_count = 0;
        let mut has_uppercase = false;
        let mut has_content = false;
        for ch in s.chars() {
            has_content = has_content || !ch.is_whitespace();
            char_count += 1;
            has_uppercase |= ch.is_uppercase();
        }

        if !has_content || char_count < self.min_keyword_length() || self.stop_words_lookup.contains(s) {
            return false;
        }

        !has_uppercase || !self.stop_words_lookup.contains(&s.to_lowercase())
    }
}

#[derive(Debug, Clone)]
pub struct KeywordExtractConfigBuilder {
    stop_words: Cow<'static, BTreeSet<String>>,
    min_keyword_length: usize,
    use_hmm: bool,
}

impl Default for KeywordExtractConfigBuilder {
    fn default() -> Self {
        KeywordExtractConfigBuilder {
            stop_words: Cow::Borrowed(default_stop_words()),
            min_keyword_length: 2,
            use_hmm: false,
        }
    }
}

impl KeywordExtractConfigBuilder {
    /// Builds the [`KeywordExtractConfig`] with the current configuration.
    pub fn build(self) -> KeywordExtractConfig {
        // Unmodified defaults share both collections; custom builders own their data.
        let stop_words_lookup = match &self.stop_words {
            Cow::Borrowed(words) => {
                Cow::Borrowed(DEFAULT_STOP_WORDS_LOOKUP.get_or_init(|| stop_words_lookup(words)))
            }
            Cow::Owned(words) => Cow::Owned(stop_words_lookup(words)),
        };
        KeywordExtractConfig {
            stop_words: self.stop_words,
            stop_words_lookup,
            min_keyword_length: self.min_keyword_length,
            use_hmm: self.use_hmm,
        }
    }

    /// If set, when segment cannot be found in the dictionary, fall back to HMM model.
    #[allow(dead_code)]
    pub fn use_hmm(mut self, yes: bool) -> Self {
        self.use_hmm = yes;
        self
    }

    /// Sets the length that any segments less than it will not be considered as a keyword.
    #[allow(dead_code)]
    pub fn min_keyword_length(mut self, length: usize) -> Self {
        self.min_keyword_length = length;
        self
    }

    /// Add a new stop word.
    #[allow(dead_code)]
    pub fn add_stop_word(mut self, word: impl Into<String>) -> Self {
        self.stop_words.to_mut().insert(word.into());
        self
    }

    /// Remove a stop word.
    #[allow(dead_code)]
    pub fn remove_stop_word(mut self, word: impl AsRef<str>) -> Self {
        self.stop_words.to_mut().remove(word.as_ref());
        self
    }

    /// Replace all stop words with new stop words set.
    #[allow(dead_code)]
    pub fn set_stop_words(mut self, stop_words: BTreeSet<String>) -> Self {
        self.stop_words = Cow::Owned(stop_words);
        self
    }
}

/// Extracts keywords from a given sentence with the Jieba instance.
pub trait KeywordExtract {
    fn extract_keywords(
        &self,
        jieba: &Jieba,
        sentence: &str,
        top_k: usize,
        allowed_pos: &[&str],
    ) -> Vec<Keyword>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::{textrank::TextRank, tfidf::TfIdf};

    #[test]
    fn keyword_whitespace() {
        let config = KeywordExtractConfig::builder().min_keyword_length(1).build();
        for token in ["\n", "\r\n", "\u{3000}\u{a0}", "\t"] {
            assert!(!config.is_keyword(token));
        }
        let j = Jieba::with_dict(&mut "学习 100 n\n學習 100 n\n".as_bytes()).unwrap();
        let tf = TfIdf::default();
        let tr = TextRank::default();
        for extractor in [&tf as &dyn KeywordExtract, &tr] {
            let lf = extractor.extract_keywords(&j, "学习\n學習\n学习", 10, &[]);
            assert_eq!(lf.len(), 2);
            assert_eq!(lf, extractor.extract_keywords(&j, "学习\r\n學習\r\n学习", 10, &[]));
        }
    }

    #[test]
    fn deferred_tags_match_streamed_tags() {
        let lexicon = "南京 100 custom\nAPI-foo 50 connector\nWES 40 latin\n龘 0 zero\n";
        let jieba = Jieba::with_dict(&mut lexicon.as_bytes()).unwrap();
        let sentence = "南京 小明硕士毕业于中国科学院 API-foo WES-5.4.5 龘 42 API-foo";
        for hmm in [false, true] {
            let eager = jieba.tag(sentence, hmm);
            let mut deferred = Vec::new();
            jieba.cut_words(sentence, hmm, |word, _| {
                deferred.push((word, jieba.tag_of(word)));
            });
            assert_eq!(
                deferred,
                eager
                    .iter()
                    .map(|tag| (tag.word, tag.tag))
                    .collect::<Vec<_>>()
            );
            assert!(deferred.contains(&("南京", "custom")));
            assert!(deferred.contains(&("龘", "zero")));
            if hmm {
                assert!(deferred.iter().any(|&(word, _)| word == "硕士"));
                assert!(deferred.contains(&("API-foo", "connector")));
            }
        }
    }

    #[test]
    fn zero_top_k_returns_without_segmenting() {
        let jieba = Jieba::empty();
        let tfidf = TfIdf::new(None::<&mut &[u8]>, KeywordExtractConfig::default());
        let textrank = TextRank::default();
        // A second segmentation here would try to borrow the same scratch.
        jieba.cut_words("南京", false, |_, _| {
            for extractor in [&tfidf as &dyn KeywordExtract, &textrank] {
                for filter in [&[][..], &["n"][..]] {
                    assert!(extractor
                        .extract_keywords(&jieba, "南京", 0, filter)
                        .is_empty());
                }
            }
        });
    }

    #[test]
    fn pos_filter_preserves_tfidf_totals_and_textrank_window_positions() {
        let lexicon = "南京 10 n\n北京 10 ns\n广州 10 n\n的 10 u\n";
        let jieba = Jieba::with_dict(&mut lexicon.as_bytes()).unwrap();
        let mut idf = "南京 3\n北京 3\n广州 3\n".as_bytes();
        let tfidf = TfIdf::new(Some(&mut idf), KeywordExtractConfig::default());
        let textrank = TextRank::new(2, KeywordExtractConfig::default());

        let weighted_words = |keywords: Vec<Keyword>| {
            keywords
                .into_iter()
                .map(|kw| (kw.keyword, kw.tag, kw.weight))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            weighted_words(tfidf.extract_keywords(&jieba, "南京南京的北京广州", 10, &["n"])),
            [
                ("南京".into(), "n".into(), 2.0),
                ("广州".into(), "n".into(), 1.0)
            ]
        );
        let disconnected = (1.0_f64 - 0.85) * 1e10;
        assert_eq!(
            weighted_words(textrank.extract_keywords(&jieba, "南京的北京的广州", 10, &["n"])),
            [
                ("南京".into(), "n".into(), disconnected),
                ("广州".into(), "n".into(), disconnected)
            ]
        );
    }

    #[test]
    fn defaults_share_stop_words_and_custom_builders_stay_independent() {
        let first = KeywordExtractConfig::default();
        let second = KeywordExtractConfig::builder()
            .min_keyword_length(3)
            .use_hmm(true)
            .build();
        assert!(std::ptr::eq(first.stop_words(), second.stop_words()));
        assert!(std::ptr::eq(
            first.stop_words_lookup.as_ref(),
            second.stop_words_lookup.as_ref()
        ));

        let builder = KeywordExtractConfig::builder().add_stop_word("股票");
        let custom = builder.clone().remove_stop_word("the").build();
        let other = builder.build();
        assert!(custom.is_keyword("the"));
        assert!(!custom.is_keyword("股票"));
        assert!(!other.is_keyword("the"));
        assert!(!other.is_keyword("股票"));
        assert!(!first.is_keyword("the"));
        assert!(first.is_keyword("股票"));

        let empty = KeywordExtractConfig::builder()
            .set_stop_words(BTreeSet::new())
            .build();
        assert!(empty.stop_words().is_empty());
        assert!(empty.is_keyword("the"));
        assert!(!first.stop_words().is_empty());
    }

    #[test]
    fn shared_and_owned_stop_words_filter_unicode_identically() {
        let shared = KeywordExtractConfig::default();
        let owned = KeywordExtractConfig::builder()
            .set_stop_words(shared.stop_words().clone())
            .build();
        assert_eq!(shared, owned);
        for (word, expected) in [
            ("the", false),
            ("THE", false),
            ("The", false),
            ("𠀀", false),
            ("𠀀🙂", true),
            ("股票", true),
        ] {
            assert_eq!(shared.is_keyword(word), expected, "{word}");
            assert_eq!(owned.is_keyword(word), expected, "{word}");
        }
        let custom = KeywordExtractConfig::builder()
            .set_stop_words(BTreeSet::from(["äpfel".into()]))
            .build();
        assert!(!custom.is_keyword("ÄPFEL"));
        assert!(shared.is_keyword("ÄPFEL"));
    }
}
