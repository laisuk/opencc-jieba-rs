# Private Jieba maintenance notes

## Local emission index expansion

The maintainer tool derives `hmm_aliases.data` from the original `hmm.model` and
`dicts/STCharacters.txt`. Keep the vendored model intact. After either input changes,
run `cargo run --locked -p dict-generate -- --hmm-aliases` from the repository root.
The generator's freshness test checks the exact bytes in both dictionary orders.

The published crate includes the model and the sorted UTF-8 TSV. Its build script
validates those pairs and assigns shared row IDs without loading a conversion pack.
Recheck coverage, conflicts and table sizes with `cargo test --test hmm_expansion`
and repeat the [phrase audit](../../dev-docs/hmm-cross-script-expansion.md) for changed tables.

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
- Dictionary matching uses the local character trie (`trie.rs`) with direct
  backward route scoring, interned POS tags, cached log frequencies, and
  reusable thread-local scratch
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

## Selective upstream backports — jieba-rs v0.12.0

A selective backport survey of upstream jieba-rs v0.12.0 was completed against the private integration. Individual
changes were evaluated for correctness, segmentation parity, performance, memory usage, public API compatibility, and
Rust 1.75.0 compatibility.

This was not a full upstream version upgrade or source replacement. Only changes suitable for the local architecture and
compatibility requirements were adopted.

| Change                                       | Decision               |
|----------------------------------------------|------------------------|
| Zero-frequency route scoring (`eeba0611f0`)  | Adopted                |
| Streaming keyword extraction (`a66a323f6a`)  | Adopted                |
| Unknown-word POS cache (`228f123f16`)        | Evaluated, not adopted |
| Direct Trie route scoring (`36df36a223`)     | Adopted                |
| Narrower HMM probability storage and scoring | Evaluated, not adopted |

Rejected changes and their evaluation results are retained below to document the engineering decisions and avoid
repeating unsuccessful experiments.

The original vendored source identity remains unverified. These selective backports do not establish full compatibility
with upstream v0.12.0.

