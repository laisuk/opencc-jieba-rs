//! Keyword extraction utilities based on Jieba.
//!
//! This module provides internal implementations and supporting types for
//! keyword extraction using the following algorithms:
//!
//! - **TextRank** — a graph-based ranking algorithm based on word co-occurrence
//! - **TF-IDF** — a statistical method based on term frequency and inverse document frequency
//!
//! These implementations are used by the public [`OpenCC`](crate::OpenCC) API
//! to provide keyword extraction with optional part-of-speech (POS) filtering.
//!
//! Available with the default-enabled `keywords` feature.
//!
//! # Features
//!
//! - Unified internal implementation for multiple keyword extraction methods
//! - Optional POS filtering to improve keyword quality
//! - Support for both plain (`Vec<String>`) and weighted (`Vec<Keyword>`) outputs
//!
//! # POS Filtering
//!
//! Keyword extraction functions in this crate support optional filtering by
//! part-of-speech (POS) tags. This helps remove low-information tokens such as
//! adverbs and particles, improving the quality of extracted keywords.
//!
//! A recommended preset is provided:
//!
//! - [`POS_KEYWORDS`] — common nouns and verbs for general-purpose keyword extraction
//!
//! # Usage
//!
//! Most users should use the high-level methods provided by [`OpenCC`](crate::OpenCC):
//!
//! ```
//! use opencc_jieba_rs::{OpenCC, POS_KEYWORDS};
//!
//! let opencc = OpenCC::new();
//!
//! let keywords = opencc.keyword_extract_textrank_pos(
//!     "自然语言处理和机器学习",
//!     5,
//!     Some(POS_KEYWORDS),
//! );
//!
//! println!("{:?}", keywords);
//! ```
//!
//! # Design Notes
//!
//! - This module centralizes keyword extraction logic to avoid duplication.
//! - Internal functions are marked `pub(crate)` and are not part of the public API.
//! - POS filters are accepted as `&[&str]` for zero-allocation input at the API level,
//!   and passed directly to the extractors.
//!
//! # See also
//!
//! - [`KeywordMethod`] — selects the extraction algorithm
//! - [`POS_KEYWORDS`] — recommended POS filter preset
//! - [`OpenCC::keyword_extract_textrank`](crate::OpenCC::keyword_extract_textrank)
//! - [`OpenCC::keyword_extract_tfidf`](crate::OpenCC::keyword_extract_tfidf)

use crate::jieba_rs::{Jieba, Keyword, KeywordExtract, TextRank, TfIdf};

/// Keyword extraction algorithm available with the default-enabled `keywords` feature.
///
/// Specifies which algorithm to use when extracting keywords from text.
///
/// # Variants
///
/// - [`TextRank`](KeywordMethod::TextRank)
///   A graph-based ranking algorithm that evaluates word importance based on
///   co-occurrence relationships within the text.
///
/// - [`TfIdf`](KeywordMethod::TfIdf)
///   A statistical method that ranks words based on their frequency in the input
///   text and their inverse frequency across a corpus.
///
/// # Usage
///
/// This enum is used internally by keyword extraction functions to select
/// the desired algorithm. Most users will interact with higher-level methods
/// such as:
///
/// ```
/// use opencc_jieba_rs::OpenCC;
///
/// let opencc = OpenCC::new();
///
/// let textrank = opencc.keyword_extract_textrank("自然语言处理和机器学习", 5);
/// let tfidf = opencc.keyword_extract_tfidf("自然语言处理和机器学习", 5);
///
/// println!("TextRank: {:?}", textrank);
/// println!("TF-IDF: {:?}", tfidf);
/// ```
///
/// # Notes
///
/// TextRank ranks candidates by token co-occurrence. TF-IDF weights term
/// frequency using the bundled IDF table. The two scores use different scales.
///
/// # See also
///
/// - [`OpenCC::keyword_extract_textrank`](crate::OpenCC::keyword_extract_textrank)
/// - [`OpenCC::keyword_extract_tfidf`](crate::OpenCC::keyword_extract_tfidf)
/// - [`POS_KEYWORDS`]
///
/// # Since
/// v0.7.4
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeywordMethod {
    /// Graph-based keyword ranking using word co-occurrence.
    TextRank,
    /// Statistical keyword ranking based on TF-IDF scores.
    TfIdf,
}

