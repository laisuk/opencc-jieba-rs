//! # opencc-jieba-rs
//!
//! `opencc-jieba-rs` is a high-performance Rust library for Chinese text conversion,
//! segmentation, and keyword extraction. It integrates [Jieba](https://github.com/fxsjy/jieba) for word segmentation
//! and a multi-stage OpenCC-style dictionary system for converting between different Chinese variants.
//!
//! ## Features
//!
//! - Simplified ↔ Traditional Chinese conversion, regional variants and Japanese Shinjitai mappings
//! - Multi-pass dictionary-based phrase replacement
//! - Fast and accurate word segmentation using Jieba
//! - Jieba user dictionary loading with [`OpenCC::load_user_dict`], [`OpenCC::load_user_dict_entries`],
//!   [`OpenCC::try_new_with_user_dict_path`], and [`OpenCC::new_with_user_dict`]
//! - Post-load custom OpenCC conversion dictionaries with per-slot
//!   [`CustomDictMode::Append`] and [`CustomDictMode::Override`] semantics
//! - TF-IDF and TextRank extraction with the default-enabled `keywords` feature
//! - Optional quote conversion (e.g., 「」 ↔ “”)
//! - Optional Unicode compatibility normalization through [`OpenCC`]
//! - Optional rare-character display fallbacks with [`OpenCC::detofu`] and [`DetofuMap`]
//!
//! ## Example
//!
//! ```rust
//! use opencc_jieba_rs::OpenCC;
//!
//! let opencc = OpenCC::new();
//! let s = opencc.s2t("“春眠不觉晓，处处闻啼鸟。”", true);
//! assert_eq!(s, "「春眠不覺曉，處處聞啼鳥。」");
//! ```
//!
//! ## Use Cases
//!
//! - Text normalization for NLP and search engines
//! - Cross-regional Chinese content adaptation
//! - Automatic subtitle or document localization
//!
//! # Conversion Overview (OpenCC + Jieba)
//!
//! `opencc_jieba_rs::OpenCC` provides a set of high-level helpers that mirror
//! common OpenCC configurations, built on top of:
//!
//! - **OpenCC dictionaries** (character / phrase mappings)
//! - **Jieba segmentation** for phrase-level matching
//! - Optional **quote conversion** after dictionary lookup
//!
//! The high-level text conversion methods take `&self` and `&str` input and
//! return an owned `String`.
//!
//! ## Quick Start
//!
//! Construct a converter once and reuse it for multiple inputs. [`OpenCC`] is
//! `Send + Sync`, so an immutable instance can also be shared between threads
//! with [`std::sync::Arc`]. Dictionary updates require exclusive `&mut` access.
//!
//! ```rust
//! let opencc = opencc_jieba_rs::OpenCC::new();
//!
//! let s = "这里进行着“汉字转换”测试。";
//! let t = opencc.s2t(s, false);       // Simplified → Traditional (phrase-level)
//! let tw = opencc.t2tw(&t, false); // Traditional → Taiwan Traditional
//! ```
//!
//! ## Core Simplified ↔ Traditional
//!
//! Prefer [`OpenCC::convert_with_config`] when the configuration is known in code.
//! For external configuration strings, validate with [`OpenccConfig::try_from`]
//! before converting. [`OpenCC::convert`] returns `"Invalid config: <config>"`
//! as output text for an invalid name rather than returning a `Result`.
//!
//! ```rust
//! use opencc_jieba_rs::{OpenCC, OpenccConfig};
//!
//! # fn main() -> Result<(), &'static str> {
//! let config = OpenccConfig::try_from("s2t").map_err(|_| "unsupported configuration")?;
//! let cc = OpenCC::new();
//! assert_eq!(cc.convert_with_config("汉字", config, false), "漢字");
//! # Ok(())
//! # }
//! ```
//!
//! [`OpenCC::s2t`] and [`OpenCC::t2s`] use phrase and character dictionaries
//! with internal Jieba segmentation. For configuration-driven conversion, use
//! [`OpenCC::convert`] or [`OpenCC::convert_with_config`]. Character-level
//! conversion helpers are internal implementation details.
//!
//! Each [`OpenCC`] round segments again. Within one round, dictionary order
//! breaks ties for the same key. A replacement goes directly into that round’s
//! output. Regional modes ending in `p` add vocabulary choices to spelling variants.
//!
//! ## Taiwan Traditional (Tw)
//!
//! | Direction      | Method             | Description                                               |
//! |----------------|--------------------|-----------------------------------------------------------|
//! | T → Tw         | [`OpenCC::t2tw`]   | Standard Traditional → Taiwan variants.                  |
//! | T → Tw (phr.)  | [`OpenCC::t2twp`]  | T→Tw with Taiwan phrase and variant preferences.         |
//! | Tw → T         | [`OpenCC::tw2t`]   | Taiwan variants → Standard Traditional.                  |
//! | Tw → T (phr.)  | [`OpenCC::tw2tp`]  | Tw→T with additional reverse phrase normalization.       |
//!
//! - [`OpenCC::s2tw`] and [`OpenCC::s2twp`] convert to Traditional first,
//!   then use the corresponding Taiwan dictionaries together in round two.
//! - [`OpenCC::tw2s`] normalizes reverse variants before simplification.
//!   [`OpenCC::tw2sp`] uses the [`OpenCC::tw2tp`] lookup order in round one
//!   and simplifies the result in round two.
//! - `t2tw` uses `tw_variants_phrases` + `tw_variants` for Taiwan-specific forms.
//! - `t2twp` uses one ordered pass: `tw_phrases`, `tw_variants_phrases`, then
//!   `tw_variants`. The first matching dictionary wins.
//! - `tw2t` and `tw2tp` are reverse directions. `tw2tp` likewise uses one
//!   ordered pass: `tw_phrases_rev`, `tw_variants_rev_phrases`, then
//!   `tw_variants_rev`.
//!
//! ## Hong Kong Traditional (HK)
//!
//! | Direction      | Method              | Description                                          |
//! |----------------|---------------------|------------------------------------------------------|
//! | T → HK         | [`OpenCC::t2hk`]    | Standard Traditional → Hong Kong variants.          |
//! | T → HK (phr.)  | [`OpenCC::t2hkp`]   | T→HK with Hong Kong phrase and variant preferences.  |
//! | HK → T         | [`OpenCC::hk2t`]    | Hong Kong variants → Standard Traditional.          |
//! | HK → T (phr.)  | [`OpenCC::hk2tp`]   | HK→T with reverse phrase normalization.              |
//! | S → HKP        | [`OpenCC::s2hkp`]   | Simplified → Hong Kong with phrase preferences.     |
//! | HKP → S        | [`OpenCC::hk2sp`]   | Hong Kong phrases → Simplified.                     |
//!
//! - `t2hk` applies `hk_variants_phrases` + `hk_variants` (contextual and character variants).
//! - `hk2t` uses `hk_variants_rev_phrases` + `hk_variants_rev` to normalize
//!   back to standard Traditional.
//! - `t2hkp` and [`OpenCC::hk2tp`] check `hk_phrases` or `hk_phrases_rev`
//!   before variant phrases and character variants in a single pass.
//! - [`OpenCC::s2hk`] and [`OpenCC::s2hkp`] convert to Traditional first.
//!   The latter checks regional vocabulary before variants in round two.
//! - [`OpenCC::hk2s`] reverses variants before simplification. [`OpenCC::hk2sp`]
//!   checks reverse vocabulary first in the same round as reverse variants.
//!
//! ## Japanese Kanji (Shinjitai)
//!
//! | Direction | Method             | Description                                                  |
//! |-----------|--------------------|--------------------------------------------------------------|
//! | T → JP    | [`OpenCC::t2jp`]   | Traditional → Japanese Shinjitai-like variants (Kanji).     |
//! | JP → T    | [`OpenCC::jp2t`]   | Japanese Shinjitai → Traditional Chinese mappings.  |
//!
//! - `t2jp` uses `jps_characters_rev` to map Traditional forms to standard
//!   Japanese Shinjitai (e.g. 體 → 体, 圖 → 図 where applicable).
//! - `jp2t` checks `jps_phrases` before `jps_characters` in one round. See
//!   [`OpenCC::jp2t`] and [`OpenCC::t2jp`] for legacy pack handling.
//!
//! ## Optional quote conversion
//!
//! With `punctuation` enabled, conversions to Simplified map `「」` to `“”`
//! and `『』` to `‘’`. Every other configuration, including Japanese mappings,
//! applies the opposite replacements. With `false` the quote pass is skipped.
//! Custom mappings can still change punctuation.
//!
//! Conversion rounds and quote directions are listed in [`OpenCC::convert`].
//!
//! ## User Dictionaries
//!
//! User dictionaries influence token boundaries and can change which conversion
//! keys match. Use [`OpenCC::load_custom_dicts`] to add conversion mappings.
//!
//! To add a single word, use [`OpenCC::add_word`]. `None` for the frequency
//! asks Jieba to suggest one. Omitted tags preserve existing POS. Use `Some("")` to clear it.
//!
//! ```rust
//! use opencc_jieba_rs::OpenCC;
//!
//! # fn main() -> Result<(), opencc_jieba_rs::OpenccError> {
//! let mut cc = OpenCC::new();
//! cc.add_word("星际量子茶壶", Some(100_000), Some("n"))?;
//! assert_eq!(cc.jieba_cut("星际量子茶壶", false), vec!["星际量子茶壶"]);
//! # Ok(())
//! # }
//! ```
//!
//! Jieba user dictionaries can be loaded during construction or added later to
//! an existing [`OpenCC`] instance. Entries use the format:
//!
//! ```text
//! word [freq] [tag]
//! ```
//!
//! Jieba suggests omitted frequencies in file order. Explicit frequencies may
//! be zero. A tag without a frequency must consist of letters only.
//!
//! ```no_run
//! use opencc_jieba_rs::OpenCC;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let cc = OpenCC::try_new_with_user_dict_path("dicts/user_dict.txt")?;
//! let words = cc.jieba_cut("OpenAI和云计算", false);
//! # Ok(())
//! # }
//! ```
//!
//! To load several dictionaries in order:
//!
//! ```no_run
//! use opencc_jieba_rs::OpenCC;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut cc = OpenCC::new();
//! cc.load_user_dict("dicts/user_dict.txt")?;
//! cc.load_user_dict("dicts/domain_terms.txt")?;
//! # Ok(())
//! # }
//! ```
//!
//! [`OpenCC::new_with_user_dict`] loads `dicts/user_dict.txt` relative to the
//! current working directory.
//!
//! ## Optional keyword extraction
//!
//! The `keywords` Cargo feature is enabled by default and provides TF-IDF and
//! TextRank extraction, including all `OpenCC::keyword_extract_*` and
//! `OpenCC::keyword_weight_*` methods, `Keyword`, `KeywordMethod`, and `POS_KEYWORDS`.
//!
//! Each keyword method removes CR and LF before segmenting with HMM disabled. The
//! default minimum length is two Unicode scalar values. Built-in English stop
//! words are excluded. `None` and `Some(&[])` skip only POS filtering. `top_k`
//! caps the number of results and zero yields an empty vector. Weighted calls
//! return `keyword`, `weight` and `tag` even without a POS filter. Compare scores
//! within the same ranking. TextRank uses a five-token window and TF-IDF
//! uses the bundled IDF table.
//!
//! To omit those APIs and the embedded IDF dictionary, use:
//!
//! ```toml
//! [dependencies]
//! opencc-jieba-rs = { version = "0.9.2", default-features = false }
//! ```
//!
//! Segmentation, POS tagging ([`OpenCC::jieba_tag`]), user dictionaries, OpenCC conversion,
//! and custom conversion dictionaries remain available. The C API explicitly enables
//! `keywords` to preserve all existing exported functions. Cargo features are additive;
//! another dependency enabling `keywords` enables it for the shared library build.
//!
//! ## v0.9 migration and low-level tokenizer access
//!
//! Jieba is now maintained inside this crate. The public `OpenCC::jieba` field
//! contains a local tokenizer, not the external `jieba_rs::Jieba` type. Direct
//! assignment of external tokenizers and calls into external Jieba APIs therefore
//! need updating. Low-level `cut*` methods return token records with a `.word`
//! field; prefer [`OpenCC::jieba_cut`] and its search/full variants for owned tokens.
//! Weighted results use this crate's `Keyword` type when
//! `keywords` is enabled. For advanced access, [`Jieba`], [`Token`], [`Tag`],
//! [`TokenizeMode`], [`HmmModel`], and [`JiebaError`] are available at the crate root.
//! The tokenizer implementation module itself remains private.
//!
//! Segmentation wrappers ([`OpenCC::jieba_cut`], [`OpenCC::jieba_cut_for_search`],
//! [`OpenCC::jieba_cut_all`], [`OpenCC::jieba_cut_and_join`], and [`OpenCC::jieba_tag`])
//! preserve the corresponding low-level Jieba boundaries in serial and parallel
//! execution. Earlier releases split at OpenCC delimiters, so connector compounds,
//! CRLF pairs, Full-mode ASCII groups, joined output, and POS tags may differ.
//! Conversion retains its existing delimiter splitting.
//!
//! With HMM enabled, Jieba uses Simplified emission probabilities for 142
//! Traditional characters missing from the model. Existing model entries take
//! precedence. This can change word boundaries and phrase conversion results.
//!
//! Use [`OpenCC::tokenize`] for borrowed tokens from the active Jieba dictionary.
//! It preserves exact serial Jieba token order and original input offsets.
//! Inputs of at least 16,384 UTF-8 bytes (16 KiB) may be processed in parallel at
//! independent Jieba run boundaries when multiple Rayon workers are available.
//! Other segmentation and conversion APIs retain the 5,000-byte threshold.
//!
//! ```rust
//! use opencc_jieba_rs::{OpenCC, TokenizeMode};
//!
//! let cc = OpenCC::new();
//! let input = "自然語言處理";
//! for token in cc.tokenize(input, TokenizeMode::Default, true) {
//!     assert_eq!(token.word, &input[token.byte_start..token.byte_end]);
//!     assert_eq!(token.end - token.start, token.word.chars().count());
//! }
//! ```
//!
//! Token `start` / `end` offsets count Unicode scalar values; `byte_start` /
//! `byte_end` are UTF-8 byte offsets for slicing the original input. Both are
//! zero-based and end-exclusive. [`TokenizeMode::Search`] may emit overlapping
//! tokens. Tokens borrow the input; tags can also borrow the tokenizer.
//!
//! High-level conversion methods continue to return owned `String` values.
//! Internal `Cow` fast paths avoid unchanged intermediate strings; they do not
//! make the public conversion API allocation-free.
//!
//! ## Feature availability
//!
//! | Feature | Default | API |
//! |---|---|---|
//! | `keywords` | Yes | TF-IDF, TextRank, keyword result types and POS filters |
//! | `dictionary-build` | No | Pack-generation utilities and native compression |
//!
//! docs.rs enables all features. Runtime conversion, segmentation, POS tagging,
//! normalization, DeTofu, and custom-pack loading also work with no default features.
//!
//! The crate uses edition **2021** and is developed and tested against Rust
//! **1.75.0**. No `rust-version` requirement is imposed on crate consumers;
//! older compilers may work but are not verified. Dependency resolution can
//! impose its own compiler requirements. See the
//! [MSRV guide](https://github.com/laisuk/opencc-jieba-rs/blob/v0.9.1/MSRV-1.75.0-GUIDE.md)
//! for dependency-lockfile and native compression requirements.
//!
//! ## Segmentation and keywords
//!
//! These APIs operate on the supplied text without implicitly converting its script:
//!
//! ```rust
//! use opencc_jieba_rs::OpenCC;
//!
//! let cc = OpenCC::new();
//! let words = cc.jieba_cut("自然语言处理", true);
//! assert_eq!(cc.jieba_cut_and_join("自然语言处理", true, "/"), words.join("/"));
//!
//! // Keyword extraction requires the default-enabled `keywords` feature.
//! # #[cfg(feature = "keywords")]
//! # {
//! let keywords = cc.keyword_weight_tfidf_pos(
//!     "自然语言处理与机器学习", 5, Some(opencc_jieba_rs::POS_KEYWORDS),
//! );
//! assert!(keywords.len() <= 5);
//! for kw in keywords {
//!     println!("{} [{}]: {}", kw.keyword, kw.tag, kw.weight);
//! }
//! # }
//! ```
//!
//! ## Zstandard decoding and Cargo features
//!
//! Embedded OpenCC and Jieba dictionaries and custom conversion packs are
//! decoded by a private, vendored pure Rust decoder derived from ruzstd 0.9.0
//! with selected v0.9.1 and subsequent upstream fixes.
//! Runtime decoding is available with the default features and does not require
//! the native `zstd` / `zstd-sys` dependency or a C compiler for Zstandard.
//!
//! The optional `dictionary-build` feature exposes `dictionary_build`
//! utilities and enables the native `zstd` dependency for **compression only**.
//! Enable it when generating packs; it is unnecessary when loading them.
//!
//! ## Custom Conversion Dictionaries
//!
//! Zstd-compressed conversion packs generated by the workspace
//! `dict-generate` tool can replace the built-in OpenCC mappings at runtime.
//! This API is available without the `dictionary-build` feature:
//!
//! ```no_run
//! use opencc_jieba_rs::OpenCC;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut cc = OpenCC::try_new_with_dictionary_zstd("dictionary.json.zst")?;
//! cc.load_user_dict("dicts/user_dict.txt")?;
//! # Ok(())
//! # }
//! ```
//!
//! See [`OpenCC::load_dictionary_zstd`] to replace the conversion pack on an
//! existing instance. Both loaders decode one Zstandard frame containing JSON;
//! frames with or without a frame content size are supported. See
//! [`OpenCC::load_dictionary_zstd`] for decoding limits.
//!
//! ## Unicode Compatibility Normalization
//!
//! Compatibility normalization is exposed only through [`OpenCC`]:
//!
//! - [`OpenCC::normalize_compat`] normalizes CJK Compatibility Ideographs.
//! - [`OpenCC::normalize_unicode_compat`] applies only the crate's curated
//!   Unicode compatibility mappings.
//! - [`OpenCC::normalize_compat_extended`] checks CJK mappings first and uses
//!   the curated table for scalars left unchanged. Each input scalar is mapped once.
//!
//! These methods are optional preprocessing steps and do not perform OpenCC
//! dictionary conversion. Normalize first, then pass the result to
//! [`OpenCC::convert`] or a direct conversion method when needed.
//!
//! ```rust
//! use opencc_jieba_rs::OpenCC;
//!
//! let cc = OpenCC::new();
//! let normalized = cc.normalize_compat_extended("天龍八部書裡的聼眾");
//! let simplified = cc.t2s(&normalized, false);
//!
//! assert_eq!(normalized, "天龍八部書裡的聽眾");
//! assert_eq!(simplified, "天龙八部书里的听众");
//! ```
//!
//! ## Rare-character display fallback (DeTofu)
//!
//! Apply [`OpenCC::detofu`] after conversion when the target font has limited
//! rare-character coverage. Only mapped characters at the selected extension
//! threshold or later are replaced; unmapped characters remain unchanged.
//! This pass does not detect font support and can replace a character with a
//! different written form, so keep the original text when fidelity matters.
//!
//! ```rust
//! use opencc_jieba_rs::{DetofuLevel, OpenCC};
//!
//! let cc = OpenCC::new();
//! let converted = cc.t2s("驂騑", false);
//! assert_eq!(converted, "骖𬴂");
//! assert_eq!(cc.detofu(&converted, DetofuLevel::ExtB), "骖騑");
//! ```
//!
//! [`DetofuLevel::ExtB`] selects all supported Extension B–I mappings;
//! [`DetofuLevel::ExtC`] preserves Extension B mappings. For custom fallbacks,
//! use [`OpenCC::detofu_with_custom_pairs`] or build a reusable [`DetofuMap`].
//! [`OpenCC::detofu_into`] and [`DetofuMap::detofu_into`] append to an output
//! buffer; clear it first when reusing it for an independent result.
//!
//! ## When to Use What?
//!
//! - Use **`s2t` / `t2s`** for general purpose Simplified/Traditional
//!   conversion.
//! - Use **`t2tw` / `t2twp` / `tw2t` / `tw2tp`** when targeting **Taiwan**
//!   content or normalizing it.
//! - Use **`t2hk` / `t2hkp` / `hk2t` / `hk2tp`** for Hong Kong variants, and
//!   **`s2hkp` / `hk2sp`** when Hong Kong phrase preferences are required.
//! - Use **`t2jp` / `jp2t`** for interoperability with **Japanese Kanji** forms,
//!   including phrase disambiguation in the Japanese-to-Traditional direction.
//!
//! For segmentation-only or keyword extraction APIs, see:
//!
//! - [`OpenCC::jieba_cut`] — Jieba segmentation (accurate mode)
//! - [`OpenCC::jieba_cut_for_search`] — Jieba segmentation optimized for search indexing
//! - [`OpenCC::jieba_cut_all`] — Jieba full segmentation mode
//! - [`OpenCC::jieba_cut_and_join`] — accurate segmentation joined without owned per-token strings
//! - [`OpenCC::jieba_tag`] — segmentation with POS tags
//! - [`OpenCC::tokenize`] — borrowed tokens with Unicode scalar and UTF-8 byte offsets
//! - `OpenCC::keyword_extract_textrank` (requires `keywords`) — keyword extraction using TextRank
//! - `OpenCC::keyword_extract_tfidf` (requires `keywords`) — keyword extraction using TF-IDF
//!
//! These utilities can be used independently of Chinese variant conversion,
//! or combined with [`OpenCC::convert`] results for downstream NLP tasks such
//! as indexing, text analysis, and keyword extraction.

