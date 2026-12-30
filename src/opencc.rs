use crate::dictionary_lib::{
    CustomDictFileSpec, CustomDictMode, CustomDictSpec, DictMap, DictSlot, Dictionary,
};
#[cfg(feature = "keywords")]
use crate::jieba_rs::Keyword;
use crate::jieba_rs::{
    segmentation_chunks, BoundaryPolicy, Jieba, SegmentationChunk, Token, TokenizeMode,
};
#[cfg(feature = "keywords")]
use crate::keyword::{self, keyword_extract_internal, KeywordMethod};
use crate::opencc_config::OpenccConfig;
use crate::zstd::decompress;
use crate::{compat_ideographs, detofu, dictionary_lib, unicode_compat, DetofuLevel, DetofuMap};
use rayon::prelude::*;
use regex::Regex;
use std::borrow::Cow;
use std::fs::File;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Cursor;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::{fmt, io};

// Append unchanged spans without creating a String until the first difference.
struct ConversionOutput<'a> {
    input: &'a str,
    prefix: usize,
    owned: Option<String>,
}
impl<'a> ConversionOutput<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            prefix: 0,
            owned: None,
        }
    }
    fn push_str(&mut self, value: &str) {
        if let Some(out) = &mut self.owned {
            out.push_str(value);
            return;
        }
        if self
            .input
            .as_bytes()
            .get(self.prefix..self.prefix + value.len())
            == Some(value.as_bytes())
        {
            self.prefix += value.len();
        } else {
            let mut out = String::with_capacity(self.input.len());
            out.push_str(&self.input[..self.prefix]);
            out.push_str(value);
            self.owned = Some(out);
        }
    }
    fn push(&mut self, ch: char) {
        self.push_str(ch.encode_utf8(&mut [0; 4]));
    }
    fn finish(self) -> Cow<'a, str> {
        match self.owned {
            Some(out) => Cow::Owned(out),
            None if self.prefix == self.input.len() => Cow::Borrowed(self.input),
            None => Cow::Owned(self.input[..self.prefix].to_owned()),
        }
    }
}

/// Maps scalars lazily, copying the unchanged prefix only on the first replacement.
pub(crate) fn map_chars_cow(input: &str, mut map: impl FnMut(char) -> char) -> Cow<'_, str> {
    let mut chars = input.char_indices();
    while let Some((offset, ch)) = chars.next() {
        let mapped = map(ch);
        if mapped != ch {
            let mut out = String::with_capacity(input.len());
            out.push_str(&input[..offset]);
            out.push(mapped);
            out.extend(chars.map(|(_, ch)| map(ch)));
            return Cow::Owned(out);
        }
    }
    Cow::Borrowed(input)
}

pub(crate) const DICT_HANS_HANT_ZSTD: &[u8] =
    include_bytes!("dictionary_lib/dicts/dict_hans_hant.txt.zst");

/// Master delimiter string containing all punctuation and whitespace treated
/// as token boundaries by OpenCC-Jieba.
///
/// This includes:
///
/// - ASCII whitespace such as space, tab, carriage return, and line feed
/// - ASCII punctuation and symbols
/// - Common CJK punctuation such as `、。『』「」《》【】`
/// - Fullwidth punctuation such as `，；：？！～`
///
/// The string is used to build a compact bitmap for fast delimiter checks.
/// Most callers should use [`is_delimiter`] instead of referencing this
/// constant directly.
const DELIMITER_STR: &str =
    " \t\n\r!\"#$%&'()*+,-./:;<=>?@[\\]^_{}|~＝、。“”‘’『』「」﹁﹂—－（）《》〈〉？！…／＼︒︑︔︓︿﹀︹︺︙︐［﹇］﹈︕︖︰︳︴︽︾︵︶｛︷｝︸﹃﹄【︻】︼　～．，；：";

/// Lazily initialized delimiter bitmap for all BMP code points
/// (`U+0000..=U+FFFF`).
///
/// The bitmap contains 65,536 bits stored as 1024 `u64` words. A set bit
/// means the corresponding character is treated as a delimiter by
/// [`is_delimiter`].
static DELIM_BMP: OnceLock<[u64; 1024]> = OnceLock::new();

/// Returns the global delimiter bitmap, initializing it on first use.
///
/// Initialization is performed once for the lifetime of the program.
/// Subsequent calls return a shared reference to the precomputed bitmap.
#[inline(always)]
fn delim_bmp() -> &'static [u64; 1024] {
    DELIM_BMP.get_or_init(|| {
        let mut bm = [0u64; 1024];
        for ch in DELIMITER_STR.chars() {
            let u = ch as u32;
            if u <= 0x_FFFF {
                let idx = (u >> 6) as usize;
                let bit = u & 63;
                bm[idx] |= 1u64 << bit;
            }
        }
        bm
    })
}

/// Returns `true` for a conversion delimiter used by [`OpenCC::split_string_ranges`].
/// Jieba segmentation methods use their own boundaries.
///
/// This function performs a constant-time bitmap lookup for any BMP character
/// (`U+0000..=U+FFFF`). Non-BMP code points currently return `false`, since
/// the delimiter table only covers the BMP.
///
/// # Arguments
///
/// * `c` - The character to test.
///
/// # Returns
///
/// - `true` if `c` is considered a delimiter
/// - `false` otherwise
///
/// # Performance
///
/// After initialization a BMP lookup uses:
///
/// - one bitmap access
/// - one bit test
/// - no hashing or heap allocation
///
/// The bitmap is initialized once and then reused for the rest of the
/// process lifetime.
///
/// # Examples
///
/// ```
/// use opencc_jieba_rs::is_delimiter;
///
/// assert!(is_delimiter('。'));
/// assert!(is_delimiter(' '));
/// assert!(!is_delimiter('你'));
/// ```
#[inline(always)]
pub fn is_delimiter(c: char) -> bool {
    let u = c as u32;
    if u <= 0x_FFFF {
        let bm = delim_bmp();
        let word = unsafe { *bm.get_unchecked((u >> 6) as usize) };
        ((word >> (u & 63)) & 1) != 0
    } else {
        false
    }
}

/// Lazily initialized regex used by [`OpenCC::zho_check`] to strip
/// non-Chinese content before heuristic classification.
///
/// This regex is compiled once on first use and then reused for the lifetime
/// of the program.
static STRIP_REGEX: OnceLock<Regex> = OnceLock::new();

#[inline]
fn strip_regex() -> &'static Regex {
    STRIP_REGEX.get_or_init(|| {
        Regex::new(r"[!-/:-@\[-`{-~\t\n\v\f\r 0-9A-Za-z_著]")
            .expect("STRIP_REGEX must be a valid regex")
    })
}

// Minimum UTF-8 input size in bytes for parallel dispatch.
const PARALLEL_THRESHOLD: usize = 5000;
const TOKENIZE_PARALLEL_THRESHOLD: usize = 16 * 1024;

#[inline]
fn use_parallel(input_len: usize, threshold: usize) -> bool {
    input_len >= threshold && rayon::current_num_threads() > 1
}

// Independent tokenizer runs are grouped into tasks separately from dispatch.
const SEGMENTATION_CHUNK_TARGET: usize = 2048;

fn parallel_segmentation_chunks(
    input: &str,
    policy: BoundaryPolicy,
    threshold: usize,
) -> Option<Vec<SegmentationChunk>> {
    if !use_parallel(input.len(), threshold) {
        return None;
    }
    let chunks = segmentation_chunks(input, policy, SEGMENTATION_CHUNK_TARGET);
    (chunks.len() > 1).then_some(chunks)
}

/// A slice of dictionary references used in a single conversion round.
///
/// Each round consists of one or more [`DictMap`] dictionaries that are
/// applied in priority order during phrase conversion.
///
/// The first dictionary that matches a phrase wins.
///
/// This is an internal helper type used by [`OpenCC::convert_rounds`]
/// to represent a single stage of dictionary-based conversion.
///
/// # Example
///
/// ```ignore
/// let round = [&self.dictionary.st_phrases, &self.dictionary.st_characters];
/// ```
type DictRefs<'a> = &'a [&'a DictMap];

/// A sequence of dictionary rounds used in a multi-stage conversion pipeline.
///
/// Each element in the slice represents one conversion stage. The output of
/// each round becomes the input of the next.
///
/// Internally this allows OpenCC configurations such as:
///
/// ```text
/// input
///   ↓ round1 (phrase dictionaries)
///   ↓ round2 (variant dictionaries)
///   ↓ round3 (final normalization)
/// output
/// ```
///
/// This type is used internally by [`OpenCC::convert_rounds`] to simplify
/// multi-pass dictionary pipelines like `s2twp`, `tw2sp`, and `hk2s`.
type DictRounds<'a> = &'a [DictRefs<'a>];

/// Error type returned by fallible [`OpenCC`] constructors and dictionary-loading APIs.
///
/// This error currently covers:
///
/// - embedded Jieba dictionary initialization
/// - embedded zstd dictionary decoding
/// - custom OpenCC conversion dictionary loading
/// - user dictionary file I/O
/// - user dictionary parsing
///
/// # Examples
///
/// ```no_run
/// use opencc_jieba_rs::OpenCC;
///
/// let opencc = OpenCC::try_new_with_user_dict_path("dicts/user_dict.txt")?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub enum OpenccError {
    /// Failed to decode the embedded Jieba dictionary with the vendored
    /// pure Rust Zstandard decoder. The payload contains the decoder's message.
    ZstdDecode(String),

    /// Failed to initialize the embedded Jieba tokenizer.
    JiebaInit(String),

    /// Failed to open or read a custom OpenCC conversion dictionary pack.
    DictionaryIo(io::Error),

    /// Failed to decompress a custom OpenCC conversion dictionary pack with
    /// the vendored pure Rust Zstandard decoder. The payload contains the
    /// decoder's message; JSON errors use [`OpenccError::DictionaryParse`].
    DictionaryDecode(String),

    /// Failed to deserialize a custom OpenCC conversion dictionary pack.
    DictionaryParse(String),

    /// The custom OpenCC conversion dictionary uses a newer unsupported schema.
    UnsupportedDictionarySchema {
        /// Schema version found in the custom dictionary pack.
        found: u16,
        /// Newest schema version supported by this crate release.
        max_supported: u16,
    },

    /// Failed to open or read a Jieba user dictionary file as UTF-8.
    UserDictIo(io::Error),

    /// Invalid user file entry or rejected in-memory word or tag.
    ///
    /// [`OpenCC::load_user_dict`] expects whitespace-separated fields:
    ///
    /// ```text
    /// word [freq] [tag]
    /// ```
    ///
    /// Example:
    ///
    /// ```text
    /// 云计算 100000 n
    /// 蓝翔 100000 nz
    /// 区块链 10 nz
    /// ```
    UserDictParse(String),

    /// Failed to validate or apply a custom conversion dictionary entry.
    CustomDictParse(String),

    /// Failed to read a custom conversion dictionary file.
    CustomDictIo(io::Error),

    /// Failed to parse a custom conversion dictionary file.
    CustomDictFileParse(String),
}

impl fmt::Display for OpenccError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZstdDecode(e) => write!(f, "zstd decode error: {e}"),
            Self::JiebaInit(e) => write!(f, "jieba initialization error: {e}"),
            Self::DictionaryIo(e) => write!(f, "conversion dictionary I/O error: {e}"),
            Self::DictionaryDecode(e) => {
                write!(f, "conversion dictionary decode error: {e}")
            }
            Self::DictionaryParse(e) => {
                write!(f, "conversion dictionary parse error: {e}")
            }
            Self::UnsupportedDictionarySchema {
                found,
                max_supported,
            } => write!(
                f,
                "unsupported conversion dictionary schema {found}; maximum supported is {max_supported}"
            ),
            Self::UserDictIo(e) => write!(f, "user dictionary I/O error: {e}"),
            Self::UserDictParse(e) => write!(f, "user dictionary parse error: {e}"),
            Self::CustomDictParse(e) => {
                write!(f, "custom conversion dictionary error: {e}")
            },
            Self::CustomDictIo(e) => {
                write!(f, "custom conversion dictionary I/O error: {e}")
            }
            Self::CustomDictFileParse(e) => {
                write!(f, "custom conversion dictionary parse error: {e}")
            },
        }
    }
}

impl std::error::Error for OpenccError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DictionaryIo(e) | Self::UserDictIo(e) | Self::CustomDictIo(e) => Some(e),
            _ => None,
        }
    }
}

/// A single in-memory Jieba user-dictionary entry.
///
/// `UserDictEntry` provides the structured equivalent of one line in a
/// Jieba user dictionary file:
///
/// ```text
/// word [freq] [tag]
/// ```
///
/// For structured entries the frequency is required and influences Jieba's segmentation behavior.
/// The part-of-speech tag is optional.
///
/// This type is intended for applications that already hold custom terms in
/// memory and therefore do not need to create a temporary user-dictionary
/// file before loading them into [`OpenCC`].
///
/// # Fields
///
/// - [`word`](Self::word) — The word or phrase to add to the Jieba dictionary.
/// - [`freq`](Self::freq) — The word frequency used by Jieba segmentation.
/// - [`tag`](Self::tag) — Optional part-of-speech tag, such as `"n"` or `"nz"`.
///
/// # Example
///
/// ```
/// use opencc_jieba_rs::UserDictEntry;
///
/// let entry = UserDictEntry {
///     word: "云计算".to_string(),
///     freq: 100_000,
///     tag: Some("n".to_string()),
/// };
///
/// assert_eq!(entry.word, "云计算");
/// assert_eq!(entry.freq, 100_000);
/// assert_eq!(entry.tag.as_deref(), Some("n"));
/// ```
///
/// An entry does not require a POS tag:
///
/// ```
/// use opencc_jieba_rs::UserDictEntry;
///
/// let entry = UserDictEntry {
///     word: "OpenAI".to_string(),
///     freq: 100_000,
///     tag: None,
/// };
///
/// assert_eq!(entry.tag, None);
/// ```
///
/// # See also
///
/// - [`OpenCC::load_user_dict`](crate::OpenCC::load_user_dict) for loading
///   Jieba user-dictionary entries from a file.
///
/// # Since
/// v0.8.0
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDictEntry {
    /// Nonempty word or phrase. Structured loading accepts whitespace verbatim.
    pub word: String,

    /// Explicit frequency, including zero. Higher frequencies favor keeping the word together.
    pub freq: usize,

    /// A supplied tag replaces the POS, including an empty string to clear it.
    /// Omission preserves the current tag or defaults to empty for a new word.
    pub tag: Option<String>,
}

/// The main struct for performing Chinese text conversion and segmentation.
///
/// `OpenCC` combines a vendored Jieba tokenizer with OpenCC-style dictionaries,
/// supporting Simplified and Traditional Chinese, Taiwan and Hong Kong forms,
/// and Japanese Shinjitai mappings. It supports multi-round phrase replacement
/// and keyword extraction with the default-enabled `keywords` feature.
///
/// # Example
///
/// ```rust
/// use opencc_jieba_rs::OpenCC;
///
/// let opencc = OpenCC::new();
/// let result = opencc.s2t("“春眠不觉晓，处处闻啼鸟。”", true);
/// assert_eq!(result, "「春眠不覺曉，處處聞啼鳥。」");
/// ```
///
/// # Features
///
/// - Supports segmentation with Jieba (HMM on/off)
/// - Dictionary-based multi-pass phrase replacement
/// - Conversion between: Simplified ↔ Traditional, Taiwan, HK, Japanese
/// - Optional quote conversion after dictionary lookup
///
/// # Conversion rounds
///
/// Each round segments delimiter-bounded chunks with Jieba and HMM enabled.
/// Whole-token lookup precedes fallback. Keys cannot span token boundaries.
/// For a given key the first matching dictionary wins. Unmatched two-character
/// tokens fall back to individual characters. Longer unmatched tokens use
/// left-to-right longest matching within the token (up to 64 characters per
/// fallback lookup). Single-character delimiters pass through unchanged.
/// Only a subsequent round can resegment and convert a replacement.
///
/// Taiwan and Hong Kong variant dictionaries handle characters and contextual
/// spellings. Configurations ending in `p` also apply regional vocabulary
/// preferences. See [`OpenCC::convert`] for the full list.
///
pub struct OpenCC {
    /// Shared low-level tokenizer from this crate's vendored Jieba implementation.
    ///
    /// Since v0.9.0 this is not the external `jieba_rs::Jieba` type. Do not
    /// assign an external tokenizer here or assume upstream return types:
    /// low-level segmentation returns token records with a `.word` field.
    /// Prefer the high-level `jieba_cut*` wrappers for `Vec<String>` results.
    ///
    /// This field is intentionally exposed for advanced callers that need direct
    /// access to `jieba-rs` APIs not wrapped by [`OpenCC`].
    ///
    /// OpenCC conversion dictionaries are stored separately, so read-only use of
    /// this tokenizer does not modify the active OpenCC conversion mappings.
    ///
    /// For ordinary user-dictionary updates, prefer
    /// [`OpenCC::add_word`], [`OpenCC::load_user_dict`], or
    /// [`OpenCC::load_user_dict_entries`].
    pub jieba: Arc<Jieba>,
    /// The conversion dictionary.
    dictionary: Dictionary,
}

impl OpenCC {
    /// Creates a new instance of `OpenCC` with built-in dictionaries and a Jieba tokenizer.
    ///
    /// Loads the default compressed dictionary for Simplified-Traditional conversion,
    /// initializes the Jieba tokenizer, and prepares the dictionary engine.
    /// Both embedded resources use the vendored pure Rust Zstandard decoder;
    /// the `dictionary-build` feature is not required.
    /// If the embedded conversion JSON fails to deserialize, the loader prints
    /// a diagnostic to stderr and falls back to empty conversion mappings.
    ///
    /// # Panics
    ///
    /// Panics if an embedded dictionary cannot be decoded, the embedded
    /// conversion dictionary uses an unsupported schema, or Jieba initialization
    /// fails.
    ///
    /// # Example
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let opencc = OpenCC::new();
    /// ```
    pub fn new() -> Self {
        Self::try_new_internal().expect("failed to init OpenCC")
    }

