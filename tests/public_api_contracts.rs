//! Consumer-facing contracts checked through crate-root exports only.
use opencc_jieba_rs::{DetofuMap, OpenCC, OpenccConfig};

#[test]
fn segmentation_uses_jieba_boundaries_instead_of_opencc_delimiters() {
    let mut cc = OpenCC::new();
    cc.add_word("甲-乙", Some(100_000), Some("nz")).unwrap();

    let input = "甲-乙\r\n";
    let old: Vec<_> = cc
        .split_string_ranges(input, true)
        .into_iter()
        .flat_map(|range| cc.jieba.cut(&input[range], false))
        .map(|token| token.word)
        .collect();
    assert_eq!(old, ["甲", "-", "乙", "\r", "\n"]);
    assert_eq!(cc.jieba_cut(input, false), ["甲-乙", "\r\n"]);
    assert_eq!(cc.jieba_cut_and_join(input, false, "|"), "甲-乙|\r\n");
    assert_eq!(cc.jieba_tag(input, false)[0], ("甲-乙".into(), "nz".into()));

    let input = "C++，abc\ndef";
    let old: Vec<_> = cc
        .split_string_ranges(input, true)
        .into_iter()
        .flat_map(|range| cc.jieba.cut_all(&input[range]))
        .map(|token| token.word)
        .collect();
    assert_eq!(old, ["C+", "+", "，", "abc\n", "def"]);
    assert_eq!(cc.jieba_cut_all(input), ["C++", "，", "abc\ndef"]);
}

#[test]
fn segmentation_and_tokenization_match_serial_jieba_across_threshold_and_threads() {
    use opencc_jieba_rs::TokenizeMode;

    let mut cc = OpenCC::new();
    cc.add_word("甲-乙", Some(100_000), Some("nz")).unwrap();
    cc.add_word("Alpha-beta_42", Some(100_000), Some("eng"))
        .unwrap();
    cc.add_word("IP位址", Some(0), Some("n")).unwrap();
    let sample = "南京市长江大桥與軟體，甲-乙 Alpha-beta_42 C++ abc\ndef\r\n𠀀㐀𠀁豈🙂\t!IP位址";
    let mut inputs = vec![
        String::new(),
        sample.to_owned(),
        "甲".repeat(5500),
        "IP位址".repeat(2100),
        "Alpha-beta_42".repeat(1300),
        "🙂\r\n".repeat(2800),
    ];
    for size in [4999, 5000, 5001, 16383, 16384, 16385] {
        let mut input = sample.repeat(size / sample.len());
        input.push_str(&"x".repeat(size - input.len()));
        assert_eq!(input.len(), size);
        inputs.push(input);
    }

    for threads in [1, 2, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            for input in &inputs {
                let scalar_bytes: Vec<_> = input
                    .char_indices()
                    .map(|(byte, _)| byte)
                    .chain(std::iter::once(input.len()))
                    .collect();
                let full: Vec<_> = cc
                    .jieba
                    .cut_all(input)
                    .into_iter()
                    .map(|t| t.word)
                    .collect();
                assert_eq!(cc.jieba_cut_all(input), full);
                for hmm in [false, true] {
                    for mode in [TokenizeMode::Default, TokenizeMode::Search] {
                        let expected = cc.jieba.tokenize(input, mode, hmm);
                        let actual = cc.tokenize(input, mode, hmm);
                        assert_eq!(
                            actual,
                            expected,
                            "{threads} workers, {} bytes, {mode:?}, HMM={hmm}",
                            input.len()
                        );
                        for (token, serial) in actual.iter().zip(&expected) {
                            let slice = &input[token.byte_start..token.byte_end];
                            assert_eq!(token.word.as_ptr(), slice.as_ptr());
                            assert_eq!(token.word.as_ptr(), serial.word.as_ptr());
                            assert_eq!(scalar_bytes[token.start], token.byte_start);
                            assert_eq!(scalar_bytes[token.end], token.byte_end);
                        }
                    }
                    let cut: Vec<_> = cc
                        .jieba
                        .cut(input, hmm)
                        .into_iter()
                        .map(|t| t.word)
                        .collect();
                    let search: Vec<_> = cc
                        .jieba
                        .cut_for_search(input, hmm)
                        .into_iter()
                        .map(|t| t.word)
                        .collect();
                    let tags: Vec<_> = cc
                        .jieba
                        .tag(input, hmm)
                        .into_iter()
                        .map(|t| (t.word.to_owned(), t.tag.to_owned()))
                        .collect();
                    assert_eq!(cc.jieba_cut(input, hmm), cut);
                    assert_eq!(cc.jieba_cut_for_search(input, hmm), search);
                    assert_eq!(cc.jieba_tag(input, hmm), tags);
                    for delimiter in ["", "|", "🙂"] {
                        assert_eq!(
                            cc.jieba_cut_and_join(input, hmm, delimiter),
                            cut.join(delimiter)
                        );
                    }
                }
            }
        });
    }
}