mod dictionary_lib;
#[cfg(feature = "keywords")]
mod keyword;
mod opencc;
mod opencc_config;

mod compat_ideographs;
mod detofu;
#[cfg(feature = "dictionary-build")]
pub mod dictionary_build;
pub(crate) mod jieba_rs;
mod rustc_hash;
mod unicode_compat;
#[allow(clippy::upper_case_acronyms)]
mod zstd;

pub use dictionary_lib::{CustomDictFileSpec, CustomDictMode, CustomDictSpec, DictSlot};
// Name every type exposed by the public OpenCC::jieba tokenizer API.
#[cfg(feature = "keywords")]
pub use jieba_rs::Keyword;
pub use jieba_rs::{Error as JiebaError, HmmModel, Jieba, Tag, Token, TokenizeMode};
#[cfg(feature = "keywords")]
pub use keyword::{KeywordMethod, POS_KEYWORDS};
pub use opencc::{find_max_utf8_length, is_delimiter, OpenCC, OpenccError, UserDictEntry};
pub use opencc_config::OpenccConfig;
// DeTofu API
pub use crate::detofu::{DetofuLevel, DetofuMap};
// Kept at the crate root for the internal keyword module's existing call path.
#[cfg(feature = "keywords")]
pub(crate) use opencc::strip_newlines_cow;