    /// Creates an [`OpenCC`] instance with a custom Zstd-compressed conversion
    /// dictionary pack.
    ///
    /// Packs produced by the workspace `dict-generate` tool are accepted. This
    /// changes the OpenCC character and phrase mappings only; the bundled Jieba
    /// tokenizer dictionary remains in use.
    ///
    /// Decoding uses the vendored pure Rust Zstandard decoder and requires no
    /// Cargo feature. Frames without a frame content size are also supported.
    /// See [`OpenCC::load_dictionary_zstd`] for frame handling and limits.
    ///
    /// A Jieba user dictionary can be added afterward with
    /// [`OpenCC::load_user_dict`]:
    ///
    /// ```no_run
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::try_new_with_dictionary_zstd("dictionary.json.zst")?;
    /// cc.load_user_dict("dicts/user_dict.txt")?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, the Zstd or JSON data is
    /// invalid, the pack uses a newer unsupported schema, or Jieba cannot be
    /// initialized.
    pub fn try_new_with_dictionary_zstd<P: AsRef<Path>>(path: P) -> Result<Self, OpenccError> {
        let dictionary = Self::read_dictionary_zstd(path)?;
        Self::try_new_with_dictionary(dictionary)
    }

    /// Replaces this instance's OpenCC conversion mappings from a custom
    /// Zstd-compressed dictionary pack.
    ///
    /// Decoding uses the vendored pure Rust decoder derived from ruzstd 0.9.0
    /// with selected v0.9.1 and subsequent upstream fixes,
    /// without requiring `dictionary-build` or the native `zstd` dependency.
    /// The first Zstandard frame must contain a JSON conversion pack. Trailing
    /// input is ignored; a leading skippable frame is rejected. Frames with or
    /// without a frame content size are accepted. A declared size up to 64 MiB
    /// is only a preallocation hint, not an output limit. Decoding rejects
    /// windows larger than 128 MiB and nonzero Zstandard dictionary IDs (external
    /// compression dictionaries are unsupported). Checksum bytes are consumed
    /// but their values are not verified.
    ///
    /// This method composes with [`OpenCC::try_new_with_user_dict_path`] and
    /// [`OpenCC::new_with_user_dict`]. The existing dictionary remains unchanged
    /// if loading or validation fails.
    ///
    /// ```no_run
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::try_new_with_user_dict_path("dicts/user_dict.txt")?;
    /// cc.load_dictionary_zstd("dictionary.json.zst")?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, the Zstd or JSON data is
    /// invalid or unsupported by the decoder, or the pack uses a newer
    /// unsupported schema. These failures are reported as
    /// [`OpenccError::DictionaryIo`], [`OpenccError::DictionaryDecode`],
    /// [`OpenccError::DictionaryParse`], or
    /// [`OpenccError::UnsupportedDictionarySchema`], respectively.
    pub fn load_dictionary_zstd<P: AsRef<Path>>(&mut self, path: P) -> Result<(), OpenccError> {
        let dictionary = Self::read_dictionary_zstd(path)?;
        self.dictionary = dictionary;
        Ok(())
    }

    /// Applies custom OpenCC conversion dictionary entries to this instance.
    ///
    /// Each [`CustomDictSpec`] targets one logical [`crate::DictSlot`] and is applied
    /// in the order supplied.
    ///
    /// [`CustomDictMode::Append`] merges entries into the existing slot using
    /// last-wins semantics for duplicate keys.
    ///
    /// [`CustomDictMode::Override`] clears the target slot first, then inserts
    /// the supplied entries.
    ///
    /// This method modifies OpenCC conversion dictionaries only. It does not
    /// modify the Jieba tokenizer or Jieba user dictionary.
    ///
    /// # Arguments
    ///
    /// * `specs` - Custom conversion dictionary specifications to apply.
    ///
    /// # Notes
    ///
    /// Custom dictionaries are applied post-load to the dictionary already owned
    /// by this [`OpenCC`] instance. This means they compose naturally with both
    /// the built-in conversion dictionary and dictionaries loaded through
    /// [`OpenCC::load_dictionary_zstd`].
    ///
    /// # Errors
    ///
    /// Empty keys or values, keys longer than 65,535 Unicode scalar values,
    /// and violations of the [`DictSlot`] character-only rules return
    /// [`OpenccError::CustomDictParse`] before any slot changes. In character-only
    /// slots the entire key and the entire value must each be one Unicode scalar.
    /// Phrase slots accept multiple scalars on either side.
    /// An empty override clears its slot.
    ///
    /// # Phrase matching and Jieba
    ///
    /// A conversion key must fit inside one token. If Jieba splits the source
    /// phrase, [`Self::add_word`] can encourage a single token. The [`OpenCC`]
    /// matching rules apply to custom entries. A later successful call to
    /// [`Self::load_dictionary_zstd`] replaces these mappings along with the rest of the pack.
    ///
    /// # Since
    /// v0.8.0
    pub fn load_custom_dicts(&mut self, specs: &[CustomDictSpec]) -> Result<(), OpenccError> {
        for spec in specs {
            for (key, value) in &spec.pairs {
                if key.is_empty() {
                    return Err(OpenccError::CustomDictParse(
                        "custom dictionary key must not be empty".to_string(),
                    ));
                }

                if value.is_empty() {
                    return Err(OpenccError::CustomDictParse(
                        "custom dictionary value must not be empty".to_string(),
                    ));
                }

                spec.slot
                    .validate_custom_pair(key, value)
                    .map_err(OpenccError::CustomDictParse)?;

                u16::try_from(key.chars().count()).map_err(|_| {
                    OpenccError::CustomDictParse(
                        "custom dictionary key exceeds supported character length".to_string(),
                    )
                })?;
            }
        }

        for spec in specs {
            let dict = self.dictionary.custom_slot_mut(spec.slot);

            if spec.mode == CustomDictMode::Override {
                dict.clear();
            }

            for (key, value) in &spec.pairs {
                let len_chars = key.chars().count() as u16;

                dict.insert_with_len(key.clone(), value.clone(), len_chars);
            }
        }

        Ok(())
    }

    /// Loads and applies custom OpenCC conversion dictionaries from plaintext files.
    ///
    /// Each [`CustomDictFileSpec`] targets one logical [`crate::DictSlot`] and may contain
    /// one or more OpenCC-style dictionary files.
    ///
    /// Files use the format:
    ///
    /// ```text
    /// source<TAB>target
    /// ```
    ///
    /// Empty lines and comment lines starting with `#` are ignored. If multiple
    /// target values are present, only the first whitespace-separated value is used.
    /// For character-only slots (see [`DictSlot`]), the source and this first
    /// value must each contain one Unicode scalar. Phrase slots allow longer mappings.
    ///
    /// A first-line UTF-8 BOM is skipped. Leading whitespace before `#` is
    /// allowed. The source before the first tab is used verbatim.
    ///
    /// Files within each specification are read in the supplied order. The parsed
    /// entries are then applied through [`OpenCC::load_custom_dicts`], so pair-based
    /// and file-based customization share identical append/override semantics.
    ///
    /// This method modifies OpenCC conversion dictionaries only. It does not modify
    /// Jieba segmentation or Jieba user dictionaries.
    ///
    /// # Errors
    ///
    /// Read failures return [`OpenccError::CustomDictIo`]. Malformed lines and
    /// character-only violations return [`OpenccError::CustomDictFileParse`] with
    /// the path and one-based line number. [`Self::load_custom_dicts`] also
    /// validates the resulting pairs before applying any changes.
    /// An override with no files clears the slot.
    ///
    /// No conversion dictionary changes are applied unless all files have been
    /// successfully parsed.
    ///
    /// # Since
    /// v0.8.0
    pub fn load_custom_dict_files<P>(
        &mut self,
        specs: &[CustomDictFileSpec<P>],
    ) -> Result<(), OpenccError>
    where
        P: AsRef<Path>,
    {
        let mut pair_specs = Vec::with_capacity(specs.len());

        for spec in specs {
            let mut pairs = Vec::new();

            for path in &spec.files {
                pairs.extend(Self::read_custom_dict_file(path, spec.slot)?);
            }

            pair_specs.push(CustomDictSpec {
                slot: spec.slot,
                pairs,
                mode: spec.mode,
            });
        }

        self.load_custom_dicts(&pair_specs)
    }

    /// Reads an OpenCC-style custom conversion dictionary file into key-value pairs.
    ///
    /// The expected format is:
    ///
    /// ```text
    /// source<TAB>target
    /// ```
    ///
    /// Blank lines and comment lines beginning with `#` are ignored. A UTF-8 BOM
    /// is stripped from the first physical line. If multiple target candidates are
    /// present, only the first whitespace-separated value is retained.
    fn read_custom_dict_file<P: AsRef<Path>>(
        path: P,
        slot: DictSlot,
    ) -> Result<Vec<(String, String)>, OpenccError> {
        let path = path.as_ref();
        let file = File::open(path).map_err(OpenccError::CustomDictIo)?;
        let reader = BufReader::new(file);

        let mut pairs = Vec::new();

        for (lineno, line) in reader.lines().enumerate() {
            let line = line.map_err(OpenccError::CustomDictIo)?;
            let mut s = line.trim_end();

            if lineno == 0 {
                if let Some(rest) = s.strip_prefix('\u{FEFF}') {
                    s = rest;
                }
            }

            if s.is_empty() || s.trim_start().starts_with('#') {
                continue;
            }

            let Some((key, values)) = s.split_once('\t') else {
                return Err(OpenccError::CustomDictFileParse(format!(
                    "{}:{}: missing TAB separator",
                    path.display(),
                    lineno + 1
                )));
            };

            let value = values.split_whitespace().next().unwrap_or("");

            if key.is_empty() || value.is_empty() {
                return Err(OpenccError::CustomDictFileParse(format!(
                    "{}:{}: empty key or value",
                    path.display(),
                    lineno + 1
                )));
            }

            slot.validate_custom_pair(key, value).map_err(|message| {
                OpenccError::CustomDictFileParse(format!(
                    "{}:{}: {message}",
                    path.display(),
                    lineno + 1
                ))
            })?;

            pairs.push((key.to_owned(), value.to_owned()));
        }

        Ok(pairs)
    }

