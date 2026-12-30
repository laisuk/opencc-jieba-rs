# opencc-jieba-rs

High-performance Rust-based Chinese text converter integrating Jieba segmentation with `OpenCC` dictionaries.

[![GitHub release](https://img.shields.io/github/v/release/laisuk/opencc-jieba-rs?style=flat-square)](https://github.com/laisuk/opencc-jieba-rs/releases)
[![Crates.io](https://img.shields.io/crates/v/opencc-jieba-rs)](https://crates.io/crates/opencc-jieba-rs)
[![Docs.rs](https://docs.rs/opencc-jieba-rs/badge.svg)](https://docs.rs/opencc-jieba-rs)
![Crates.io](https://img.shields.io/crates/d/opencc-jieba-rs)
[![Latest Downloads](https://img.shields.io/github/downloads/laisuk/opencc-jieba-rs/latest/total.svg)](https://github.com/laisuk/opencc-jieba-rs/releases/latest)
![License](https://img.shields.io/github/license/laisuk/opencc-jieba-rs)
[![Build and Release](https://github.com/laisuk/opencc-jieba-rs/actions/workflows/release.yml/badge.svg)](https://github.com/laisuk/opencc-jieba-rs/actions/workflows/release.yml)
![Build Status](https://github.com/laisuk/opencc-jieba-rs/actions/workflows/rust_build_test.yml/badge.svg)

A Rust-based Chinese text converter that integrates **Jieba word segmentation** with **`OpenCC lexicons`** for
phrase-aware conversion. It provides high-performance **Simplified ↔ Traditional Chinese** (zh-Hans ↔ zh-Hant)
conversion, with support for both segmentation and conversion dictionaries.

## Features

- 📦 Simple CLI tool for converting between Simplified and Traditional Chinese.
- 🔍 Lexicon-driven phrase conversion using `OpenCC` dictionaries.
- ⚡ Accurate segmentation powered by Jieba with a **combined Hans + Hant dictionary**.
- 🔠 Works with both **Simplified (zh-Hans)** and **Traditional (zh-Hant)** Chinese text.
- 🧹 Optional Unicode compatibility normalization for CJK compatibility and extracted-text forms.
- 🛠️ Designed to be embedded as a Rust library or used standalone.

### 🔽 Downloads

- [Windows (arm64/x64/x86)](https://github.com/laisuk/opencc-jieba-rs/releases/latest)
- [macOS (arm64/x64)](https://github.com/laisuk/opencc-jieba-rs/releases/latest)
- [Linux (arm64/x64)](https://github.com/laisuk/opencc-jieba-rs/releases/latest)

---

## Library Usage

To add this crate to your project:

```bash
cargo add opencc-jieba-rs
```

The examples below target v0.9.2. Before publication, use a local checkout to
try the release candidate; `cargo add` installs the latest published version.

For v0.9.2, use the following dependency declaration in `Cargo.toml`:

```toml
opencc-jieba-rs = "0.9.2"
```

Use `opencc-jieba-rs` as a library:

```rust
use opencc_jieba_rs::{OpenCC, OpenccConfig};

fn main() {
    let opencc = OpenCC::new();

    assert_eq!(
        opencc.convert_with_config("这是一个测试", OpenccConfig::S2t, false),
        "這是一個測試"
    );

    // Direct one-pass Hong Kong phrase APIs.
    assert_eq!(opencc.t2hkp("鼠標", false), "滑鼠");
    assert_eq!(opencc.hk2tp("滑鼠", false), "鼠標");

    // The same conversion through the strongly typed public API.
    assert_eq!(
        opencc.convert_with_config("鼠標", OpenccConfig::T2hkp, false),
        "滑鼠"
    );
}
```

For configuration names supplied by users, parse with `OpenccConfig::try_from(name)` and handle the error before calling
`convert_with_config`. The convenience `convert` method returns `"Invalid config: <config>"` as output text for an
invalid configuration; it does not return a `Result`.

Names are ASCII case-insensitive bare identifiers such as `s2t` or `T2HKP`. Whitespace and `.json` suffixes are not
accepted. `OpenccConfig::ALL` lists all 20 configurations grouped by conversion family; use `to_ffi()` for numeric
FFI values rather than an array index.

Construct `OpenCC` once and reuse it across inputs. It implements `Send + Sync`, so an immutable converter can be shared
between threads using `std::sync::Arc`. Dictionary updates require `&mut OpenCC`; Jieba updates use copy-on-write if
the public `jieba` tokenizer is shared. Conversion mappings and Jieba segmentation dictionaries are independent.

The `punctuation` flag controls the punctuation pass. Unicode compatibility normalization and DeTofu are separate,
opt-in steps: normalize before conversion and apply DeTofu afterward when needed. Conversion is many-to-one in some
directions, so converting back does not guarantee recovery of the original text.

Segmentation and keyword extraction can also be used independently:

```rust
use opencc_jieba_rs::{OpenCC, POS_KEYWORDS};

fn main() {
    let cc = OpenCC::new();
    let words = cc.jieba_cut("自然语言处理", true);
    let search_words = cc.jieba_cut_for_search("自然语言处理", true);
    let tagged = cc.jieba_tag("自然语言处理", true);
    let keywords = cc.keyword_weight_tfidf_pos("自然语言处理与机器学习", 5, Some(POS_KEYWORDS));
}
```

With HMM enabled, Jieba can use the original Simplified Chinese emission probabilities
for Traditional characters missing from the model. The crate ships a compact alias index
derived from all eligible STCharacters alternatives. Partial model entries take precedence. See the
[coverage audit and segmentation examples](dev-docs/hmm-cross-script-expansion.md).

For joined segmentation, `cc.jieba_cut_and_join(text, hmm, delimiter)` produces the same
text as `cc.jieba_cut(text, hmm).join(delimiter)` while avoiding an owned string per token.
Punctuation and whitespace tokens are preserved, including their separators.

**Segmentation boundary change:** `jieba_cut()`, `jieba_cut_for_search()`,
`jieba_cut_all()`, `jieba_cut_and_join()`, and `jieba_tag()` now match the
corresponding low-level Jieba operations in serial and parallel execution.
Earlier releases split at `OpenCC delimiters`, which could break connector
compounds, split CRLF pairs, or change Full-mode ASCII groups. Existing consumers
may see different token counts, joined text, or POS tags. Conversion retains
its existing delimiter splitting. Parallel segmentation uses independent Jieba
runs for inputs of at least 5,000 UTF-8 bytes when multiple workers are available.

Run the repository's broader API example with `cargo run --example use_opencc_jieba_tests`.

> 📦 Crate: [opencc-jieba-rs on crates.io](https://crates.io/crates/opencc-jieba-rs)  
> 📄 Docs: [docs.rs/opencc-jieba-rs](https://docs.rs/opencc-jieba-rs/)

### Optional keyword extraction

The `keywords` Cargo feature is enabled by default and provides TF-IDF and
TextRank extraction, including all `OpenCC::keyword_extract_*` and
`OpenCC::keyword_weight_*` methods, `Keyword`, `KeywordMethod`, and `POS_KEYWORDS`.
To omit those APIs and the embedded IDF dictionary, use:

```toml
[dependencies]
opencc-jieba-rs = { version = "0.9.2", default-features = false }
```

Segmentation, POS tagging (`jieba_tag()`), user dictionaries, OpenCC conversion,
and custom conversion dictionaries remain available. The C API explicitly enables
`keywords` to preserve all existing exported functions. Cargo features are additive;
another dependency enabling `keywords` enables it for the shared library build.

### Cargo features and v0.9 migration

| Feature            | Default | Provides                                                         |
|--------------------|---------|------------------------------------------------------------------|
| `keywords`         | Yes     | TF-IDF, TextRank, `Keyword`, `KeywordMethod`, and `POS_KEYWORDS` |
| `dictionary-build` | No      | Pack-generation utilities and native Zstandard compression       |

Runtime conversion, segmentation, POS tagging, normalization, DeTofu, and loading custom
packs work with `default-features = false`. docs.rs builds with all features; check the
feature requirements before copying keyword or pack-generation examples.

v0.9.0 vendors the Jieba implementation inside this crate. Prefer the `OpenCC` wrappers;
`OpenCC::jieba` now holds a local tokenizer type rather than an external `jieba_rs::Jieba`.
Code that assigns an external tokenizer to that field or passes it to external Jieba APIs
needs updating. Low-level `cut*` calls return token records; use `.word` for text, or use
`OpenCC::jieba_cut*` for `Vec<String>`. Import weighted results as `opencc_jieba_rs::Keyword`,
not `jieba_rs::Keyword`. Advanced callers can import `Jieba`, `Token`, `Tag`, `TokenizeMode`, `HmmModel`, and
`JiebaError` from `opencc_jieba_rs`. The implementation module remains private.
The high-level conversion methods still return owned `String` values; internal borrowed
fast paths do not change those signatures. The C ABI remains version 1.

### Tokenization with offsets

`OpenCC::tokenize()` returns borrowed `Token` records using the active Jieba dictionary
and the requested HMM setting. It preserves exact serial Jieba output, including
token order and original input offsets. Inputs of at least 16,384 UTF-8 bytes (16 KiB) may
be processed in parallel at independent Jieba run boundaries when multiple Rayon
workers are available. The chunk target is 2 KiB; other segmentation and conversion
APIs retain their 5,000-byte parallel threshold.

```rust
use opencc_jieba_rs::{OpenCC, TokenizeMode};

let cc = OpenCC::new();
let input = "自然語言處理";

for token in cc.tokenize(input, TokenizeMode::Default, true) {
assert_eq ! (token.word, & input[token.byte_start..token.byte_end]);
assert_eq ! (token.end - token.start, token.word.chars().count());
}
```

Offsets are zero-based and end-exclusive. `start` and `end` count Unicode scalar
values, while `byte_start` and `byte_end` are UTF-8 byte offsets for slicing the
original input. `TokenizeMode::Search` may emit overlapping tokens.

---

## Unicode compatibility normalization

`OpenCC` provides three optional normalization methods for text containing Unicode compatibility characters, glyph
variants, or artifacts commonly produced by PDF and document extraction:

| Method                              | Behavior                                                                  |
|-------------------------------------|---------------------------------------------------------------------------|
| `OpenCC::normalize_compat`          | Normalizes Unicode CJK Compatibility Ideographs.                          |
| `OpenCC::normalize_unicode_compat`  | Applies only the crate's curated `Unicode_Compatibility.txt` mappings.    |
| `OpenCC::normalize_compat_extended` | Combines CJK Compatibility Ideographs with the curated compatibility map. |

These methods are preprocessing helpers: they do not perform Simplified/Traditional conversion or modify the `OpenCC`
instance. Normalize the input first, then pass the result to `convert`, `convert_with_config`, or a direct conversion
method when needed. The normalization tables are internal implementation details; the supported public API is exposed
through `OpenCC`.

Normalize CJK Compatibility Ideographs:

```rust
use opencc_jieba_rs::OpenCC;

fn main() {
    let cc = OpenCC::new();

    assert_eq!(
        cc.normalize_compat("天龍八部書裡的喬峰是契丹人"),
        "天龍八部書裡的喬峰是契丹人"
    );
}
```

Apply only the curated Unicode compatibility table. This deliberately leaves CJK Compatibility Ideographs unchanged:

```rust
use opencc_jieba_rs::OpenCC;

fn main() {
    let cc = OpenCC::new();

    assert_eq!(cc.normalize_unicode_compat("聼"), "聽");
    assert_eq!(cc.normalize_unicode_compat("金"), "金");
}
```

Use extended normalization before `OpenCC` conversion when both normalization tables are desired:

```rust
use opencc_jieba_rs::OpenCC;

fn main() {
    let cc = OpenCC::new();
    let normalized = cc.normalize_compat_extended("天龍八部書裡的聼眾");
    let simplified = cc.convert(&normalized, "t2s", false);

    assert_eq!(normalized, "天龍八部書裡的聽眾");
    assert_eq!(simplified, "天龙八部书里的听众");
}
```

Normalization can also improve Jieba segmentation by converting compatibility and glyph variants into canonical forms
that exist in the Jieba dictionary:

```rust
use opencc_jieba_rs::OpenCC;

fn main() {
    let cc = OpenCC::new();
    let input = "聼聼竒羙⽟䂖甁噐⾳";
    let normalized = cc.normalize_compat_extended(input);

    assert_eq!(
        cc.jieba_cut(input, true),
        vec!["聼", "聼", "竒", "羙", "⽟", "䂖", "甁", "噐", "⾳"]
    );
    assert_eq!(
        cc.jieba_cut(&normalized, true),
        vec!["聽聽", "奇美", "玉石", "瓶器音"]
    );
}
```

This is a curated, position-stable one-Unicode-scalar-to-one-Unicode-scalar normalization pass. It is not a general NFC,
NFD, NFKC, or NFKD implementation. Unmapped characters are preserved.

---

## DeTofu: tofu-safe fallback for rare CJK characters

DeTofu is an optional post-conversion display-compatibility pass for rare CJK extension characters that may render as
tofu boxes on some systems, fonts, browsers, document viewers, mobile devices, or e-book readers.

```rust
use opencc_jieba_rs::{DetofuLevel, OpenCC};

fn main() {
    let cc = OpenCC::new();
    let converted = cc.t2s("驂騑", false);
    assert_eq!(converted, "骖𬴂");
    assert_eq!(cc.detofu(&converted, DetofuLevel::ExtB), "骖騑");
}
```

`ExtB` selects all supported `Extension B–I` mappings; later levels preserve mappings from earlier extension blocks.
Unmapped characters remain unchanged. DeTofu does not detect font support, and its fallback forms can differ from the
converted script. Keep the original text when fidelity matters. The CLI `--detofu` flag uses `ExtB`.

This is an advanced compatibility feature rather than common `OpenCC` conversion usage. See the
[DeTofu User Guide](DETOFU_USER_GUIDE.md) for Rust APIs, threshold behavior, custom fallback pairs, and custom fallback
files.

---

## C API Usage (`opencc_jieba_capi`)

You can also use `opencc-jieba-rs` via a C API for integration with C/C++ projects. The maintained C and C++ headers
live in [`capi/include`](./capi/include); add that directory to your compiler's include path.

| Registration                                                                  | C                                           | C++17 helper        |
|-------------------------------------------------------------------------------|---------------------------------------------|---------------------|
| Supplied word only                                                            | `opencc_jieba_add_word()` (v0.8.1.1)        | `addWord()`         |
| Supplied word and a distinct Simplified/Traditional counterpart when detected | `opencc_jieba_add_word_extended()` (v0.9.1) | `addWordExtended()` |

In C, set `has_freq` to false for automatic frequency or true for an explicit value, including zero. Pass `NULL` to omit
the POS tag. In C++, omit either optional argument or pass `std::nullopt`.
See [word registration across scripts](#add-a-word-with-simplifiedtraditional-variants) for how this affects regional
conversion.

### Example

```c
#include <stdio.h>
#include "opencc_jieba_capi.h"

int main(void) {
    void *opencc = opencc_jieba_new();
    if (opencc == NULL) {
        fputs("Failed to initialize OpenCC\n", stderr);
        return 1;
    }
    const char *config = u8"s2twp";
    const char *text = u8"意大利邻国法兰西罗浮宫里收藏的“蒙娜丽莎的微笑”画像是旷世之作。";
    printf("Text: %s\n", text);
    int code = opencc_jieba_zho_check(opencc, text);
    printf("Text Code: %d\n", code);
    char *result = opencc_jieba_convert(opencc, text, config, true);
    if (result == NULL) {
        fputs("Conversion failed\n", stderr);
        opencc_jieba_delete(opencc);
        return 1;
    }
    code = opencc_jieba_zho_check(opencc, result);
    printf("Converted: %s\n", result);
    printf("Converted Code: %d\n", code);
    opencc_jieba_free_string(result);
    opencc_jieba_delete(opencc);

    return 0;
}
```

### Output

```text
Text: 意大利邻国法兰西罗浮宫里收藏的“蒙娜丽莎的微笑”画像是旷世之作。
Text Code: 2
Converted: 義大利鄰國法蘭西羅浮宮裡收藏的「蒙娜麗莎的微笑」畫像是曠世之作。
Converted Code: 1
```

### Notes

- `opencc_jieba_new()` initializes the engine.
- `opencc_jieba_convert(...)` performs the conversion with the specified config (e.g., `s2t`, `t2hkp`, `hk2tp`).
- `opencc_jieba_free_string(...)` must be called to free the returned string.
- `opencc_jieba_delete(...)` must be called to free `OpenCC` instance.
- `opencc_jieba_zho_check(...)` to detect zh-Hant (1), zh-Hans (2), others (0).

### Length-aware UTF-8 conversion

Use `opencc_jieba_convert_utf8()` for an explicit byte range, such as a slice
of a larger buffer or text containing embedded NULs. Pass the input byte count
without a trailing terminator, or pass `NULL` with a count of zero. The
configuration name is a NUL-terminated string such as `"s2t"`.

```c
/* Uses stdio.h and opencc_jieba_capi.h. */
static bool write_converted(const void *opencc, FILE *stream) {
    const char input[] = u8"汉\0𠀀字";
    opencc_jieba_utf8_buffer_t result = {0};
    if (!opencc_jieba_convert_utf8(opencc, input, sizeof(input) - 1,
                                  "s2t", false, &result)) {
        char *error = opencc_jieba_last_error();
        if (error) {
            fprintf(stderr, "%s\n", error);
            opencc_jieba_free_string(error);
        }
        return false;
    }
    const bool written = result.len == 0 ||
                         fwrite(result.data, 1, result.len, stream) == result.len;
    opencc_jieba_utf8_buffer_free(&result);
    return written;
}
```

The result contains `len` readable bytes and has no guaranteed NUL terminator.
Keep `data`, `len`, and `capacity` intact until you release the original
descriptor with `opencc_jieba_utf8_buffer_free()`. Release resets it to
`{NULL, 0, 0}`, so the same descriptor can be reused or released again.
Successful empty results also use this empty descriptor. Check the boolean
return value to distinguish them from failures. Read failure diagnostics on
the calling thread. A successful call clears that thread's last error.

In C++17, `OpenccJiebaHelper::convert(std::string_view)` borrows the view's byte
range and returns a `std::string` that preserves embedded NULs. On failure, it
returns the native diagnostic. Configuration validation applies to empty views
too. Use `convert_cstr()` for the legacy NUL-terminated path.

Pair the updated C++ helper with a library build that exports
`opencc_jieba_convert_utf8()` and `opencc_jieba_utf8_buffer_free()`. The C ABI
number remains `1`, so it does not distinguish older builds that lack these symbols.
See the [canonical C header](./capi/include/opencc_jieba_capi.h).

### Length-aware tokenization with offsets

`opencc_jieba_tokenize()` accepts an explicit UTF-8 byte range, including embedded
NULs, and returns an `OpenccJiebaTokenBuffer` containing offset-only records.
Choose `OPENCC_JIEBA_TOKENIZE_DEFAULT` (0) or `OPENCC_JIEBA_TOKENIZE_SEARCH` (1).
Both modes preserve the Rust tokenizer's emission order, including overlapping
Search tokens. The existing 16 KiB tokenization dispatch threshold applies.

```c
/* Uses stdio.h and opencc_jieba_capi.h. */
const char input[] = u8"自然語言處理";
OpenccJiebaTokenBuffer tokens = {0};
if (opencc_jieba_tokenize(opencc, input, sizeof(input) - 1,
                         OPENCC_JIEBA_TOKENIZE_DEFAULT, true, &tokens)) {
    for (size_t i = 0; i < tokens.len; ++i) {
        const OpenccJiebaToken token = tokens.data[i];
        fwrite(input + token.byte_start, 1, token.byte_end - token.byte_start, stdout);
    }
}
opencc_jieba_token_buffer_free(&tokens);
```

The result owns a contiguous read-only array of `len` records, independent of
the input and instance. Keep its pointer, length, and capacity intact; release
the original descriptor with `opencc_jieba_token_buffer_free()`, which resets it
to `{NULL, 0, 0}` and preserves the thread-local error. Check the boolean result
to distinguish successful empty output from failure. Success clears the last
error, and failure sets a diagnostic available through `opencc_jieba_last_error()`.

In C++17, the helper returns an owning `std::vector<OpenccJiebaHelper::Token>` and
throws `std::runtime_error` with the native diagnostic on failure. Native buffer
cleanup is automatic.

```cpp
OpenccJiebaHelper helper;
const std::string_view input = u8"自然語言處理";
for (const auto &token : helper.tokenize(input, OpenccJiebaHelper::TokenizeMode::Default)) {
    const auto word = input.substr(token.byte_start, token.byte_end - token.byte_start);
}
```

All offsets are zero-based and end-exclusive. `start` and `end` count Unicode
scalar values (as opposed to UTF-16 code units), and `byte_start` and `byte_end`
index UTF-8 bytes. The original UTF-8 input must remain valid and unchanged when
retrieving token text. The new exports are additive; link against an updated
C API library. The ABI number remains `1`.

---

## Python tokenization with offsets

The Python ctypes facade exposes `OpenCC.tokenize(text, mode="default", hmm=True)`.
It returns a list of immutable `Token` named tuples with the four offset fields,
using the native tokenizer and preserving emission order.

```python
from opencc_jieba_rs import OpenCC

cc = OpenCC()
text = "自然語言處理\0𠀀"
encoded = text.encode("utf-8")

for token in cc.tokenize(text, mode="search", hmm=True):
    word = text[token.start:token.end]
    assert word == encoded[token.byte_start:token.byte_end].decode("utf-8")
```

Both modes support embedded NULs. Unicode scalar offsets (`start`, `end`) are
Python string indices; byte offsets (`byte_start`, `byte_end`) index UTF-8 bytes.
All offsets are zero-based and end-exclusive. Search mode may emit overlapping
tokens. The wrapper copies only the four offsets and always frees the native
buffer, so returned records remain valid independently of the converter.

Tokenization requires a native library exporting `opencc_jieba_tokenize()` and
`opencc_jieba_token_buffer_free()`. Build the C API with
`cargo build -p opencc_jieba_capi --locked` and use the resulting platform library in
`python/opencc_jieba_rs/`. Older bundled libraries still support their existing
operations; calling `tokenize()` with one raises `RuntimeError` with an update
diagnostic. Invalid modes and native failures raise `ValueError`.

The Python CLI also supports `python -m opencc_jieba_rs segment --show-offsets`
with `--mode cut` or `--mode search`. It emits the same five TSV columns (`word`, `start`, `end`, `byte_start`,
`byte_end`) in native order. The
word field uses JSON string escaping without surrounding quotes; recover it
with `json.loads('"' + field + '"')`. Explicit delimiters/separators and
`full` or `tag` mode are incompatible. Empty input emits only the header.

Offsets index the Python CLI's decoded and optionally normalized input.
File input uses universal newline translation (CRLF and CR become LF),
while piped stdin preserves decoded line endings and trailing newlines.
BOM handling follows the selected Python input codec (for example,
`utf-8-sig` strips a UTF-8 BOM). Both normalization options run before
tokenization; extended normalization takes precedence.

For repository testing with the newly built library without replacing a bundled
binary, set `OPENCC_JIEBA_TEST_LIBRARY` to its path and run
`python -m unittest discover -s python -p test_python_api.py -v`.

---

## Project Structure

- `src/lib.rs` – Crate entry point, module declarations, and public re-exports.
- `src/opencc.rs` – Main `OpenCC` implementation, conversion, segmentation, Jieba user dictionary, and runtime custom
  dictionary APIs.
- `src/opencc_config.rs` – Strongly typed conversion configuration.
- `src/dictionary_lib/` – Internal runtime dictionary implementation and public custom dictionary slot/spec definitions.
- `capi/opencc_jieba_capi` – C ABI implementation crate.
- `capi/include` – Canonical public C and C++ headers.
- `tools/opencc-jieba/src/main.rs` – `opencc-jieba` CLI implementation.
- `dicts/` – `OpenCC` text lexicons which converted into JSON format.

---

## Dictionary compression (Zstd)

[Zstandard](https://github.com/facebook/zstd) - `zstd`: A fast lossless compression algorithm, targeting real-time
compression scenarios at zlib-level and better compression ratios.

```sh
zstd -19 src/dictionary_lib/dicts/dictionary.json -o src/dictionary_lib/dicts/dictionary.json.zst
zstd -19 src/dictionary_lib/dicts/dict_hans_hant.txt -o src/dictionary_lib/dicts/dict_hans_hant.txt.zst
```

> These .txt files are used for development only.  
> The runtime uses .zst files generated with zstd.  
> These are included in the crate, but the .txt source files are not.

Runtime loading uses a private, vendored pure Rust decoder derived from ruzstd 0.9.0 with
selected v0.9.1 and subsequent upstream fixes for both embedded dictionaries
and custom packs. Default builds do not require native `zstd` / `zstd-sys` or a C compiler for Zstandard.
The optional `dictionary-build` feature enables native `zstd` for pack compression only.

For pack-generation APIs in a Rust build tool, enable the feature explicitly:

```toml
opencc-jieba-rs = { version = "0.9.2", features = ["dictionary-build"] }
```

`dictionary_build` reads plaintext sources from `./dicts` in the working directory. Those source dictionaries are not
included in the published crate; obtain them from the repository. The workspace `dict-generate` tool enables the feature
automatically.

The loader reads one Zstandard frame and ignores trailing input. Frames without a frame content size are supported;
a declared size up to 64 MiB is only an allocation hint. Windows larger than 128 MiB, nonzero compression dictionary
IDs, and leading skippable frames are rejected. Checksum bytes are consumed but their values are not verified.

### Refresh the built-in HMM aliases (maintainers)

From the repository root, regenerate the asset after changing either `dicts/STCharacters.txt`
or `src/jieba_rs/hmm.model`. Commit the regenerated `src/jieba_rs/hmm_aliases.data` with
the source update. The workspace test checks that the asset is current.

```bash
cargo run --locked -p dict-generate -- --hmm-aliases
cargo test --locked -p dict-generate hmm_aliases
cargo test --locked --test hmm_expansion
```

Generating the stock pack with
`cargo run --locked -p dict-generate -- --format zstd --output src/dictionary_lib/dicts/dictionary.json.zst`
also refreshes the aliases. Custom conversion packs do not change segmentation.

### Generate and load a custom conversion dictionary

Power users can edit the `OpenCC` source files under `dicts/` and generate a runtime conversion pack with the workspace
tool:

```bash
cargo run -p dict-generate -- --format zstd --output dictionary.json.zst
```

Load that pack without enabling any Cargo feature:

```rust
use opencc_jieba_rs::OpenCC;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cc = OpenCC::try_new_with_dictionary_zstd("dictionary.json.zst")?;
    println!("{}", cc.s2t("汉字", false));
    Ok(())
}
```

Custom `OpenCC` conversion dictionaries and Jieba user dictionaries are independent and can be combined in either order:

```rust
use opencc_jieba_rs::OpenCC;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Start with the custom `OpenCC` conversion pack, then add Jieba terms.
    let mut cc = OpenCC::try_new_with_dictionary_zstd("dictionary.json.zst")?;
    cc.load_user_dict("dicts/user_dict.txt")?;

    // Or start with a Jieba user dictionary and replace the conversion pack:
    let mut cc = OpenCC::try_new_with_user_dict_path("dicts/user_dict.txt")?;
    cc.load_dictionary_zstd("dictionary.json.zst")?;

    Ok(())
}
```

The loader decodes the Zstd frame and validates JSON structure and the dictionary schema version before replacing the
active conversion
mappings.

Schema 3 uses the upstream-aligned JP/HK slots:

| Runtime slot              | Source dictionary              |
|---------------------------|--------------------------------|
| `hk_phrases`              | `HKPhrases.txt`                |
| `hk_phrases_rev`          | `HKPhrasesRev.txt`             |
| `hk_variants_phrases`     | `HKVariantsPhrases.txt`        |
| `hk_variants`             | `HKVariants.txt`               |
| `hk_variants_rev_phrases` | `HKVariantsRevPhrases.txt`     |
| `hk_variants_rev`         | `HKVariantsRev.txt`            |
| `jps_phrases`             | `JPShinjitaiPhrases.txt`       |
| `jps_characters`          | `JPShinjitaiCharacters.txt`    |
| `jps_characters_rev`      | `JPShinjitaiCharactersRev.txt` |

The legacy `JPVariants.txt` and `JPVariantsRev.txt` slots are not emitted in schema-3 packs. Schema-2 custom packs
remain loadable through compatibility fallbacks.

---

## Custom `OpenCC` conversion dictionaries

For smaller runtime changes, you do not need to rebuild or replace the complete Zstd conversion pack. `OpenCC` can apply
custom mappings directly to individual `OpenCC` dictionary slots after the converter has been created.

Custom conversion dictionaries are separate from Jieba user dictionaries:

- **O`penCC custom dictionaries`** change conversion mappings such as `帕兰蒂尔 → 柏蘭蒂爾`.
- **Jieba user dictionaries** change tokenization, frequencies, and POS tags.

They can be used independently or together. For domain-specific phrases, a Jieba entry can preserve the phrase as one
token while a custom `OpenCC` slot provides its conversion.

### Load custom mappings from pairs

Use `CustomDictSpec` when mappings are already available in memory:

```rust
use opencc_jieba_rs::{CustomDictMode, CustomDictSpec, DictSlot, OpenCC};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cc = OpenCC::new();

    cc.load_custom_dicts(&[CustomDictSpec {
        slot: DictSlot::STPhrases,
        pairs: vec![("帕兰蒂尔".to_string(), "柏蘭蒂爾".to_string())],
        mode: CustomDictMode::Append,
    }])?;

    assert_eq!(cc.s2t("帕兰蒂尔", false), "柏蘭蒂爾");
    Ok(())
}
```

`Append` keeps the existing slot and adds or replaces the supplied keys. When multiple specs or mappings target the same
key, the last applied value wins.
`Override` clears the selected slot first and then inserts the custom mappings. Other dictionary slots are left
unchanged.

Custom dictionary loading is transactional: validation or parsing errors do not partially modify the converter.

### Load custom mappings from `OpenCC` text files

Use `CustomDictFileSpec` to load one or more OpenCC-style dictionary files:

```rust
use opencc_jieba_rs::{
    CustomDictFileSpec, CustomDictMode, DictSlot, OpenCC,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cc = OpenCC::new();

    cc.load_custom_dict_files(&[CustomDictFileSpec {
        slot: DictSlot::STPhrases,
        files: vec!["dicts/my_phrases.txt"],
        mode: CustomDictMode::Append,
    }])?;

    Ok(())
}
```

Files are applied in the listed order and use the normal `OpenCC` dictionary format:

```text
source<TAB>target
```

Blank lines and comment lines beginning with `#` are ignored. UTF-8 BOM is accepted, and when a source line contains
multiple whitespace-separated target values, the first target is used.

### Available custom dictionary slots

`DictSlot::ALL` is the single source of truth for the public slot list, and
`DictSlot::canonical_name()` returns each stable slot name.

| `DictSlot`             | Conversion dictionary                       |
|------------------------|---------------------------------------------|
| `STCharacters`         | Simplified → Traditional characters         |
| `STPhrases`            | Simplified → Traditional phrases            |
| `TSCharacters`         | Traditional → Simplified characters         |
| `TSPhrases`            | Traditional → Simplified phrases            |
| `TWPhrases`            | Traditional → Taiwan phrases                |
| `TWPhrasesRev`         | Taiwan → Traditional phrases                |
| `HKPhrases`            | Traditional → Hong Kong phrases             |
| `HKPhrasesRev`         | Hong Kong → Traditional phrases             |
| `TWVariants`           | Traditional → Taiwan character variants     |
| `TWVariantsPhrases`    | Traditional → Taiwan phrase variants        |
| `TWVariantsRev`        | Taiwan → Traditional character variants     |
| `TWVariantsRevPhrases` | Taiwan → Traditional phrase variants        |
| `HKVariants`           | Traditional → Hong Kong character variants  |
| `HKVariantsPhrases`    | Traditional → Hong Kong phrase variants     |
| `HKVariantsRev`        | Hong Kong → Traditional character variants  |
| `HKVariantsRevPhrases` | Hong Kong → Traditional phrase variants     |
| `JPSCharacters`        | Japanese Shinjitai → Traditional characters |
| `JPSCharactersRev`     | Traditional → Japanese Shinjitai characters |
| `JPSPhrases`           | Japanese Shinjitai → Traditional phrases    |

The `JPS*` names are the canonical public slot names. The physical bundled files retain the `JPShinjitai*.txt`
filenames.

### Combine custom conversion mappings with Jieba terms

For domain-specific phrases, both layers can be useful:

```rust
use opencc_jieba_rs::{CustomDictMode, CustomDictSpec, DictSlot, OpenCC};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cc = OpenCC::new();

    // Tokenization: preserve the domain term as one Jieba token.
    cc.load_user_dict("dicts/user_dict.txt")?;

    // Conversion: define how that token should be converted.
    cc.load_custom_dicts(&[CustomDictSpec {
        slot: DictSlot::STPhrases,
        pairs: vec![("帕兰蒂尔".to_string(), "柏蘭蒂爾".to_string())],
        mode: CustomDictMode::Append,
    }])?;

    assert_eq!(cc.s2t("帕兰蒂尔", false), "柏蘭蒂爾");
    Ok(())
}
```

Custom slot mappings are applied to the conversion dictionary already owned by the `OpenCC` instance, so they also
compose with a converter created from a custom Zstd conversion pack.

---

## User dictionary

`opencc-jieba-rs` supports loading Jieba user dictionaries without directly using the lower-level `jieba-rs` API.

### Add a single word

Use `OpenCC::add_word()` for ordinary single-word additions:

```rust
use opencc_jieba_rs::OpenCC;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cc = OpenCC::new();
    cc.add_word("唐培里侬", Some(3), Some("nz"))?;
    cc.add_word("自然语言处理", None, Some("n"))?;
    cc.add_word("星际量子茶壶", None, None)?;
    Ok(())
}
```

The method has the following signature:

```rust,ignore
pub fn add_word(
    &mut self,
    word: &str,
    freq: Option<usize>,
    tag: Option<&str>,
) -> Result<(), OpenccError>
```

- `word`: A non-empty word or phrase without whitespace.
- `freq`: `Some(n)` sets an explicit frequency; `None` delegates frequency selection to Jieba.
- `tag`: An optional part-of-speech (POS) tag, such as `"n"` or `"nz"`; `None` omits the tag.
  A supplied tag must not contain whitespace or NUL characters. It replaces the current tag.
  Use `Some("")` to clear it. Omission preserves the current tag or gives a new word an empty tag.

An empty word, whitespace in the word, or whitespace or NUL in the tag returns `OpenccError::UserDictParse`.
Validation occurs before mutation, so invalid arguments leave the tokenizer unchanged.

The method uses `Arc::make_mut()` for safe copy-on-write mutation: when the tokenizer is shared, it is cloned before
modification, and other owners retain their original dictionary. An unshared tokenizer is modified without cloning.
This changes the instance's Jieba segmentation dictionary, not `OpenCC` conversion mappings.

Use `load_user_dict()` for dictionary files, or `load_user_dict_entries()` for multiple in-memory `UserDictEntry` values
with explicit frequencies for in-memory entries. `add_word()` is convenient for a single word and also supports
automatic frequency selection.
The public `pub jieba: Arc<Jieba>` field remains available for advanced direct Jieba access.

### Add a word with Simplified/Traditional variants

`OpenCC::add_word()` registers the supplied word only. `OpenCC::add_word_extended()` also registers a distinct
Simplified/Traditional counterpart when `zho_check()` determines the script. It uses `s2t` for Simplified input and
`t2s` for Traditional input. Undetermined input registers only the supplied word.

Registering both forms helps Jieba recognize custom phrase boundaries across scripts. Regional `OpenCC` dictionary
slots still handle vocabulary conversion for `s2tw`, `s2twp`, `s2hk`, `tw2s`, `tw2sp`, and `hk2s`. For example,
registering `计算机` adds the counterpart `計算機`, while the Taiwan phrase dictionary handles conversion to `電腦`.
The basic conversions use phrase context. For example, `s2t` produces `頭髮乾燥` from `头发干燥`, and registering
either form with `add_word_extended()` adds both spellings to Jieba.
A high frequency makes Jieba more likely to keep the word intact.

```rust
use opencc_jieba_rs::OpenCC;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cc = OpenCC::new();

    // Registers 计算机程序 and 計算機程序.
    cc.add_word_extended("计算机程序", Some(100_000), Some("nz"))?;

    // Registers 應用程式 and 应用程式.
    cc.add_word_extended("應用程式", Some(100_000), Some("nz"))?;

    Ok(())
}
```

Both forms use the same optional frequency and POS tag. When frequency is omitted, Jieba determines it for each form.

### Default user dictionary path

```rust
use opencc_jieba_rs::OpenCC;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Loads dicts/user_dict.txt
    let opencc = OpenCC::new_with_user_dict()?;
    Ok(())
}
```

### Custom user dictionary path

```rust
use opencc_jieba_rs::OpenCC;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let opencc = OpenCC::try_new_with_user_dict_path("dicts/user_dict.txt")?;
    Ok(())
}
```

### Load multiple user dictionaries

```rust
use opencc_jieba_rs::OpenCC;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut opencc = OpenCC::new();

    opencc.load_user_dict("dicts/user_dict.txt")?;
    opencc.load_user_dict("dicts/user_cantonese_dict.txt")?;

    Ok(())
}
```

### In-memory user dictionary entries

Applications that already hold terms in memory can use `UserDictEntry` directly without creating a temporary dictionary
file. Each entry contains a word, required frequency, and optional part-of-speech tag.

```rust
use opencc_jieba_rs::{OpenCC, UserDictEntry};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let entries = [
        UserDictEntry {
            word: "云计算".to_string(),
            freq: 100_000,
            tag: Some("n".to_string()),
        },
        UserDictEntry {
            word: "OpenAI".to_string(),
            freq: 100_000,
            tag: None,
        },
    ];

    let mut opencc = OpenCC::new();
    opencc.load_user_dict_entries(&entries)?;

    Ok(())
}
```

You can also construct the converter with in-memory entries directly:

```rust
use opencc_jieba_rs::{OpenCC, UserDictEntry};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let entries = [UserDictEntry {
        word: "人工智能".to_string(),
        freq: 100_000,
        tag: Some("n".to_string()),
    }];

    let opencc = OpenCC::try_new_with_user_dict_entries(&entries)?;
    Ok(())
}
```

This is useful for dynamic sources such as GUI text input, databases, configuration files, generated terminology, or
network data. In-memory Jieba entries affect tokenization only; they do not modify `OpenCC` conversion mappings.

### User dictionary format

Use one whitespace-separated entry per line:

```text
word [freq] [tag]
```

Example:

```text
云计算 100000 n
人工智能 100000 n
区块链 10 nz
Palantir 100000 nz
帕兰提尔 100000 nz
OpenAI 100000
ChatGPT 100000
```

Jieba suggests missing frequencies in file order, including across repeated `-U` files in command-line order.
Explicit frequencies are nonnegative integers, including zero. A tag without a frequency must contain only letters.
OpenCC calls `suggest_freq()` for each omitted frequency after applying all preceding lines.
Duplicate words keep the last supplied POS. The vendored `Jieba::load_dict()` and `Jieba::with_dict()`
require `word freq [tag]`.
Blank lines are ignored. A malformed entry rejects the whole file.

```text
衹見樹木
鲗鱼涌
繫結 v
写程序 3
小程序 10000 n
```

User dictionaries are loaded into the current tokenizer in order.  
Conflict handling follows `jieba-rs` behavior.

---

## Installation

For the Rust library, see [Library Usage](#library-usage). To build the CLI tools from the repository (with a current
stable Rust toolchain):

```bash
git clone https://github.com/laisuk/opencc-jieba-rs
cd opencc-jieba-rs
cargo build --release --workspace
```

The CLI tool will be located at:

```text
target/release/opencc-jieba
```

## Usage: `opencc-jieba convert`

```text
opencc-jieba convert: Convert Chinese Traditional/Simplified text using OpenCC

Usage: opencc-jieba.exe convert [OPTIONS] --config <config>

Options:
  -i, --input <file>                  Input <file> (use stdin if omitted for non-office documents)
  -o, --output <file>                 Output <file> (use stdout if omitted for non-office documents)
  -c, --config <config>               Conversion configuration (s2t | s2tw | s2twp | s2hk | s2hkp | t2s | t2tw | t2twp | t2hk | t2hkp | tw2s | tw2sp | tw2t | tw2tp | hk2s | hk2sp | hk2t | hk2tp | jp2t | t2jp)
  -p, --punct                         Enable punctuation conversion
  -D, --custom-dict <SLOT:MODE:FILE>  Custom conversion dictionary file, e.g. HKPhrasesRev:append:my_hk_dict.txt (slot names are ASCII case-insensitive)
  -U, --user-dict-file <FILE>         Jieba user dictionary file; may be specified multiple times
  -n, --norm-compat                   Normalize CJK Compatibility Ideographs before processing
  -E, --norm-compat-extended          Normalize extended Unicode compatibility forms before processing
      --detofu                        Apply DeTofu fallback for CJK Extension B-I characters after conversion
  -q, --quiet                        Suppress input encoding detection messages
      --in-enc <encoding>             Input encoding (default: auto for files, UTF-8 for stdin)
      --out-enc <encoding>            Output encoding: UTF-8, UTF-16LE (Unicode), UTF-16BE, GB18030, GBK, GB2312, Big5, Shift-JIS, etc. (UTF-16 output includes BOM) [default: UTF-8]
  -h, --help                          Print help
```

## Usage: `opencc-jieba segment`

```text
opencc-jieba segment: Segment Chinese input text into words

Usage: opencc-jieba.exe segment [OPTIONS]

Options:
  -i, --input <file>           Input file to segment
  -o, --output <file>          Write segmented result to file
  -d, --delim <character>      Delimiter character for segmented text (use " " for space) [default: /]
  -s, --separator <character>  Separator character for segmented mode=tag (use " " for space) [default: /]
  -m, --mode <mode>            Segmentation mode: cut | search | all | tag [default: cut] [possible values: cut, search, all, tag]
      --show-offsets           Output escaped token text and scalar/UTF-8 byte offsets as TSV (cut/search only)
      --no-hmm                 Disable HMM for segmentation and tagging
  -U, --user-dict-file <FILE>  Jieba user dictionary file; may be specified multiple times
  -n, --norm-compat            Normalize CJK Compatibility Ideographs before processing
  -E, --norm-compat-extended   Normalize extended Unicode compatibility forms before processing
      --in-enc <encoding>      Encoding for input: UTF-8|GB2312|GBK|gb18030|BIG5 [default: UTF-8]
      --out-enc <encoding>      Output encoding: UTF-8, UTF-16LE (Unicode), UTF-16BE, GB18030, GBK, GB2312, Big5, Shift-JIS, etc. (UTF-16 output includes BOM) [default: UTF-8]
  -h, --help                   Print help
```

Use `opencc-jieba segment --show-offsets --mode search` (or `--mode cut`)
to output TSV with a header and columns `word`, `start`, `end`,
`byte_start`, and `byte_end`. Token text uses Rust's reversible
`str::escape_debug()` convention (including escaped backslashes, tabs, newlines,
NULs and Unicode escapes). Search mode preserves native emission order and
overlapping tokens. Offsets are zero-based and end-exclusive, measured in
Unicode scalar values and UTF-8 bytes respectively. Empty input emits only
the header. Modes `all` and `tag` and explicit `--delim` or `--separator`
options are incompatible with this flag.

Offsets index the decoded, preprocessed segmentation input. With literal
UTF-8 input encoding, a leading UTF-8 BOM is retained for UTF-8 output and
removed for other output encodings, as in ordinary segmentation. Other
input encodings use the existing decoder's BOM handling. Stdin converts CRLF
and standalone CR to LF and removes all trailing LFs; file input preserves
line endings and trailing newlines. Optional `--norm-compat` and
`--norm-compat-extended` normalization may change characters and their lengths
before offsets are calculated (extended normalization takes precedence).
Output encoding follows the existing CLI rules below.

For both `convert` and `segment`, `--out-enc` accepts `cp1200` and `Unicode`
for UTF-16LE and `cp1201` and `UnicodeFFFE` for UTF-16BE. If a legacy
encoding cannot represent a character, the CLI writes an HTML numeric
character reference and warns on stderr.

```bash
opencc-jieba convert -c s2t -i input.txt -o converted.txt --out-enc UTF-16LE
opencc-jieba segment -i input.txt -o segmented.txt --out-enc UTF-16BE
```

## Usage: `opencc-jieba office`

Supported Office formats: `.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp`, `.epub`

```text
opencc-jieba office: Convert Office or EPUB documents using OpenCC

Usage: opencc-jieba.exe office [OPTIONS] --config <config>

Options:
  -i, --input <file>                  Input <file> (use stdin if omitted for non-office documents)
  -o, --output <file>                 Output <file> (use stdout if omitted for non-office documents)
  -c, --config <config>               Conversion configuration (s2t | s2tw | s2twp | s2hk | s2hkp | t2s | t2tw | t2twp | t2hk | t2hkp | tw2s | tw2sp | tw2t | tw2tp | hk2s | hk2sp | hk2t | hk2tp | jp2t | t2jp)
  -p, --punct                         Enable punctuation conversion
  -D, --custom-dict <SLOT:MODE:FILE>  Custom conversion dictionary file, e.g. HKPhrasesRev:append:my_hk_dict.txt (slot names are ASCII case-insensitive)
  -U, --user-dict-file <FILE>         Jieba user dictionary file; may be specified multiple times
  -f, --format <ext>                  Force office document format <ext>: docx, xlsx, pptx, odt, ods, odp, epub
  -n, --norm-compat                   Normalize CJK Compatibility Ideographs before processing
  -E, --norm-compat-extended          Normalize extended Unicode compatibility forms before processing
      --detofu                        Apply DeTofu fallback for CJK Extension B-I characters after conversion
  -k, --keep-font                     Preserve original font styles
  -F, --convert-filename              Convert the output filename using the selected OpenCC configuration
  -h, --help                          Print help
```

### Example

```bash
# Convert Simplified Chinese to Traditional Chinese
opencc-jieba convert -i input.txt -o output.txt --config s2t

# Convert Traditional Chinese (Taiwan Standard) to Simplified Chinese
opencc-jieba convert -i input.txt -o output.txt --config tw2s

# Normalize CJK Compatibility Ideographs before conversion
opencc-jieba convert -i input.txt -o output.txt --config t2s --norm-compat

# Normalize CJK Compatibility Ideographs and curated Unicode compatibility forms
opencc-jieba convert -i input.txt -o output.txt --config t2s --norm-compat-extended

# Apply rare-character display fallbacks after conversion
opencc-jieba convert -i input.txt -o output.txt --config t2s --detofu

# Convert with a Jieba user dictionary and a custom OpenCC conversion dictionary
opencc-jieba convert -i input.txt -o output.txt --config hk2sp \
  --user-dict-file user_dict.txt \
  --custom-dict HkPhrasesRev:append:my_hk_dict.txt

# Convert Traditional Chinese (Taiwan Standard) to Simplified Chinese with idioms
opencc-jieba office -i input.docx -o output.docx --config tw2sp --punct --format docx --keep-font

# Convert an Office document with a Jieba user dictionary
opencc-jieba office -i input.docx -o output.docx --config s2t \
  --user-dict-file user_dict.txt

# Segment text file contents then output to new file
opencc-jieba segment -i input.txt -o output.txt --delim ","

# Segment using a Jieba user dictionary
opencc-jieba segment -i input.txt -o output.txt \
  --user-dict-file user_dict.txt

# Segment after normalizing CJK Compatibility Ideographs
opencc-jieba segment -i input.txt -o output.txt --norm-compat

# Segment after applying the full extended compatibility normalization
opencc-jieba segment -i input.txt -o output.txt --norm-compat-extended

# Segment with POS tagging (format: word:tag)
opencc-jieba segment -i input.txt -o output.txt --mode tag --delim " " --separator ":"

# Segment from console input with POS tagging
opencc-jieba segment --mode tag --delim " " --separator ":"
```

- Supported conversions:
    - `s2t` – Simplified to Traditional
    - `s2tw` – Simplified to Traditional Taiwan
    - `s2twp` – Simplified to Traditional Taiwan with idioms
    - `s2hk` – Simplified to Hong Kong Traditional
    - `s2hkp` – Simplified to Hong Kong Traditional with phrase preferences
    - `t2s` – Traditional to Simplified
    - `t2tw` – Traditional to Taiwan variants
    - `t2twp` – Traditional to Taiwan variants with phrase preferences
    - `t2hk` – Traditional to Hong Kong variants
    - `t2hkp` – Traditional to Hong Kong variants with phrase preferences
    - `tw2s` – Traditional Taiwan to Simplified
    - `tw2sp` – Traditional Taiwan to Simplified with idioms
    - `tw2t` – Taiwan variants to Traditional
    - `tw2tp` – Taiwan variants to Traditional with phrase normalization
    - `hk2s` – Hong Kong variants to Simplified
    - `hk2sp` – Hong Kong variants to Simplified with phrase normalization
    - `hk2t` – Hong Kong variants to Traditional
    - `hk2tp` – Hong Kong variants to Traditional with phrase normalization
    - `jp2t` – Japanese Shinjitai to Traditional
    - `t2jp` – Traditional to Japanese Shinjitai

### Lexicons

The library and conversion CLI use embedded `OpenCC` conversion dictionaries and a combined Hans/Hant Jieba dictionary.
No external dictionary files are needed for ordinary conversion or segmentation.

---

## 📦 Dependency Notes

- Jieba, the runtime Zstandard decoder, and Fx hashing are maintained as private vendored modules.
  There is no external `jieba-rs` dependency. See the bundled maintenance notes and third-party notices.
- The library allows compatible Rayon updates (`rayon = "1.10"`) and does not directly
  depend on `rayon-core`. Rust 1.75.0 applications may need to pin both crates
  themselves; see the compatibility guide. Keep `Cargo.lock` for reproducible builds.

> Rust compatibility: edition **2021**, developed and tested with **Rust 1.75.0**.
> No `rust-version` requirement is imposed on crate consumers. Older
> compilers may work but are not verified; dependencies can require newer compilers.
> Omitting a minimum version does not guarantee compatibility below 1.75.0.
>
> For older toolchains, see:
> [Rust 1.75.0 compatibility guide](https://github.com/laisuk/opencc-jieba-rs/blob/v0.9.1/MSRV-1.75.0-GUIDE.md)

---

## Release integrity checks

Run from the repository root with the checked-in lockfile:

```sh
cargo test --locked --workspace --all-features
cargo test --locked -p opencc-jieba-rs --no-default-features --lib --tests
cargo test --locked -p opencc-jieba-rs --no-default-features --doc
cargo doc --locked -p opencc-jieba-rs --no-deps --all-features
cargo doc --locked -p opencc-jieba-rs --no-deps --no-default-features
cargo package --locked -p opencc-jieba-rs --allow-dirty
cargo test --locked --all-features --manifest-path target/package/opencc-jieba-rs-0.9.2/Cargo.toml
cargo test --locked --no-default-features --manifest-path target/package/opencc-jieba-rs-0.9.2/Cargo.toml
```

For documentation review, set `RUSTDOCFLAGS="-D warnings"` in your shell. Package verification
checks that the published sources build independently of the repository. The archive includes
test fixtures and embedded runtime assets; plaintext pack-generation dictionaries and the
large benchmark novel remain repository-only. See [C/C++ regression commands](./capi/tests/README.md)
for native ABI checks. `--allow-dirty` permits a release candidate working tree; it does not publish.

CI also builds warning-free documentation from the packaged sources in both feature configurations
and checks that the runtime dictionaries, HMM model, and third-party license notices are present.
Examples and benchmarks remain repository-only. The checkout checks above select library, integration,
and documentation tests explicitly so they do not compile keyword-dependent benchmark examples.
Use a clean, reviewed tree for the final release
and rerun `cargo package` without `--allow-dirty`.

Before publishing v0.9.2, review and resolve the outstanding source and linguistic-data provenance questions in
the [Jieba maintenance notes](src/jieba_rs/VENDOR_NOTES.md#licenses-attribution-and-unresolved-release-questions).
Passing build and package checks does not resolve those attribution questions. Keep the changelog's
release date marked `Unreleased` until the release is finalized.

## Credits

- [OpenCC](https://github.com/BYVoid/OpenCC) – Lexicon source.
- [jieba-rs](https://github.com/messense/jieba-rs) — upstream project for the vendored tokenizer;
  see [JIEBA-LICENSE](./JIEBA-LICENSE).

## License

- This project is licensed under the MIT License. See the [LICENSE](./LICENSE) file for details.
- See [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md) for bundled `OpenCC lexicons` (Apache-2.0),
  Jieba and the Zstandard decoder (MIT), and Fx hashing (MIT OR Apache-2.0).

## Feedback / Contributions

- Issues, suggestions, and constructive feedback are welcome.
- If you find this tool useful, please ⭐ star the repo or fork it.