impl KeywordMethod {
    /// Parses a string into a [`KeywordMethod`].
    ///
    /// This function maps string identifiers (commonly used in CLI or FFI)
    /// to the corresponding keyword extraction method.
    ///
    /// Supported values (ASCII case-insensitive, without trimming):
    /// - `"textrank"` → [`KeywordMethod::TextRank`]
    /// - `"tfidf"` → [`KeywordMethod::TfIdf`]
    ///
    /// # Arguments
    ///
    /// * `method` - The method name as a string slice.
    ///
    /// # Returns
    ///
    /// - `Some(KeywordMethod)` if the input matches a supported method
    /// - `None` if the input is invalid or unsupported
    ///
    /// # Example
    ///
    /// ```
    /// use opencc_jieba_rs::KeywordMethod;
    ///
    /// assert_eq!(
    ///     KeywordMethod::parse_str("textrank"),
    ///     Some(KeywordMethod::TextRank)
    /// );
    ///
    /// assert_eq!(
    ///     KeywordMethod::parse_str("TextRank"),
    ///     Some(KeywordMethod::TextRank)
    /// );
    ///
    /// assert_eq!(
    ///     KeywordMethod::parse_str("TFIDF"),
    ///     Some(KeywordMethod::TfIdf)
    /// );
    ///
    /// assert_eq!(KeywordMethod::parse_str("unknown"), None);
    /// ```
    #[inline]
    pub fn parse_str(method: &str) -> Option<Self> {
        if method.eq_ignore_ascii_case("textrank") {
            Some(Self::TextRank)
        } else if method.eq_ignore_ascii_case("tfidf") {
            Some(Self::TfIdf)
        } else {
            None
        }
    }
}

/// Recommended part-of-speech (POS) tags for keyword extraction.
///
/// Available with the default-enabled `keywords` feature. Pass `Some(POS_KEYWORDS)`
/// to a POS-aware method to opt in. The list matches tags exactly.
///
/// This preset includes common **content-bearing words** such as nouns and verbs,
/// including person, place and organization names.
///
/// # Included POS tags
///
/// - `"n"`  — common nouns
/// - `"nr"` — person names
/// - `"ns"` — place names
/// - `"nt"` — organization names
/// - `"nz"` — other proper nouns
/// - `"v"`  — verbs
/// - `"vn"` — verb-noun compounds
///
/// # Usage
///
/// ```
/// use opencc_jieba_rs::{OpenCC, POS_KEYWORDS};
///
/// let opencc = OpenCC::new();
///
/// let keywords = opencc.keyword_extract_textrank_pos(
///     "自然语言处理和机器学习",
///     5,
///     Some(POS_KEYWORDS),
/// );
///
/// println!("{:?}", keywords);
/// ```
///
/// # Notes
///
/// The preset excludes tags outside the list, including `"a"` and `"eng"`.
/// Length and stop-word checks still apply to matching tokens.
///
/// Customize POS filters to match your use case:
///
/// - Add `"a"` for adjectives if descriptive terms are important.
/// - Keep only `"n"` for common nouns.
///
/// # See also
///
/// - [`keyword_extract_textrank_pos`](crate::OpenCC::keyword_extract_textrank_pos)
/// - [`keyword_extract_tfidf_pos`](crate::OpenCC::keyword_extract_tfidf_pos)
///
/// # Since
/// v0.7.4
pub const POS_KEYWORDS: &[&str] = &["n", "nr", "ns", "nt", "nz", "v", "vn"];