    /// Loads a Jieba user dictionary into the current [`OpenCC`] instance.
    ///
    /// Entries update frequencies in file order and may change segmentation,
    /// including which phrases match during conversion. Conversion mappings
    /// are loaded separately via [`Self::load_custom_dict_files`].
    ///
    /// # Jieba sharing behavior
    ///
    /// User-dictionary changes are applied after validation, cloning only when shared.
    ///
    /// Existing clones of [`OpenCC::jieba`] continue referring to the previous
    /// tokenizer snapshot. Newly obtained clones use the updated tokenizer.
    ///
    /// # User dictionary format
    ///
    /// Use UTF-8 text with one entry per line:
    ///
    /// ```text
    /// word [freq] [tag]
    /// ```
    ///
    /// Example:
    ///
    /// ```text
    /// 云计算 100000 n
    /// 蓝翔 100000 nz
    /// 区块链 10 nz
    /// ```
    ///
    /// Omit the frequency to let Jieba suggest it in file order, as in
    /// `word` or `word tag`. Without a frequency each tag character must
    /// satisfy [`char::is_alphabetic`].
    /// Explicit frequencies are unsigned integers, including zero.
    ///
    /// Blank lines are skipped. Lines use whitespace-separated fields with no
    /// comment syntax. Tags cannot contain NUL. The last supplied tag wins.
    /// I/O or format errors leave the tokenizer unchanged.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::new();
    /// cc.load_user_dict("dicts/user_dict.txt")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn load_user_dict<P: AsRef<Path>>(&mut self, path: P) -> Result<(), OpenccError> {
        let file = File::open(path).map_err(OpenccError::UserDictIo)?;
        let mut reader = BufReader::new(file);
        let mut text = String::new();
        std::io::Read::read_to_string(&mut reader, &mut text).map_err(OpenccError::UserDictIo)?;
        let entries = parse_user_dict(&text)?;
        let jieba = Arc::make_mut(&mut self.jieba);
        for (word, freq, tag) in entries {
            jieba.add_word(word, freq, tag);
        }
        Ok(())
    }

    /// Loads in-memory Jieba user-dictionary entries into this [`OpenCC`] instance.
    ///
    /// This is the structured equivalent of [`OpenCC::load_user_dict`], but accepts
    /// already parsed [`UserDictEntry`] values instead of reading a dictionary file.
    ///
    /// Each entry contains:
    ///
    /// - a word or phrase
    /// - a required frequency
    /// - an optional part-of-speech tag
    ///
    /// An empty word returns [`OpenccError::UserDictParse`] before any updates.
    /// This structured path checks only for empty words. It accepts whitespace
    /// and unrestricted tags. Entries apply in order, cloning a shared tokenizer on write.
    /// Omitted tags preserve existing tags. Supplied tags replace them, including empty strings.
    ///
    /// Updates affect segmentation and POS lookup, which can influence conversion
    /// and keyword extraction. Conversion mappings are managed separately.
    ///
    /// # Arguments
    ///
    /// * `entries` - Jieba user-dictionary entries to add.
    ///
    /// # Example
    ///
    /// ```
    /// use opencc_jieba_rs::{OpenCC, UserDictEntry};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::new();
    ///
    /// let entries = vec![
    ///     UserDictEntry {
    ///         word: "云计算".to_string(),
    ///         freq: 100_000,
    ///         tag: Some("n".to_string()),
    ///     },
    ///     UserDictEntry {
    ///         word: "OpenAI".to_string(),
    ///         freq: 100_000,
    ///         tag: None,
    ///     },
    /// ];
    ///
    /// cc.load_user_dict_entries(&entries)?;
    ///
    /// assert_eq!(cc.jieba_cut("云计算", false), vec!["云计算"]);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Since
    /// v0.8.0
    pub fn load_user_dict_entries(&mut self, entries: &[UserDictEntry]) -> Result<(), OpenccError> {
        for entry in entries {
            if entry.word.is_empty() {
                return Err(OpenccError::UserDictParse(
                    "user dictionary word must not be empty".to_string(),
                ));
            }
        }

        let jieba = Arc::make_mut(&mut self.jieba);
        for entry in entries {
            jieba.add_word(&entry.word, Some(entry.freq), entry.tag.as_deref());
        }

        Ok(())
    }

    /// Adds a word or updates its frequency in this instance's Jieba segmentation dictionary.
    ///
    /// This is a convenient high-level alternative to accessing the public
    /// [`OpenCC::jieba`] tokenizer directly. It supports an optional frequency
    /// and an optional part-of-speech (POS) tag.
    ///
    /// Omitted tags default to empty for new words and preserve existing tags.
    /// A supplied tag replaces the current tag. Use `Some("")` to clear it.
    /// The change affects Jieba word segmentation and related operations that
    /// use this tokenizer. It does not modify the OpenCC Simplified/Traditional
    /// conversion dictionaries.
    ///
    /// # Arguments
    ///
    /// - `word`: The word or phrase to register. It must be non-empty and must
    ///   not contain whitespace.
    /// - `freq`: Optional word frequency. `Some(n)` explicitly sets the
    ///   frequency to `n`. `None` uses [`Jieba::suggest_freq`].
    /// - `tag`: Optional part-of-speech tag, such as `"n"` (noun) or `"nz"`
    ///   (proper noun). `None` gives a new word an empty tag. A supplied tag must not contain
    ///   whitespace or NUL characters.
    ///
    /// # Sharing and mutation
    ///
    /// The tokenizer is stored in an [`Arc`](std::sync::Arc).
    /// This method uses [`Arc::make_mut`](std::sync::Arc::make_mut) to obtain
    /// mutable access, cloning the tokenizer when necessary.
    ///
    /// Consequently, an existing shared tokenizer snapshot is not modified.
    /// Other owners of the previous snapshot continue using their original
    /// Jieba dictionary, while this `OpenCC` instance uses the updated one.
    ///
    /// Repeated calls on an unshared tokenizer can modify it without
    /// cloning the entire tokenizer each time.
    ///
    /// # Errors
    ///
    /// Returns [`OpenccError::UserDictParse`] if:
    ///
    /// - `word` is empty or contains whitespace.
    /// - `tag` contains whitespace or a NUL character (`'\0'`).
    ///
    /// Validation occurs before mutation. Invalid arguments leave the
    /// current tokenizer unchanged.
    ///
    /// # Examples
    ///
    /// Add a word with an explicit frequency and POS tag:
    ///
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::new();
    ///
    /// cc.add_word("唐培里侬", Some(3), Some("nz"))?;
    /// cc.add_word("人工智能", Some(100), Some("n"))?;
    ///
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Let Jieba determine the frequency, with or without a POS tag:
    ///
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::new();
    ///
    /// cc.add_word("自然语言处理", None, Some("n"))?;
    /// cc.add_word("星际量子茶壶", None, None)?;
    ///
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Invalid entries return an error:
    ///
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let mut cc = OpenCC::new();
    ///
    /// assert!(cc.add_word("", None, None).is_err());
    /// assert!(cc.add_word("hello world", None, None).is_err());
    /// assert!(cc.add_word("测试", Some(10), Some("bad tag")).is_err());
    /// ```
    ///
    /// # See also
    ///
    /// - [`OpenCC::load_user_dict`] — load entries from a Jieba dictionary file.
    /// - [`OpenCC::load_user_dict_entries`] — load multiple structured entries.
    /// - [`OpenCC::jieba`] — direct access to the underlying tokenizer for
    ///   advanced use cases.
    pub fn add_word(
        &mut self,
        word: &str,
        freq: Option<usize>,
        tag: Option<&str>,
    ) -> Result<(), OpenccError> {
        if word.is_empty() || word.chars().any(char::is_whitespace) {
            return Err(OpenccError::UserDictParse(
                "word must not be empty or contain whitespace".into(),
            ));
        }

        if tag.is_some_and(|tag| tag.chars().any(char::is_whitespace) || tag.contains('\0')) {
            return Err(OpenccError::UserDictParse(
                "tag must not contain whitespace or NUL".into(),
            ));
        }

        Arc::make_mut(&mut self.jieba).add_word(word, freq, tag);
        Ok(())
    }

    /// Adds or updates a word and its Simplified/Traditional Chinese counterpart
    /// in this instance's Jieba segmentation dictionary.
    ///
    /// This extends [`OpenCC::add_word`] by automatically registering both the
    /// original word and its converted counterpart, when they differ.
    ///
    /// The conversion direction is determined using [`OpenCC::zho_check`]:
    ///
    /// - `2` (Simplified): converts the word using [`Self::s2t`] with quote conversion disabled.
    /// - `1` (Traditional): converts the word using [`Self::t2s`] with quote conversion disabled.
    /// - `0` (undetermined): registers the original word only.
    ///
    /// An explicit frequency applies to both forms. With `None`, Jieba suggests
    /// frequencies separately in registration order. Each form takes the supplied tag,
    /// including an empty string to clear it. Omission preserves each form's current tag.
    /// If conversion produces an identical word, it is registered only once.
    ///
    /// # Limitations
    ///
    /// This method supports Simplified/Traditional **script conversion only**.
    /// It does not generate region-specific vocabulary variants using configurations
    /// such as `s2tw`, `s2twp`, `tw2s`, `tw2sp`, `s2hk`, or `hk2s`.
    ///
    /// For example, `计算机` converts to `計算機`, not `電腦`.
    ///
    /// Use a custom dictionary or register regional terms explicitly when needed.
    ///
    /// Registration affects segmentation and tagging. Token boundaries can
    /// change which phrases match during conversion.
    ///
    /// A high word frequency encourages Jieba to preserve a word during
    /// segmentation, but does not guarantee preservation in every context.
    ///
    /// # Arguments
    ///
    /// - `word`: The word or phrase to register. It must be non-empty and must
    ///   not contain whitespace.
    /// - `freq`: Optional word frequency. `Some(n)` explicitly sets the
    ///   frequency. `None` uses [`Jieba::suggest_freq`].
    /// - `tag`: Optional POS tag for new words. `None` stores an empty tag.
    ///   Supplied tags must be free of whitespace and NUL characters.
    ///
    /// # Sharing and mutation
    ///
    /// The tokenizer is stored in an [`Arc`](std::sync::Arc).
    /// This method uses [`Arc::make_mut`](std::sync::Arc::make_mut) once to obtain
    /// mutable access, cloning the tokenizer only when necessary.
    ///
    /// Existing shared tokenizer snapshots remain unchanged.
    /// Both word registrations occur on this instance's updated tokenizer.
    ///
    /// # Errors
    ///
    /// Returns [`OpenccError::UserDictParse`] if:
    ///
    /// - `word` is empty or contains whitespace.
    /// - `tag` contains whitespace or a NUL character (`'\0'`).
    ///
    /// Validation occurs before mutation. Invalid arguments leave the
    /// tokenizer unchanged.
    ///
    /// # Examples
    ///
    /// Register both Simplified and Traditional forms:
    ///
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::new();
    ///
    /// cc.add_word_extended("计算机程序", Some(100_000), Some("nz"))?;
    /// cc.add_word_extended("人工智能", Some(100_000), Some("n"))?;
    ///
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Let Jieba determine the frequency:
    ///
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::new();
    ///
    /// cc.add_word_extended("自然语言处理", None, Some("n"))?;
    /// cc.add_word_extended("星际量子茶壶", None, None)?;
    ///
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Invalid entries return an error:
    ///
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let mut cc = OpenCC::new();
    ///
    /// assert!(cc.add_word_extended("", None, None).is_err());
    /// assert!(cc.add_word_extended("hello world", None, None).is_err());
    /// assert!(cc.add_word_extended("测试", Some(10), Some("bad tag")).is_err());
    /// ```
    ///
    /// # See also
    ///
    /// - [`OpenCC::add_word`] — register a single word without conversion.
    /// - [`OpenCC::zho_check`] — detect Simplified or Traditional Chinese.
    /// - [`OpenCC::load_user_dict_entries`] — register multiple structured entries.
    /// - [`OpenCC::jieba`] — direct access to the underlying tokenizer.
    ///
    /// # Since
    /// v0.9.1
    pub fn add_word_extended(
        &mut self,
        word: &str,
        freq: Option<usize>,
        tag: Option<&str>,
    ) -> Result<(), OpenccError> {
        // Validate before modifying the tokenizer.
        if word.is_empty() || word.chars().any(char::is_whitespace) {
            return Err(OpenccError::UserDictParse(
                "word must not be empty or contain whitespace".into(),
            ));
        }

        if tag.is_some_and(|tag| tag.chars().any(char::is_whitespace) || tag.contains('\0')) {
            return Err(OpenccError::UserDictParse(
                "tag must not contain whitespace or NUL".into(),
            ));
        }

        // Detect script and convert using s2t/t2s only.
        let converted = match self.zho_check(word) {
            2 => Some(self.convert(word, "s2t", false)),
            1 => Some(self.convert(word, "t2s", false)),
            _ => None,
        };

        // Obtain mutable access once.
        let jieba = Arc::make_mut(&mut self.jieba);

        // Always register the original word.
        jieba.add_word(word, freq, tag);

        // Register the counterpart only when different.
        if let Some(converted) = converted {
            if converted != word {
                jieba.add_word(&converted, freq, tag);
            }
        }

        Ok(())
    }

    /// Internal fallible constructor for [`OpenCC`].
    ///
    /// This method initializes the embedded Jieba tokenizer from the compressed
    /// dictionary bundled with the crate. Embedded conversion pack initialization
    /// follows the same fallback and panic rules as [`Self::new`].
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the embedded zstd dictionary cannot be decoded
    /// - the embedded Jieba dictionary cannot be decoded or initialized
    ///
    /// # Notes
    ///
    /// This is an internal helper used by fallible constructors such as
    /// [`OpenCC::try_new_with_user_dict_path`]. Most users should call
    /// [`OpenCC::new`] or other public constructors instead.
    ///
    /// The returned instance contains only the built-in dictionary. User
    /// dictionaries can be loaded later via [`OpenCC::load_user_dict`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// // Normally not called directly; shown here for completeness
    /// let cc = OpenCC::try_new_with_user_dict_path("dicts/user_dict.txt")?;
    /// # Ok(())
    /// # }
    /// ```
    fn try_new_internal() -> Result<Self, OpenccError> {
        Self::try_new_with_dictionary(Dictionary::new())
    }

    fn try_new_with_dictionary(dictionary: Dictionary) -> Result<Self, OpenccError> {
        let data =
            decompress(DICT_HANS_HANT_ZSTD).map_err(|e| OpenccError::ZstdDecode(e.to_string()))?;

        let mut cursor = Cursor::new(data);

        let jieba =
            Jieba::with_dict(&mut cursor).map_err(|e| OpenccError::JiebaInit(e.to_string()))?;

        Ok(OpenCC {
            jieba: Arc::new(jieba),
            dictionary,
        })
    }

    fn read_dictionary_zstd<P: AsRef<Path>>(path: P) -> Result<Dictionary, OpenccError> {
        let compressed = std::fs::read(path).map_err(OpenccError::DictionaryIo)?;

        let json = decompress(&compressed)
            .map_err(|error| OpenccError::DictionaryDecode(error.to_string()))?;

        let dictionary: Dictionary = serde_json::from_slice(&json)
            .map_err(|error| OpenccError::DictionaryParse(error.to_string()))?;

        if dictionary.schema_version > dictionary_lib::SCHEMA_VERSION {
            return Err(OpenccError::UnsupportedDictionarySchema {
                found: dictionary.schema_version,
                max_supported: dictionary_lib::SCHEMA_VERSION,
            });
        }

        Ok(dictionary)
    }

    /// Creates a new [`OpenCC`] instance and loads a user dictionary from the given path.
    ///
    /// On success this gives the same tokenizer and conversion mappings as:
    ///
    /// ```no_run
    /// # use opencc_jieba_rs::OpenCC;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut cc = OpenCC::new();
    /// cc.load_user_dict("dicts/user_dict.txt")?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Embedded conversion mappings follow the fallback and panic rules of [`Self::new`].
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the embedded Jieba dictionary cannot be decoded or initialized
    /// - the user dictionary file cannot be opened or read as UTF-8
    /// - the user dictionary format is invalid
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let cc = OpenCC::try_new_with_user_dict_path("dicts/user_dict.txt")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_new_with_user_dict_path<P: AsRef<Path>>(path: P) -> Result<Self, OpenccError> {
        let mut opencc = Self::try_new_internal()?;
        opencc.load_user_dict(path)?;
        Ok(opencc)
    }

    /// Creates a new [`OpenCC`] instance and loads in-memory Jieba
    /// user-dictionary entries.
    ///
    /// This is the structured equivalent of
    /// [`OpenCC::try_new_with_user_dict_path`]. It initializes the built-in
    /// OpenCC conversion dictionaries and Jieba tokenizer, then applies the
    /// supplied [`UserDictEntry`] values.
    ///
    /// Entries affect segmentation and tagging. See [`Self::load_user_dict_entries`]
    /// for validation and duplicate handling.
    ///
    /// # Arguments
    ///
    /// * `entries` - Jieba user-dictionary entries to load.
    ///
    /// Embedded conversion mappings follow the fallback and panic rules of [`Self::new`].
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the embedded Jieba dictionary cannot be decoded or initialized
    /// - any entry has an empty word (see [`Self::load_user_dict_entries`])
    ///
    /// # Example
    ///
    /// ```
    /// use opencc_jieba_rs::{OpenCC, UserDictEntry};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let entries = [UserDictEntry {
    ///     word: "云计算".to_string(),
    ///     freq: 100_000,
    ///     tag: Some("n".to_string()),
    /// }];
    ///
    /// let cc = OpenCC::try_new_with_user_dict_entries(&entries)?;
    ///
    /// assert_eq!(cc.jieba_cut("云计算", false), vec!["云计算"]);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Since
    /// v0.8.0
    pub fn try_new_with_user_dict_entries(entries: &[UserDictEntry]) -> Result<Self, OpenccError> {
        let mut opencc = Self::try_new_internal()?;
        opencc.load_user_dict_entries(entries)?;
        Ok(opencc)
    }

    /// Creates a new [`OpenCC`] instance and loads a user dictionary from the
    /// default path `dicts/user_dict.txt` relative to the current working directory.
    ///
    /// This is a convenience wrapper around
    /// [`OpenCC::try_new_with_user_dict_path`].
    ///
    /// # Behavior
    ///
    /// - If the file exists, it will be loaded
    /// - If the file is missing or invalid, an error is returned
    ///
    /// Embedded conversion mappings follow the fallback and panic rules of [`Self::new`].
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the embedded Jieba dictionary cannot be decoded or initialized
    /// - the default user dictionary cannot be opened or read as UTF-8
    /// - the user dictionary format is invalid
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let cc = OpenCC::new_with_user_dict()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn new_with_user_dict() -> Result<Self, OpenccError> {
        Self::try_new_with_user_dict_path("dicts/user_dict.txt")
    }

    /// Performs dictionary-based phrase-level conversion with character-level fallback.
    ///
    /// This is the core logic for converting text using Jieba segmentation and one or more
    /// dictionaries. Tokens are matched against phrase dictionaries in priority order, with
    /// a per-character fallback when no phrase match exists.
    ///
    /// ## Workflow
    /// 1. Split the input into ranges based on delimiters (punctuation, whitespace, etc.).
    /// 2. For each range, segment with Jieba (`cut`) with or without HMM.
    /// 3. For each token:
    ///    - If it is a known delimiter, return it unchanged.
    ///    - Otherwise, look it up in each dictionary (short-circuiting on the first match).
    ///    - If no match is found, fall back to character-by-character conversion (in-place).
    ///
    /// ## Parallelism
    /// - If the input length ≥ `PARALLEL_THRESHOLD`, ranges are processed in parallel
    ///   and concatenated into the output.
    /// - For shorter inputs, ranges are processed serially to avoid overhead.
    ///
    /// # Arguments
    /// * `input` - The input text to convert.
    /// * `dictionaries` - Slice of dictionary references, ordered by priority.
    /// * `hmm` - Whether to enable HMM mode in Jieba segmentation.
    ///
    /// # Returns
    /// A fully converted `String`, combining phrase-level and character-level replacements.
    ///
    /// # Examples
    /// ```ignore
    /// // Simplified → Traditional with phrase-first matching
    /// let opencc = OpenCC::new();
    /// let out = opencc.phrases_cut_convert(
    ///     "汉字转换示例",
    ///     &[&dict_phrases, &dict_chars],
    ///     false,
    /// );
    /// assert!(out.contains("漢字"));
    /// ```
    fn phrases_cut_convert(&self, input: &str, dictionaries: &[&DictMap], hmm: bool) -> String {
        self.phrases_cut_convert_cow(input, dictionaries, hmm)
            .into_owned()
    }

    fn phrases_cut_convert_cow<'a>(
        &self,
        input: &'a str,
        dictionaries: &[&DictMap],
        hmm: bool,
    ) -> Cow<'a, str> {
        let ranges = self.split_string_ranges(input, true);
        if use_parallel(input.len(), PARALLEL_THRESHOLD) {
            let chunks: Vec<Cow<'a, str>> = ranges
                .into_par_iter()
                .map(|range| {
                    let chunk = &input[range];
                    let mut out = ConversionOutput::new(chunk);
                    self.append_converted_chunk(chunk, dictionaries, hmm, &mut out);
                    out.finish()
                })
                .collect();
            if chunks.iter().all(|chunk| matches!(chunk, Cow::Borrowed(_))) {
                return Cow::Borrowed(input);
            }
            let mut out = String::with_capacity(chunks.iter().map(|chunk| chunk.len()).sum());
            for chunk in chunks {
                out.push_str(&chunk);
            }
            Cow::Owned(out)
        } else {
            let mut out = ConversionOutput::new(input);
            for range in ranges {
                self.append_converted_chunk(&input[range], dictionaries, hmm, &mut out);
            }
            out.finish()
        }
    }

    /// Converts a single Jieba-produced chunk directly into the provided output buffer.
    ///
    /// This helper is shared by the serial and parallel paths in
    /// [`OpenCC::phrases_cut_convert`] so both execution modes use the same
    /// phrase lookup, delimiter fast-path, and character-fallback behavior.
    ///
    /// # Arguments
    /// * `chunk` - A non-delimiter text slice to segment and convert.
    /// * `dictionaries` - Conversion dictionaries in precedence order.
    /// * `hmm` - Whether Jieba HMM mode is enabled.
    /// * `out` - Destination buffer receiving converted output.
    #[inline(always)]
    fn append_converted_chunk(
        &self,
        chunk: &str,
        dictionaries: &[&DictMap],
        hmm: bool,
        out: &mut ConversionOutput<'_>,
    ) {
        // This callback only reads dictionaries and writes to out while Jieba
        // holds its thread-local scratch.
        self.jieba.cut_words(chunk, hmm, |phrase, len| {
            if len == 1 {
                if phrase.chars().next().is_some_and(is_delimiter) {
                    out.push_str(phrase);
                } else {
                    Self::convert_by_char(phrase, dictionaries, out);
                }
                return;
            }

            // Preserve the multi-character length calculation in u16.
            let phrase_len = 2 + (len - 2) as u16;
            for dict in dictionaries {
                if dict.has_key_len(phrase_len) {
                    if let Some(t) = dict.get(phrase) {
                        out.push_str(t);
                        return;
                    }
                }
            }

            if phrase_len < 3 {
                Self::convert_by_char(phrase, dictionaries, out);
            } else {
                Self::convert_by_fallback_fmm(phrase, dictionaries, out);
            }
        });
    }

    /// Fallback character-by-character conversion (in-place).
    ///
    /// Used when a token (phrase) is not matched in any dictionary during segmentation.
    /// Each Unicode scalar is looked up across the provided dictionaries (in priority order),
    /// and the first match wins. Output is written directly into `out` to avoid extra
    /// allocations and cloning.
    ///
    /// ## Behavior
    /// - Iterates `s.chars()` and encodes each `char` into a small stack buffer to form a `&str` key.
    /// - For each character key, searches dictionaries in order and appends the first mapped value.
    /// - If no mapping is found, appends the original character.
    ///
    /// # Arguments
    /// * `s` — Source slice to convert (typically short tokens from jieba).
    /// * `dictionaries` — Slice of dictionary references, ordered by precedence.
    /// * `out` — Output buffer to write converted text into.
    ///
    /// # Examples
    /// ```ignore
    /// // Internal helper; shown here for illustration.
    /// // In production, this is called from phrase-level conversion and internal character-level helpers.
    /// let mut out = ConversionOutput::new("測試");
    /// convert_by_char("測試", &[&dict_chars], &mut out);
    /// assert!(!out.is_empty());
    /// ```
    ///
    /// # Notes
    /// - This function is intentionally non-allocating for per-character keys (uses a stack buffer).
    /// - Keep it non-public if it is only an internal helper.
    #[inline(always)]
    fn convert_by_char(s: &str, dictionaries: &[&DictMap], out: &mut ConversionOutput<'_>) {
        // tiny stack buffer to avoid alloc for 1-char string creation
        // we’ll build a &str temporarily via encode_utf8
        let mut buf = [0u8; 4];

        for ch in s.chars() {
            let key = ch.encode_utf8(&mut buf); // &str for this char, no heap alloc
            let mut replaced = None;

            for dict in dictionaries {
                if dict.min_len() > 1 {
                    continue;
                }

                if let Some(v) = dict.get(key) {
                    replaced = Some(v);
                    break;
                }
            }

            match replaced {
                Some(v) => out.push_str(v),
                None => out.push(ch),
            }
        }
    }

    /// Fallback FMM conversion for an unmatched jieba token.
    ///
    /// The full token has already failed phrase lookup before entering this helper,
    /// so the first FMM window skips the full-token candidate.
    ///
    /// For short tokens, prefer `convert_by_char()` instead:
    /// - len 1: FMM is pointless
    /// - len 2: FMM degenerates to char conversion
    #[inline(always)]
    fn convert_by_fallback_fmm(s: &str, dictionaries: &[&DictMap], out: &mut ConversionOutput<'_>) {
        debug_assert!(s.chars().count() >= 3);

        // Longest key length that exists in any dictionary.
        let global_max_len = dictionaries.iter().map(|d| d.max_len()).max().unwrap_or(1) as usize;

        let mut start = 0usize;

        while start < s.len() {
            let rest = &s[start..];

            // Store candidate byte ends for this suffix.
            // Most `OpenCC` phrase lengths are small; 64 is enough for normal mask-backed keys.
            let mut ends = [0usize; 64];
            let mut count = 0usize;

            for (idx, ch) in rest.char_indices().take(global_max_len) {
                ends[count] = idx + ch.len_utf8();
                count += 1;

                if count == ends.len() {
                    break;
                }
            }

            if count == 0 {
                break;
            }

            // At start == 0, the full token was already tried and failed by caller.
            // So skip that exact full-token slice to avoid duplicate lookup.
            let skip_full_token = start == 0 && ends[count - 1] == rest.len();

            let mut replaced: Option<(&str, usize)> = None;

            for n in (0..count).rev() {
                if skip_full_token && n == count - 1 {
                    continue;
                }

                let key_len = (n + 1) as u16;
                let end = ends[n];
                let key = &rest[..end];

                for dict in dictionaries {
                    if !dict.has_key_len(key_len) {
                        continue;
                    }

                    if let Some(v) = dict.get(key) {
                        replaced = Some((v, end));
                        break;
                    }
                }

                if replaced.is_some() {
                    break;
                }
            }

            match replaced {
                Some((v, consumed)) => {
                    out.push_str(v);
                    start += consumed;
                }
                None => {
                    let ch = rest.chars().next().unwrap();
                    out.push(ch);
                    start += ch.len_utf8();
                }
            }
        }
    }

    /// Splits text into non-overlapping ranges between delimiter characters.
    ///
    /// The nonempty UTF-8 byte ranges cover `text` in order. Each [`is_delimiter`]
    /// match ends a range, even for consecutive delimiters. Empty input yields no ranges.
    ///
    /// - If `inclusive` is true, the delimiter is included at the end of each content range.
    /// - If `inclusive` is false, content segments and delimiter segments are separate ranges.
    ///
    /// Example: "Hello,World!"
    ///   Output (inclusive=true):  vec![0..6, 6..12] ("Hello,", "World!")
    ///   Output (inclusive=false): vec![0..5, 5..6, 6..11, 11..12] ("Hello", ",", "World", "!")
    pub fn split_string_ranges(&self, text: &str, inclusive: bool) -> Vec<Range<usize>> {
        let mut ranges = Vec::new();
        let mut current_segment_start = 0;

        // Iterate directly over char_indices for efficiency
        for (byte_idx, ch) in text.char_indices() {
            if is_delimiter(ch) {
                // Get the end byte index of the current character (delimiter)
                let ch_len = ch.len_utf8();
                let ch_end = byte_idx + ch_len;

                if inclusive {
                    // Include the delimiter at the end of the current content segment
                    ranges.push(current_segment_start..ch_end);
                } else {
                    // Exclusive: Content segment (if any)
                    if current_segment_start < byte_idx {
                        ranges.push(current_segment_start..byte_idx); // Content before delimiter
                    }
                    // Exclusive: Delimiter itself as a separate range
                    ranges.push(byte_idx..ch_end);
                }
                current_segment_start = ch_end; // Advance start for the next segment
            }
        }

        // Add the last segment if it's not empty and the string didn't end with a delimiter
        if current_segment_start < text.len() {
            ranges.push(current_segment_start..text.len());
        }

        ranges
    }

    /// Run a segmentation operation directly or on independent Jieba chunks.
    // The returned iterator can borrow its input chunk.
    //noinspection RsNeedlessLifetimes
    fn segment_impl<'a, T, I, F>(
        &self,
        input: &'a str,
        policy: BoundaryPolicy,
        process: F,
    ) -> Vec<T>
    where
        T: Send,
        I: IntoIterator<Item = T>,
        F: Fn(&'a str) -> I + Sync + Send,
    {
        if let Some(chunks) = parallel_segmentation_chunks(input, policy, PARALLEL_THRESHOLD) {
            chunks
                .into_par_iter()
                .flat_map_iter(|chunk| process(&input[chunk.bytes]))
                .collect()
        } else {
            process(input).into_iter().collect()
        }
    }

    /// Tokenizes the original input using the active Jieba dictionary and HMM setting.
    ///
    /// Tokens borrow their text from `input`. All offsets are zero-based and
    /// end-exclusive: `start` and `end` count Unicode scalar values, while
    /// `byte_start` and `byte_end` are UTF-8 byte offsets for slicing the input.
    /// [`TokenizeMode::Search`] may emit overlapping tokens.
    ///
    /// Matches [`Jieba::tokenize`] exactly, without OpenCC delimiter splitting or
    /// normalization. Inputs of at least 16,384 UTF-8 bytes may be processed in
    /// parallel at independent Jieba run boundaries when multiple Rayon workers
    /// are available. Token order and borrowed text are preserved, and offsets
    /// refer to the original input.
    ///
    /// # Example
    ///
    /// ```
    /// use opencc_jieba_rs::{OpenCC, TokenizeMode};
    ///
    /// let cc = OpenCC::new();
    /// let input = "自然語言處理";
    /// for token in cc.tokenize(input, TokenizeMode::Default, true) {
    ///     assert_eq!(token.word, &input[token.byte_start..token.byte_end]);
    ///     assert_eq!(token.end - token.start, token.word.chars().count());
    /// }
    /// ```
    pub fn tokenize<'a>(&self, input: &'a str, mode: TokenizeMode, hmm: bool) -> Vec<Token<'a>> {
        if let Some(chunks) = parallel_segmentation_chunks(
            input,
            BoundaryPolicy::Default,
            TOKENIZE_PARALLEL_THRESHOLD,
        ) {
            self.tokenize_chunks(input, mode, hmm, chunks)
        } else {
            self.jieba.tokenize(input, mode, hmm)
        }
    }

    fn tokenize_chunks<'a>(
        &self,
        input: &'a str,
        mode: TokenizeMode,
        hmm: bool,
        chunks: Vec<SegmentationChunk>,
    ) -> Vec<Token<'a>> {
        chunks
            .into_par_iter()
            .flat_map_iter(|chunk| {
                let byte_start = chunk.bytes.start;
                let scalar_start = chunk.scalar_start;
                self.jieba
                    .tokenize(&input[chunk.bytes], mode, hmm)
                    .into_iter()
                    .map(move |mut token| {
                        token.start += scalar_start;
                        token.end += scalar_start;
                        token.byte_start += byte_start;
                        token.byte_end += byte_start;
                        token
                    })
            })
            .collect()
    }

    /// Segments input text using Jieba **accurate mode**.
    ///
    /// Accurate mode is the standard segmentation algorithm used for
    /// natural-language processing tasks. It attempts to produce the most
    /// reasonable tokenization for general text processing.
    ///
    /// Uses Jieba's own `cut()` boundaries, preserving its punctuation,
    /// whitespace, connector compounds, and dictionary matches. Previous
    /// releases split at OpenCC delimiters, which could change these tokens.
    ///
    /// For large inputs, segmentation may be automatically parallelized
    /// using Rayon at independent Jieba run boundaries. Results match the
    /// corresponding serial Jieba operation in order and content.
    ///
    /// # Arguments
    ///
    /// * `input` — The input text to segment.
    /// * `hmm` — Enable Hidden Markov Model (HMM) segmentation for eligible unknown runs.
    ///
    /// # Returns
    ///
    /// A `Vec<String>` containing segmented tokens.
    ///
    /// # Notes
    ///
    /// - This is the **default Jieba segmentation mode**.
    /// - With HMM enabled, missing Traditional forms can share the original Simplified
    ///   emission vector at build time. Existing partial vectors take precedence.
    /// - Large inputs may run in parallel when independent chunks and workers are available.
    ///
    /// # Example
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    ///
    /// let tokens = opencc.jieba_cut("南京市长江大桥", true);
    ///
    /// assert!(tokens.contains(&"南京市".to_string()));
    /// ```
    pub fn jieba_cut(&self, input: &str, hmm: bool) -> Vec<String> {
        self.segment_impl(input, BoundaryPolicy::Default, |chunk| {
            self.jieba
                .cut(chunk, hmm)
                .into_iter()
                .map(|token| token.word.to_owned())
        })
    }

    /// Segments input text using Jieba **search mode**.
    ///
    /// Search mode generates additional overlapping tokens to improve
    /// recall for search engines or indexing systems. Longer words are
    /// further decomposed into smaller substrings so that partial matches
    /// can be discovered during search queries.
    ///
    /// Uses the same boundaries and emission order as Jieba's
    /// `cut_for_search()`, including overlapping tokens. Previous releases
    /// split at OpenCC delimiters, which could change these tokens.
    ///
    /// For large inputs, segmentation may be automatically parallelized
    /// using Rayon at independent Jieba run boundaries. Results match the
    /// corresponding serial Jieba operation in order and content.
    ///
    /// # Arguments
    ///
    /// * `input` — The input text to segment.
    /// * `hmm` — Enable Hidden Markov Model (HMM) segmentation for eligible unknown runs.
    ///
    /// # Returns
    ///
    /// A `Vec<String>` containing segmented tokens suitable for search indexing.
    ///
    /// # Notes
    ///
    /// - Search mode can add dictionary bigrams and trigrams and parts of connected
    ///   identifiers before the original token. Short inputs may match [`OpenCC::jieba_cut`].
    /// - Tokens may overlap due to substring generation.
    /// - Large inputs may run in parallel when independent chunks and workers are available.
    ///
    /// # Example
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    ///
    /// let tokens = opencc.jieba_cut_for_search("南京市长江大桥", true);
    ///
    /// assert!(tokens.contains(&"南京市".to_string()));
    /// assert!(tokens.contains(&"南京".to_string()));
    /// ```
    ///
    /// # Since
    /// v0.7.3
    pub fn jieba_cut_for_search(&self, input: &str, hmm: bool) -> Vec<String> {
        self.segment_impl(input, BoundaryPolicy::Default, |chunk| {
            self.jieba
                .cut_for_search(chunk, hmm)
                .into_iter()
                .map(|token| token.word.to_owned())
        })
    }

    /// Segments input text using Jieba **full mode**.
    ///
    /// Full mode emits overlapping dictionary matches, including mixed ASCII/CJK
    /// entries, and individual uncovered CJK characters. Matches cannot split
    /// an ASCII alphanumeric run.
    ///
    /// Uses Jieba's own `cut_all()` boundaries, including its grouping of
    /// ASCII alphanumerics, `+`, `#`, and newlines. Previous releases split at
    /// OpenCC delimiters, which could change these groups.
    ///
    /// For large inputs, segmentation may be automatically parallelized
    /// using Rayon at independent Jieba run boundaries. Results match the
    /// corresponding serial Jieba operation in order and content.
    ///
    /// # Arguments
    ///
    /// * `input` — The input text to segment.
    ///
    /// # Returns
    ///
    /// A `Vec<String>` containing matches and uncovered text in input order.
    ///
    /// # Notes
    ///
    /// - Token counts depend on dictionary coverage and overlap.
    /// - Hidden Markov Model (HMM) is **not used** in this mode.
    /// - Large inputs may run in parallel when independent chunks and workers are available.
    ///
    /// # Example
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    ///
    /// let tokens = opencc.jieba_cut_all("南京市长江大桥");
    ///
    /// assert!(tokens.contains(&"南京".to_string()));
    /// assert!(tokens.contains(&"南京市".to_string()));
    /// ```
    ///
    /// # Since
    /// v0.7.3
    pub fn jieba_cut_all(&self, input: &str) -> Vec<String> {
        self.segment_impl(input, BoundaryPolicy::Full, |chunk| {
            self.jieba
                .cut_all(chunk)
                .into_iter()
                .map(|token| token.word.to_owned())
        })
    }

    /// Tags input text using Jieba **part-of-speech (POS) tagging**.
    ///
    /// Jieba looks up dictionary tags (which may be empty) and guesses a tag
    /// for unknown tokens. The `hmm` flag controls segmentation. The POS model
    /// may still guess tags for unknown CJK tokens with `hmm` disabled.
    /// This is useful for downstream natural-language processing tasks such as
    /// keyword filtering, grammar analysis, readability checks, and text mining.
    ///
    /// Uses the same boundaries and tags as Jieba's `tag()`, including
    /// punctuation and whitespace. Previous releases split at OpenCC
    /// delimiters, which could change token boundaries and tags.
    ///
    /// For large inputs, tagging may be automatically parallelized
    /// using Rayon at independent Jieba run boundaries. Results match the
    /// corresponding serial Jieba operation in order and content.
    ///
    /// # Arguments
    ///
    /// * `input` — The input text to tag.
    /// * `hmm` — Enable Hidden Markov Model (HMM) segmentation for eligible unknown runs.
    ///
    /// # Returns
    ///
    /// A `Vec<(String, String)>` containing `(token, tag)` pairs.
    ///
    /// # Notes
    ///
    /// - Common tags include `n` (noun), `v` (verb), `a` (adjective),
    ///   `r` (pronoun), `ns` (place name), and `eng` (English word).
    /// - Large inputs may run in parallel when independent chunks and workers are available.
    ///
    /// # Example
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    ///
    /// let tagged = opencc.jieba_tag("我喜欢学习Rust语言", true);
    ///
    /// assert!(tagged.iter().any(|(word, tag)| word == "我" && tag == "r"));
    /// ```
    ///
    /// # Since
    /// v0.7.3
    pub fn jieba_tag(&self, input: &str, hmm: bool) -> Vec<(String, String)> {
        self.segment_impl(input, BoundaryPolicy::Default, |chunk| {
            self.jieba
                .tag(chunk, hmm)
                .into_iter()
                .map(|tag| (tag.word.to_owned(), tag.tag.to_owned()))
        })
    }

    /// Segments input text using Jieba and joins the result into a single string.
    ///
    /// Equivalent to `jieba_cut(input, hmm).join(delimiter)`, without collecting
    /// owned strings for every token. It shares Jieba's token boundaries,
    /// which may differ from previous releases that split at OpenCC delimiters.
    ///
    /// # Arguments
    ///
    /// * `input` - The input text to be segmented.
    /// * `hmm` - Enable HMM segmentation for eligible unknown runs.
    /// * `delimiter` - Inserted between adjacent tokens, including around whitespace
    ///   and punctuation tokens. An empty delimiter concatenates the tokens.
    ///
    /// # Returns
    ///
    /// A single `String` with segmented words joined by `delimiter`.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let input = "南京市长江大桥";
    /// let joined = opencc.jieba_cut_and_join(input, true, " ");
    ///
    /// // Verify equivalence with the standard Jieba cut + join.
    /// assert_eq!(joined, opencc.jieba_cut(input, true).join(" "));
    /// assert_eq!(opencc.jieba_cut_and_join("", false, "/"), "");
    /// assert_eq!(opencc.jieba_cut_and_join("甲 乙", false, "|"), "甲| |乙");
    /// ```
    pub fn jieba_cut_and_join(&self, input: &str, hmm: bool, delimiter: &str) -> String {
        let mut output = String::new();
        let mut has_tokens = false;
        if let Some(ranges) =
            parallel_segmentation_chunks(input, BoundaryPolicy::Default, PARALLEL_THRESHOLD)
        {
            // Indexed collection preserves chunk order. Track token presence
            // separately: an empty token still needs a boundary separator.
            let chunks: Vec<_> = ranges
                .into_par_iter()
                .map(|range| {
                    let chunk = &input[range.bytes];
                    let mut joined = String::with_capacity(chunk.len());
                    let mut has_tokens = false;
                    for token in self.jieba.cut(chunk, hmm) {
                        Self::append_joined(&mut joined, &mut has_tokens, token.word, delimiter);
                    }
                    (joined, has_tokens)
                })
                .collect();
            let capacity = chunks.iter().map(|(s, _)| s.len()).sum::<usize>()
                + chunks
                    .iter()
                    .filter(|(_, present)| *present)
                    .count()
                    .saturating_sub(1)
                    * delimiter.len();
            output.reserve(capacity);
            for (chunk, present) in chunks {
                if present {
                    Self::append_joined(&mut output, &mut has_tokens, &chunk, delimiter);
                }
            }
        } else {
            output.reserve(input.len());
            for token in self.jieba.cut(input, hmm) {
                Self::append_joined(&mut output, &mut has_tokens, token.word, delimiter);
            }
        }
        output
    }

    fn append_joined(output: &mut String, has_tokens: &mut bool, word: &str, delimiter: &str) {
        if *has_tokens {
            output.push_str(delimiter);
        }
        output.push_str(word);
        *has_tokens = true;
    }

    /// Converts Simplified Chinese to Traditional Chinese.
    ///
    /// Checks `st_phrases` before `st_characters` in one Jieba-segmented round.
    ///
    /// # Arguments
    ///
    /// * `input` - The Simplified Chinese input text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Returns
    ///
    /// A `String` containing the converted Traditional Chinese.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let s = opencc.s2t("“春眠不觉晓，处处闻啼鸟。”", true);
    /// assert_eq!(s, "「春眠不覺曉，處處聞啼鳥。」");
    /// ```
    pub fn s2t(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [&self.dictionary.st_phrases, &self.dictionary.st_characters];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Traditional Chinese to Simplified Chinese.
    ///
    /// Checks `ts_phrases` before `ts_characters` in one Jieba-segmented round.
    ///
    /// # Arguments
    ///
    /// * `input` - The Traditional Chinese input.
    /// * `punctuation` - Apply the final quote mapping. `「」` → `“”` and `『』` → `‘’`.
    ///
    /// # Returns
    ///
    /// A `String` containing the Simplified Chinese output.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let s = opencc.t2s("「春眠不覺曉，處處聞啼鳥。」", true);
    /// assert_eq!(s, "“春眠不觉晓，处处闻啼鸟。”");
    /// ```
    pub fn t2s(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [&self.dictionary.ts_phrases, &self.dictionary.ts_characters];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "t")
        } else {
            result
        }
    }

    /// Converts Simplified Chinese to Traditional Chinese (Taiwan variants).
    ///
    /// After Simplified-to-Traditional conversion, round two checks Taiwan
    /// variant phrases before character variants. Use [`Self::s2twp`] for regional vocabulary.
    ///
    /// # Arguments
    ///
    /// * `input` - The Simplified Chinese input text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let tw = opencc.s2tw("“春眠不觉晓，处处闻啼鸟。”", true);
    /// assert_eq!(tw, "「春眠不覺曉，處處聞啼鳥。」");
    /// ```
    pub fn s2tw(&self, input: &str, punctuation: bool) -> String {
        let round1 = [&self.dictionary.st_phrases, &self.dictionary.st_characters];
        let round2 = [
            &self.dictionary.tw_variants_phrases,
            &self.dictionary.tw_variants,
        ];

        let result = self.convert_rounds(input, &[&round1, &round2], true);

        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Traditional Chinese (Taiwan standard) to Simplified Chinese.
    ///
    /// Round one checks reverse Taiwan character variants before reverse variant
    /// phrases. Round two applies Traditional-to-Simplified phrases and characters.
    /// Use [`Self::tw2sp`] to reverse regional vocabulary as well.
    ///
    /// # Arguments
    ///
    /// * `input` - The Taiwanese Traditional Chinese input.
    /// * `punctuation` - Apply the final quote mapping. `「」` → `“”` and `『』` → `‘’`.
    ///
    /// # Returns
    ///
    /// A `String` in Simplified Chinese.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let simp = opencc.tw2s("「春眠不覺曉，處處聞啼鳥。」", true);
    /// assert_eq!(simp, "“春眠不觉晓，处处闻啼鸟。”");
    /// ```
    pub fn tw2s(&self, input: &str, punctuation: bool) -> String {
        let round1 = [
            &self.dictionary.tw_variants_rev,
            &self.dictionary.tw_variants_rev_phrases,
        ];
        let round2 = [&self.dictionary.ts_phrases, &self.dictionary.ts_characters];

        let result = self.convert_rounds(input, &[&round1, &round2], true);

        if punctuation {
            Self::convert_punctuation(result, "t")
        } else {
            result
        }
    }

    /// Converts Simplified Chinese to Traditional Chinese (Taiwan), with optional punctuation conversion.
    ///
    /// Performs two dictionary-conversion rounds:
    ///
    /// 1. Simplified-to-Traditional phrases before characters.
    /// 2. Taiwan vocabulary, variant phrases, and character variants together,
    ///    in that priority order.
    ///
    /// Punctuation marks are optionally converted after both dictionary rounds,
    /// including quote styles (`“”` → `「」`).
    ///
    /// # Arguments
    ///
    /// * `input` - The Simplified Chinese input.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let result = opencc.s2twp("“你好，世界”", true);
    /// assert_eq!(result, "「你好，世界」");
    /// assert_eq!(opencc.s2tw("鼠标", false), "鼠標");
    /// assert_eq!(opencc.s2twp("鼠标", false), "滑鼠");
    /// ```
    pub fn s2twp(&self, input: &str, punctuation: bool) -> String {
        let round1 = [&self.dictionary.st_phrases, &self.dictionary.st_characters];
        let round2 = [
            &self.dictionary.tw_phrases,
            &self.dictionary.tw_variants_phrases,
            &self.dictionary.tw_variants,
        ];

        let result = self.convert_rounds(input, &[&round1, &round2], true);

        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Taiwanese Traditional Chinese to Simplified Chinese, with optional punctuation conversion.
    ///
    /// Conversion uses two rounds, with the first matching dictionary winning
    /// for each key within a round:
    ///
    /// 1. As in [`Self::tw2tp`], check `tw_phrases_rev`, `tw_variants_rev_phrases`,
    ///    then `tw_variants_rev` in a single pass.
    /// 2. Resegment the result and check `ts_phrases` before `ts_characters`.
    ///
    /// # Arguments
    ///
    /// * `input` - The Traditional Chinese input.
    /// * `punctuation` - Apply the final quote mapping. `「」` → `“”` and `『』` → `‘’`.
    ///
    /// # Returns
    ///
    /// The converted Simplified Chinese text.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let result = opencc.tw2sp("「春眠不覺曉，處處聞啼鳥。」", true);
    /// assert_eq!(result, "“春眠不觉晓，处处闻啼鸟。”");
    /// assert_eq!(opencc.tw2s("滑鼠", false), "滑鼠");
    /// assert_eq!(opencc.tw2sp("滑鼠", false), "鼠标");
    /// ```
    pub fn tw2sp(&self, input: &str, punctuation: bool) -> String {
        let round1 = [
            &self.dictionary.tw_phrases_rev,
            &self.dictionary.tw_variants_rev_phrases,
            &self.dictionary.tw_variants_rev,
        ];
        let round2 = [&self.dictionary.ts_phrases, &self.dictionary.ts_characters];

        let result = self.convert_rounds(input, &[&round1, &round2], true);

        if punctuation {
            Self::convert_punctuation(result, "t")
        } else {
            result
        }
    }

    /// Converts Simplified Chinese to Traditional Chinese (Hong Kong variants).
    ///
    /// After Simplified-to-Traditional conversion, round two checks Hong Kong
    /// variant phrases before character variants. Use [`Self::s2hkp`] for regional vocabulary.
    ///
    /// # Arguments
    ///
    /// * `input` - Simplified Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let hk = opencc.s2hk("“春眠不觉晓，处处闻啼鸟。”", true);
    /// assert_eq!(hk, "「春眠不覺曉，處處聞啼鳥。」");
    /// ```
    pub fn s2hk(&self, input: &str, punctuation: bool) -> String {
        let round1 = [&self.dictionary.st_phrases, &self.dictionary.st_characters];
        let round2 = [
            &self.dictionary.hk_variants_phrases,
            &self.dictionary.hk_variants,
        ];

        let result = self.convert_rounds(input, &[&round1, &round2], true);

        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Simplified Chinese to Hong Kong Traditional with phrase
    /// preferences (S → T → HKP).
    ///
    /// Round 1 applies the standard Simplified-to-Traditional dictionaries.
    /// Round 2 applies Hong Kong vocabulary, variant phrases, and character
    /// variants together in priority order.
    ///
    /// # Arguments
    ///
    /// * `input` - Simplified Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Example
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.s2hk("鼠标", false), "鼠標");
    /// assert_eq!(opencc.s2hkp("鼠标", false), "滑鼠");
    /// ```
    pub fn s2hkp(&self, input: &str, punctuation: bool) -> String {
        let round1 = [&self.dictionary.st_phrases, &self.dictionary.st_characters];
        let round2 = [
            &self.dictionary.hk_phrases,
            &self.dictionary.hk_variants_phrases,
            &self.dictionary.hk_variants,
        ];

        let result = self.convert_rounds(input, &[&round1, &round2], true);

        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Traditional Chinese to Simplified Chinese (Hong Kong variants).
    ///
    /// Round one checks reverse Hong Kong variant phrases before character variants.
    /// Round two simplifies phrases and characters. [`Self::hk2sp`] also reverses
    /// regional vocabulary in round one.
    ///
    /// # Arguments
    ///
    /// * `input` - Hong Kong Traditional Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `「」` → `“”` and `『』` → `‘’`.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let hk = opencc.hk2s("「春眠不覺曉，處處聞啼鳥。」", true);
    /// assert_eq!(hk, "“春眠不觉晓，处处闻啼鸟。”");
    /// ```
    pub fn hk2s(&self, input: &str, punctuation: bool) -> String {
        let round1 = [
            &self.dictionary.hk_variants_rev_phrases,
            &self.dictionary.hk_variants_rev,
        ];
        let round2 = [&self.dictionary.ts_phrases, &self.dictionary.ts_characters];

        let result = self.convert_rounds(input, &[&round1, &round2], true);

        if punctuation {
            Self::convert_punctuation(result, "t")
        } else {
            result
        }
    }

    /// Converts Hong Kong Traditional text with phrase preferences to
    /// Simplified Chinese (HKP → T → S).
    ///
    /// Round 1 reverses Hong Kong vocabulary, contextual variants, and
    /// character variants together, in that order. Round 2 applies the standard
    /// Traditional-to-Simplified dictionaries.
    ///
    /// # Arguments
    ///
    /// * `input` - Hong Kong Traditional Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `「」` → `“”` and `『』` → `‘’`.
    ///
    /// # Example
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.hk2s("滑鼠", false), "滑鼠");
    /// assert_eq!(opencc.hk2sp("滑鼠", false), "鼠标");
    /// ```
    pub fn hk2sp(&self, input: &str, punctuation: bool) -> String {
        let round1 = [
            &self.dictionary.hk_phrases_rev,
            &self.dictionary.hk_variants_rev_phrases,
            &self.dictionary.hk_variants_rev,
        ];
        let round2 = [&self.dictionary.ts_phrases, &self.dictionary.ts_characters];

        let result = self.convert_rounds(input, &[&round1, &round2], true);

        if punctuation {
            Self::convert_punctuation(result, "t")
        } else {
            result
        }
    }

    /// Converts Traditional Chinese (T) text to **Taiwan Traditional Chinese (T→Tw)**.
    ///
    /// This corresponds to the OpenCC configuration **`t2tw`**, applying
    /// Taiwan-specific character and phrase variants. See [`Self::t2twp`] for regional vocabulary.
    ///
    /// The conversion performs:
    /// - Phrase-level segmentation via Jieba
    /// - Dictionary-based replacements using **`tw_variants_phrases`** before **`tw_variants`**
    ///
    /// # Arguments
    /// - `input` — UTF-8 Traditional Chinese text.
    /// - `punctuation` — Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Returns
    /// A `String` containing the converted Taiwan Traditional Chinese output.
    ///
    /// # Example
    /// ```rust
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.t2tw("鼠標", false), "鼠標");
    /// ```
    pub fn t2tw(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [
            &self.dictionary.tw_variants_phrases,
            &self.dictionary.tw_variants,
        ];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Traditional Chinese (T) text to **Taiwan Traditional Chinese with
    /// regional vocabulary (T→Twp)**.
    ///
    /// This corresponds to the OpenCC configuration **`t2twp`**. It segments the
    /// input once and applies these dictionaries in precedence order:
    ///
    /// 1. `tw_phrases`
    /// 2. `tw_variants_phrases`
    /// 3. `tw_variants`
    ///
    /// For the same key, the first matching dictionary wins. A replacement
    /// is not passed through the remaining dictionaries, so dictionary precedence
    /// remains deterministic without a second conversion round. Quote conversion runs last.
    ///
    /// # Arguments
    /// - `input` — UTF-8 Traditional Chinese text.
    /// - `punctuation` — Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Returns
    /// A `String` containing the fully converted Taiwan Traditional Chinese result
    /// with Taiwan-specific vocabulary and variants.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.t2twp("鼠標", false), "滑鼠");
    /// ```
    pub fn t2twp(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [
            &self.dictionary.tw_phrases,
            &self.dictionary.tw_variants_phrases,
            &self.dictionary.tw_variants,
        ];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts **Taiwan Traditional Chinese (Tw)** text to **Standard Traditional
    /// Chinese (T)**.
    ///
    /// This corresponds to the OpenCC configuration **`tw2t`**.
    /// Normalizes character and phrase variants. [`Self::tw2tp`] also reverses regional vocabulary.
    ///
    /// This function performs:
    /// - Phrase-level segmentation using Jieba
    /// - A single-round dictionary replacement using:
    ///   - `tw_variants_rev` (reverse character variants)
    ///   - `tw_variants_rev_phrases` (reverse phrase-level variants)
    ///
    /// # Arguments
    /// - `input` — UTF-8 Taiwan Traditional Chinese text.
    /// - `punctuation` — Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Returns
    /// A `String` containing the normalized Traditional Chinese output.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.tw2t("滑鼠", false), "滑鼠");
    /// ```
    pub fn tw2t(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [
            &self.dictionary.tw_variants_rev,
            &self.dictionary.tw_variants_rev_phrases,
        ];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts **Taiwan Traditional Chinese (Tw)** to **Standard Traditional Chinese
    /// with reverse vocabulary mappings (Tw→Tp)**.
    ///
    /// This corresponds to the OpenCC configuration **`tw2tp`**. It segments the
    /// input once and applies these dictionaries in precedence order:
    ///
    /// 1. `tw_phrases_rev`
    /// 2. `tw_variants_rev_phrases`
    /// 3. `tw_variants_rev`
    ///
    /// For the same key, the first matching dictionary wins. A replacement
    /// is not passed through the remaining dictionaries, avoiding a second
    /// segmentation and conversion round. Quote conversion runs last.
    ///
    /// # Arguments
    /// - `input` — UTF-8 Taiwan Traditional Chinese text.
    /// - `punctuation` — Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Returns
    /// A `String` containing fully normalized Traditional Chinese with enhanced
    /// phrase-level corrections.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.tw2tp("滑鼠", false), "鼠標");
    /// ```
    pub fn tw2tp(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [
            &self.dictionary.tw_phrases_rev,
            &self.dictionary.tw_variants_rev_phrases,
            &self.dictionary.tw_variants_rev,
        ];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Standard Traditional Chinese (T) text to **Hong Kong Traditional
    /// Chinese (T→HK)**.
    ///
    /// This corresponds to the OpenCC configuration **`t2hk`**, applying
    /// `hk_variants_phrases` before `hk_variants`. For regional vocabulary use [`Self::t2hkp`].
    ///
    /// Phrase-level segmentation is used internally.
    ///
    /// # Arguments
    ///
    /// * `input` - UTF-8 Traditional Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    pub fn t2hk(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [
            &self.dictionary.hk_variants_phrases,
            &self.dictionary.hk_variants,
        ];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Traditional Chinese (T) to **Hong Kong Traditional Chinese with
    /// phrase preferences (T→HKP)**.
    ///
    /// This corresponds to the **`t2hkp`** configuration. It segments the input
    /// once and applies these dictionaries in precedence order:
    ///
    /// 1. `hk_phrases`
    /// 2. `hk_variants_phrases`
    /// 3. `hk_variants`
    ///
    /// For the same key, the first matching dictionary wins. A replacement
    /// is not passed through the remaining dictionaries, preserving deterministic
    /// dictionary precedence without a second conversion round. Quote conversion runs last.
    ///
    /// # Arguments
    ///
    /// * `input` - UTF-8 Traditional Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Returns
    ///
    /// Hong Kong Traditional Chinese using regional phrases and variants.
    ///
    /// # Example
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.t2hkp("鼠標", false), "滑鼠");
    /// ```
    pub fn t2hkp(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [
            &self.dictionary.hk_phrases,
            &self.dictionary.hk_variants_phrases,
            &self.dictionary.hk_variants,
        ];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Hong Kong Traditional Chinese text back to **Standard Traditional
    /// Chinese (HK→T)**.
    ///
    /// This corresponds to the OpenCC configuration **`hk2t`**, applying the reverse
    /// transformation using:
    /// - Hong Kong reverse variant phrases (`hk_variants_rev_phrases`)
    /// - Reverse character-level mappings (`hk_variants_rev`)
    ///
    /// Segmentation precedes lookup. [`Self::hk2tp`] also reverses Hong Kong vocabulary.
    ///
    /// # Arguments
    ///
    /// * `input` - UTF-8 Hong Kong Traditional Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    pub fn hk2t(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [
            &self.dictionary.hk_variants_rev_phrases,
            &self.dictionary.hk_variants_rev,
        ];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Hong Kong Traditional Chinese (HK) to **Standard Traditional
    /// Chinese with reverse vocabulary mappings (HK→TP)**.
    ///
    /// This corresponds to the **`hk2tp`** configuration. It segments the input
    /// once and applies these dictionaries in precedence order:
    ///
    /// 1. `hk_phrases_rev`
    /// 2. `hk_variants_rev_phrases`
    /// 3. `hk_variants_rev`
    ///
    /// For the same key, the first matching dictionary wins. A replacement
    /// is not passed through the remaining dictionaries, avoiding a second
    /// segmentation and conversion round. Quote conversion runs last.
    ///
    /// # Arguments
    ///
    /// * `input` - UTF-8 Hong Kong Traditional Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Returns
    ///
    /// Standard Traditional Chinese with Hong Kong phrases and variants normalized.
    ///
    /// # Example
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.hk2tp("滑鼠", false), "鼠標");
    /// ```
    pub fn hk2tp(&self, input: &str, punctuation: bool) -> String {
        let dict_refs = [
            &self.dictionary.hk_phrases_rev,
            &self.dictionary.hk_variants_rev_phrases,
            &self.dictionary.hk_variants_rev,
        ];
        let result = self.phrases_cut_convert(input, &dict_refs, true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts Traditional Chinese (T) text to **Japanese Shinjitai (T→JP)**.
    ///
    /// This corresponds to the OpenCC configuration **`t2jp`**, applying the
    /// `jps_characters_rev` mapping. For packs older than schema 3, an empty
    /// reverse table selects the legacy Japanese variants instead.
    ///
    /// Phrase-level segmentation is performed.
    ///
    /// # Arguments
    ///
    /// * `input` - UTF-8 Traditional Chinese text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// This maps written forms without translating the text.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let out = opencc.t2jp("體育", false);    // 體 → 体
    /// assert_eq!(out, "体育");         // Standard Japanese Shinjitai form
    /// ```
    pub fn t2jp(&self, input: &str, punctuation: bool) -> String {
        let dictionary = if self.dictionary.schema_version < 3
            && self.dictionary.jps_characters_rev.is_empty()
        {
            &self.dictionary.legacy_jp_variants
        } else {
            &self.dictionary.jps_characters_rev
        };
        let result = self.phrases_cut_convert(input, &[dictionary], true);
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Converts **Japanese Shinjitai (JP)** text back to **Traditional Chinese (T)**.
    ///
    /// This corresponds to the OpenCC configuration **`jp2t`**, checking these
    /// mappings in order:
    ///
    /// - Japanese phrase-level variants (`jps_phrases`)
    /// - Shinjitai-to-Traditional character mappings (`jps_characters`)
    ///
    /// Jieba segments once. For packs older than schema 3, a nonempty
    /// legacy reverse Japanese variant table has lowest priority.
    ///
    /// # Arguments
    ///
    /// * `input` - UTF-8 Japanese Shinjitai text.
    /// * `punctuation` - Apply the final quote mapping. `“”` → `「」` and `‘’` → `『』`.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    ///
    /// // Common Shinjitai → Traditional:
    /// assert_eq!(opencc.jp2t("教育", false), "教育");       // unchanged (identical)
    /// assert_eq!(opencc.jp2t("体力", false), "體力");       // 体 → 體
    /// assert_eq!(opencc.jp2t("図書", false), "圖書");       // 図 → 圖
    /// ```
    pub fn jp2t(&self, input: &str, punctuation: bool) -> String {
        let result = if self.dictionary.schema_version < 3
            && !self.dictionary.legacy_jp_variants_rev.is_empty()
        {
            let dict_refs = [
                &self.dictionary.jps_phrases,
                &self.dictionary.jps_characters,
                &self.dictionary.legacy_jp_variants_rev,
            ];
            self.phrases_cut_convert(input, &dict_refs, true)
        } else {
            let dict_refs = [
                &self.dictionary.jps_phrases,
                &self.dictionary.jps_characters,
            ];
            self.phrases_cut_convert(input, &dict_refs, true)
        };
        if punctuation {
            Self::convert_punctuation(result, "s")
        } else {
            result
        }
    }

    /// Applies multiple dictionary-conversion rounds sequentially.
    ///
    /// This helper implements the **multi-stage dictionary pipeline** used by
    /// several OpenCC configurations (such as `s2twp`, `tw2sp`, `hk2s`, etc.).
    ///
    /// Each round is a slice of [`DictMap`] dictionaries applied in priority order.
    /// The output of one round becomes the input to the next.
    ///
    /// Conceptually the pipeline looks like:
    ///
    /// ```text
    /// input
    ///   ↓ round1 (phrase dictionaries)
    ///   ↓ round2 (variant dictionaries)
    ///   ↓ round3 (final normalization)
    /// output
    /// ```
    ///
    /// Internally this simply loops through each round and calls
    /// [`phrases_cut_convert`] with the corresponding dictionary slice.
    ///
    /// # Arguments
    ///
    /// * `input` - The source UTF-8 text.
    /// * `rounds` - Ordered sequence of dictionary rounds.
    /// * `hmm` - Whether to enable Jieba HMM segmentation.
    ///
    /// # Returns
    ///
    /// A newly allocated `String` containing the fully converted text.
    ///
    /// # Notes
    ///
    /// - This function is an **internal helper** used to simplify conversion
    ///   pipelines and reduce nested `phrases_cut_convert` calls.
    /// - Unchanged rounds borrow their input and retain any existing owned buffer.
    ///
    /// [`DictMap`]: DictMap
    #[inline]
    fn convert_rounds(&self, input: &str, rounds: DictRounds<'_>, hmm: bool) -> String {
        let mut iter = rounds.iter();

        let Some(first) = iter.next() else {
            return input.to_owned();
        };

        let mut current = self.phrases_cut_convert_cow(input, first, hmm);

        for round in iter {
            if let Cow::Owned(next) = self.phrases_cut_convert_cow(&current, round, hmm) {
                current = Cow::Owned(next);
            }
        }

        current.into_owned()
    }

    /// Internal character-level Simplified → Traditional conversion.
    ///
    /// Uses only the `st_characters` dictionary, without segmentation or
    /// phrase matching. This helper is not part of the public API.
    fn st<'a>(&self, input: &'a str) -> Cow<'a, str> {
        let dict_refs = [&self.dictionary.st_characters];
        let mut output = ConversionOutput::new(input);
        Self::convert_by_char(input, &dict_refs, &mut output);
        output.finish()
    }

    /// Internal character-level Traditional → Simplified conversion.
    ///
    /// Uses only the `ts_characters` dictionary, without segmentation or
    /// phrase matching. This helper is not part of the public API.
    fn ts<'a>(&self, input: &'a str) -> Cow<'a, str> {
        let dict_refs = [&self.dictionary.ts_characters];
        let mut output = ConversionOutput::new(input);
        Self::convert_by_char(input, &dict_refs, &mut output);
        output.finish()
    }

    /// Converts Chinese text between different variants using a configuration string.
    ///
    /// This is the **generic entry point** for OpenCC-style conversions. It supports
    /// conversion between Simplified, Traditional, Taiwan, Hong Kong, and Japanese
    /// character variants.
    ///
    /// Internally this function parses `config` into [`OpenccConfig`] and dispatches
    /// to the corresponding conversion pipeline.
    ///
    /// For Rust callers, using [`convert_with_config`] with the strongly-typed
    /// [`OpenccConfig`] enum is recommended to avoid string parsing.
    ///
    /// Each round uses the [`OpenCC`] matching rules. With `punctuation` enabled,
    /// `t2s`, `tw2s`, `tw2sp`, `hk2s` and `hk2sp` convert corner quotes to curly
    /// quotes. All other modes, including both Japanese directions, convert
    /// curly quotes to corner quotes. With `false` the final quote pass is skipped.
    ///
    /// # Arguments
    ///
    /// * `input` - The UTF-8 text to convert.
    /// * `config` - Bare configuration name, ASCII case-insensitive, without
    ///   surrounding whitespace or a `.json` suffix. Regional modes ending in
    ///   `p` add vocabulary preferences to character and phrase variants.
    ///
    ///   - `"s2t"`   — Simplified → Traditional
    ///   - `"s2tw"`  — Simplified → Taiwan Traditional
    ///   - `"s2twp"` — Simplified → Taiwan Traditional (regional vocabulary)
    ///   - `"s2hk"`  — Simplified → Hong Kong Traditional
    ///   - `"s2hkp"` — Simplified → Hong Kong Traditional (phrase preferences)
    ///   - `"t2s"`   — Traditional → Simplified
    ///   - `"t2tw"`  — Traditional → Taiwan Traditional
    ///   - `"t2twp"` — Traditional → Taiwan Traditional (regional vocabulary)
    ///   - `"t2hk"`  — Traditional → Hong Kong Traditional
    ///   - `"t2hkp"` — Traditional → Hong Kong Traditional (phrase preferences)
    ///   - `"tw2s"`  — Taiwan Traditional → Simplified
    ///   - `"tw2sp"` — Taiwan Traditional → Simplified (regional vocabulary)
    ///   - `"tw2t"`  — Taiwan Traditional → Standard Traditional
    ///   - `"tw2tp"` — Taiwan Traditional → Standard Traditional (phrase refinement)
    ///   - `"hk2s"`  — Hong Kong Traditional → Simplified
    ///   - `"hk2sp"` — Hong Kong Traditional → Simplified (phrase preferences)
    ///   - `"hk2t"`  — Hong Kong Traditional → Standard Traditional
    ///   - `"hk2tp"` — Hong Kong Traditional → Standard Traditional (phrase normalization)
    ///   - `"jp2t"`  — Japanese Shinjitai → Traditional Chinese
    ///   - `"t2jp"`  — Traditional Chinese → Japanese Shinjitai
    ///
    /// * `punctuation` - Enable the final quote pass described above.
    ///
    /// # Returns
    ///
    /// A newly allocated `String` containing the converted text.
    ///
    /// If `config` is invalid, the function returns a string in the form:
    ///
    /// ```text
    /// Invalid config: <config>
    /// ```
    ///
    /// # Examples
    ///
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let opencc = OpenCC::new();
    ///
    /// let traditional = opencc.convert("“春眠不觉晓，处处闻啼鸟。”", "s2t", true);
    /// let taiwanese = opencc.convert("“春眠不觉晓，处处闻啼鸟。”", "s2tw", true);
    ///
    /// assert_eq!(traditional, "「春眠不覺曉，處處聞啼鳥。」");
    /// assert_eq!(taiwanese, traditional);
    /// assert_eq!(opencc.convert("鼠标", "S2TWP", false), "滑鼠");
    ///
    /// let invalid = opencc.convert("“春眠不觉晓，处处闻啼鸟。”", "unknown", true);
    /// assert_eq!(invalid, "Invalid config: unknown");
    /// ```
    ///
    /// [`convert_with_config`]: OpenCC::convert_with_config
    /// [`OpenccConfig`]: OpenccConfig
    pub fn convert(&self, input: &str, config: &str, punctuation: bool) -> String {
        match OpenccConfig::try_from(config) {
            Ok(cfg) => self.convert_with_config(input, cfg, punctuation),
            Err(_) => {
                format!("Invalid config: {}", config)
            }
        }
    }

    /// Converts Chinese text using a strongly-typed [`OpenccConfig`].
    ///
    /// This method avoids string parsing and is the recommended API for Rust callers.
    /// It also maps cleanly to the C FFI numeric config (`opencc_config_t`).
    ///
    /// # Arguments
    ///
    /// * `input` - UTF-8 text to convert.
    /// * `config_id` - Typed selection of the pipeline described in [`Self::convert`].
    /// * `punctuation` - Enable the final quote pass described in [`Self::convert`].
    ///
    /// # Example
    ///
    /// ```rust
    /// use opencc_jieba_rs::{OpenCC, OpenccConfig};
    ///
    /// let converter = OpenCC::new();
    /// let out = converter.convert_with_config("汉字转换测试", OpenccConfig::S2t, false);
    /// assert_eq!(out, "漢字轉換測試");
    /// ```
    pub fn convert_with_config(
        &self,
        input: &str,
        config_id: OpenccConfig,
        punctuation: bool,
    ) -> String {
        match config_id {
            OpenccConfig::S2t => self.s2t(input, punctuation),
            OpenccConfig::S2tw => self.s2tw(input, punctuation),
            OpenccConfig::S2twp => self.s2twp(input, punctuation),
            OpenccConfig::S2hk => self.s2hk(input, punctuation),
            OpenccConfig::S2hkp => self.s2hkp(input, punctuation),
            OpenccConfig::T2s => self.t2s(input, punctuation),
            OpenccConfig::T2tw => self.t2tw(input, punctuation),
            OpenccConfig::T2twp => self.t2twp(input, punctuation),
            OpenccConfig::T2hk => self.t2hk(input, punctuation),
            OpenccConfig::T2hkp => self.t2hkp(input, punctuation),
            OpenccConfig::Tw2s => self.tw2s(input, punctuation),
            OpenccConfig::Tw2sp => self.tw2sp(input, punctuation),
            OpenccConfig::Tw2t => self.tw2t(input, punctuation),
            OpenccConfig::Tw2tp => self.tw2tp(input, punctuation),
            OpenccConfig::Hk2s => self.hk2s(input, punctuation),
            OpenccConfig::Hk2sp => self.hk2sp(input, punctuation),
            OpenccConfig::Hk2t => self.hk2t(input, punctuation),
            OpenccConfig::Hk2tp => self.hk2tp(input, punctuation),
            OpenccConfig::Jp2t => self.jp2t(input, punctuation),
            OpenccConfig::T2jp => self.t2jp(input, punctuation),
        }
    }

    /// Checks the type of Chinese text (Simplified, Traditional, or Other).
    ///
    /// Takes a UTF-8 prefix of at most 1000 bytes, removes printable ASCII,
    /// ASCII whitespace and `著`, then takes at most 200 bytes of the remainder.
    /// Other punctuation and non-Chinese text can consume the sample budget.
    /// Both cuts respect character boundaries. Only character mappings are tested.
    /// Traditional-to-Simplified changes take precedence for mixed text.
    ///
    /// # Arguments
    ///
    /// * `input` - The input string to check.
    ///
    /// # Returns
    ///
    /// An `i32` code indicating the type of Chinese text:
    /// - `1`: Traditional if `ts_characters` changes the sample.
    /// - `2`: Simplified if only `st_characters` changes it.
    /// - `0`: Empty, unchanged or undetermined.
    ///
    /// # Examples
    ///
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert_eq!(opencc.zho_check("“春眠不觉晓，处处闻啼鸟。”"), 2);
    /// assert_eq!(opencc.zho_check("「春眠不覺曉，處處聞啼鳥。」"), 1);
    /// assert_eq!(opencc.zho_check("Hello World!"), 0);
    /// assert_eq!(opencc.zho_check("汉漢"), 1);
    /// assert_eq!(opencc.zho_check(&("a".repeat(1000) + "漢")), 0);
    /// assert_eq!(opencc.zho_check(&("。".repeat(67) + "漢")), 0);
    /// ```
    pub fn zho_check(&self, input: &str) -> i32 {
        if input.is_empty() {
            return 0;
        }
        let check_length = find_max_utf8_length(input, 1000);
        let _strip_text = strip_regex().replace_all(&input[..check_length], "");
        let max_bytes = find_max_utf8_length(_strip_text.as_ref(), 200);
        let strip_text = &_strip_text[..max_bytes];
        if strip_text != self.ts(strip_text) {
            1
        } else if strip_text != self.st(strip_text) {
            2
        } else {
            0
        }
    }

    /// Converts Chinese punctuation between Simplified and Traditional styles.
    ///
    /// This helper normalizes punctuation according to the specified source style:
    ///
    /// - `"s"` converts Simplified-style punctuation to Traditional-style punctuation.
    /// - `"t"` converts Traditional-style punctuation to Simplified-style punctuation.
    ///
    /// # Arguments
    ///
    /// * `text` - The input text whose punctuation will be converted.
    /// * `style` - The source punctuation style: `"s"` for Simplified or `"t"` for Traditional.
    ///
    /// # Returns
    ///
    /// A `String` with punctuation converted to the opposite style.
    fn convert_punctuation(text: String, style: &str) -> String {
        match Self::convert_punctuation_cow(&text, style) {
            Cow::Borrowed(_) => text,
            Cow::Owned(out) => out,
        }
    }

    fn convert_punctuation_cow<'a>(text: &'a str, style: &str) -> Cow<'a, str> {
        map_chars_cow(text, |ch| match (style, ch) {
            ("s", '“') => '「',
            ("s", '”') => '」',
            ("s", '‘') => '『',
            ("s", '’') => '』',
            ("t", '「') => '“',
            ("t", '」') => '”',
            ("t", '『') => '‘',
            ("t", '』') => '’',
            _ => ch,
        })
    }
}

