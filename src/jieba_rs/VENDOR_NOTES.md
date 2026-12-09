# Private Jieba maintenance notes

## Origin and confidence

The upstream Rust project is [jieba-rs](https://github.com/messense/jieba-rs),
an implementation of [Jieba](https://github.com/fxsjy/jieba).
The original integration scaffold claimed **jieba-rs 0.11.0**. This was an
importer's statement, not a verified source identity: the exact upstream version
and commit are **unknown / unverified**. No source archive checksum or upstream
revision accompanies the bundle. The local import was committed as `21d67d4` (Vendor Jieba core and document local
adaptations); that local commit does not authenticate the upstream baseline.
The previous external dependency was pinned to 0.7.4 (see the repository history
and historical changelog); that pin does not identify this bundle.
Historical module documentation mentioned other upstream versions; those claims
must not be used as provenance evidence. No full upstream source comparison or
drop-in compatibility audit has been performed.

## Why a private module

The current integration keeps control of the shared Hans/Hant dictionary,
embedded data decoding, internal data structures, and dependency/MSRV surface
inside this crate. `src/lib.rs` declares `pub(crate) mod jieba_rs`; this is not
a separately supported replacement crate. These are observable design reasons
for the present arrangement; the original author's complete vendoring rationale
is not recorded. Preserve Rust **1.75.0** when maintaining it.

## Current adaptations and API surface

The following describes the checked-in working source, including adaptations
already present on the branch. Without an authenticated upstream baseline, it
is not an exhaustive attribution of which changes originated locally.

- Imports use `crate::jieba_rs`; the parent re-exports `Keyword`, while the
  tokenizer module, models, and extractor implementations remain private to the crate.
  `OpenCC::jieba` exposes an instance of the local tokenizer for advanced use, but
  external Jieba types are not interchangeable. Prefer the parent `OpenCC` methods.
- `Jieba::empty()` is empty; `new()` and `Default` load the parent's embedded
  dictionary. There is no separate upstream default dictionary or
  `load_default_dict()` method. `with_dict` and `load_dict` accept `BufRead`.
  The original scaffold's claim that `new()` is empty was incorrect.
- `cut`, `cut_all`, and `cut_for_search` return `Vec<Token>` carrying word and
  position information; parent wrappers expose their own results. Do not assume
  signatures or token offsets match any particular upstream release.
- Dictionary matching uses the local character trie (`trie.rs`) and sparse DAG,
  interned POS tags, cached log frequencies, and reusable thread-local scratch
  buffers with retention limits. Character-class scanning is implemented locally
  rather than through regular expressions in this module.
- `HMM` segmentation uses generated indexed emission tables and reusable Viterbi
  buffers. `HmmModel` supports a custom segmentation model. POS uses a separate
  lazily loaded compound HMM and longest-span fallback tag selection.
- TF-IDF and TextRank use local hash aliases, a minimal float ordering wrapper,
  and heap ranking with explicit word tie-breaking. TextRank stores its graph
  in flat adjacency arrays and filters candidates using the extractor config.
  These implementations require regression review when importing changes;
  equivalent results across upstream versions have not been established.

## Selective upstream backports

- [eeba0611f0](https://github.com/messense/jieba-rs/commit/eeba0611f0):
  the sparse DAG scorer skips zero-frequency edges and uses its frequency-1
  single-character fallback where no eligible edge remains. A zero dictionary
  total is treated as one for route normalization so fallback scores stay
  finite. Equal scores still choose the longer edge.
  Zero-frequency records remain available for dictionary membership, POS
  lookup, exhaustive/search cuts, and the existing HMM run membership check.
  Direct `load_dict` still reads omitted frequencies as zero. The parent
  file loader requires an explicit frequency, and `add_word(word, None, tag)`
  still calls `suggest_freq`.
- [a66a323f6a](https://github.com/messense/jieba-rs/commit/a66a323f6a):
  TF-IDF and TextRank stream words through the existing `cut_words` adapter
  and return before segmentation for a zero result limit. The POS filter
  triggers one lookup per distinct eligible word, including rejected words.
  Without a POS filter, only the selected results are tagged. Word lookup
  uses the existing trie and POS guesser and can run inside a streaming
  callback without reentering segmentation. For tokens emitted inside a
  matched block, the sparse DAG contains the same exact-span entries as
  the trie, including zero-frequency records. Outside such a block,
  `tag_each` already uses the trie directly. TextRank keeps rejected
  tokens' positions in its co-occurrence window.

The keyword comparison against the post-route-fix baseline (`90167d0`)
matched 432 ordered result vectors, including tags and exact `f64` weight
bits. The matrix covered both extractors, HMM on and off, empty, selective
and rejecting POS filters, four result limits including zero, and
Simplified, Traditional and mixed text with repeated and unknown words.
It used the embedded lexicon, a custom overlay and an empty lexicon.

The existing `benchmarks/jieba_baseline.rs` harness measured the following
core extraction medians in microseconds per call on Windows with Rust
1.75.0 release builds and `RAYON_NUM_THREADS=1`. The before build included
the route fix. The harness uses HMM off and no POS filter for these rows.

| Fixture | TF-IDF before → after | TextRank before → after |
| --- | ---: | ---: |
| Simplified long | 257.11 → 238.70 | 281.05 → 300.56 |
| Traditional long | 249.59 → 228.47 | 302.81 → 277.32 |
| Mixed long | 337.36 → 330.72 | 393.48 → 339.06 |
| Mixed short | 2.78 → 2.55 | 4.99 → 5.57 |
| Mixed short, top-k zero | 1.67 → 0.003 | 2.52 → 0.003 |

Allocation bytes stayed the same for these nonzero-limit rows. The
zero-limit rows allocated zero bytes after the change. The timings are
single-run comparisons of seven-batch medians and vary by fixture.

### Unknown-word POS cache evaluation

We evaluated the thread-local Fx cache for unknown-word POS inference in
[228f123f16](https://github.com/messense/jieba-rs/commit/228f123f16)
and declined to adopt it. The implementation continues to infer POS
directly for unknown words, and both earlier selective backports remain
in place.

The initial evaluation kept the upstream 8,192-entry cap and cached single
characters. It retained 565,113 additional allocator-requested bytes on a
thread filled with short keys. Warm repeated HMM tagging was 8.8× faster,
while unique single-character tagging took 42–43% longer. The local POS
model already has a fast single-character path. The tuned experiment
cached words of at least two Unicode scalars and at most 32 UTF-8 bytes.
It cleared its keys on the first eligible miss at 2,048 entries and
reused the buckets. Dictionary tags and ASCII heuristics took precedence,
so dictionary updates could not invalidate cached built-in model results.

The evaluation compared Windows x64 Rust 1.75.0 release builds against
`6616c87`. Steady-state figures are the median of three run medians,
each based on seven batches. The builds alternated between runs. The cold
cases used a fresh process for each model-cold sample or a fresh thread
with the shared model already loaded for each cache-cold sample.

| Workload | Baseline, µs | Tuned, µs |
| --- | ---: | ---: |
| Model and cache cold | 26,320.20 | 26,248.00 |
| Model warm, cache empty | 13.00 | 15.10 |
| Repeated unknown words, HMM off | 43.83 | 57.67 |
| Repeated unknown words, HMM on | 376.32 | 51.88 |
| 10,000 unique single characters, HMM off | 1,098.95 | 1,083.65 |
| 10,000 unique single characters, HMM on | 940.39 | 993.88 |
| 10,000 unique two-character words, direct POS inference | 97.11 | 555.92 |

For Simplified, Traditional and mixed fixtures, ordinary segmentation
changed by −0.3% to +1.1% in elapsed time. Serial conversion changed by
−2.5% to +1.5%, and four-worker conversion changed by −5.9% to −0.2%.
With the default HMM-off keyword settings, TF-IDF changed by +0.4% to
+3.2% with no POS filter and −0.2% to +2.9% with a filter. TextRank
changed by +0.8% to +4.2% with no filter and −5.9% to +0.3% with a filter.
The keyword measurements showed no consistent speedup.

Filling the tuned cache with six-byte keys requested 282,514 additional
bytes in 2,057 allocations and retained 147,318 additional bytes on a
thread with warm inference scratch. Continuing through 8,192 distinct
keys retained the same number of bytes. The key payload was capped at
64 KiB and the full table and maximum-length keys together request about
196 KiB per thread on that build, excluding allocator overhead.

The 432 keyword vectors matched the baseline exactly, including weight
bits, and the release snapshot matched for tagging, segmentation and
conversion. The gain for repeated HMM-enabled tagging did not justify
the cost on HMM-disabled tagging and compound misses, the retained
per-thread allocation, or the lack of a consistent keyword speedup.

The standalone benchmark retains the tagging, direct POS inference,
keyword, segmentation, and conversion workloads. The memory figures above
came from temporary instrumentation used during the cache experiments.
Run the retained workloads from the repository root with:

```sh
cargo +1.75.0 run --locked --release --manifest-path benchmarks/Cargo.toml --bin jieba_baseline -- --pos-review
```

## Segmentation performance

- `cut_for_search()` advances UTF-8 byte offsets and Unicode scalar offsets
  together as it visits the parts of a connector-separated token. It advances
  past filtered parts and their separators too, so later parts retain their
  original offsets. Connector parts still precede dictionary n-grams and the
  original token in the search result.
- Serial and parallel `OpenCC` conversion use the crate-private `cut_words()`
  adapter to consume `cut_each()` output directly. The adapter uses the scalar
  length already computed by Jieba and avoids allocating a `Vec<Token>` per
  conversion chunk. Jieba holds its mutable thread-local scratch borrow during
  emission, so callbacks must avoid reentering segmentation on the same thread.
  The conversion callback reads the dictionaries and writes to the output buffer.
- Trie lookahead remains at 3 and HMM emission uses its existing callbacks.
  Benchmarking lookahead distances 0, 2, and 4 and passing scalar lengths
  through HMM callbacks found inconsistent gains or workload-specific slowdowns.

The [performance review](../../benchmarks/jieba/CONSERVATIVE-PERFORMANCE.md)
records the stage profile, allocation and timing measurements, and exact-output
comparisons for segmentation, POS tagging, and conversion.

## Dictionary and model integration

`src/opencc.rs::DICT_HANS_HANT_ZSTD` embeds
`src/dictionary_lib/dicts/dict_hans_hant.txt.zst`. Both `Jieba::new()` and the
parent constructor decode it through `crate::zstd::decompress` and pass a cursor
to `Jieba::with_dict`. `load_dict` parses word/frequency/optional-tag entries;
parent user-dictionary APIs add their own validation and transactional handling.
`OpenCC` conversion dictionaries are a separate representation and should not be
confused with the tokenizer lexicon.

`data/idf.txt.zst` and `data/posseg.txt.zst` are embedded with `include_bytes!`
and decoded lazily using `OnceLock`. The root `build.rs` reads `hmm.model` and
generates `OUT_DIR/hmm_data.rs`, included by `hmm.rs`; its emission index is
restricted to the segmenter's configured Han range. Update generator and consumer
together. Do not silently replace any of these linguistic assets during a code
update. Their exact source revisions and transformation commands are unrecorded.

## Dependencies and features

- The external `jieba-rs` dependency has been removed from the manifest.
- `ordered-float` is replaced here by `keywords/ordered_float.rs` (f64 ordering
  only); see its module header for scope and provenance limitations.
- Hash maps/sets use `std::collections` with the parent's vendored
  `crate::rustc_hash::FxBuildHasher`, rather than an external rustc-hash dependency.
- The local trie avoids an external trie implementation; HMM table generation
  is in `build.rs`, with no `jieba-macros` dependency. The precise upstream
  dependency versions/replacement history have not been verified.
- This module uses `bytecount`, but no regex imports or `include-flate` macros.
  The parent still depends on `regex` for classification; it no longer depends on
  `include-flate`. Check actual usage before changing dependencies.
- Embedded Zstd decoding uses the parent's vendored decoder. Native `zstd` is
  optional and tied to the parent's `dictionary-build` feature.
- TF-IDF and TextRank use the parent's default-enabled `keywords` feature. POS
  tagging remains available without it. The parent has no `default-dict`, `tfidf`,
  or `textrank` feature switches.

## Tests

Local `cfg(test)` tests cover the trie, sparse DAG, HMM, POS, TextRank, and float
comparison semantics. `HMM` expectations use ordinary assertions (a commented
`expect_test` import remains); POS tests run without the old `default-dict`
gate. TF-IDF tests in `keywords/tfidf_tests.rs` cover shared built-in data, custom
loads, filtering, and concurrent first use; these run with `keywords`. Parent integration tests cover segmentation,
tags, keywords, user
dictionaries, conversion, and public API contracts. This is not evidence that
the complete upstream test suite or feature matrix has been retained or passed.
All existing tests must remain intact during maintenance.

## Importing future upstream changes

The implementation module stays private, but the parent crate re-exports `Jieba`,
`Token`, `Tag`, `TokenizeMode`, `HmmModel`, and `JiebaError` for the public
`OpenCC::jieba` field. Those types and their public methods are part of the Rust
API contract; review upstream changes to them as public API changes.

1. Obtain a specific upstream tag and commit, retain its archive checksum,
   license, model/dictionary provenance, and a clean source baseline. Resolve
   the current unidentified baseline if possible before attempting a three-way
   merge. Record the evidence here; do not infer a version from similar APIs.
2. Review individual fixes against the private integration. Preserve dictionary
   ownership, API visibility, token/offset contracts, ordering/tie-breaking,
   custom models, user-dictionary behavior, and parent conversion semantics.
   Review model or dictionary updates as separate behavior changes.
3. Audit dependencies, licenses, feature gates, build generation, and APIs for
   Rust 1.75.0. Avoid importing newer standard-library APIs without an MSRV-safe
   adaptation. Update these notes with the source revision and local patch list.
4. Run `cargo +1.75.0 check --locked -p opencc-jieba-rs` and
   `cargo +1.75.0 test --locked -p opencc-jieba-rs`, including doctests and the
   existing segmentation/POS/keyword/user-dictionary/conversion regressions.
   Also test `--features dictionary-build` when affected and workspace/C API
   consumers when interfaces change. Compare outputs against an identified
   upstream baseline before claiming compatibility.
5. Review the distributable archive (`cargo package --list`) and installed
   notices, not just the Git checkout, before publishing.

## Licenses, attribution, and unresolved release questions

Upstream jieba-rs is MIT licensed. The root `JIEBA-LICENSE` contains the notice
for **Copyright (c) 2018 - 2019 messense** and **Copyright (c) 2019 Paul Meng**.
Retain that copyright and permission notice in copies or substantial portions
of the software, including distributions of this adaptation. Keep attribution
for any subsequently imported code or data; the parent's MIT declaration alone
does not document all bundled components. OpenCC-derived assets have separate
notices in `THIRD_PARTY_NOTICES.md` and `dicts/LICENSE`.

Outstanding checks before release:

- Authenticate the claimed Jieba 0.11.0 baseline and the origins/licenses of the
  HMM, POS, IDF, and combined Hans/Hant lexicon assets. The bundled source license
  does not establish the lineage of each repackaged data file.
- Establish whether the local OrderedFloat code was independently implemented
  or copied/adapted, and from which revision; upstream ordered-float is MIT
  licensed, but no matching import record or dedicated license copy is present.
- Packaging now explicitly includes `JIEBA-LICENSE`, this note, `hmm.model`,
  and compressed IDF/POS data; `THIRD_PARTY_NOTICES.md` describes the vendored
  implementation. Package verification checks these assets and the build script.
  This corrects the earlier scaffold's packaging omissions without authenticating
  the unresolved upstream/data provenance above.