- [eeba0611f0](https://github.com/messense/jieba-rs/commit/eeba0611f0):
  the route scorer skips zero-frequency candidates and uses its frequency-1
  single-character fallback where no eligible candidate remains. A zero dictionary
  total is treated as one for route normalization so fallback scores stay
  finite. Equal scores still choose the longer edge.
  Zero-frequency records remain available for dictionary membership, POS
  lookup, exhaustive/search cuts, and the existing HMM run membership check.
- [a66a323f6a](https://github.com/messense/jieba-rs/commit/a66a323f6a):
  TF-IDF and TextRank stream words through the existing `cut_words` adapter
  and return before segmentation for a zero result limit. The POS filter
  triggers one lookup per distinct eligible word, including rejected words.
  Without a POS filter, only the selected results are tagged. Word lookup
  uses the existing trie and POS guesser and can run inside a streaming
  callback without reentering segmentation. Both tagging paths use
  exact dictionary membership, including zero-frequency records. TextRank
  keeps rejected tokens' positions in its co-occurrence window.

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

| Fixture                 | TF-IDF before → after | TextRank before → after |
|-------------------------|----------------------:|------------------------:|
| Simplified long         |       257.11 → 238.70 |         281.05 → 300.56 |
| Traditional long        |       249.59 → 228.47 |         302.81 → 277.32 |
| Mixed long              |       337.36 → 330.72 |         393.48 → 339.06 |
| Mixed short             |           2.78 → 2.55 |             4.99 → 5.57 |
| Mixed short, top-k zero |          1.67 → 0.003 |            2.52 → 0.003 |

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

| Workload                                                | Baseline, µs | Tuned, µs |
|---------------------------------------------------------|-------------:|----------:|
| Model and cache cold                                    |    26,320.20 | 26,248.00 |
| Model warm, cache empty                                 |        13.00 |     15.10 |
| Repeated unknown words, HMM off                         |        43.83 |     57.67 |
| Repeated unknown words, HMM on                          |       376.32 |     51.88 |
| 10,000 unique single characters, HMM off                |     1,098.95 |  1,083.65 |
| 10,000 unique single characters, HMM on                 |       940.39 |    993.88 |
| 10,000 unique two-character words, direct POS inference |        97.11 |    555.92 |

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

### Direct Trie route scoring

We adopted direct Trie route scoring from
[36df36a223](https://github.com/messense/jieba-rs/commit/36df36a223) after
evaluating it against `bf622c6`. The route pass visits starting positions
backward and walks each prefix forward, with the existing three-position
lookahead in the direction of the outer traversal. It preserves the
`f64` scoring operation order, the longer-edge tie-break, zero-frequency
exclusion, and the normalized frequency-1 fallback. This uses Rust
1.75-compatible control flow and retains streaming emission.

The backport removed the encoded sparse DAG edges, position offsets,
thread-local DAG scratch and DAG-specific tests. HMM unjoined runs and
search-mode grams use exact Trie lookup over decoded characters. POS
keeps route-provided word IDs and looks up other tokens by their exact
decoded span or string. These lookups include zero-frequency dictionary
records. Exhaustive cuts still walk positions and prefixes forward.
`BlockRef` retains the decoded characters and start position, and
thread-local route, character and HMM scratch still use their existing
retention policy.

The release snapshot matched `bf622c6` byte for byte for 512 generated
inputs and six fixed fixtures, including an empty input and a long
delimiter-free block. The segmentation matrix covered five dictionary
and model setups, both HMM settings, exhaustive cuts, search mode,
token offsets, streamed words and scalar lengths, and POS tags. The
conversion matrix covered all 20 configurations, both punctuation
settings and one- and four-worker pools. The separate 432-vector
keyword comparison also matched exactly, including `f64` weight bits.

The release comparison uses the `jieba_baseline --direct-route-review`
mode with `RAYON_NUM_THREADS=1` on Windows x64 and Rust 1.75.0. It measures
short Simplified, medium Traditional and mixed, the local
`benchmarks/ChangFeng_Simp.txt` novel (3.29 MB), and a long
delimiter-free fixture with a custom overlapping lexicon. Conversion
uses one- and four-worker pools. Each reported steady-state time is the
median of three alternated run medians, each based on seven timed
batches. Constructor rows and fresh-process `--cold` samples are
separate from token-processing measurements.

| Workload               | Novel baseline → direct Trie | Long overlap baseline → direct Trie |
|------------------------|-----------------------------:|------------------------------------:|
| Ordinary cut, HMM off  |             56.82 → 49.85 ms |                      2.29 → 1.93 ms |
| Ordinary cut, HMM on   |             62.37 → 57.39 ms |                      2.31 → 1.94 ms |
| Streaming cut, HMM off |             39.12 → 33.15 ms |                      1.62 → 1.29 ms |
| Streaming cut, HMM on  |             43.63 → 40.84 ms |                      1.63 → 1.27 ms |
| Search cut             |             67.85 → 62.31 ms |                      3.94 → 3.43 ms |
| POS tagging            |           114.42 → 111.59 ms |                      2.98 → 2.58 ms |
| TF-IDF                 |             57.14 → 49.20 ms |                      2.28 → 1.97 ms |
| TextRank               |             87.31 → 81.53 ms |                      2.80 → 2.43 ms |
| Serial conversion      |           170.93 → 156.85 ms |                      8.61 → 7.83 ms |
| Four-worker conversion |             62.35 → 60.47 ms |                      8.65 → 7.80 ms |

Across all five fixtures, median elapsed time fell by 8–25% for
ordinary cuts, 6–26% for streaming, 8–17% for search, 7–23% for TF-IDF,
3–14% for TextRank, and 8–15% for serial conversion. Four-worker
conversion fell by 3–10% on inputs crossing the parallel threshold.
Short-input POS tagging was essentially flat; the other tag medians
fell by 2–13%. These results are from one Windows machine. Warm
`Jieba::new` moved from 157.97 to 158.46 ms and warm `OpenCC::new`
from 174.56 to 179.20 ms. Fresh-process medians were 175.32 to
160.81 ms and 179.05 to 177.07 ms respectively. The observed
constructor ranges overlapped between builds.

The benchmark records allocation calls and requested bytes after
warming each case. Its scratch rows measure a single streaming call
on a fresh thread and count net allocator-requested bytes still live
after the call, before the thread exits. Scratch rows exclude output
vectors, allocator overhead and shared dictionary or model data.
Warm allocation calls and requested bytes were unchanged across the
measured cases, and all warmed streams allocated zero bytes.

| Fresh-thread stream, HMM on | Allocation calls |        Requested bytes |        Retained bytes |
|-----------------------------|-----------------:|-----------------------:|----------------------:|
| Simplified short            |           17 → 8 |          2,712 → 1,240 |           1,568 → 800 |
| Traditional medium          |           14 → 5 |          2,576 → 1,104 |           1,648 → 880 |
| Mixed medium                |           15 → 8 |          2,496 → 1,792 |         1,520 → 1,136 |
| Novel                       |          24 → 14 |          4,828 → 2,844 |         2,544 → 1,520 |
| Long overlap                |          50 → 17 | 11,337,656 → 5,046,264 | 7,143,448 → 3,997,720 |

For the long overlap fixture the HMM-off scratch figures were identical.
The novel's HMM-off retained scratch fell from 2,432 to 1,408 bytes.

Build the benchmark with
`cargo +1.75.0 build --locked --release --manifest-path benchmarks/Cargo.toml --bin jieba_baseline`.
Use `--direct-route-snapshot` for the deterministic output comparison
and `--direct-route-review` for timings and scratch. The novel timing
requires the local `benchmarks/ChangFeng_Simp.txt` corpus.

### Segmentation HMM precision evaluation

We evaluated narrower built-in segmentation HMM parameters against
`d1e9425`. The full `f32` variant used `f32` tables and rolling
Viterbi scores and represented the out-of-range finite sentinel with
`-3.14e30`. The mixed variant narrowed only the emission table and
decoded its sentinel back to the original `-3.14e100` before
accumulating in `f64`. Both preserved the comparison and state order
and left runtime-loaded models and the separate POS model untouched.

Neither variant was adopted. Of 53,330 compared result vectors,
full `f32` changed six and mixed precision changed two.
All reported differences were in 10,000 generated inputs. The fixed
fixtures and both sets of 21,630 novel lines matched. A targeted
mixed-precision regression moved the boundary from `学净净 / 净燥`
to `学净 / 净净燥` inside `择干数州九魚学净净净燥`. The original
recurrence gave the two paths a one-ULP score difference. Rounding the
emissions made those scores tie even with `f64` accumulation. A second
regression protects a runtime-loaded model whose winning path depends
on a probability difference below `f32` precision.

Windows x64 Rust 1.75.0 release measurements used three interleaved
runs per build with the same allocator instrumentation and seven
timed batches per steady-state case. The novel was the local
`ChangFeng_Simp.txt` corpus. Times below are median milliseconds.

| Workload                                             |  `f64` | Full `f32` |  Mixed |
|------------------------------------------------------|-------:|-----------:|-------:|
| First `Jieba::new` in a fresh process                | 158.73 |     159.57 | 165.12 |
| Warm `Jieba::new`                                    | 156.01 |     155.25 | 156.12 |
| First runtime `HmmModel::load`, after `Jieba::new`   |   3.06 |       2.86 |   3.06 |
| Direct HMM, delimiter-free                           |  0.391 |      0.397 |  0.435 |
| Direct HMM, novel                                    |  12.87 |      12.69 |  13.75 |
| End-to-end cut with embedded lexicon, delimiter-free |  0.865 |      0.973 |  0.977 |
| End-to-end cut with embedded lexicon, novel          |  55.04 |      57.12 |  57.05 |

The built-in probability arrays occupied 468,352 bytes with `f64`,
234,176 bytes with full `f32`, and 234,256 bytes with mixed precision,
as measured by `size_of_val`. The 41,798-byte character index was
identical. Heap scratch measured after direct HMM segmentation was
also identical, including 266,240 retained bytes on the long
delimiter-free input. The table reduction reflects static payload
size. Total process memory was outside the measurement. The retained
`f64` implementation keeps its original footprint.

Final validation on Rust 1.75.0:

- Default features: 297 passed, 4 ignored.
- No default features: 261 passed, 4 ignored.
- Workspace, all features: 414 passed, 5 ignored.
- `git diff --check`: passed.

## Selective upstream backports — jieba-rs v0.12.1

The comparison baseline for this backport is the private implementation at
`450feeb`. The [upstream release diff](https://github.com/messense/jieba-rs/compare/v0.12.0...v0.12.1)
was reviewed commit by commit. The combined Hans/Hant lexicon, HMM, POS and
IDF assets, CharTrie, direct route scoring and thread-local scratch are unchanged.

- [#180](https://github.com/messense/jieba-rs/commit/30ec67a) makes
  `load_dict` read and parse every entry before applying any changes.
  Pending words and tags share a single string buffer. Replay preserves the
  original order, last frequency, and last supplied tag for duplicate keys.
  Read, UTF-8 and frequency parse errors leave entries, tag internment and
  route totals unchanged. `with_dict` streams through the shared parser into
  a private instance that is dropped on failure, keeping embedded initialization
  free of staging allocations.
- [#182](https://github.com/messense/jieba-rs/commit/62d3408) adds one scalar
  token for each uncovered CJK position in `cut_all`, including supplementary
  ideographs. The forward CharTrie walk still emits every dictionary match in
  its original order. Fallbacks fill gaps in the union of those matches and
  carry both UTF-8 and scalar offsets. Non-CJK block handling is unchanged.
- [#181](https://github.com/messense/jieba-rs/commit/7b2e643) was declined.
  Zero frequency already excludes a record from route scoring. Making it
  logically absent would also change `has_word`, remove existing exhaustive
  matches and search n-grams, and let the HMM rejoin runs that a zero-frequency
  entry currently keeps split. Direct dictionary loads also create such records
  when frequency is omitted. POS and both keyword extractors still use exact
  record lookup for tags, including zero-frequency records. Even with that
  metadata lookup preserved, changing the HMM token stream could change POS
  outputs, keyword candidates, TF-IDF counts and TextRank co-occurrence edges.
- [#179](https://github.com/messense/jieba-rs/commit/05b7c30) contributed
  the simpler error matching and a regression test for display and source.
  Its dictionary split, SIMD and scratch rewrites, POS binary loading,
  keyword rewrites and C API refactors were declined. The POS binary loader's
  unchecked UTF-8 path relies on an upstream build-time guarantee for an asset
  format the private vendor does not use. The other refactors cross the local
  tokenizer, ranking or FFI boundaries and require separate evaluation.

The Rust 1.75.0 release comparison used `jieba_baseline --direct-route-snapshot`.
Across 512 generated inputs and six fixed fixtures per dictionary or model
setup, all ordinary cuts, streaming cuts, search results and POS tags matched
the baseline with HMM on and off. Of 2,590 exhaustive vectors, 2,300 changed.
The differences were 176,246 added singletons, with existing matches and their
order preserved. The comparison checked complete coverage and exact byte and
scalar offsets. All 560 conversion outputs matched across the 20 configurations,
both punctuation settings and one- and four-worker pools. A separate 432-vector
comparison found exact keyword order, tags and weight bits for both extractors
with HMM on and off, three POS filters and four result limits.
The additional `--review-snapshot` corpus comparison, including the 3.29 MB
novel and the one- and four-worker segmentation wrappers, matched for all
operations except five exhaustive vectors.

A Windows x64 Rust 1.75.0 release probe timed `load_dict` on a fresh empty
instance with generated UTF-8 user entries. Timings are medians of three
interleaved runs of seven batches. Requested bytes include reallocations.
The input staging buffers are dropped at the end of each load.

| Entries | Baseline → atomic load | Allocation calls |       Requested bytes |
|--------:|-----------------------:|-----------------:|----------------------:|
|      16 |         2.60 → 2.85 µs |          12 → 21 |           904 → 2,654 |
|  10,000 |         1.85 → 1.93 ms |          36 → 64 | 1,278,088 → 2,916,318 |

The Windows x64 release `jieba_baseline --review` comparison took one
seven-batch median per build and workload. All seven exhaustive fixtures had
identical allocation counts and requested bytes. The novel used the local
3.29 MB `ChangFeng_Simp.txt` corpus.

| `cut_all` fixture | Baseline → backport | Time change |
|-------------------|--------------------:|------------:|
| Simplified novel  |    60.55 → 63.70 ms |       +5.2% |
| Traditional       |  313.85 → 322.32 µs |       +2.7% |
| Mixed             |  126.74 → 115.20 µs |       −9.1% |
| OOV               |    34.81 → 41.23 µs |      +18.4% |
| Uninterrupted     |    85.76 → 96.91 µs |      +13.0% |
| ASCII connectors  |    28.64 → 28.68 µs |       +0.1% |
| Short Simplified  |      0.61 → 0.66 µs |       +8.2% |

Median changes across ordinary cut, search, wrapper cut and conversion rows
were within 1.3%, with wider individual timing differences. Allocation
counts and bytes matched outside eight four-worker wrapper cut rows, where
requests varied in both directions. The single before/after run provides a
spot check of performance and allocation behavior.

Rust 1.75.0 validation, including doctests, passed with default features (300 passed, 4 ignored), no default features
(264 passed, 4 ignored), and
all workspace features (418 passed, 5 ignored).

### Exhaustive cut performance follow-up

`cut_all` now updates coverage once per CJK start position. The Trie
still visits every prefix, shortest first, so the last match supplies the
furthest end at that position. Every match shares the byte and scalar start
offsets computed for that position. A position at the coverage boundary
with no match emits one fallback immediately. The existing Trie walk,
prefetch distance and scratch buffers are reused.

The Windows host denied CPU sampling through WPR (`0xc5585011`). Profiling
used controlled release ablations with Rust 1.75.0, fat LTO and one codegen
unit. The timing harness used the seven existing `--review` fixtures, warmed
each implementation, then interleaved batches with rotated and reversed
order. The table gives medians from the 11-batch confirmation run. A separate
11-batch run also reduced the median on every fixture. The confirmation run
was faster than the initial #182 implementation in 74 of 77 paired batches.
Warmed allocation counts and requested bytes matched all three
implementations on every fixture.

| Fixture          | Pre-#182 → corrected tokens | Pre-#182 µs | Initial #182 µs | Optimized µs | vs. initial #182 |
|------------------|----------------------------:|------------:|----------------:|-------------:|-----------------:|
| Novel            |       1,456,150 → 1,456,178 |   62,813.80 |       67,507.10 |    64,399.90 |            −4.6% |
| Traditional      |             19,200 → 19,200 |      363.57 |          383.67 |       360.75 |            −6.0% |
| Mixed            |             13,312 → 13,568 |      115.14 |          124.24 |       113.99 |            −8.3% |
| OOV              |               4,608 → 5,376 |       33.20 |           42.99 |        37.64 |           −12.4% |
| Uninterrupted    |             12,288 → 12,288 |       87.21 |          107.22 |        91.14 |           −15.0% |
| ASCII connectors |               4,096 → 4,096 |       28.18 |           29.40 |        28.12 |            −4.3% |
| Short Simplified |                     75 → 75 |       0.631 |           0.715 |        0.629 |           −11.9% |

The ASCII connector fixture bypasses the CJK loop and serves as a timing
control. Absolute timings varied between runs, particularly for the
traditional, mixed and uninterrupted fixtures.

- **Coverage and fallback.** The fully covered uninterrupted fixture
  had a 20.01 µs regression before optimization with identical output.
  The new loop recovered 16.08 µs. Suppressing fallback pushes in the
  optimized loop, while advancing coverage as usual, reduced the OOV median
  from 37.64 to 34.88 µs and dropped 768 tokens. The equivalent fully covered
  control was 91.14 versus 90.17 µs. These ablations estimate the cost of
  materializing the extra output and include compiler code layout effects.
- **Traversal and emission.** The exploratory Trie-only sink counted spans
  while leaving block decoding and non-CJK handling in place. On uninterrupted
  text it took 47.72 µs against 87.87 µs for the initial corrected implementation.
  That gap includes coverage, byte and scalar offset calculation, slicing and
  output writes. Removing prefetch improved some short fixtures but slowed the
  novel by about 6% in exploration, so the existing prefetch stayed.
- **Byte offsets and callbacks.** Calculating the absolute byte end directly
  in the old per-match callback gave mixed results. Forcing the outer Trie
  callback inline and outlining the fallback loop as cold also gave mixed or
  small gains. Updating coverage per start without sharing start offsets had
  little effect. Duplicating the match and fallback emitters performed
  similarly to the shared emitter in the first interleaved run. A branchless
  maximum per position gave up gains on mixed and short text. These variants
  were dropped.

The full `--direct-route-snapshot` matched the initial #182 implementation
byte for byte across 23,870 lines. This includes all exhaustive tokens,
their byte and scalar offsets, zero-frequency matches, supplementary-plane
CJK coverage, and the one- and four-worker conversion matrix.
The additional corpus comparison against pre-#182 reproduced the same five
exhaustive-vector differences as the initial backport.
Rust 1.75.0 retests passed for default features (300 tests), no default
features (264 tests), and all workspace features (418 tests), including
doctests.

## Selective upstream backports — post-v0.12.1

- [PR #185](https://github.com/messense/jieba-rs/commit/bbfc4fbbe73017e2c0af3741668d1eb07397492d)
  requires an explicit unsigned frequency in `with_dict` and `load_dict`.
  OpenCC accepts `word`, `word tag`, `word freq` and `word freq tag`.
  Each omitted frequency calls `suggest_freq` after all preceding updates.
- [PR #189](https://github.com/messense/jieba-rs/commit/0c8f64c5ac5e8e14fc2f37df655864cad9272815)
  updates the single interned POS on registration and duplicate loads.
  Omission preserves the current tag or defaults to empty for a new word.
  An explicit empty string clears the tag.
- [#192](https://github.com/messense/jieba-rs/commit/6ff6b1ceeb5eee485d197b72d42bd0be8e3a37df)
  computes the lower median over final IDF values after overrides using linear
  selection. Custom loads stage entries until EOF. Failed or empty updates
  preserve the shared `OnceLock` table and its `Cow` borrowing state.
- [#186](https://github.com/messense/jieba-rs/commit/078b557751e7c727be2993b2585bc5e022afca7d)
  excludes Unicode whitespace-only tokens during keyword validation.
  TextRank still counts filtered positions in its window.
- [#184](https://github.com/messense/jieba-rs/commit/b02e1e7bcd7d119028b8f89402283dd30746429a)
  widens the aggregate to `u128`. Word frequencies stay `usize`, suggestions
  saturate, and DAG scoring uses cached logarithms. Zero retains membership.

- [#183](https://github.com/messense/jieba-rs/commit/e1200b7a05ec7eb13901f277869a331f8a8cf0f7)
  emits unsupported CJK scalars individually in unknown runs. Dictionary
  matches take precedence. Non-CJK spans still use the connector splitter.
- [#194](https://github.com/messense/jieba-rs/commit/8992f9b8994b39851c6eb725a982eb94d15085af)
  checks custom emission keys only for ideographs recognized by the local
  CJK classifier. ASCII emissions cannot change identifier boundaries.
  The built-in model keeps its U+4E00–U+9FD5 range check and indexed
  Hans/Hant rows. POS inference uses its own model.

- [#188](https://github.com/messense/jieba-rs/commit/f69653cbfde53010ebaafe88686fed01d6b75224)
  extends full-mode trie walks across ASCII and CJK. Matches appear by start,
  shortest prefix first, even inside an earlier match. Only whole ASCII
  alphanumeric runs can participate. For example, `小SUV` excludes `小S`
  and `ABCT恤` excludes `T恤`. Uncovered ideographs remain singletons (#182).
  Local full-mode chunks use the same connector class as accurate mode plus
  LF. Registered identifiers such as `Alpha-beta_42` can now match in full.
  Unmatched ASCII keeps the previous grouping of alphanumerics, plus signs,
  hashes and LF. Other uncovered punctuation stays separate. CJK-only runs
  use a specialized trie walk without ASCII boundary checks.
- #187 declined. Explicit zero keeps dictionary membership, including
  exhaustive hits, while route scoring excludes zero-frequency candidates.
- #193 serves as a dictionary integrity reference only. The #190 dictionary
  data changes were excluded from this code backport.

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
and decoded lazily using `OnceLock`. The root `build.rs` reads `hmm.model` and `hmm_aliases.data` and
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

Local `cfg(test)` tests cover the trie, route scoring, HMM, POS, TextRank, and float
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