/// Keyword extraction, available with the default-enabled `keywords` feature.
#[cfg(feature = "keywords")]
impl OpenCC {
    /// Extracts top keywords using the TextRank algorithm.
    ///
    /// TextRank is a graph-based algorithm that ranks words based on co-occurrence.
    /// This method segments the input, builds a co-occurrence graph, and returns the
    /// highest-scoring keywords.
    ///
    /// Requires the default-enabled `keywords` feature. Jieba segments with HMM disabled.
    /// Candidates need at least two Unicode scalar values. Jieba excludes built-in
    /// English stop words case-insensitively. TextRank considers the next four
    /// positions in a five-token window, counting rejected tokens toward its span.
    ///
    /// # Arguments
    ///
    /// * `input` - Text to segment after removing CR and LF without inserting spaces.
    /// * `top_k` - Maximum number of distinct keywords. Zero returns an empty vector.
    ///
    /// # Returns
    ///
    /// A `Vec<String>` of keywords sorted by importance.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert!(opencc.keyword_extract_textrank("自然语言处理", 0).is_empty());
    /// let keywords = opencc.keyword_extract_textrank("自然语言处理和机器学习", 5);
    /// println!("{:?}", keywords);
    /// ```
    pub fn keyword_extract_textrank(&self, input: &str, top_k: usize) -> Vec<String> {
        keyword_extract_internal(&self.jieba, input, top_k, KeywordMethod::TextRank, None)
    }