#[test]
fn tokenize_preserves_jieba_tokens_and_offsets() {
    use opencc_jieba_rs::TokenizeMode;

    let cc = OpenCC::new();
    for mode in [TokenizeMode::Default, TokenizeMode::Search] {
        for hmm in [false, true] {
            assert!(cc.tokenize("", mode, hmm).is_empty());
            for input in ["南京市长江大桥", "软件與軟體，ASCII 123!\t\r\n𠀀😀龍"]
            {
                let tokens = cc.tokenize(input, mode, hmm);
                assert!(!tokens.is_empty());
                assert_eq!(tokens, cc.jieba.tokenize(input, mode, hmm));
                for token in tokens {
                    let slice = &input[token.byte_start..token.byte_end];
                    assert_eq!(token.word, slice);
                    assert_eq!(token.word.as_ptr(), slice.as_ptr());
                    assert_eq!(token.start, input[..token.byte_start].chars().count());
                    assert_eq!(token.end, input[..token.byte_end].chars().count());
                }
            }
        }
    }
}

#[test]
fn tokenize_uses_active_user_dictionary() {
    use opencc_jieba_rs::{TokenizeMode, UserDictEntry};

    let mut cc = OpenCC::new();
    let input = "火星詞測試";
    cc.load_user_dict_entries(&[UserDictEntry {
        word: input.to_owned(),
        freq: 100_000,
        tag: Some("n".to_owned()),
    }])
    .unwrap();

    for mode in [TokenizeMode::Default, TokenizeMode::Search] {
        for hmm in [false, true] {
            let tokens = cc.tokenize(input, mode, hmm);
            assert_eq!(tokens, cc.jieba.tokenize(input, mode, hmm));
            assert!(tokens.iter().any(|token| token.word == input));
        }
    }
}

#[test]
fn tokenizer_types_are_accessible_to_consumers() {
    use opencc_jieba_rs::{HmmModel, Jieba, JiebaError, Tag, Token, TokenizeMode};
    use std::sync::Arc;

    let mut cc = OpenCC::new();
    let tokenizer: &Arc<Jieba> = &cc.jieba;
    let tokens: Vec<Token<'_>> = tokenizer.tokenize("汉字", TokenizeMode::Search, false);
    for token in tokens {
        assert_eq!(&"汉字"[token.byte_start..token.byte_end], token.word);
    }
    let tags: Vec<Tag<'_>> = tokenizer.tag("汉字", false);
    assert!(!tags.is_empty());

    let custom: Result<Jieba, JiebaError> = Jieba::with_dict(&mut "汉字 10 n\n".as_bytes());
    cc.jieba = Arc::new(custom.unwrap());
    assert_eq!(cc.jieba_cut("汉字", false), vec!["汉字"]);
    // The HMM setter's argument must also be nameable outside the crate.
    let _: fn(&mut Jieba, HmmModel) = Jieba::set_hmm_model;
}