/// Internal keyword extraction implementation shared by all public APIs.
///
/// This function performs keyword extraction using the specified [`KeywordMethod`],
/// optionally applying part-of-speech (POS) filtering. It is used internally by
/// higher-level `OpenCC` methods to avoid code duplication.
///
/// # Arguments
///
/// * `jieba` - Reference to the underlying Jieba tokenizer.
/// * `input` - Input text to extract keywords from.
/// * `top_k` - Maximum number of keywords to return.
/// * `method` - Keyword extraction algorithm to use (e.g. `TextRank`, `TfIdf`).
/// * `allowed_pos` - Optional slice of POS tags used to filter candidate words.
///   - `None` and `Some(&[])` disable POS filtering only.
///   - `Some(&["n", "nr", ...])` restricts extraction to specific POS categories.
///
/// # Returns
///
/// A `Vec<String>` containing extracted keywords sorted by importance.
///
/// # Implementation notes
///
/// - CR and LF are removed from the input before processing.
/// - POS filters are borrowed directly by the underlying extractors.
/// - This function centralizes shared logic for both TextRank and TF-IDF
///   keyword extraction, ensuring consistent behavior across all variants.
///
/// # Usage
///
/// This is an internal helper and should not be called directly.
/// Use the public `OpenCC` methods instead:
///
/// - [`OpenCC::keyword_extract_textrank`](crate::OpenCC::keyword_extract_textrank)
/// - [`OpenCC::keyword_extract_textrank_pos`](crate::OpenCC::keyword_extract_textrank_pos)
/// - [`OpenCC::keyword_extract_tfidf`](crate::OpenCC::keyword_extract_tfidf)
/// - [`OpenCC::keyword_extract_tfidf_pos`](crate::OpenCC::keyword_extract_tfidf_pos)
///
/// # Since
/// v0.7.4
pub(crate) fn keyword_extract_internal(
    jieba: &Jieba,
    input: &str,
    top_k: usize,
    method: KeywordMethod,
    allowed_pos: Option<&[&str]>,
) -> Vec<String> {
    let cleaned_input = crate::strip_newlines_cow(input);

    let allowed_pos = allowed_pos.unwrap_or_default();

    let keywords = match method {
        KeywordMethod::TextRank => {
            let extractor = TextRank::default();
            extractor.extract_keywords(jieba, &cleaned_input, top_k, allowed_pos)
        }
        KeywordMethod::TfIdf => {
            let extractor = TfIdf::default();
            extractor.extract_keywords(jieba, &cleaned_input, top_k, allowed_pos)
        }
    };

    keywords.into_iter().map(|k| k.keyword).collect()
}

/// Internal weighted keyword extraction using the TextRank algorithm.
///
/// This function performs keyword extraction using TextRank and returns
/// structured [`Keyword`] objects containing both the keyword string and
/// its score and POS tag. It optionally applies part-of-speech (POS) filtering
/// to restrict candidate words.
///
/// # Arguments
///
/// * `jieba` - Reference to the underlying Jieba tokenizer.
/// * `input` - Input text to analyze.
/// * `top_k` - Maximum number of keywords to return.
/// * `allowed_pos` - Optional slice of POS tags used to filter candidate words.
///   - `None` and `Some(&[])` disable POS filtering only.
///   - `Some(&["n", "nr", ...])` restricts extraction to specific POS categories.
///
/// # Returns
///
/// A `Vec<Keyword>` where each element contains:
/// - `keyword`: The extracted word.
/// - `tag`: Its POS tag, also returned without POS filtering.
/// - `weight`: The TextRank score representing its importance.
///
/// # Implementation notes
///
/// - CR and LF are removed from the input before processing.
/// - POS filters are borrowed directly by the underlying extractors.
/// - This function is shared by public APIs to avoid duplication and ensure
///   consistent behavior.
///
/// # Usage
///
/// This is an internal helper and should not be called directly.
/// Use the public `OpenCC` methods instead:
///
/// - [`OpenCC::keyword_weight_textrank`](crate::OpenCC::keyword_weight_textrank)
/// - [`OpenCC::keyword_weight_textrank_pos`](crate::OpenCC::keyword_weight_textrank_pos)
///
/// [`Keyword`]: crate::Keyword
///
/// # Since
/// v0.7.4
pub(crate) fn keyword_weight_textrank_internal(
    jieba: &Jieba,
    input: &str,
    top_k: usize,
    allowed_pos: Option<&[&str]>,
) -> Vec<Keyword> {
    let cleaned_input = crate::strip_newlines_cow(input);
    let keyword_extractor = TextRank::default();

    let allowed_pos = allowed_pos.unwrap_or_default();

    keyword_extractor.extract_keywords(jieba, &cleaned_input, top_k, allowed_pos)
}