    /// Extracts top keywords using the TextRank algorithm with optional POS filtering.
    ///
    /// This method performs word segmentation and applies the TextRank algorithm
    /// to rank keywords based on co-occurrence relationships. It optionally filters
    /// candidate words by part-of-speech (POS) tags before ranking.
    ///
    /// Requires the default-enabled `keywords` feature. Jieba segments with HMM disabled.
    /// Candidates need at least two Unicode scalar values. Jieba excludes built-in
    /// English stop words case-insensitively. TextRank considers the next four
    /// positions in a five-token window, counting rejected tokens toward its span.
    ///
    /// # Arguments
    ///
    /// * `input` - Text to segment after removing CR and LF without inserting spaces.
    /// * `top_k` - Maximum number of distinct keywords. Zero returns an empty vector.
    /// * `allowed_pos` - Match POS tags exactly. See [`POS_KEYWORDS`](crate::POS_KEYWORDS).
    ///   `None` and `Some(&[])` disable POS filtering. Length and stop-word checks still apply.
    ///
    /// # Returns
    ///
    /// A `Vec<String>` of distinct keywords in descending score order.
    ///
    /// # Example
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let opencc = OpenCC::new();
    ///
    /// let keywords = opencc.keyword_extract_textrank_pos(
    ///     "自然语言处理和机器学习",
    ///     5,
    ///     Some(&["n", "nr", "v"]),
    /// );
    ///
    /// println!("{:?}", keywords);
    /// ```
    ///
    /// # Notes
    ///
    /// - POS tags follow the Jieba tagging scheme.
    /// - Common useful tags include:
    ///   - `"n"`  (noun)
    ///   - `"nr"` (person name)
    ///   - `"ns"` (place name)
    ///   - `"nt"` (organization)
    ///   - `"v"`  (verb)
    ///
    /// - Use [`POS_KEYWORDS`](crate::POS_KEYWORDS) for a preset of noun and verb tags.
    ///
    /// # See also
    ///
    /// - [`keyword_extract_textrank`](Self::keyword_extract_textrank)
    /// - [`keyword_weight_textrank`](Self::keyword_weight_textrank)
    /// - [`keyword_weight_textrank_pos`](Self::keyword_weight_textrank_pos)
    ///
    /// # Since
    /// v0.7.4
    pub fn keyword_extract_textrank_pos(
        &self,
        input: &str,
        top_k: usize,
        allowed_pos: Option<&[&str]>,
    ) -> Vec<String> {
        keyword_extract_internal(
            &self.jieba,
            input,
            top_k,
            KeywordMethod::TextRank,
            allowed_pos,
        )
    }

