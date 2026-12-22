These regression programs compile against the canonical headers and a freshly
built C API library. The C++ helper requires C++17. Assertions must be enabled.

On Linux, from the repository root:

```sh
cargo build -p opencc_jieba_capi --locked
cc -std=c11 -Wall -Wextra -Werror -I capi/include capi/tests/add_word.c -L target/debug -lopencc_jieba_capi -o target/debug/add_word_c
c++ -std=c++17 -Wall -Wextra -Werror -I capi/include capi/tests/add_word.cpp -L target/debug -lopencc_jieba_capi -o target/debug/add_word_cpp
LD_LIBRARY_PATH=target/debug target/debug/add_word_c
LD_LIBRARY_PATH=target/debug target/debug/add_word_cpp
```

The C API release version combines Cargo's three-component package version with
`package.metadata.capi.revision` as a fourth component (including revision zero).
Cargo.lock retains the three-component package version. Windows resources and
`opencc_jieba_version_string()` report the combined version. The C regression
checks the four-component numeric format and ABI number `1`, so package version
and revision updates do not require changing the test. Rust unit tests check the
exact version against the build metadata. The release workflow accepts
four-component `v*` tags and packages both canonical headers.

Curated-only normalization regressions exercise the additive C export and the
C++ RAII method, including preserved CJK Compatibility Ideographs and empty input:

```sh
cc -std=c11 -Wall -Wextra -Werror -I capi/include capi/tests/normalize_unicode_compat.c -L target/debug -lopencc_jieba_capi -o target/debug/normalize_unicode_compat_c
c++ -std=c++17 -Wall -Wextra -Werror -I capi/include capi/tests/normalize_unicode_compat.cpp -L target/debug -lopencc_jieba_capi -o target/debug/normalize_unicode_compat_cpp
LD_LIBRARY_PATH=target/debug target/debug/normalize_unicode_compat_c
LD_LIBRARY_PATH=target/debug target/debug/normalize_unicode_compat_cpp
```

Use the same commands with `utf8_buffer` in place of `add_word` to check
length-aware conversion from C11 and C++17.

Use `tokenize` in place of `add_word` to check the offset-only token buffer and
C++ helper. Run both executables with `RAYON_NUM_THREADS=1` and `RAYON_NUM_THREADS=4`
to exercise serial and parallel tokenization around the 16 KiB dispatch threshold.

To compare legacy and length-aware calls against the Release library on Linux:

```sh
cargo build -p opencc_jieba_capi --release --locked
c++ -O3 -std=c++17 -I capi/include capi/benchmarks/convert_utf8.cpp -L target/release -lopencc_jieba_capi -o target/release/convert_utf8_bench
LD_LIBRARY_PATH=target/release target/release/convert_utf8_bench
```

The benchmark verifies equal output before timing. It includes conversion and
buffer release and reports the median of seven samples per API and input size.