/// Internal weighted keyword extraction using the TF-IDF algorithm.
///
/// This function performs keyword extraction using TF-IDF and returns
/// structured [`Keyword`] objects containing both the keyword string and
/// its score and POS tag. It optionally applies part-of-speech (POS) filtering
/// to restrict candidate words.
///
/// # Arguments
///
/// * `jieba` - Reference to the underlying Jieba tokenizer.
/// * `input` - Input text to analyze.
/// * `top_k` - Maximum number of keywords to return.
/// * `allowed_pos` - Optional slice of POS tags used to filter candidate words.
///   - `None` and `Some(&[])` disable POS filtering only.
///   - `Some(&["n", "nr", ...])` restricts extraction to specific POS categories.
///
/// # Returns
///
/// A `Vec<Keyword>` where each element contains:
/// - `keyword`: The extracted word.
/// - `tag`: Its POS tag, also returned without POS filtering.
/// - `weight`: The TF-IDF score representing its importance.
///
/// # Implementation notes
///
/// - CR and LF are removed from the input before processing.
/// - POS filters are borrowed directly by the underlying extractors.
/// - This function is shared by public APIs to avoid duplication and ensure
///   consistent behavior.
///
/// # Usage
///
/// This is an internal helper and should not be called directly.
/// Use the public `OpenCC` methods instead:
///
/// - [`OpenCC::keyword_weight_tfidf`](crate::OpenCC::keyword_weight_tfidf)
/// - [`OpenCC::keyword_weight_tfidf_pos`](crate::OpenCC::keyword_weight_tfidf_pos)
///
/// [`Keyword`]: crate::Keyword
///
/// # Since
/// v0.7.4
pub(crate) fn keyword_weight_tfidf_internal(
    jieba: &Jieba,
    input: &str,
    top_k: usize,
    allowed_pos: Option<&[&str]>,
) -> Vec<Keyword> {
    let cleaned_input = crate::strip_newlines_cow(input);
    let keyword_extractor = TfIdf::default();

    let allowed_pos = allowed_pos.unwrap_or_default();

    keyword_extractor.extract_keywords(jieba, &cleaned_input, top_k, allowed_pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_pos_filters_preserve_results_and_empty_semantics() {
        let jieba = Jieba::new();
        let text = "研究人员正在开发自然语言处理和机器学习软件。臺北銀行提供金融服務。";
        for method in [KeywordMethod::TextRank, KeywordMethod::TfIdf] {
            let weighted = match method {
                KeywordMethod::TextRank => keyword_weight_textrank_internal,
                KeywordMethod::TfIdf => keyword_weight_tfidf_internal,
            };
            let all = weighted(&jieba, text, 100, None);
            assert!(!all.is_empty());
            assert_eq!(all, weighted(&jieba, text, 100, Some(&[])));
            for filter in [None, Some(&[][..]), Some(&["n", "v"][..])] {
                let keywords = weighted(&jieba, text, 100, filter);
                assert!(!keywords.is_empty());
                if filter.is_some_and(|tags| !tags.is_empty()) {
                    assert!(keywords
                        .iter()
                        .all(|k| ["n", "v"].contains(&k.tag.as_str())));
                }
                assert_eq!(
                    keyword_extract_internal(&jieba, text, 100, method, filter),
                    keywords.into_iter().map(|k| k.keyword).collect::<Vec<_>>()
                );
            }
            assert!(weighted(&jieba, text, 100, Some(&["unknown"])).is_empty());
        }
    }
}