    /// Returns weighted keywords using the TextRank algorithm.
    ///
    /// Requires the default-enabled `keywords` feature. Jieba segments with HMM disabled.
    /// Candidates need at least two Unicode scalar values. Jieba excludes built-in
    /// English stop words case-insensitively. TextRank considers the next four
    /// positions in a five-token window, counting rejected tokens toward its span.
    ///
    /// # Arguments
    ///
    /// * `input` - Text to segment after removing CR and LF without inserting spaces.
    /// * `top_k` - Maximum number of distinct keywords. Zero returns an empty vector.
    ///
    /// # Returns
    ///
    /// Results are ordered by descending score. Each [`Keyword`](crate::Keyword)
    /// contains the extracted word (`keyword`), its TextRank score (`weight`)
    /// and its POS `tag` even without POS filtering.
    /// Scores rank results within this input. They are not probabilities or
    /// directly comparable across algorithms.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let weighted = opencc.keyword_weight_textrank("自然语言处理和机器学习", 5);
    /// assert!(!weighted.is_empty());
    /// assert!(weighted.iter().all(|kw| !kw.tag.is_empty()));
    /// for kw in weighted {
    ///     println!("{} [{}]: {}", kw.keyword, kw.tag, kw.weight);
    /// }
    /// ```
    ///
    pub fn keyword_weight_textrank(&self, input: &str, top_k: usize) -> Vec<Keyword> {
        keyword::keyword_weight_textrank_internal(&self.jieba, input, top_k, None)
    }

    /// Returns weighted keywords using the TextRank algorithm with optional POS filtering.
    ///
    /// This method behaves the same as [`Self::keyword_weight_textrank`], but allows filtering
    /// by part-of-speech (POS) tags.
    ///
    /// Requires the default-enabled `keywords` feature. Jieba segments with HMM disabled.
    /// Candidates need at least two Unicode scalar values. Jieba excludes built-in
    /// English stop words case-insensitively. TextRank considers the next four
    /// positions in a five-token window, counting rejected tokens toward its span.
    ///
    /// # Arguments
    ///
    /// * `input` - Text to segment after removing CR and LF without inserting spaces.
    /// * `top_k` - Maximum number of distinct keywords. Zero returns an empty vector.
    /// * `allowed_pos` - Match POS tags exactly. See [`POS_KEYWORDS`](crate::POS_KEYWORDS).
    ///   `None` and `Some(&[])` disable POS filtering. Length and stop-word checks still apply.
    ///
    /// # Returns
    ///
    /// Results are ordered by descending score. Each [`Keyword`](crate::Keyword)
    /// contains the extracted word (`keyword`), its TextRank score (`weight`)
    /// and its POS `tag` even without POS filtering.
    /// Scores rank results within this input. They are not probabilities or
    /// directly comparable across algorithms.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let weighted = opencc.keyword_weight_textrank_pos(
    ///     "自然语言处理和机器学习",
    ///     5,
    ///     Some(&["n", "nr", "v"]),
    /// );
    /// for kw in weighted {
    ///     assert!(["n", "nr", "v"].contains(&kw.tag.as_str()));
    ///     println!("{} [{}]: {}", kw.keyword, kw.tag, kw.weight);
    /// }
    /// ```
    ///
    /// # Since
    /// v0.7.4
    pub fn keyword_weight_textrank_pos(
        &self,
        input: &str,
        top_k: usize,
        allowed_pos: Option<&[&str]>,
    ) -> Vec<Keyword> {
        keyword::keyword_weight_textrank_internal(&self.jieba, input, top_k, allowed_pos)
    }

