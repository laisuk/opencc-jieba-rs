# Changelog

All notable changes to this project will be documented in this file.

This project adheres to [Semantic Versioning](https://semver.org/).

---

## [0.9.2] - Unreleased

### Fixed

- [#183](https://github.com/messense/jieba-rs/commit/e1200b7a05ec7eb13901f277869a331f8a8cf0f7)
  splits unsupported ideographs individually during HMM fallback.
- [#194](https://github.com/messense/jieba-rs/commit/8992f9b8994b39851c6eb725a982eb94d15085af)
  lets custom segmentation models recognize additional CJK emission keys
  while preserving ASCII identifiers and numeric tokens.
- TF-IDF uses the lower median of the merged table after overrides (#192).
  Failed reads leave the table and median intact.
- TF-IDF and TextRank exclude whitespace-only keywords, including CRLF (#186).
- Jieba supports totals above `usize::MAX` and caps frequency suggestions at that limit (#184).

### Changed

- Vendored Jieba dictionary readers require an unsigned frequency, including zero (#185).
  `OpenCC` user files still support automatic frequencies in file order. Supplied POS tags
  replace previous tags, omitted tags preserve them, and explicit empty tags clear them (#189).

- Python: stream unchanged Office and EPUB entries and validate temporary archives
  before replacing the destination. Preserve the original error if ZIP cleanup fails.
- Python: reject EPUB destinations inside the source tree or aliasing source files.
- Python: use document-specific font markers with `--keep-font` and reject missing,
  duplicated or reordered markers.

- Jieba HMM segmentation shares existing emission rows for 142 previously missing
  Traditional characters. This keeps 凶燄 intact in s2t and converts 製坏 to 制坯 in t2s.

- Jieba user files accept `word` and `word tag` with automatic frequencies in load order.
  The CLI reports the failing `-U` path and dictionary error before segmentation input.
- The published crate now ships a 1,136-byte HMM alias table in place of
  `dicts/STCharacters.txt`. All 142 mappings and generated emission tables
  remain identical. Maintainers can refresh the table with
  `cargo run --locked -p dict-generate -- --hmm-aliases`.

- Segmentation and POS wrappers now follow native Jieba boundaries in both serial
  and parallel execution. This intentionally changes segmentation at `OpenCC`
  delimiters, preserving connector compounds, CRLF pairs in Default/Search/POS
  modes, and Full-mode ASCII grouping. Consumers may observe changed token counts,
  joined output, or tags. Conversion delimiter splitting and C ABI are unchanged.
- Routed `OpenccJiebaHelper::convert(std::string_view)` through the new C API.
  It reports conversion failures through the thread-local diagnostic, including
  invalid configuration names on empty input. Rebuilt callers need a library
  that exports the new functions. `convert_cstr()` still uses the legacy C entry point.
- Updated curated Unicode Compatibility mapping table and dictionary data.

### Added

- [#188](https://github.com/messense/jieba-rs/commit/f69653cbfde53010ebaafe88686fed01d6b75224)
  extends exhaustive segmentation to mixed entries such as `IP地址` and
  `小SUV`. Dictionary matches can span connectors but cannot split an ASCII
  alphanumeric run. Uncovered CJK characters still appear individually.

- Added `opencc-jieba segment --show-offsets` for cut and search modes, emitting
  escaped token text and zero-based, end-exclusive Unicode scalar and UTF-8
  byte offsets as TSV in native token order after CLI input preprocessing.
  The Python CLI supports the same flag with JSON-escaped word fields.

- Added `OpenCC::tokenize()` for direct Jieba tokenization with borrowed token text,
  Unicode scalar offsets, and UTF-8 byte offsets in default and search modes.
  Supports parallel tokenization at independent Jieba run boundaries while
  preserving exact serial order, offsets, and borrowed token text. Uses a 16 KiB
  parallel dispatch threshold and 2 KiB chunk target; other segmentation and
  conversion APIs retain the 5,000-byte threshold.
- Added `opencc_jieba_tokenize()` and `opencc_jieba_token_buffer_free()` for
  explicit-length UTF-8 tokenization with offset-only records, plus the C++17
  `OpenccJiebaHelper::tokenize()` RAII wrapper. Results preserve ordered Unicode
  scalar and UTF-8 byte offsets, support embedded NULs, and have no borrowed
  text pointers. The C ABI number remains 1.
- Added Python ctypes `OpenCC.tokenize()` with immutable offset-only `Token`
  records, embedded NUL support, exact Search emission order, and guaranteed
  native buffer cleanup. Requires the new additive C ABI exports.
- Added `opencc_jieba_convert_utf8()` and `opencc_jieba_utf8_buffer_free()`
  for explicit-length UTF-8 conversion, including embedded NULs, supplementary
  Unicode, and empty input. The Rust-owned result carries a pointer, byte length,
  and capacity. The new exports are additive and the C ABI number stays at 1.
- Added Rust, C11, and C++17 regression coverage for UTF-8 validation, argument
  handling, output ownership, and repeated release.
- Added 140 contemporary Chinese vocabulary entries, including
  Simplified Chinese, Traditional Chinese, and regional variants.

### Fixed

- All eight character-only slots now require exactly one Unicode scalar per
  key and replacement in custom conversion dictionaries. In-memory loading
  checks the entire replacement. Runtime file loading and dictionary builds
  check the first replacement candidate and report the file and line on error.
  Phrase slots still accept multi-scalar keys and replacements.
- `opencc-jieba` now replaces text files only after writing and flushing succeed.
  This covers conversion and segmentation, including offsets and tagging.
  A failed write or rename preserves the existing file. The CLI also rejects hard links
  that point to the input file.
- Office conversion failures now return a nonzero exit status.
- Excluded zero-frequency Jieba entries from route scoring while preserving
  dictionary membership. Positions without an eligible match still fall back
  to a single character at frequency 1.
- Made Jieba's `load_dict()` atomic. Read errors, invalid UTF-8, and invalid
  frequencies leave the existing dictionary unchanged. Duplicate entries
  still update the frequency and retain the original POS tag.
- Fixed Jieba's `cut_all()` to emit each CJK scalar left uncovered by
  dictionary matches, including supplementary-plane characters. Overlapping
  matches retain their order and all tokens carry exact byte and scalar offsets.

### Performance

- Removed the C++ input string copy and the intermediate Rust `CString` on the
  length-aware path. In the Windows x64 Release C API benchmark, median conversion
  and release time fell from 816.44 ns to 771.42 ns for 48 bytes (5.51%) and from
  520.89 µs to 502.45 µs for 96 KiB (3.54%).
- Deferred POS tagging in TF-IDF and TextRank. Both extractors return early
  for a zero result limit, tag each distinct eligible word at most once when
  filtering by POS, and tag only selected results when there is no POS filter.
  Keyword order, tags, and weights are unchanged.
- Scored Trie matches directly during the backward route pass, removing
  the sparse DAG and its thread-local buffers. The change preserves route
  scoring, tie-breaking, and the three-position Trie lookahead. In the Windows
  release benchmarks, ordinary cuts took 8–25% less time and retained scratch
  fell 44% on the long overlapping-prefix fixture.
- Reduced coverage tracking in `cut_all()` by updating it once per start
  position and sharing start offsets across overlapping matches. Compared
  with the initial OOV fix, median time fell 15.0% on fully covered
  uninterrupted text and 12.4% on the OOV fixture. Allocation counts and
  requested bytes matched across all seven benchmark fixtures.

### Documentation

- Recorded the selective Jieba backports, exact-output checks, and benchmark
  results in [the vendor notes](src/jieba_rs/VENDOR_NOTES.md). The evaluated
  thread-local POS cache was declined.
- Documented the selective Jieba v0.12.1 backports, release parity checks,
  and exhaustive-cut performance experiments in
  [the vendor notes](src/jieba_rs/VENDOR_NOTES.md#selective-upstream-backports--jieba-rs-v0121).

---

## [0.9.1] - 2026-12-09

### Added

- Added `OpenCC::add_word_extended()`, `opencc_jieba_add_word_extended()`, and
  `OpenccJiebaHelper::addWordExtended()`. These register a word and, when distinct,
  its basic Simplified or Traditional counterpart in Jieba. Undetermined input
  registers only the supplied word. Regional `OpenCC` dictionaries still handle
  vocabulary conversion.
- Added Rust, C, and C++ regression coverage for cross-script registration and
  segmentation, optional arguments, validation, and thread-local C API errors.
- Added regression tests for connector-heavy search tokens, mixed-width Unicode
  offsets, supplementary-plane characters, and runtime-loaded HMM models.
- Added serial and parallel conversion regression coverage for dictionary
  precedence, FMM fallback, delimiter preservation, and both HMM modes.
- Extended the Jieba benchmark harness with performance review, complete
  output snapshot comparison, and connector-scaling modes.
- Added a detailed performance report and CSV measurements under
  `benchmarks/jieba/`, documenting accepted and rejected optimization candidates,
  stage profiling, allocation statistics, and reproduction instructions.

### Changed

- Updated the Simplified-to-Traditional phrase dictionary and Taiwan vocabulary
  mappings in both directions, and rebuilt the bundled `OpenCC` dictionary.
- Shared validation, panic handling, and thread-local error reporting between the
  two C word-registration functions.
- Optimized CLI input and output encoding handling (`--in-enc` and `--out-enc`)
  for the `convert` and `segment` subcommands.
- Relaxed the Rayon dependency requirement from `=1.10` to `1.10` to avoid
  downstream dependency conflicts and allow compatible Rayon updates.
- Removed the direct `rayon-core` dependency.

### Performance

- Streamed Jieba words directly into the `OpenCC` conversion output buffer,
  eliminating intermediate token vectors in both serial and parallel conversion.
- Reused Unicode word lengths already computed by Jieba, avoiding redundant
  character counting during conversion.
- Optimized connector-separated tokens in Jieba search mode by maintaining
  incremental UTF-8 byte and Unicode scalar offsets instead of repeatedly
  scanning token prefixes, reducing quadratic offset calculation to linear work.
- Reduced serial novel conversion allocation and reallocation requests from
  468,189 to 37 (99.992% reduction), with cumulative requested allocation bytes
  reduced by approximately 84.8%.
- Improved conversion performance on a real-world Chinese novel of approximately
  one million characters:
    - Serial conversion: 199.92 ms → 167.03–184.57 ms.
    - Four-thread conversion: 70.47 ms → 60.47–62.21 ms.
    - Across 14 conversion benchmark cases, geometric mean execution time decreased
      by 13.0–14.4%.
- Improved search-mode performance on a 28 KB connector-heavy identifier from
  approximately 3.81 ms to 0.38–0.41 ms (9.3–10.0× faster).
- Retained the existing trie lookahead distance of 3 and HMM emission path
  after alternative implementations demonstrated inconsistent performance
  gains or workload-specific regressions.

### Fixed

- Backported selected ruzstd v0.9.1 and later decoder fixes from
  `opencc-fmmseg`. The vendored decoder now checks block sizes and repeat
  offsets, rejects reserved sequence compression mode bits, and allocates
  history lazily. It accepts Zstandard windows up to 128 MiB.

### Documentation

- Updated `MSRV-1.75.0-GUIDE.md` with dependency pinning guidance for Rust 1.75.0 users.
- Refined public Rust API documentation and updated Cargo dependency examples
  for v0.9.1.
- Updated README installation instructions, feature documentation, dependency
  notes, and package verification commands.

### Compatibility

- Preserved existing C API signatures and ABI 1 compatibility.
- Preserved byte-for-byte baseline output equivalence across segmentation modes,
  token offsets, POS tagging, custom dictionaries, runtime HMM models, and
  serial and parallel conversion in optimization regression tests.
- Retained Rust 2021 edition and the tested Rust 1.75.0 development baseline.
- Preserved MSRV-compatible dependency versions in `Cargo.lock` and verified
  compatibility through locked CI tests.
- Modern Rust users can resolve newer compatible Rayon versions without
  additional dependency pins.

---

## [0.9.0] - 2026-11-18

Changes for the upcoming v0.9.0 release, accumulated since the v0.8.1 tag.
The separately released C API revision 0.8.1.1 is recorded below.

### Added

- Added the default-enabled `keywords` Cargo feature. Disabling default features omits TF-IDF,
  TextRank, their high-level APIs, and the embedded IDF dictionary while retaining conversion,
  segmentation, POS tagging, user dictionaries, normalization, DeTofu, and custom-pack loading.
  The C API explicitly enables keywords to retain its exported functions.
- Added reproducible segmentation, joined-token, TF-IDF memory, and conversion-allocation benchmarks,
  plus regression coverage for feature combinations, joined-token equivalence, keyword data sharing,
  and unchanged conversion paths.

### Changed

- Replaced the external `jieba-rs` dependency with a private vendored implementation. Local trie/DAG
  storage, generated HMM tables, cached frequencies, and reusable segmentation scratch buffers reduce
  repeated work. Bundled the Jieba license and maintenance notes; the precise upstream baseline and
  some linguistic asset provenance remain unverified.
- **Rust migration:** `OpenCC::jieba` now contains the vendored tokenizer rather than the external
  `jieba_rs::Jieba`. Low-level segmentation returns token records; use `.word` or the high-level
  `OpenCC::jieba_cut*` wrappers. Weighted results use `opencc_jieba_rs::Keyword`. External Jieba types
  are no longer interchangeable with these types. High-level conversion signatures and C ABI version 1
  are retained.
- Shared immutable built-in TF-IDF data across extractors with lazy one-time decoding; custom data
  detaches on mutation. Compressed embedded IDF and POS assets with Zstandard level 19.
- Replaced token collection and joining with incremental output construction in
  `OpenCC::jieba_cut_and_join`, preserving serial/parallel order and equivalence to
  `jieba_cut(input, hmm).join(delimiter)`. The C API now calls this optimized path directly.
- Reduced conversion allocations with internal borrowed fast paths: unchanged chunks and dictionary
  rounds borrow their input, character conversion allocates on the first difference, and punctuation
  passes preserve an existing output buffer when no replacement occurs. Compatibility normalization
  also uses a lazy scalar mapper. Public string-returning APIs still return owned `String` values.
- Removed the initial input copy in multi-round conversion and reused the already computed token
  character count for fallback selection.
- Replaced the external `rustc-hash` dependency with a private module adapted from rustc-hash 2.1.3,
  ported from `opencc-fmmseg` with Rust 1.75 compatibility. Bundled upstream licenses and maintenance notes;
  serialized dictionary schemas are unchanged.
- Updated `OpenCC` mappings, the combined Hans/Hant Jieba lexicon, and curated Unicode compatibility data.
- Re-exported `Jieba`, `Token`, `Tag`, `TokenizeMode`, `HmmModel`, and `JiebaError` at the crate
  root so advanced callers can name the types exposed through `OpenCC::jieba`.
- Refined docs.rs and README feature, tokenizer migration, ownership, and release-verification guidance.
  Updated package contents to include vendored runtime assets, notices, and integration-test fixtures.
  Added CI checks for warning-free docs, builds without keyword extraction, and packaged-crate tests.
- Kept edition 2021 and Rust 1.75.0 as the development/test baseline without imposing a
  `rust-version` requirement. Extended packaged-source checks to cover documentation
  and tests with all features and without default features, plus explicit runtime-asset and
  license-notice checks. No-default-feature checkout checks select library, integration, and
  documentation tests explicitly; examples and benchmarks remain excluded from the published crate.
- Kept the maintainer's ignored local Rust 1.75.0 toolchain override for IDE and
  build/test gates; it is not included in the published crate.
- Rewrote the Rust 1.75 guide for the vendored dependency graph, removing obsolete
  `include-flate` / `libflate` pins and the `core2` patch. Documented feature combinations,
  downstream lockfiles, native compression requirements, and the separate Windows 7 build path.
- CLI: Optimized font placeholder restoration during Office and EPUB document conversion.

### Fixed

- Made office conversion write through a temporary output and commit by rename after successful
  conversion, avoiding input truncation and partial destination replacement. Added failure and
  output-path regression coverage.
- Corrected stale external Jieba documentation links, dependency claims, and vendoring setup notes;
  fixed a rustdoc warning that prevented documentation builds with warnings denied.

---

## C API 0.8.1.1 - 2026-10-23

### Added

- Added `opencc_jieba_add_word(instance, word, has_freq, freq, tag)` and C++17
  `OpenccJiebaHelper::addWord()` for dynamic Jieba updates on an existing instance,
  supporting automatic or explicit frequency (including zero) and optional POS tags.
- Added regression coverage for validation, segmentation, repeated updates, and
  thread-local errors. Callers must synchronize mutation with all instance access.

### Changed

- C API version strings include the build revision on all platforms (`0.8.1.1`).
  Cargo retains version `0.8.1` with C API metadata revision `1`; the core Rust
  version and C ABI number `1` are unchanged.

## \[0.8.1] - 2026-10-21

### Added

- Added high-level `OpenCC::add_word()` for single-word Jieba dictionary additions with optional frequency and POS tag
  support and safe copy-on-write mutation through `Arc::make_mut()`.
- Added `OpenCC::detofu` with configurable CJK extension fallback levels from Extension B through Extension I.
- Added reusable `DetofuMap`, custom fallback files and pairs, and appending `detofu_into` APIs for buffer reuse.
- CLI: Added `--detofu` to `convert` and `office`, applying `Extension B–I` fallbacks after conversion.
- Added C API support for compatibility normalization and DeTofu with `opencc_jieba_normalize_compat`,
  `opencc_jieba_normalize_compat_extended`, and `opencc_jieba_detofu`.
- Added C API constructors for in-memory Jieba user dictionaries, custom conversion dictionaries, and combined
  user/custom dictionary initialization.
- Expanded the C++ RAII helper with custom dictionary construction, compatibility normalization, DeTofu, tagging,
  weighted keyword extraction, and native error handling.

### Changed

- Updated conversion dictionary data and the curated Unicode compatibility mapping table.
- Replaced runtime native `zstd` / `zstd-sys` decoding with a private vendored pure Rust decoder derived from
  ruzstd 0.9.0 for embedded `OpenCC` and Jieba dictionaries and custom conversion packs. Native `zstd` is now optional
  and enabled only by `dictionary-build` for compression; runtime loading requires no Cargo feature.
- Retained support for frames without a frame content size. Declared sizes up to 64 MiB serve only as allocation
  hints; decoding retains the required backreference history and enforces a 100 MiB window limit.
- Documented runtime decoding, custom-pack frame handling and errors, and the compression feature split in rustdoc
  and the README. Existing public API signatures and dictionary schemas are unchanged.
- Expanded crate-level usage examples for typed configurations, single-word Jieba additions, and DeTofu.
  docs.rs builds include the optional `dictionary_build` module; runtime users do not need to enable that feature.
- Clarified configuration parsing and grouped iteration order versus numeric FFI values, converter reuse and thread
  sharing, and the normalization/conversion/DeTofu pipeline in the public documentation.
- Made the runnable API example fail on incorrect results and added public API contract coverage for all 20
  configuration names, numeric FFI values, and typed/string/direct conversion dispatch.

### Fixed

- Made vendored Zstandard decoder tests self-contained for published crate sources, which include compressed runtime
  dictionaries but exclude the plaintext dictionary JSON.
- Feature-gated dictionary-pack builders now return an I/O error when base source dictionaries cannot be read,
  matching their documented `io::Result` contract instead of panicking.

---

## \[0.8.0] - 2026-08-26

### Added

- Added optional Unicode compatibility preprocessing through
  `OpenCC::normalize_compat`, `OpenCC::normalize_unicode_compat`, and
  `OpenCC::normalize_compat_extended`. The normalization tables remain internal implementation details and are not
  exposed as public modules.
- Added `OpenCC::try_new_with_dictionary_zstd` to construct a converter from a custom Zstd conversion pack produced by
  `dict-generate`.
- Added transactional `OpenCC::load_dictionary_zstd` so custom conversion packs compose with existing Jieba
  user-dictionary constructors and loaders.
- Added dedicated errors for conversion-pack I/O, decoding, parsing, and unsupported schema versions.
- Added post-load custom conversion dictionaries with `DictSlot`, `CustomDictMode`, `CustomDictSpec`, and
  `CustomDictFileSpec`, supporting per-slot `append` and `override` semantics.
- Added transactional `OpenCC::load_custom_dicts` and `OpenCC::load_custom_dict_files` APIs. Custom mappings are applied
  to the conversion dictionary already owned by the converter, allowing them to compose with both the built-in
  dictionary and custom Zstd conversion packs.
- Added plaintext custom-dictionary file loading with ordered multi-file composition, UTF-8 BOM and comment handling,
  and OpenCC-style tab-separated mappings.
- Added `-D` / `--custom-dict <slot>:<append|override>:<path>` to `dict-generate`, allowing custom conversion
  dictionaries to be composed into generated JSON and Zstd packs without modifying the base dictionary sources. Multiple
  custom dictionaries are applied in command-line order using the same slot and mode semantics as the Rust API.
- Added `-D` / `--custom-dict <slot>:<append|override>:<path>` to the `opencc-jieba convert` command, allowing custom
  conversion dictionaries to be applied post-load for individual text conversions. This option affects `OpenCC`
  conversion
  mappings only and does not modify Jieba tokenization.
- Added `UserDictEntry` for defining Jieba user-dictionary entries directly in memory with a word, required frequency,
  and optional part-of-speech tag.
- Added transactional `OpenCC::load_user_dict_entries` for applying in-memory Jieba user-dictionary entries to an
  existing converter without requiring a temporary dictionary file.
- Added `OpenCC::try_new_with_user_dict_entries` for constructing a converter with in-memory Jieba user-dictionary
  entries.
- Kept custom `OpenCC` conversion dictionaries independent of Jieba user dictionaries, allowing applications to control
  conversion mappings and domain-specific tokenization separately through either file-based or in-memory APIs.
- Added Hong Kong phrase configurations `s2hkp` and `hk2sp`, backed by the new `HKPhrases.txt` and `HKPhrasesRev.txt`
  dictionary slots.
- Added direct Hong Kong phrase APIs `OpenCC::t2hkp` and `OpenCC::hk2tp`, plus the `t2hkp` and `hk2tp` configurations
  across the typed Rust API, workspace CLIs, C/C++ integration, and Python wrapper.
- CLI: Added repeatable `-U` / `--user-dict-file <FILE>` support to the `convert`, `office`, and `segment` commands,
  allowing Jieba user dictionaries to be loaded for custom tokenization.
- CLI: Added `-n` / `--norm-compat` and `-E` / `--norm-compat-extended`
  to the `opencc-jieba convert` and `segment` commands for optional compatibility normalization before processing.
  Extended normalization takes precedence when both flags are supplied.

### Changed

- Refactored the runtime dictionary map and long-key-length set to use
  `rustc_hash`'s `FxHashMap` and `FxHashSet` while preserving the serialized dictionary schema.
- Unified all direct conversion methods to accept a `punctuation: bool` argument, matching `convert` and
  `convert_with_config`. This is a source-breaking change for callers of the previously one-argument direct APIs
  (`t2tw`, `t2twp`, `tw2t`, `tw2tp`, `t2hk`, `t2hkp`, `hk2t`, `hk2tp`, `t2jp`, and `jp2t`); pass `false` to preserve the
  previous behavior. The signatures of `OpenCC::convert` and `OpenCC::convert_with_config` are unchanged.
- Added forward variant phrase slots `hk_variants_phrases` and
  `tw_variants_phrases`.
- Updated JSON schema 3 with backward compatibility for schema-2 custom packs.
- Replaced the legacy `jp_variants` / `jp_variants_rev` schema-3 model with
  `jps_characters_rev`, matching `JPShinjitaiCharactersRev.txt`.
- Updated the Japanese chains: `t2jp` uses `jps_characters_rev`, while
  `jp2t` uses `jps_phrases` followed by `jps_characters`.
- Refactored `s2twp` from three dictionary passes to two: Taiwan phrases, variant phrases, and character variants now
  run together in round 2.
- Refactored the direct `t2twp` and `tw2tp` APIs from two conversion rounds to one ordered dictionary pass. The first
  matching dictionary wins and emitted replacements are no longer reprocessed by later dictionaries.
- Documented all direct Taiwan and Hong Kong phrase conversions and their dictionary precedence on docs.rs and in the
  README.
- Moved the maintained C and C++ headers into `capi/include` and updated all release and C API artifact workflows while
  preserving the published
  `include/` archive layout.
- Improved unmatched Jieba token handling by adding an internal fallback forward maximum matching (FMM) pass for tokens
  of three or more characters, allowing phrase recovery before character-by-character conversion while preserving the
  existing conversion pipeline and performance.
- Made generated JSON conversion packs deterministic by serializing entries within each dictionary slot in
  lexicographical key order, while preserving the existing slot order and dictionary contents. The stable ordering also
  improves Zstd compression without affecting runtime conversion behavior.
- Extracted the core `OpenCC` implementation from `lib.rs` into a dedicated `opencc.rs` module, leaving `lib.rs` as the
  crate entry point.
- Extended the bundled Jieba dictionary with additional Traditional Chinese orthographic variants, improving phrase
  segmentation for zh-Hant input while preserving the original dictionary entries, frequencies, and part-of-speech tags.

---

## \[0.7.6] - 2026-05-06

### Changed

- Updated conversion dictionary data.
- Re-enabled default `jieba-rs` features while retaining explicit `tfidf` and `textrank` support.
    - This restores easier access to low-level `jieba-rs` APIs such as `Jieba::new()`,
      `Jieba::default()`, and `load_default_dict()` for downstream crates.
    - `OpenCC::new()` behavior is unchanged: it still initializes Jieba with
      `opencc-jieba-rs`'s bundled Hans/Hant dictionary via `Jieba::with_dict(...)`.
    - User dictionaries loaded through `OpenCC::load_user_dict()` continue to be merged into the existing tokenizer and
      follow `jieba-rs` conflict behavior.

### Notes

- Re-enabling `jieba-rs` defaults also enables its `default-dict` feature. This improves Cargo feature unification for
  downstream users, but may retain `jieba-rs`'s embedded default dictionary support in size-sensitive binaries even when
  `OpenCC` itself uses the bundled Hans/Hant dictionary. In release builds, the current LTO-oriented profile
  (`lto = "fat"`,
  `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`) can allow unused static dictionary data to be optimized
  out when the low-level default dictionary APIs are not used. This has been verified in real downstream builds, though
  exact results may vary by target, linker, and build profile.
- `jieba-rs` remains exactly pinned to `=0.7.4` to preserve stable segmentation behavior, API compatibility, and
  MSRV-oriented dependency resolution.

---

## \[0.7.5] - 2026-05-01

### Added

- Added `load_user_dict()` to load Jieba user dictionaries at runtime.
- Added `try_new_with_user_dict_path()` for fallible initialization with a user dictionary.
- Added `new_with_user_dict()` to load user dictionary from default path `dicts/user_dict.txt`.
- Support for loading multiple user dictionaries sequentially.

### Changed

- Replaced `once_cell` with standard library `OnceLock`.
- Updated conversion dictionary data.
- Dependency strategy refined:
    - Pinned critical dependencies (`jieba-rs`, `rayon`) to preserve MSRV and behavior.
    - Allowed transitive dependencies (e.g. `libflate`) to float for ecosystem compatibility.

### CLI

- `opencc-jieba`:
    - Added segment mode: `tag`.

### Fixed

- Fixed fresh dependency resolution issues caused by over-pinning `libflate`.
- Restored the dependency strategy used by earlier stable releases: pin direct compatibility-sensitive dependencies
  while allowing transitive compression dependencies to resolve newer ecosystem fixes.

### Notes

- This release improves compatibility with newer Rust toolchains (1.81+) by allowing dependency resolution that avoids
  yanked crates (e.g. `core2`).
- Users targeting older toolchains (e.g. Rust 1.75) may refer to:
    - `MSRV-1.75.0-GUIDE.md`

---

## \[0.7.4] - 2026-03-23

### Added

- Added POS-aware keyword extraction:
    - `keyword_extract_textrank_pos`
    - `keyword_extract_tfidf_pos`
    - `keyword_weight_textrank_pos`
    - `keyword_weight_tfidf_pos`
- Added `KeywordMethod` enum for unified keyword extraction backend
- Added `POS_KEYWORDS` preset for recommended POS filtering

### Changed

- Refactored keyword extraction into unified internal module (`keyword.rs`)
- Improved API consistency across TextRank and TF-IDF methods
- Optimized CLI tools `opencc-jieba` and `opencc-clip-jieba`
- Updated dictionary data

### Improved

- Improved keyword extraction quality using POS filtering (better semantic relevance)
- Reduced API duplication via shared internal implementation
- Enhanced documentation (docs.rs) with POS usage and examples

---

## \[0.7.3] - 2026-03-16

### Added

- Introduced `OpenccConfig` enum as the conversion configuration.
- Added `convert_with_config()`.
- Added Jieba segmentation APIs:
    - `jieba_cut_for_search()` — segmentation optimized for search indexing.
    - `jieba_cut_all()` — full segmentation mode.
- Added `jieba_tag()` — part-of-speech (POS) tagging API returning `(token, tag)` pairs.

### Changed

- Updated lexicon dictionaries to v1.2.0.
- Code optimizations and internal refactoring.
- Refactored Jieba segmentation pipeline with a shared internal implementation.
- C API:
    - Improved memory management.
    - Added `opencc_jieba_abi_number()` and `opencc_jieba_version_string()`.

---

## \[0.7.2] – 2025-10-28

### Changed

- **Dictionary migration:** all `HashMap<String, String>` fields are now refactored into the new **`DictMap`**
  structure.  
  Each `DictMap` includes:
    - `min_len` — shortest key length (in Unicode scalars)
    - `max_len` — longest key length
    - `key_len_mask` — bitmask for fast length gating (1 → 64)
    - `long_lengths` — explicit set for keys > 64

- **Serialization:**
    - Dropped legacy/custom Serde fallback.
    - Enforced strict JSON schema with `#[serde(deny_unknown_fields)]`.
    - Introduced **schema version 2** for dictionary consistency.

- **Embedded artifact:**
    - `dictionary_lib` now embeds a rebuilt `dictionary.json.zst` (strict v2 schema).
    - Verified with **44 / 44 passing tests** across all dictionary and conversion cases.

--

## \[0.7.1] - 2025-10-05

### Changed

- Optimized zho_check () to scan only first 1000 bytes of input string.
- Optimized and add more wrapper methods in OpenccJiebaHelper.hpp
- Update dictionaries
- Optimized split input text by delimiters

### Fixed

- Fixed CLI tool opencc-jieba office pptx (temp file/directory creation error) and epub (Windows file/directory access
  denied error).

---

## \[0.7.0] - 2025-08-23

### Added

- Add OpenOffice document and Epub conversion to CLI opencc-jieba.

### Changed

- Update STPhrases.txt
- Optimized token cut and conversion string heap allocations.
- Optimized general token cut with reduced string heap allocations
- Changed opencc-clip-jieba to use clap format as command arguments.

---

## \[0.6.0] - 2025-07-13

### Changed

- Improved performance with redesign `OpenCC-Jieba` **segmentation and conversion logic**.
- Improved **parallelism** implementation.

---

## \[0.5.0] – 2025-06-18

### Added

- First official crates.io release of `opencc-jieba-rs`.
- Built with **Rust** and a **Jieba-style lexicon segmenter**, powered by **`OpenCC lexicons`** for Chinese text
  conversion.
- Support for:
    - Simplified ↔ Traditional (ST, TS)
    - Taiwan, Hong Kong, and Japanese variants
    - Phrase and character dictionaries
    - Punctuation conversion
- `Jieba` default to use **Large Dictionary** which supports both **Simplified and Traditional Chinese** text *
  *segmentation**.
- `Dictionary` structure to preload dictionaries for Jieba.
- Built-in `Zstd-compressed JSON dictionary` loading.
- Methods to `serialize/deserialize` dictionaries (JSON and compressed).
- **Thread-parallel support** via `Rayon` for large text input.
- Utility for UTF-8 script detection (`zho_check`).
- **CLI** and **FFI** compatibility planned via workspace.

### Changed

- N/A

### Removed

- N/A

