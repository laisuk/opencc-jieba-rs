# Cross-script emission coverage in Jieba

[OpenCC issue #1560](https://github.com/BYVoid/OpenCC/issues/1560) reports that punctuation
and missing Jieba emissions can split phrases before conversion. For example, splitting
複製 prevents the regional mapping to 拷贝 in the reported configuration. Our local
baseline already keeps 複製 together. The audit below uses plain s2t and t2s with
punctuation conversion disabled. Regional conversion and punctuation handling are
outside the measured scope.

## Model and build policy

The vendored model has 14,632 keys. U+4E00 through U+9FD5 includes 20,950 scalars
and 14,631 original keys (69.84%). Of these, 5,271 have four emissions and 9,360
have partial vectors. The model also contains ∶ outside this range. Coverage means
at least one state is populated.

The maintainer tool in `tools/dict-generate/src/hmm_aliases.rs` examines every
single-scalar alternative in STCharacters, skipping identities, missing sources,
existing children and mappings with either scalar outside U+4E00 through U+9FD5.
It reads parents only from the original model. A child inherits all four slots (B, E, M, S), including missing states,
without normalization. For example, 製
shares 制's [-6.238088, -6.090364, -7.130572, -7.843552]. 複 retains only S.

Of 144 missing candidates with parents, 79 come from single-candidate entries
and 63 from 60 multi-candidate entries after excluding two conflicts. Equal
vectors use the lowest parent scalar. Different vectors permanently disqualify
the child regardless of entry order. 逕 has 迳 and 径, and 瀋 has 渖 and 沈.
The resulting 142 aliases raise coverage to 14,773 (70.52%), leaving 6,177 gaps.

## Regenerating and shipping aliases

Run `cargo run --locked -p dict-generate -- --hmm-aliases` from the repository
root after changing STCharacters.txt or hmm.model. Generating the stock conversion
pack at `src/dictionary_lib/dicts/dictionary.json.zst` without overrides also
refreshes this asset. The maintainer tests regenerate from the two sources in
memory, reverse dictionary order and compare both outputs to the checked-in bytes.
The shared build helper parses the model for both the generator and the consumer.

The published crate ships `src/jieba_rs/hmm_aliases.data` instead of the plaintext
STCharacters dictionary. Each UTF-8 line is a child, a tab, a parent and LF.
There is no BOM or header. Children must strictly increase by Unicode scalar.
The crate build script watches the model and TSV, checks both scalar ranges,
and requires each child to be absent and each parent present in the original
model. This rules out recursive edges. No conversion pack is decoded at build
time. The packaged regression tests use only the model, TSV and generated arrays.

## Phrase audits

Each build reused one default OpenCC instance without user dictionaries. For
each direction, evaluate each key in isolation with `jieba_cut` and the internal
`phrases_cut_convert` using the corresponding phrase and character dictionaries.
The isolated harness checked HMM-on outputs against public s2t or t2s.
Only STCharacters supplied mappings for expansion.

The initial scan counted keys containing any missing scalar, including scalars
outside the range. STPhrases dropped from 102 affected keys (85 distinct gaps)
to 96 (80). TSPhrases dropped from 21 (7) to 18 (4). Of the remaining ST gaps,
24 are outside the range, three have unmodeled parents and 53 lack a nonidentity
parent. TS retains one conflict and three without parents. Among the original
123 keys, first-target matches with HMM on rose from 68 to 69 ST and 1 to 2 TS.
HMM off gave 78 ST and 1 TS in both builds.

Additional probes showed that 繫|結 became 繫結 but still converted to 系结.
複製 stayed together and yielded 复制. 脺|脏 stayed split and missed 脺臟 because
脺 has no eligible parent.

The full run compared 52,281 ST and 559 TS keys. All 52,840 HMM-off token lists
and outputs matched across builds. With HMM on, 52,834 were unchanged, including
all 52,717 keys with original coverage. Each changed key contains an inherited
character. Two misses became first choices and no valid match regressed.

| Direction and mode | First choice | Other listed choice | No listed match |
|--------------------|-------------:|--------------------:|----------------:|
| ST off, both       |       47,888 |                  14 |           4,379 |
| ST on, original    |       49,879 |                   4 |           2,398 |
| ST on, expanded    |       49,880 |                   4 |           2,397 |
| TS off, both       |          269 |                   1 |             289 |
| TS on, original    |          368 |                   1 |             190 |
| TS on, expanded    |          369 |                   1 |             189 |

| Direction | Original tokens    | Expanded tokens  | Original output | Expanded output | Target       |
|-----------|--------------------|------------------|-----------------|-----------------|--------------|
| ST        | 凶／燄             | 凶燄             | 兇燄            | 凶燄            | 凶燄         |
| ST        | 包利／克莱／荳／斯 | 包利／克莱／荳斯 | 包利克萊荳斯    | 包利克萊荳斯    | 包利克萊荳斯 |
| ST        | 向／溼／性         | 向／溼性         | 向溼性          | 向溼性          | 向濕性       |
| ST        | 苏／隄             | 苏隄             | 蘇隄            | 蘇隄            | 蘇隄         |
| TS        | 製／坏             | 製坏             | 制坏            | 制坯            | 制坯         |
| TS        | 麪／坏／兒         | 麪坏／兒         | 面坏儿          | 面坏儿          | 面坯儿       |

Dictionary targets measure conversion agreement. They supply no segmentation gold standard.

## Tables and verification

The build assigns original rows in scalar order, then copies parent row IDs
into empty EMIT_INDEX slots. Runtime still performs the same index and row loads.
The 20,899 u16 slots cost 41,798 bytes. The 14,631 four-f64 rows cost 468,192
bytes. Combined payload stays at 509,990 bytes versus 514,534 with separate
inherited rows. Full deduplication could reduce this to 7,273 rows and 274,534
bytes. Defer that change to keep original row IDs stable. Separately investigate
Viterbi precision when adding ordinary log scores to very large negative missing
scores. This change retains the sentinel, Unicode filters and scoring algorithm.

The original and shared builds emitted identical EMIT_PROBS source. The integration
test compares original bits, verifies parent row identity, reverses dictionary
order and checks conflicts and nonrecursive mappings. All full-audit records
matched the separate-row candidate byte for byte, including both HMM settings.
Rust 1.75.0 workspace tests with all features passed (438 passed, five ignored).

## Release segmentation timings

Windows x86-64 MSVC, Rust 1.75.0, default features. Use one initialized converter
per process and call jieba.cut(text, true) on each passage repeated 32 times.
After ten warmups take five batches of 200 calls with black_box on input and
result. Run original, expanded, expanded, original three times. Median time
per call across 30 batches per build follows.

| Passage                                                                                | Original µs | Expanded µs | Change |
|----------------------------------------------------------------------------------------|------------:|------------:|-------:|
| 中国制造业正在发展，软件工程师复制文件并绑定账号。北京大学研究自然语言处理与机器学习。 |      15.046 |      15.183 | +0.91% |
| 中國製造業正在發展，軟體工程師複製檔案並繫結帳號。北京大學研究自然語言處理與機器學習。 |      15.606 |      15.707 | +0.65% |

These short local samples measure end-to-end segmentation. They cannot isolate
lookup latency or establish a statistically significant slowdown.