    /// Extracts top keywords using the TF-IDF algorithm.
    ///
    /// TF-IDF combines term frequency with inverse document frequency.
    ///
    /// Requires the default-enabled `keywords` feature. Jieba segments with HMM disabled.
    /// Candidates need at least two Unicode scalar values. Jieba excludes built-in
    /// English stop words case-insensitively. TF-IDF multiplies relative frequency
    /// among accepted tokens by bundled IDF, using the median IDF for unknown terms.
    ///
    /// # Arguments
    ///
    /// * `input` - Text to segment after removing CR and LF without inserting spaces.
    /// * `top_k` - Maximum number of distinct keywords. Zero returns an empty vector.
    ///
    /// # Returns
    ///
    /// A `Vec<String>` of top-ranked keywords.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// assert!(opencc.keyword_extract_tfidf("THE and 我", 5).is_empty());
    /// let keywords = opencc.keyword_extract_tfidf("深度学习正在改变人工智能", 5);
    /// println!("{:?}", keywords);
    /// ```
    pub fn keyword_extract_tfidf(&self, input: &str, top_k: usize) -> Vec<String> {
        keyword_extract_internal(&self.jieba, input, top_k, KeywordMethod::TfIdf, None)
    }

    /// Extracts top keywords using the TF-IDF algorithm with optional POS filtering.
    ///
    /// This method performs word segmentation and ranks keywords based on their
    /// TF-IDF (Term Frequency–Inverse Document Frequency) scores. It optionally
    /// filters candidate words by part-of-speech (POS) tags before ranking.
    ///
    /// Requires the default-enabled `keywords` feature. Jieba segments with HMM disabled.
    /// Candidates need at least two Unicode scalar values. Jieba excludes built-in
    /// English stop words case-insensitively. TF-IDF multiplies relative frequency
    /// among accepted tokens by bundled IDF, using the median IDF for unknown terms.
    ///
    /// # Arguments
    ///
    /// * `input` - Text to segment after removing CR and LF without inserting spaces.
    /// * `top_k` - Maximum number of distinct keywords. Zero returns an empty vector.
    /// * `allowed_pos` - Match POS tags exactly. See [`POS_KEYWORDS`](crate::POS_KEYWORDS).
    ///   `None` and `Some(&[])` disable POS filtering. Length and stop-word checks still apply.
    ///
    /// # Returns
    ///
    /// A `Vec<String>` of distinct keywords in descending score order.
    ///
    /// # Example
    /// ```
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let opencc = OpenCC::new();
    ///
    /// let keywords = opencc.keyword_extract_tfidf_pos(
    ///     "深度学习正在改变人工智能",
    ///     5,
    ///     Some(&["n", "nr", "v"]),
    /// );
    ///
    /// println!("{:?}", keywords);
    /// ```
    ///
    /// # Notes
    ///
    /// - POS tags follow the Jieba tagging scheme.
    /// - Common useful tags include:
    ///   - `"n"`  (noun)
    ///   - `"nr"` (person name)
    ///   - `"ns"` (place name)
    ///   - `"nt"` (organization)
    ///   - `"v"`  (verb)
    ///
    /// - For missing terms, TF-IDF uses the median IDF from the embedded table.
    ///
    /// # See also
    ///
    /// - [`keyword_extract_tfidf`](Self::keyword_extract_tfidf)
    /// - [`keyword_weight_tfidf`](Self::keyword_weight_tfidf)
    /// - [`keyword_weight_tfidf_pos`](Self::keyword_weight_tfidf_pos)
    ///
    /// # Since
    /// v0.7.4
    pub fn keyword_extract_tfidf_pos(
        &self,
        input: &str,
        top_k: usize,
        allowed_pos: Option<&[&str]>,
    ) -> Vec<String> {
        keyword_extract_internal(&self.jieba, input, top_k, KeywordMethod::TfIdf, allowed_pos)
    }

    /// Returns weighted keywords using the TF-IDF algorithm.
    ///
    /// Requires the default-enabled `keywords` feature. Jieba segments with HMM disabled.
    /// Candidates need at least two Unicode scalar values. Jieba excludes built-in
    /// English stop words case-insensitively. TF-IDF multiplies relative frequency
    /// among accepted tokens by bundled IDF, using the median IDF for unknown terms.
    ///
    /// # Arguments
    ///
    /// * `input` - Text to segment after removing CR and LF without inserting spaces.
    /// * `top_k` - Maximum number of distinct keywords. Zero returns an empty vector.
    ///
    /// # Returns
    ///
    /// Results are ordered by descending score. Each [`Keyword`](crate::Keyword)
    /// contains the extracted word (`keyword`), its TF-IDF score (`weight`)
    /// and its POS `tag` even without POS filtering.
    /// Scores rank results within this input. They are not probabilities or
    /// directly comparable across algorithms.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let weighted = opencc.keyword_weight_tfidf("深度学习正在改变人工智能", 5);
    /// assert!(!weighted.is_empty());
    /// assert!(weighted.windows(2).all(|pair| pair[0].weight >= pair[1].weight));
    /// for kw in weighted {
    ///     println!("{} [{}]: {}", kw.keyword, kw.tag, kw.weight);
    /// }
    /// ```
    ///
    pub fn keyword_weight_tfidf(&self, input: &str, top_k: usize) -> Vec<Keyword> {
        keyword::keyword_weight_tfidf_internal(&self.jieba, input, top_k, None)
    }

    /// Returns weighted keywords using the TF-IDF algorithm with optional POS filtering.
    ///
    /// This method behaves the same as [`Self::keyword_weight_tfidf`], but allows filtering
    /// by part-of-speech (POS) tags.
    ///
    /// Requires the default-enabled `keywords` feature. Jieba segments with HMM disabled.
    /// Candidates need at least two Unicode scalar values. Jieba excludes built-in
    /// English stop words case-insensitively. TF-IDF multiplies relative frequency
    /// among accepted tokens by bundled IDF, using the median IDF for unknown terms.
    ///
    /// # Arguments
    ///
    /// * `input` - Text to segment after removing CR and LF without inserting spaces.
    /// * `top_k` - Maximum number of distinct keywords. Zero returns an empty vector.
    /// * `allowed_pos` - Match POS tags exactly. See [`POS_KEYWORDS`](crate::POS_KEYWORDS).
    ///   `None` and `Some(&[])` disable POS filtering. Length and stop-word checks still apply.
    ///
    /// # Returns
    ///
    /// Results are ordered by descending score. Each [`Keyword`](crate::Keyword)
    /// contains the extracted word (`keyword`), its TF-IDF score (`weight`)
    /// and its POS `tag` even without POS filtering.
    /// Scores rank results within this input. They are not probabilities or
    /// directly comparable across algorithms.
    ///
    /// # Example
    /// ```
    /// let opencc = opencc_jieba_rs::OpenCC::new();
    /// let input = "深度学习正在改变人工智能";
    /// assert_eq!(
    ///     opencc.keyword_weight_tfidf_pos(input, 5, Some(&[])),
    ///     opencc.keyword_weight_tfidf_pos(input, 5, None),
    /// );
    /// let weighted = opencc.keyword_weight_tfidf_pos(
    ///     input,
    ///     5,
    ///     Some(&["n", "nr", "v"]),
    /// );
    /// for kw in weighted {
    ///     assert!(["n", "nr", "v"].contains(&kw.tag.as_str()));
    ///     println!("{} [{}]: {}", kw.keyword, kw.tag, kw.weight);
    /// }
    /// ```
    ///
    /// # Since
    /// v0.7.4
    pub fn keyword_weight_tfidf_pos(
        &self,
        input: &str,
        top_k: usize,
        allowed_pos: Option<&[&str]>,
    ) -> Vec<Keyword> {
        keyword::keyword_weight_tfidf_internal(&self.jieba, input, top_k, allowed_pos)
    }
}

impl OpenCC {
    /// Normalizes CJK Compatibility Ideographs with the built-in Unicode table.
    ///
    /// It performs an optional Unicode compatibility normalization pre-pass and
    /// does not change this [`OpenCC`] instance, the selected OpenCC config,
    /// conversion dictionaries, segmentation behavior, script detection, or
    /// punctuation conversion.
    ///
    /// Use this before [`OpenCC::convert`] or [`OpenCC::convert_with_config`]
    /// when input may contain CJK Compatibility Ideographs such as `金` and you
    /// want upstream OpenCC-compatible behavior. Unmapped compatibility
    /// ideographs remain unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let cc = OpenCC::new();
    /// assert_eq!(cc.normalize_compat("金庸"), "金庸");
    /// ```
    ///
    /// Normalize before applying an OpenCC conversion:
    ///
    /// ```rust
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let cc = OpenCC::new();
    /// let normalized = cc.normalize_compat("金庸小說");
    /// let converted = cc.convert(&normalized, "s2t", false);
    ///
    /// assert_eq!(converted, "金庸小說");
    /// ```
    pub fn normalize_compat(&self, text: &str) -> String {
        compat_ideographs::normalize_compat_ideographs(text)
    }

    /// Applies the full built-in compatibility normalization pre-pass.
    ///
    /// This combines the standard CJK Compatibility Ideograph mappings with the
    /// crate's curated Unicode
    /// compatibility mappings.
    ///
    /// It is the extended form of [`OpenCC::normalize_compat`]. In addition to
    /// Unicode CJK Compatibility Ideographs, it normalizes selected Unicode
    /// radicals, glyph variants, punctuation forms, and known text-extraction
    /// artifacts used by this crate's curated compatibility table.
    ///
    /// This operation is independent of OpenCC conversion. It does not change this
    /// [`OpenCC`] instance, the selected config, dictionaries, segmentation,
    /// script detection, IDS handling, or punctuation conversion.
    ///
    /// Every curated mapping is one Unicode scalar value to one Unicode scalar
    /// value. Unmapped characters are preserved unchanged.
    ///
    /// Use this as a pre-processing step before [`OpenCC::convert`] or
    /// [`OpenCC::convert_with_config`] when input may contain broader Unicode or
    /// extracted-text compatibility forms, such as text produced by PDF or
    /// document extraction.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let cc = OpenCC::new();
    ///
    /// // Includes ordinary CJK Compatibility Ideograph normalization.
    /// assert_eq!(cc.normalize_compat_extended("金庸"), "金庸");
    /// ```
    ///
    /// Each scalar is mapped once. A changed compatibility ideograph takes
    /// precedence over a curated mapping for the same input scalar.
    ///
    /// ```rust
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let cc = OpenCC::new();
    /// let normalized = cc.normalize_compat_extended("金庸聼");
    ///
    /// assert_eq!(normalized, "金庸聽");
    /// ```
    ///
    /// A typical processing pipeline is compatibility normalization first and
    /// OpenCC conversion second:
    ///
    /// ```rust
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let cc = OpenCC::new();
    /// let normalized = cc.normalize_compat_extended("金庸小說");
    /// let converted = cc.convert(&normalized, "s2t", false);
    ///
    /// assert_eq!(converted, "金庸小說");
    /// ```
    pub fn normalize_compat_extended(&self, text: &str) -> String {
        unicode_compat::normalize_unicode_compat_all(text)
    }

    /// Normalizes text using only the curated Unicode compatibility table.
    ///
    /// This applies mappings from `data/Unicode_Compatibility.txt` without
    /// applying the built-in CJK Compatibility Ideograph table used by
    /// [`OpenCC::normalize_compat`].
    ///
    /// This lower-level helper is useful when callers specifically want the
    /// crate's curated Unicode normalization rules without also normalizing
    /// characters from the CJK Compatibility Ideographs blocks.
    ///
    /// Each mapping replaces one Unicode scalar with one other scalar.
    /// Unmapped characters pass through. This method
    /// does not modify this [`OpenCC`] instance or participate in OpenCC
    /// dictionary conversion.
    ///
    /// Most applications that want the complete compatibility pre-processing
    /// behavior should prefer [`OpenCC::normalize_compat_extended`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let cc = OpenCC::new();
    ///
    /// assert_eq!(cc.normalize_unicode_compat("聼"), "聽");
    /// ```
    ///
    /// Unlike [`OpenCC::normalize_compat_extended`], this method does not apply
    /// the CJK Compatibility Ideograph table:
    ///
    /// ```rust
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let cc = OpenCC::new();
    ///
    /// assert_eq!(cc.normalize_unicode_compat("金"), "金");
    /// assert_eq!(cc.normalize_compat_extended("金"), "金");
    /// ```
    pub fn normalize_unicode_compat(&self, text: &str) -> String {
        unicode_compat::normalize_unicode_compat(text)
    }

    // DeTofu

    /// Replaces mapped CJK extension characters with display fallbacks.
    /// Unmapped characters pass through. Glyph coverage depends on the font.
    ///
    /// This is a convenience wrapper around the internal DeTofu implementation. It is intended
    /// for environments with incomplete rare-character font coverage, such as
    /// some systems, browsers, e-book readers, document viewers, or mobile
    /// platforms where non-BMP CJK extension characters may render as tofu boxes
    /// (□) or missing-glyph placeholders.
    ///
    /// DeTofu is a display compatibility pass. It does not modify OpenCC
    /// conversion dictionaries, phrase matching, regional variant selection,
    /// script detection, or punctuation conversion.
    ///
    /// For converted text, apply DeTofu after [`OpenCC::convert`] or
    /// [`OpenCC::convert_with_config`].
    ///
    /// `level` selects eligible mappings by extension label (B through I):
    ///
    /// - `ExtB` → ExtB and above
    /// - `ExtC` → ExtC and above
    /// - `ExtD` → ExtD and above
    /// - ...
    /// - `ExtI` → ExtI only
    ///
    /// # Examples
    ///
    /// Convert text normally:
    ///
    /// ```rust
    /// use opencc_jieba_rs::OpenCC;
    ///
    /// let cc = OpenCC::new();
    ///
    /// let converted = cc.convert(
    ///     "儼驂騑於上路，訪風景於崇阿",
    ///     "t2s",
    ///     false,
    /// );
    ///
    /// assert_eq!(converted, "俨骖𬴂于上路，访风景于崇阿");
    /// ```
    ///
    /// Apply DeTofu directly when text already contains rare extension
    /// characters:
    ///
    /// ```rust
    /// use opencc_jieba_rs::{DetofuLevel, OpenCC};
    ///
    /// let cc = OpenCC::new();
    /// let safe = cc.detofu("骖𬴂", DetofuLevel::ExtB);
    ///
    /// assert_eq!(safe, "骖騑");
    /// ```
    ///
    /// Apply DeTofu to the converted text for display:
    ///
    /// ```rust
    /// use opencc_jieba_rs::{DetofuLevel, OpenCC};
    ///
    /// let cc = OpenCC::new();
    ///
    /// let converted = cc.convert(
    ///     "儼驂騑於上路，訪風景於崇阿",
    ///     "t2s",
    ///     false,
    /// );
    ///
    /// let safe = cc.detofu(&converted, DetofuLevel::ExtB);
    ///
    /// assert_eq!(safe, "俨骖騑于上路，访风景于崇阿");
    /// ```
    pub fn detofu(&self, text: &str, level: DetofuLevel) -> String {
        detofu::detofu(text, level)
    }

    /// Appends the result of [`Self::detofu`] to `output`.
    ///
    /// The built-in DeTofu table is initialized once and shared across calls.
    ///
    /// The function appends to `output` and grows its capacity if necessary.
    /// Call [`String::clear`] first when reusing a buffer for an independent
    /// result.
    ///
    /// DeTofu is independent of this `OpenCC` instance's conversion
    /// dictionaries. The method is provided as a convenient high-level entry
    /// point for callers that already use `OpenCC`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use opencc_jieba_rs::{DetofuLevel, OpenCC};
    ///
    /// let cc = OpenCC::new();
    /// let mut output = String::from("結果：");
    ///
    /// cc.detofu_into("骖𬴂", DetofuLevel::ExtB, &mut output);
    ///
    /// assert_eq!(output, "結果：骖騑");
    /// output.clear();
    /// cc.detofu_into("普通文字", DetofuLevel::ExtB, &mut output);
    /// assert_eq!(output, "普通文字");
    /// ```
    pub fn detofu_into(&self, input: &str, level: DetofuLevel, output: &mut String) {
        detofu::detofu_into(input, level, output);
    }

    /// Converts non-BMP CJK extension characters using the built-in DeTofu
    /// mappings plus a user-supplied fallback file.
    ///
    /// Custom mappings are merged with the built-in table. If the same tofu-risk
    /// character exists in both sources, the last eligible custom entry wins.
    /// Entries below `level` are skipped. See [`DetofuMap::with_custom_file`]
    /// for parsing and I/O errors.
    ///
    /// The file format is UTF-8 text with tab-separated fields:
    ///
    /// ```text
    /// 𣭲	氄	B
    /// ```
    ///
    /// Format:
    ///
    /// ```text
    /// tofu_char<TAB>fallback_char<TAB>extension
    /// ```
    ///
    /// The extension column accepts the same labels as [`DetofuLevel::parse`].
    ///
    /// Lines beginning with `#` and blank lines are ignored.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use opencc_jieba_rs::{DetofuLevel, OpenCC};
    ///
    /// let cc = OpenCC::new();
    ///
    /// let safe = cc.detofu_with_custom_file(
    ///     "𣭲毛",
    ///     DetofuLevel::ExtB,
    ///     "custom_tofu.txt",
    /// )?;
    ///
    /// assert_eq!(safe, "氄毛");
    ///
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn detofu_with_custom_file<P: AsRef<Path>>(
        &self,
        input: &str,
        level: DetofuLevel,
        path: P,
    ) -> io::Result<String> {
        let map = DetofuMap::builtin(level).with_custom_file(path)?;
        Ok(map.detofu(input))
    }

    /// Converts non-BMP CJK extension characters using the built-in DeTofu
    /// mappings plus user-supplied fallback pairs.
    ///
    /// Custom pairs are merged with the built-in table. If the same tofu-risk
    /// character exists in both sources, the custom pair takes precedence.
    ///
    /// Unlike custom fallback files, direct pairs do not carry an extension column,
    /// so they apply regardless of `level`, even to BMP characters. The last pair wins.
    ///
    /// # Example
    ///
    /// ```rust
    /// use opencc_jieba_rs::{DetofuLevel, OpenCC};
    ///
    /// let cc = OpenCC::new();
    ///
    /// let safe = cc.detofu_with_custom_pairs(
    ///     "𣭲毛",
    ///     DetofuLevel::ExtB,
    ///     &[('𣭲', '氄')],
    /// );
    ///
    /// assert_eq!(safe, "氄毛");
    /// ```
    pub fn detofu_with_custom_pairs(
        &self,
        input: &str,
        level: DetofuLevel,
        pairs: &[(char, char)],
    ) -> String {
        DetofuMap::builtin(level)
            .with_custom_pairs(pairs)
            .detofu(input)
    }
}