#[test]
fn configurations_preserve_names_ffi_values_and_dispatch() {
    use OpenccConfig::*;
    type Convert = fn(&OpenCC, &str, bool) -> String;
    let cases: [(OpenccConfig, u32, &str, Convert); 20] = [
        (S2t, 1, "s2t", OpenCC::s2t),
        (S2tw, 2, "s2tw", OpenCC::s2tw),
        (S2twp, 3, "s2twp", OpenCC::s2twp),
        (S2hk, 4, "s2hk", OpenCC::s2hk),
        (T2s, 5, "t2s", OpenCC::t2s),
        (T2tw, 6, "t2tw", OpenCC::t2tw),
        (T2twp, 7, "t2twp", OpenCC::t2twp),
        (T2hk, 8, "t2hk", OpenCC::t2hk),
        (Tw2s, 9, "tw2s", OpenCC::tw2s),
        (Tw2sp, 10, "tw2sp", OpenCC::tw2sp),
        (Tw2t, 11, "tw2t", OpenCC::tw2t),
        (Tw2tp, 12, "tw2tp", OpenCC::tw2tp),
        (Hk2s, 13, "hk2s", OpenCC::hk2s),
        (Hk2t, 14, "hk2t", OpenCC::hk2t),
        (Jp2t, 15, "jp2t", OpenCC::jp2t),
        (T2jp, 16, "t2jp", OpenCC::t2jp),
        (S2hkp, 17, "s2hkp", OpenCC::s2hkp),
        (Hk2sp, 18, "hk2sp", OpenCC::hk2sp),
        (T2hkp, 19, "t2hkp", OpenCC::t2hkp),
        (Hk2tp, 20, "hk2tp", OpenCC::hk2tp),
    ];
    let cc = OpenCC::new();
    assert_eq!(OpenccConfig::ALL.len(), cases.len());
    for (config, number, name, direct) in cases {
        assert_eq!(
            OpenccConfig::ALL.iter().filter(|&&c| c == config).count(),
            1
        );
        assert_eq!(config.to_ffi(), number);
        assert_eq!(OpenccConfig::from_ffi(number), Some(config));
        assert_eq!(config.as_str(), name);
        assert_eq!(
            OpenccConfig::try_from(name.to_ascii_uppercase().as_str()),
            Ok(config)
        );
        for input in ["", "ASCII 123", "“软件鼠标，軟體滑鼠，舊字體廣國。”"] {
            for punctuation in [false, true] {
                let expected = direct(&cc, input, punctuation);
                assert_eq!(cc.convert_with_config(input, config, punctuation), expected);
                assert_eq!(cc.convert(input, name, punctuation), expected);
            }
        }
    }
    for invalid in ["", " s2t", "s2t ", "s2t.json", "unknown"] {
        assert_eq!(OpenccConfig::parse(invalid), None);
        assert!(!OpenccConfig::is_valid_config(invalid));
        assert_eq!(
            cc.convert("汉字", invalid, false),
            format!("Invalid config: {invalid}")
        );
    }
    for invalid in [0, 21, u32::MAX] {
        assert_eq!(OpenccConfig::from_ffi(invalid), None);
        assert!(!OpenccConfig::is_valid_config_ffi(invalid));
    }
}

#[test]
fn converters_can_be_shared_between_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<OpenCC>();
    assert_send_sync::<DetofuMap>();
}

#[cfg(feature = "dictionary-build")]
#[test]
fn dictionary_builders_report_missing_sources() {
    // Use a child process so changing the working directory cannot race with
    // other tests that read the repository's dictionaries.
    const CHILD: &str = "OPENCC_TEST_MISSING_SOURCES";
    if std::env::var_os(CHILD).is_some() {
        use opencc_jieba_rs::dictionary_build::*;
        use opencc_jieba_rs::CustomDictFileSpec;
        let specs: [CustomDictFileSpec<&str>; 0] = [];
        for result in [
            write_json_pretty("pack.json"),
            write_zstd("pack.zst"),
            write_json_pretty_with_custom_dict_files("pack.json", &specs),
            write_zstd_with_custom_dict_files("pack.zst", &specs),
        ] {
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        }
        return;
    }
    let directory =
        std::env::temp_dir().join(format!("opencc-missing-sources-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "dictionary_builders_report_missing_sources"])
        .env(CHILD, "1")
        .current_dir(&directory)
        .status();
    std::fs::remove_dir(&directory).unwrap();
    assert!(status.unwrap().success());
}
