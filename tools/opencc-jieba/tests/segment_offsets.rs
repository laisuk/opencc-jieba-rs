use opencc_jieba_rs::{OpenCC, TokenizeMode};
use std::fmt::Write as _;
use std::io::Write;
use std::process::{Command, Stdio};

const HEADER: &str = "word\tstart\tend\tbyte_start\tbyte_end\n";

fn segment() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_opencc-jieba"));
    command.args(["segment", "--show-offsets"]);
    command
}

fn stdin_segment(input: &str, args: &[&str]) -> String {
    let mut child = segment()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{:?}", result);
    String::from_utf8(result.stdout).unwrap()
}

fn native(cc: &OpenCC, input: &str, mode: TokenizeMode, hmm: bool) -> String {
    let mut output = HEADER.to_owned();
    for token in cc.tokenize(input, mode, hmm) {
        assert_eq!(&input[token.byte_start..token.byte_end], token.word);
        assert_eq!(input[..token.byte_start].chars().count(), token.start);
        assert_eq!(input[..token.byte_end].chars().count(), token.end);
        writeln!(
            output,
            "{}\t{}\t{}\t{}\t{}",
            token.word.escape_debug(),
            token.start,
            token.end,
            token.byte_start,
            token.byte_end
        )
        .unwrap();
    }
    output
}

#[test]
fn offsets_match_native_after_stdin_preprocessing() {
    let cc = OpenCC::new();
    let input = "南京市长江大桥𠀀 A+B C# foo_bar\r\n\t\0\\\r末尾\r\n\n";
    let processed = "南京市长江大桥𠀀 A+B C# foo_bar\n\t\0\\\n末尾";
    for (mode, cli_mode) in [
        (TokenizeMode::Default, "cut"),
        (TokenizeMode::Search, "search"),
    ] {
        for hmm in [true, false] {
            let mut args = vec!["--mode", cli_mode];
            if !hmm {
                args.push("--no-hmm");
            }
            assert_eq!(
                stdin_segment(input, &args),
                native(&cc, processed, mode, hmm)
            );
        }
    }
    assert_eq!(stdin_segment("", &[]), HEADER);
    assert_eq!(stdin_segment("\r\n\n", &["--mode", "search"]), HEADER);
}

#[test]
fn offsets_match_normalized_input() {
    let cc = OpenCC::new();
    let input = "神㍿ＡＢ𠀀";
    for (flag, normalized) in [
        ("--norm-compat", cc.normalize_compat(input)),
        (
            "--norm-compat-extended",
            cc.normalize_compat_extended(input),
        ),
    ] {
        assert_ne!(input, normalized);
        assert_eq!(
            stdin_segment(input, &[flag]),
            native(&cc, &normalized, TokenizeMode::Default, true)
        );
    }
}

#[test]
fn invalid_combinations_fail_before_input_validation() {
    for args in [
        vec!["--mode", "all"],
        vec!["--mode", "tag"],
        vec!["--delim", "/"],
        vec!["-d", "/"],
        vec!["--separator", "/"],
        vec!["-s", "/"],
    ] {
        let result = segment()
            .args(args)
            .args(["--input", "nonexistent-offset-test-input.txt"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains("--show-offsets"));
    }
}

#[test]
fn offsets_match_file_input_with_custom_dictionary_and_encoding() {
    use std::collections::hash_map::RandomState;
    use std::fs;
    use std::hash::BuildHasher;
    let dir = std::env::temp_dir().join(format!(
        "opencc-offsets-{:016x}",
        RandomState::new().hash_one(std::process::id())
    ));
    fs::create_dir(&dir).unwrap();
    let input_path = dir.join("input.txt");
    let dict_path = dir.join("dict.txt");
    let output_path = dir.join("output.tsv");
    let input = "南京市长江大桥𠀀\r\n\t\0\r\n";
    fs::write(&input_path, format!("\u{feff}{input}")).unwrap();
    fs::write(&dict_path, "南京市长江大桥 100000000 n\n").unwrap();
    let mut cc = OpenCC::new();
    cc.load_user_dict(&dict_path).unwrap();
    let result = segment()
        .args(["--mode", "search", "--no-hmm", "-i"])
        .arg(&input_path)
        .arg("-U")
        .arg(&dict_path)
        .arg("-o")
        .arg(&output_path)
        .args(["--out-enc", "UTF-16LE"])
        .output()
        .unwrap();
    let bytes = fs::read(&output_path);
    fs::remove_dir_all(&dir).unwrap();
    assert!(result.status.success(), "{:?}", result);
    assert!(result.stdout.is_empty());
    let bytes = bytes.unwrap();
    assert_eq!(&bytes[..2], &[0xff, 0xfe]);
    let units: Vec<u16> = bytes[2..]
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    assert_eq!(
        String::from_utf16(&units).unwrap(),
        native(&cc, input, TokenizeMode::Search, false)
    );
}