/// Provides a default [`OpenCC`] instance.
///
/// This is equivalent to calling [`OpenCC::new`]. It allows `OpenCC`
/// to integrate with common Rust patterns where types implement
/// [`Default`], such as:
///
/// - `OpenCC::default()`
/// - `#[derive(Default)]` in structs containing `OpenCC`
/// - generic APIs requiring `T: Default`
///
/// # Examples
///
/// ```
/// use opencc_jieba_rs::OpenCC;
///
/// let opencc = OpenCC::default();
/// let result = opencc.convert("汉字", "s2t", false);
///
/// assert_eq!(result, "漢字");
/// ```
///
/// [`Default`]: Default
impl Default for OpenCC {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns the maximum valid UTF-8 byte length for a string slice, ensuring no partial characters.
///
/// This function is useful when you need to truncate a string to a maximum byte count
/// without splitting multibyte UTF-8 characters.
///
/// # Arguments
///
/// * `sv` - The input string slice. The result is capped at `sv.len()`.
/// * `max_byte_count` - The maximum allowed byte count.
///
/// # Returns
///
/// The largest character boundary at or below `min(sv.len(), max_byte_count)`.
///
/// # Examples
///
/// ```
/// use opencc_jieba_rs::find_max_utf8_length;
/// let s = "你好abc";
/// let max_len = find_max_utf8_length(s, 7);
/// assert_eq!(&s[..max_len], "你好a");
/// ```
pub fn find_max_utf8_length(sv: &str, max_byte_count: usize) -> usize {
    // 1. No longer than max byte count
    if sv.len() <= max_byte_count {
        return sv.len();
    }
    // 2. Longer than byte count
    let mut byte_count = max_byte_count;
    while byte_count > 0 && (sv.as_bytes()[byte_count] & 0b11000000) == 0b10000000 {
        byte_count -= 1;
    }
    byte_count
}

/// Removes line-break characters only when present, borrowing otherwise.
///
/// Keyword extraction APIs normalize CR/LF before passing text into
/// Jieba-based ranking. Returning [`Cow`] avoids allocating for the common
/// case where the input is already single-line.
#[inline]
#[cfg(feature = "keywords")]
pub(crate) fn strip_newlines_cow(input: &str) -> Cow<'_, str> {
    if input.as_bytes().iter().any(|&b| b == b'\n' || b == b'\r') {
        Cow::Owned(input.replace(['\n', '\r'], ""))
    } else {
        Cow::Borrowed(input)
    }
}

type ParsedUserEntry<'a> = (&'a str, Option<usize>, Option<&'a str>);

/// Validate the entire file before mutating the tokenizer. Suggestions are
/// deferred until application so they see all preceding entries.
fn parse_user_dict(text: &str) -> Result<Vec<ParsedUserEntry<'_>>, OpenccError> {
    let mut entries = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let mut fields = line.split_whitespace();
        let Some(word) = fields.next() else {
            continue;
        };
        let second = fields.next();
        let third = fields.next();
        if fields.next().is_some() {
            return Err(OpenccError::UserDictParse(format!(
                "line {} invalid format: expected `word [freq] [tag]`",
                idx + 1
            )));
        }
        let (freq, tag) = match second {
            None => (None, None),
            Some(value) => match value.parse::<usize>() {
                Ok(freq) => (Some(freq), third),
                Err(_) if third.is_none() && value.chars().all(char::is_alphabetic) => {
                    (None, Some(value))
                }
                Err(_) => {
                    return Err(OpenccError::UserDictParse(format!(
                        "line {} invalid frequency `{}`",
                        idx + 1,
                        value
                    )));
                }
            },
        };
        if tag.is_some_and(|tag| tag.contains('\0')) {
            return Err(OpenccError::UserDictParse(format!(
                "line {} tag must not contain NUL",
                idx + 1
            )));
        }
        entries.push((word, freq, tag));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn user_dictionary_formats_and_errors() {
        assert_eq!(
            parse_user_dict("甲\n乙 0\n丙 v\n丁 3 n").unwrap(),
            vec![
                ("甲", None, None),
                ("乙", Some(0), None),
                ("丙", None, Some("v")),
                ("丁", Some(3), Some("n")),
            ]
        );
        for bad in [
            "-1",
            "1.5",
            "3x",
            "18446744073709551616",
            "bad n",
            "3 n extra",
        ] {
            let err = parse_user_dict(&format!("甲\n\n乙 {bad}")).unwrap_err();
            assert!(err.to_string().contains("line 3"));
        }
    }

    #[test]
    fn segmentation_dispatch_uses_separate_byte_thresholds() {
        let input = "a ".repeat(TOKENIZE_PARALLEL_THRESHOLD / 2 + 1);
        for workers in [1, 2, 4] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap()
                .install(|| {
                    for threshold in [PARALLEL_THRESHOLD, TOKENIZE_PARALLEL_THRESHOLD] {
                        for size in [threshold - 1, threshold, threshold + 1] {
                            let chunks = parallel_segmentation_chunks(
                                &input[..size],
                                BoundaryPolicy::Default,
                                threshold,
                            );
                            assert_eq!(chunks.is_some(), workers > 1 && size >= threshold);
                        }
                    }
                    let uninterrupted = "a".repeat(TOKENIZE_PARALLEL_THRESHOLD);
                    assert!(parallel_segmentation_chunks(
                        &uninterrupted,
                        BoundaryPolicy::Default,
                        TOKENIZE_PARALLEL_THRESHOLD,
                    )
                    .is_none());
                });
        }
    }

    #[test]
    fn lazy_output_handles_identity_deletion_and_utf8_growth() {
        for (input, parts, expected, borrowed) in [
            ("甲🙂", vec!["甲", "🙂"], "甲🙂", true),
            ("甲🙂", vec!["甲"], "甲", false),
            ("ab", vec!["a", "🙂"], "a🙂", false),
            ("甲🙂", vec!["甲", ""], "甲", false),
            ("", vec![], "", true),
        ] {
            let mut out = ConversionOutput::new(input);
            for part in parts {
                out.push_str(part);
            }
            let out = out.finish();
            assert_eq!(out, expected);
            assert_eq!(matches!(out, Cow::Borrowed(_)), borrowed);
        }
    }

    #[test]
    fn conversion_borrows_identity_and_preserves_dictionary_precedence() {
        let cc = opencc_with_dictionary(Dictionary::default(), &["甲乙丙"]);
        let identity = dict(&[("甲乙丙", "甲乙丙")]);
        let changes = dict(&[("甲", "丁")]);
        for input in ["", "甲乙丙", "Hello world!", &"甲乙丙，".repeat(400)] {
            let out = cc.phrases_cut_convert_cow(input, &[&identity, &changes], false);
            assert!(matches!(out, Cow::Borrowed(_)));
            assert_eq!(out, input);
        }
        assert_eq!(cc.phrases_cut_convert_cow("甲", &[&changes], false), "丁");
    }

    #[test]
    fn chunk_conversion_keeps_fallback_precedence_and_delimiters() {
        let cc = opencc_with_dictionary(Dictionary::default(), &["甲乙𠀀丙", "后台"]);
        let first = dict(&[("甲乙", "短"), ("𠀀", "異"), ("后台", "後臺"), ("，", "!")]);
        let second = dict(&[("甲乙", "次"), ("后台", "後台"), ("丙", "尾")]);
        let input = "甲乙𠀀丙，后台\r\n🙂 ".repeat(512);
        let expected = "短異尾，後臺\r\n🙂 ".repeat(512);

        for threads in [1, 4] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            for hmm in [false, true] {
                assert_eq!(
                    pool.install(|| cc.phrases_cut_convert(&input, &[&first, &second], hmm)),
                    expected
                );
            }
        }
    }

    #[test]
    fn scalar_mapping_borrows_and_only_maps_once() {
        assert!(matches!(map_chars_cow("普通🙂", |c| c), Cow::Borrowed(_)));
        assert_eq!(
            map_chars_cow("a甲", |c| match c {
                'a' => '甲',
                '甲' => 'b',
                _ => c,
            }),
            "甲b"
        );
        assert!(matches!(
            OpenCC::convert_punctuation_cow("普通🙂", "s"),
            Cow::Borrowed(_)
        ));
        assert_eq!(
            OpenCC::convert_punctuation_cow("“甲”‘乙’", "s"),
            "「甲」『乙』"
        );
        assert_eq!(
            OpenCC::convert_punctuation_cow("「甲」『乙』", "t"),
            "“甲”‘乙’"
        );
        let input = String::from("普通🙂");
        let ptr = input.as_ptr();
        let output = OpenCC::convert_punctuation(input, "s");
        assert_eq!(output.as_ptr(), ptr);
    }

    #[test]
    fn incremental_join_preserves_empty_tokens() {
        for delimiter in [" ", "/", "|", ""] {
            for words in [vec![], vec![""], vec!["", ""], vec!["", "南京", "", ""]] {
                let mut output = String::new();
                let mut present = false;
                for word in &words {
                    OpenCC::append_joined(&mut output, &mut present, word, delimiter);
                }
                assert_eq!(output, words.join(delimiter));
                assert_eq!(present, !words.is_empty());
            }
        }
    }

    fn dict(entries: &[(&str, &str)]) -> DictMap {
        let mut map = DictMap::default();
        for (from, to) in entries {
            map.insert_with_len(
                (*from).to_string(),
                (*to).to_string(),
                from.chars().count() as u16,
            );
        }
        map
    }

    fn opencc_with_dictionary(dictionary: Dictionary, words: &[&str]) -> OpenCC {
        let mut jieba = Jieba::new();
        for word in words {
            jieba.add_word(word, Some(100_000), Some("n"));
        }

        OpenCC {
            jieba: Arc::new(jieba),
            dictionary,
        }
    }

    #[test]
    fn tw_forward_variants_apply_phrases_before_characters() {
        let dictionary = Dictionary {
            tw_variants_phrases: dict(&[("純喫茶", "純喫茶")]),
            tw_variants: dict(&[("喫", "吃")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["純喫茶"]);

        assert_eq!(opencc.t2tw("純喫茶", false), "純喫茶");
        assert_eq!(opencc.t2tw("喫", false), "吃");
    }

    #[test]
    fn s2twp_combines_taiwan_dictionaries_in_second_round() {
        let dictionary = Dictionary {
            tw_phrases: dict(&[("甲", "乙")]),
            tw_variants_phrases: dict(&[("甲", "丁")]),
            tw_variants: dict(&[("乙", "丙")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["甲", "乙"]);

        // Taiwan phrases have first priority within round 2, and their output
        // is not fed through a separate Taiwan-variant round afterward.
        assert_eq!(opencc.s2twp("甲", false), "乙");
    }

    #[test]
    fn t2twp_uses_one_pass_with_dictionary_precedence() {
        let dictionary = Dictionary {
            tw_phrases: dict(&[("甲", "乙")]),
            tw_variants_phrases: dict(&[("甲", "丁")]),
            tw_variants: dict(&[("乙", "丙")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["甲", "乙"]);

        assert_eq!(opencc.t2twp("甲", false), "乙");
    }

    #[test]
    fn tw2sp_combines_reverse_mappings_before_simplification() {
        let dictionary = Dictionary {
            tw_phrases_rev: dict(&[("甲", "乙"), ("丙", "丁")]),
            tw_variants_rev_phrases: dict(&[("甲", "戊")]),
            tw_variants_rev: dict(&[("甲", "丙"), ("乙", "己")]),
            ts_phrases: dict(&[("乙", "庚")]),
            ts_characters: dict(&[("乙", "辛")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["甲", "乙"]);

        assert_eq!(opencc.tw2sp("甲", false), "庚");
        assert_eq!(opencc.tw2sp("「甲」", true), "“庚”");
    }

    #[test]
    fn tw2tp_uses_one_pass_with_dictionary_precedence() {
        let dictionary = Dictionary {
            tw_variants_rev: dict(&[("甲", "乙"), ("乙", "丙"), ("戊", "己")]),
            tw_variants_rev_phrases: dict(&[("甲", "丁"), ("乙", "丁")]),
            tw_phrases_rev: dict(&[("甲", "戊")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["甲", "乙"]);

        assert_eq!(opencc.tw2tp("甲", false), "戊");
        assert_eq!(opencc.tw2tp("乙", false), "丁");
    }

    #[test]
    fn hk_forward_variants_apply_phrases_before_characters() {
        let dictionary = Dictionary {
            hk_variants_phrases: dict(&[("無線新聞", "無綫新聞")]),
            hk_variants: dict(&[("線", "綫")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["無線新聞"]);

        assert_eq!(opencc.t2hk("無線新聞", false), "無綫新聞");
        assert_eq!(opencc.t2hk("線", false), "綫");
    }

    #[test]
    fn t2hkp_uses_one_pass_with_dictionary_precedence() {
        let dictionary = Dictionary {
            hk_phrases: dict(&[("甲", "乙")]),
            hk_variants_phrases: dict(&[("甲", "丁")]),
            hk_variants: dict(&[("乙", "丙")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["甲", "乙"]);

        assert_eq!(opencc.t2hkp("甲", false), "乙");
    }

    #[test]
    fn hk2tp_uses_one_pass_with_dictionary_precedence() {
        let dictionary = Dictionary {
            hk_variants_rev_phrases: dict(&[("甲", "乙"), ("乙", "丁")]),
            hk_variants_rev: dict(&[("甲", "丁"), ("乙", "丙"), ("戊", "己")]),
            hk_phrases_rev: dict(&[("甲", "戊")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["甲", "乙"]);

        assert_eq!(opencc.hk2tp("甲", false), "戊");
        assert_eq!(opencc.hk2tp("乙", false), "丁");
    }

    #[test]
    fn older_dictionary_json_defaults_new_forward_variant_phrase_slots() {
        let json = r#"{
            "schema_version": 2,
            "st_characters": {},
            "st_phrases": {},
            "ts_characters": {},
            "ts_phrases": {},
            "tw_phrases": {},
            "tw_phrases_rev": {},
            "tw_variants": {},
            "tw_variants_rev": {},
            "tw_variants_rev_phrases": {},
            "hk_variants": {},
            "hk_variants_rev": {},
            "hk_variants_rev_phrases": {},
            "jps_characters": {},
            "jps_phrases": {},
            "jp_variants": {},
            "jp_variants_rev": {}
        }"#;

        let dictionary: Dictionary = serde_json::from_str(json).unwrap();

        assert_eq!(dictionary.schema_version, 2);
        assert!(dictionary.tw_variants_phrases.is_empty());
        assert!(dictionary.hk_variants_phrases.is_empty());
    }

    #[test]
    fn schema_3_japanese_chains_use_shinjitai_slots() {
        let dictionary = Dictionary {
            schema_version: 3,
            jps_characters_rev: dict(&[("舊", "旧")]),
            jps_characters: dict(&[("旧", "舊")]),
            legacy_jp_variants: dict(&[("舊", "LEGACY")]),
            legacy_jp_variants_rev: dict(&[("旧", "LEGACY")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["舊", "旧"]);

        assert_eq!(opencc.t2jp("舊", false), "旧");
        assert_eq!(opencc.jp2t("旧", false), "舊");
    }

    #[test]
    fn schema_2_japanese_chains_keep_legacy_fallbacks() {
        let dictionary = Dictionary {
            schema_version: 2,
            legacy_jp_variants: dict(&[("舊", "旧")]),
            legacy_jp_variants_rev: dict(&[("旧", "舊")]),
            ..Default::default()
        };
        let opencc = opencc_with_dictionary(dictionary, &["舊", "旧"]);

        assert_eq!(opencc.t2jp("舊", false), "旧");
        assert_eq!(opencc.jp2t("旧", false), "舊");
    }

    #[test]
    fn schema_3_serialization_uses_only_new_jp_hk_slots() {
        let dictionary = Dictionary {
            schema_version: 3,
            ..Default::default()
        };
        let json = serde_json::to_string(&dictionary).unwrap();

        assert!(json.contains("\"hk_phrases\""));
        assert!(json.contains("\"hk_phrases_rev\""));
        assert!(json.contains("\"jps_characters_rev\""));
        assert!(!json.contains("\"jp_variants\""));
        assert!(!json.contains("\"jp_variants_rev\""));
    }

    #[test]
    fn bundled_dictionary_new_loads() {
        let dictionary = Dictionary::new();
        let json = serde_json::to_string(&dictionary).unwrap();

        assert_eq!(dictionary.schema_version, 3);
        assert!(!dictionary.st_characters.is_empty());
        assert!(!dictionary.hk_phrases.is_empty());
        assert!(!dictionary.hk_phrases_rev.is_empty());
        assert!(!dictionary.jps_characters_rev.is_empty());
        assert!(!json.contains("\"jp_variants\""));
        assert!(!json.contains("\"jp_variants_rev\""));
    }

    #[test]
    fn custom_dictionary_zstd_composes_with_jieba_user_dictionary() {
        let dictionary_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/dictionary_lib/dicts/dictionary.json.zst"
        );
        let user_dictionary_path = std::env::temp_dir().join(format!(
            "opencc-jieba-rs-user-dict-{}.txt",
            std::process::id()
        ));
        fs::write(&user_dictionary_path, "火星詞 100000 n\n").unwrap();

        let mut custom_first = OpenCC::try_new_with_dictionary_zstd(dictionary_path).unwrap();
        custom_first.load_user_dict(&user_dictionary_path).unwrap();
        assert_eq!(custom_first.s2t("汉字", false), "漢字");
        assert_eq!(custom_first.jieba_cut("火星詞", false), vec!["火星詞"]);

        let mut jieba_first = OpenCC::try_new_with_user_dict_path(&user_dictionary_path).unwrap();
        jieba_first.load_dictionary_zstd(dictionary_path).unwrap();
        assert_eq!(jieba_first.s2t("汉字", false), "漢字");
        assert_eq!(jieba_first.jieba_cut("火星詞", false), vec!["火星詞"]);

        fs::remove_file(user_dictionary_path).unwrap();
    }

    #[test]
    fn failed_custom_dictionary_load_preserves_current_dictionary() {
        let invalid_path = std::env::temp_dir().join(format!(
            "opencc-jieba-rs-invalid-dict-{}.zst",
            std::process::id()
        ));
        fs::write(&invalid_path, b"not a zstd dictionary").unwrap();

        let mut opencc = OpenCC::new();
        let before = opencc.s2t("汉字", false);
        let result = opencc.load_dictionary_zstd(&invalid_path);

        assert!(matches!(result, Err(OpenccError::DictionaryDecode(_))));
        assert_eq!(opencc.s2t("汉字", false), before);

        fs::remove_file(invalid_path).unwrap();
    }
}
