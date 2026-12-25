use clap::builder::{StringValueParser, TypedValueParser, ValueParser};
use clap::{Arg, ArgMatches, Command};
use encoding_rs::Encoding;
use encoding_rs_io::DecodeReaderBytesBuilder;
use opencc_jieba_rs::{OpenCC, OpenccConfig, TokenizeMode};
use opencc_tool_common::{parse_custom_dict_spec, read_convert_input};
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, IsTerminal, Read, Write};
use std::path::Path;
use std::sync::OnceLock;

mod office_converter;
mod text_converter;

use office_converter::OfficeConverter;
use text_converter::{create_text_converter, NormalizationMode, TextConverterOptions};

const BLUE: &str = "\x1B[1;34m";
const RESET: &str = "\x1B[0m";

const PROMPT_CONVERT: &str = concat!(
    "\x1B[1;34m",
    "Input text to convert, <ctrl-z> or <ctrl-d> to submit:",
    "\x1B[0m"
);

const PROMPT_SEGMENT: &str = concat!(
    "\x1B[1;34m",
    "Input text to segment, <ctrl-z> or <ctrl-d> to submit:",
    "\x1B[0m"
);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let matches = Command::new("opencc-jieba")
        .about(format!(
            "{}OpenCC Jieba Rust: Command Line Open Chinese Converter{}",
            BLUE, RESET
        ))
        .version(env!("OPENCC_CLI_VERSION"))
        .disable_version_flag(true)
        .arg(
            Arg::new("version")
                .short('v')
                .long("version")
                .action(clap::ArgAction::Version)
                .help("Print version information")
        )
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("convert")
                .about(format!(
                    "{}opencc-jieba convert: Convert Chinese Traditional/Simplified text using OpenCC{}",
                    BLUE, RESET
                ))
                .args(common_args())
                .args(normalization_args())
                .arg(
                    Arg::new("detofu")
                        .long("detofu")
                        .action(clap::ArgAction::SetTrue)
                        .help("Apply DeTofu fallback for CJK Extension B-I characters after conversion"),
                )
                .arg(
                    Arg::new("quiet")
                        .short('q')
                        .long("quiet")
                        .action(clap::ArgAction::SetTrue)
                        .help("Suppress input encoding detection messages"),
                )
                .args(enc_args(true))
        )
        .subcommand(
            Command::new("office")
                .about(format!(
                    "{}opencc-jieba office: Convert Office or EPUB documents using OpenCC{}",
                    BLUE, RESET
                ))
                .args(common_args())
                .args(normalization_args())
                .arg(
                    Arg::new("detofu")
                        .long("detofu")
                        .action(clap::ArgAction::SetTrue)
                        .help("Apply DeTofu fallback for CJK Extension B-I characters after conversion"),
                )
                .arg(
                    Arg::new("format")
                        .short('f')
                        .long("format")
                        .value_name("ext")
                        .help(
                            "Force office document format <ext>: docx, xlsx, pptx, odt, ods, odp, epub",
                        ),
                )
                .arg(
                    Arg::new("keep_font")
                        .short('k')
                        .long("keep-font")
                        .action(clap::ArgAction::SetTrue)
                        .help("Preserve original font styles"),
                )
                .arg(
                    Arg::new("convert_filename")
                        .short('F')
                        .long("convert-filename")
                        .action(clap::ArgAction::SetTrue)
                        .help(
                            "Convert the output filename using the selected OpenCC configuration",
                        ),
                ),
        )
        .subcommand(
            Command::new("segment")
                .about(format!(
                    "{}opencc-jieba segment: Segment Chinese input text into words{}",
                    BLUE, RESET
                ))
                .arg(
                    Arg::new("input")
                        .short('i')
                        .long("input")
                        .value_name("file")
                        .help("Input file to segment")
                        .required(false),
                )
                .arg(
                    Arg::new("output")
                        .short('o')
                        .long("output")
                        .value_name("file")
                        .help("Write segmented result to file")
                        .required(false),
                )
                .arg(
                    Arg::new("delimiter")
                        .short('d')
                        .long("delim")
                        .value_name("character")
                        .help("Delimiter character for segmented text (use \" \" for space)")
                        .required(false)
                        .default_value("/"),
                )
                .arg(
                    Arg::new("separator")
                        .short('s')
                        .long("separator")
                        .value_name("character")
                        .help("Separator character for segmented mode=tag (use \" \" for space)")
                        .required(false)
                        .default_value("/"),
                )
                .arg(
                    Arg::new("mode")
                        .short('m')
                        .long("mode")
                        .value_name("mode")
                        .value_parser(["cut", "search", "all", "tag"])
                        .default_value("cut")
                        .help("Segmentation mode: cut | search | all | tag"),
                )
                .arg(
                    Arg::new("no_hmm")
                        .long("no-hmm")
                        .action(clap::ArgAction::SetTrue)
                        .help("Disable HMM for segmentation and tagging"),
                )
                .arg(
                    Arg::new("show-offsets")
                        .long("show-offsets")
                        .action(clap::ArgAction::SetTrue)
                        .conflicts_with_all(["delimiter", "separator"])
                        .help("Output escaped token text and scalar/UTF-8 byte offsets as TSV (cut/search only)"),
                )
                .arg(user_dict_arg())
                .args(normalization_args())
                .args(enc_args(false)),
        )
        .get_matches();

    match matches.subcommand() {
        Some(("convert", sub_matches)) => handle_convert(sub_matches)?,
        Some(("office", sub_matches)) => handle_office(sub_matches)?,
        Some(("segment", sub_matches)) => {
            if let Err(err) = handle_segment(sub_matches) {
                eprintln!("Error: {err}");
                std::process::exit(1);
            }
        }
        _ => unreachable!("Clap ensures only valid subcommands are passed"),
    }

    Ok(())
}

fn get_supported_configs() -> &'static str {
    static SUPPORTED: OnceLock<String> = OnceLock::new();
    SUPPORTED.get_or_init(|| {
        let mut s = String::with_capacity(128);
        for (i, cfg) in OpenccConfig::ALL.iter().enumerate() {
            if i > 0 {
                s.push_str(" | ");
            }
            s.push_str(cfg.as_str());
        }
        s
    })
}

fn config_value_parser() -> ValueParser {
    ValueParser::new(StringValueParser::new().try_map(|s| {
        OpenccConfig::try_from(s.as_str())
            .map(OpenccConfig::as_str)
            .map(str::to_owned)
            .map_err(|_| format!("\nSupported configs: {}", get_supported_configs()))
    }))
}

fn user_dict_arg() -> Arg {
    Arg::new("user-dict-file")
        .short('U')
        .long("user-dict-file")
        .value_name("FILE")
        .action(clap::ArgAction::Append)
        .help("Jieba dictionary: word [freq] [tag]. Omitted frequencies are suggested automatically. Repeat -U in loading order.")
}

fn common_args() -> Vec<Arg> {
    vec![
        Arg::new("input")
            .short('i')
            .long("input")
            .value_name("file")
            .help("Input <file> (use stdin if omitted for non-office documents)"),
        Arg::new("output")
            .short('o')
            .long("output")
            .value_name("file")
            .help("Output <file> (use stdout if omitted for non-office documents)"),
        Arg::new("config")
            .short('c')
            .long("config")
            .required(true)
            .value_name("config")
            .value_parser(config_value_parser())
            .help(format!(
                "Conversion configuration ({})",
                get_supported_configs()
            )),
        Arg::new("punct")
            .short('p')
            .long("punct")
            .action(clap::ArgAction::SetTrue)
            .help("Enable punctuation conversion"),
        Arg::new("custom-dict")
            .short('D')
            .long("custom-dict")
            .value_name("SLOT:MODE:FILE")
            .action(clap::ArgAction::Append)
            .help(
                "Custom conversion dictionary file, e.g. \
                             HKPhrasesRev:append:my_hk_dict.txt \
                             (slot names are ASCII case-insensitive)",
            ),
        user_dict_arg(),
    ]
}

fn normalization_args() -> Vec<Arg> {
    vec![
        Arg::new("norm-compat")
            .short('n')
            .long("norm-compat")
            .action(clap::ArgAction::SetTrue)
            .help("Normalize CJK Compatibility Ideographs before processing"),
        Arg::new("norm-compat-extended")
            .short('E')
            .long("norm-compat-extended")
            .action(clap::ArgAction::SetTrue)
            .help("Normalize extended Unicode compatibility forms before processing"),
    ]
}

fn enc_args(convert: bool) -> Vec<Arg> {
    let input = Arg::new("in_enc")
        .long("in-enc")
        .value_name("encoding")
        .global(true);

    let input = if convert {
        input.help(
            "Input encoding: auto, UTF-8, UTF-16LE, UTF-16BE, \
             UTF-32LE, UTF-32BE, GB18030, GBK, GB2312, Big5, \
             Shift-JIS, etc. (default: auto for files, UTF-8 for stdin)",
        )
    } else {
        input.default_value("UTF-8").help(
            "Input encoding: UTF-8, GB18030, GBK, GB2312, \
                 Big5, Shift-JIS, etc.",
        )
    };

    vec![
        input,
        Arg::new("out_enc")
            .long("out-enc")
            .value_name("encoding")
            .default_value("UTF-8")
            .global(true)
            .help(
                "Output encoding: UTF-8, UTF-16LE (Unicode), UTF-16BE, \
                 GB18030, GBK, GB2312, Big5, Shift-JIS, etc. \
                 (UTF-16 output includes BOM)",
            ),
    ]
}

fn handle_convert(matches: &ArgMatches) -> Result<(), Box<dyn std::error::Error>> {
    let input_file = matches.get_one::<String>("input");
    let output_file = matches.get_one::<String>("output");
    let config = matches.get_one::<String>("config").unwrap();
    let in_enc = matches.get_one::<String>("in_enc").map(String::as_str);
    let out_enc = matches.get_one::<String>("out_enc").unwrap();
    let punctuation = matches.get_flag("punct");

    validate_output_encoding(out_enc)?;
    if let Some(input) = input_file {
        validate_input_file(input)?;
    }
    if let Some(path) = output_file {
        validate_output_path(path)?;
        if let Some(input) = input_file {
            validate_distinct_input_output(input, path)?;
        }
    }

    let opencc = build_opencc(matches)?;

    let text_converter = create_text_converter(
        &opencc,
        TextConverterOptions {
            config,
            punctuation,
            normalization: normalization_mode(matches),
            detofu: matches.get_flag("detofu"),
        },
    );

    let input_str = read_convert_input(
        input_file.map(String::as_str),
        in_enc,
        matches.get_flag("quiet"),
        PROMPT_CONVERT,
    )?;
    let output_str = text_converter.convert(&input_str);

    let (is_console_output, mut output) = open_output(output_file)?;

    let final_output = if is_console_output && !output_str.ends_with('\n') {
        format!("{output_str}\n")
    } else {
        output_str
    };

    encode_and_write_output(&final_output, out_enc, &mut *output)?;
    output.flush()?;

    Ok(())
}

/// Applies the optional compatibility pre-pass selected by a text command.
///
/// Extended normalization takes precedence when both flags are supplied,
/// matching the `opencc-rs` CLI behavior.
fn normalize_cli_input<'a>(
    opencc: &OpenCC,
    input: &'a str,
    normalize_compat: bool,
    normalize_compat_extended: bool,
) -> Cow<'a, str> {
    if normalize_compat_extended {
        Cow::Owned(opencc.normalize_compat_extended(input))
    } else if normalize_compat {
        Cow::Owned(opencc.normalize_compat(input))
    } else {
        Cow::Borrowed(input)
    }
}

fn normalization_mode(matches: &ArgMatches) -> NormalizationMode {
    if matches.get_flag("norm-compat-extended") {
        NormalizationMode::CompatExtended
    } else if matches.get_flag("norm-compat") {
        NormalizationMode::Compat
    } else {
        NormalizationMode::None
    }
}

/// Loads repeatable Jieba user dictionaries in command-line order.
///
/// This affects tokenization only and does not modify OpenCC conversion mappings.
fn load_user_dict_files(
    opencc: &mut OpenCC,
    matches: &ArgMatches,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(paths) = matches.get_many::<String>("user-dict-file") {
        for path in paths {
            opencc
                .load_user_dict(path)
                .map_err(|err| format!("failed to load -U dictionary '{path}': {err}"))?;
        }
    }

    Ok(())
}

/// Builds the converter used by the `convert` and `office` subcommands.
///
/// Jieba user dictionaries supplied with `-U/--user-dict-file` are loaded
/// first, in command-line order. Custom OpenCC conversion dictionaries
/// supplied with `-D/--custom-dict` are then parsed and applied post-load,
/// also in command-line order.
///
/// The two customization layers are independent: `-U` affects Jieba
/// tokenization, while `-D` affects OpenCC conversion mappings.
fn build_opencc(matches: &ArgMatches) -> Result<OpenCC, Box<dyn std::error::Error>> {
    let mut opencc = OpenCC::new();

    load_user_dict_files(&mut opencc, matches)?;

    if let Some(values) = matches.get_many::<String>("custom-dict") {
        let specs = values
            .map(|value| parse_custom_dict_spec(value))
            .collect::<Result<Vec<_>, _>>()?;

        opencc.load_custom_dict_files(&specs)?;
    }

    Ok(opencc)
}

fn handle_office(matches: &ArgMatches) -> Result<(), Box<dyn std::error::Error>> {
    let office_extensions: HashSet<&'static str> =
        ["docx", "xlsx", "pptx", "odt", "ods", "odp", "epub"].into();

    let input_file = matches
        .get_one::<String>("input")
        .ok_or("❌  Input file is required for office mode")?;
    validate_input_file(input_file)?;

    let output_file = matches.get_one::<String>("output");
    let config = matches.get_one::<String>("config").unwrap();
    let punctuation = matches.get_flag("punct");
    let keep_font = matches.get_flag("keep_font");
    let convert_filename = matches.get_flag("convert_filename");
    let format = matches.get_one::<String>("format").map(String::as_str);

    if let Some(path) = output_file {
        validate_output_path(path)?;
    }

    let office_format = if let Some(f) = format {
        f.to_lowercase()
    } else {
        let ext = Path::new(input_file)
            .extension()
            .and_then(|e| e.to_str())
            .ok_or("❌  Cannot infer file extension. Please provide --format.")?
            .to_lowercase();

        if office_extensions.contains(ext.as_str()) {
            ext
        } else {
            return Err(format!(
                "❌  Unsupported Office extension: .{ext}. Please provide --format."
            )
            .into());
        }
    };

    if !office_extensions.contains(office_format.as_str()) {
        return Err(format!("❌  Unsupported Office format: {office_format}").into());
    }

    let helper = build_opencc(matches)?;

    let text_converter = create_text_converter(
        &helper,
        TextConverterOptions {
            config,
            punctuation,
            normalization: normalization_mode(matches),
            detofu: matches.get_flag("detofu"),
        },
    );

    let final_output = match output_file {
        Some(path) => {
            let output_path = Path::new(path);

            if output_path.extension().is_none() {
                format!("{path}.{office_format}")
            } else {
                path.clone()
            }
        }
        None => {
            let input_path = Path::new(input_file);
            let file_stem = input_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("converted");

            let parent = input_path.parent().unwrap_or_else(|| ".".as_ref());

            let final_stem = if convert_filename {
                let file_stem_converted = text_converter.convert(file_stem);

                format!("{file_stem_converted}_converted")
            } else {
                format!("{file_stem}_converted")
            };

            parent
                .join(format!("{final_stem}.{office_format}"))
                .to_string_lossy()
                .to_string()
        }
    };

    validate_output_path(&final_output)?;
    validate_distinct_input_output(input_file, &final_output)?;

    match OfficeConverter::convert(
        input_file,
        &final_output,
        &office_format,
        keep_font,
        &text_converter,
    ) {
        Ok(result) if result.success => {
            eprintln!("{}\n📁  Output saved to: {}", result.message, final_output);
        }
        Ok(result) => {
            eprintln!("❌  Office document conversion failed: {}", result.message);
        }
        Err(e) => {
            eprintln!("❌  Error: {}", e);
        }
    }

    Ok(())
}

fn handle_segment(matches: &ArgMatches) -> Result<(), Box<dyn std::error::Error>> {
    let input_file = matches.get_one::<String>("input");
    let output_file = matches.get_one::<String>("output");
    let delimiter = matches.get_one::<String>("delimiter").unwrap();
    let separator = matches.get_one::<String>("separator").unwrap();
    let mode = matches.get_one::<String>("mode").unwrap();
    let in_enc = matches.get_one::<String>("in_enc").unwrap();
    let out_enc = matches.get_one::<String>("out_enc").unwrap();
    let hmm = !matches.get_flag("no_hmm");
    let show_offsets = matches.get_flag("show-offsets");
    if show_offsets && !matches!(mode.as_str(), "cut" | "search") {
        return Err("--show-offsets requires --mode cut or search".into());
    }

    validate_input_encoding(in_enc)?;
    validate_output_encoding(out_enc)?;
    if let Some(input) = input_file {
        validate_input_file(input)?;
    }
    if let Some(path) = output_file {
        validate_output_path(path)?;
        if let Some(input) = input_file {
            validate_distinct_input_output(input, path)?;
        }
    }

    let mut opencc = OpenCC::new();
    load_user_dict_files(&mut opencc, matches)?;

    let is_console = input_file.is_none();
    let mut input: Box<dyn Read> = match input_file {
        Some(file_name) => Box::new(open_input_file(file_name)?),
        None => {
            if io::stdin().is_terminal() {
                eprintln!("{PROMPT_SEGMENT}");
            }
            Box::new(BufReader::new(io::stdin().lock()))
        }
    };

    let mut buffer = read_input(&mut *input, is_console)?;
    if should_remove_bom(in_enc, out_enc) {
        remove_utf8_bom(&mut buffer);
    }

    let mut input_str = decode_input(&buffer, in_enc)?;

    if is_console {
        input_str = normalize_line_endings(&input_str);
        // Remove trailing submit newline from interactive console input
        input_str = input_str.trim_end_matches('\n').to_string();
    }

    let segment_input = normalize_cli_input(
        &opencc,
        &input_str,
        matches.get_flag("norm-compat"),
        matches.get_flag("norm-compat-extended"),
    );

    let output_str = if show_offsets {
        let tokenize_mode = if mode == "search" {
            TokenizeMode::Search
        } else {
            TokenizeMode::Default
        };
        let mut out = String::from("word\tstart\tend\tbyte_start\tbyte_end\n");
        for token in opencc.tokenize(segment_input.as_ref(), tokenize_mode, hmm) {
            writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}",
                token.word.escape_debug(),
                token.start,
                token.end,
                token.byte_start,
                token.byte_end
            )?;
        }
        out
    } else {
        match mode.as_str() {
            "search" => opencc
                .jieba_cut_for_search(segment_input.as_ref(), hmm)
                .join(delimiter),
            "all" => opencc.jieba_cut_all(segment_input.as_ref()).join(delimiter),
            "tag" => {
                let pairs = opencc.jieba_tag(segment_input.as_ref(), hmm);
                let mut out = String::new();

                for (i, (w, t)) in pairs.into_iter().enumerate() {
                    if i > 0 {
                        out.push_str(delimiter);
                    }
                    out.push_str(&w);
                    out.push_str(separator);
                    out.push_str(&t);
                }

                out
            }
            _ => opencc.jieba_cut_and_join(segment_input.as_ref(), hmm, delimiter),
        }
    };

    let (is_console_output, mut output) = open_output(output_file)?;

    let final_output = if is_console_output && !output_str.ends_with('\n') {
        format!("{output_str}\n")
    } else {
        output_str
    };

    encode_and_write_output(&final_output, out_enc, &mut *output)?;
    output.flush()?;

    Ok(())
}

fn read_input(input: &mut dyn Read, is_console: bool) -> io::Result<Vec<u8>> {
    if is_console {
        let mut reader = BufReader::new(input);
        let mut text = String::new();
        let mut line = String::new();

        loop {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            text.push_str(&line);
        }

        Ok(text.into_bytes())
    } else {
        let mut buffer = Vec::new();
        input.read_to_end(&mut buffer)?;
        Ok(buffer)
    }
}

fn decode_input(buffer: &[u8], enc: &str) -> io::Result<String> {
    validate_input_encoding(enc)?;
    if enc.eq_ignore_ascii_case("UTF-8") {
        return Ok(String::from_utf8_lossy(buffer).into_owned());
    }

    let encoding = Encoding::for_label(enc.as_bytes()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsupported encoding: {enc}"),
        )
    })?;

    let mut reader = DecodeReaderBytesBuilder::new()
        .encoding(Some(encoding))
        .build(buffer);

    let mut decoded = String::new();
    reader.read_to_string(&mut decoded)?;
    Ok(decoded)
}

fn open_output(output_file: Option<&String>) -> io::Result<(bool, Box<dyn Write>)> {
    let is_console_output = output_file.is_none();

    let output: Box<dyn Write> = match output_file {
        Some(file_name) => {
            validate_output_path(file_name)?;
            Box::new(BufWriter::new(File::create(file_name)?))
        }
        None => Box::new(BufWriter::new(io::stdout().lock())),
    };

    Ok((is_console_output, output))
}

fn encode_and_write_output(output_str: &str, enc: &str, output: &mut dyn Write) -> io::Result<()> {
    // Native UTF-16 encoding with BOM.
    if let Some(big_endian) = resolve_utf16_endian(enc) {
        let encoded = encode_utf16_bytes(output_str, big_endian, true);
        return output.write_all(&encoded);
    }

    let encoding = Encoding::for_label(enc.as_bytes()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsupported output encoding: {enc}"),
        )
    })?;

    // Zero-transcoding UTF-8 fast path, including recognized aliases.
    if encoding == encoding_rs::UTF_8 {
        return output.write_all(output_str.as_bytes());
    }

    let (encoded, _, had_errors) = encoding.encode(output_str);

    if had_errors {
        eprintln!(
            "Warning: Some characters could not be represented in {enc}; \
             HTML numeric character references were emitted."
        );
    }

    output.write_all(&encoded)
}

fn encode_utf16_bytes(text: &str, big_endian: bool, with_bom: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len().saturating_add(2));

    if with_bom {
        bytes.extend_from_slice(if big_endian {
            &[0xFE, 0xFF]
        } else {
            &[0xFF, 0xFE]
        });
    }

    for unit in text.encode_utf16() {
        let encoded = if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        };

        bytes.extend_from_slice(&encoded);
    }

    bytes
}

/// Returns the byte order for a recognized UTF-16 encoding label.
/// Some(false) = little-endian, Some(true) = big-endian.
fn resolve_utf16_endian(enc: &str) -> Option<bool> {
    let label = enc.trim().to_ascii_lowercase().replace(['-', '_'], "");

    match label.as_str() {
        "utf16" | "utf16le" | "unicode" | "cp1200" | "1200" => Some(false),
        "utf16be" | "unicodefffe" | "cp1201" | "1201" => Some(true),
        _ if Encoding::for_label(enc.as_bytes()) == Some(encoding_rs::UTF_16LE) => Some(false),
        _ if Encoding::for_label(enc.as_bytes()) == Some(encoding_rs::UTF_16BE) => Some(true),
        _ => None,
    }
}

fn validate_output_encoding(enc: &str) -> io::Result<()> {
    if resolve_utf16_endian(enc).is_some() {
        Ok(())
    } else {
        validate_input_encoding(enc)
    }
}

fn should_remove_bom(in_enc: &str, out_enc: &str) -> bool {
    in_enc.eq_ignore_ascii_case("UTF-8")
        && Encoding::for_label(out_enc.as_bytes()) != Some(encoding_rs::UTF_8)
}

fn remove_utf8_bom(input: &mut Vec<u8>) {
    if input.starts_with(&[0xEF, 0xBB, 0xBF]) {
        input.drain(..3);
    }
}

fn normalize_line_endings(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string(); // fast path
    }

    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\r' {
            if matches!(chars.peek(), Some('\n')) {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }

    out
}

fn open_input_file<P: AsRef<Path>>(path: P) -> io::Result<BufReader<File>> {
    let path = path.as_ref();
    validate_input_file(path)?;
    Ok(BufReader::new(File::open(path)?))
}

fn validate_input_file<P: AsRef<Path>>(path: P) -> io::Result<()> {
    let path = path.as_ref();

    let metadata = std::fs::metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Input file not found: {}", path.display()),
            )
        } else {
            io::Error::new(
                error.kind(),
                format!("Cannot access input file {}: {error}", path.display()),
            )
        }
    })?;

    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Input path is not a file: {}", path.display()),
        ));
    }

    Ok(())
}

fn validate_input_encoding(enc: &str) -> io::Result<()> {
    if Encoding::for_label(enc.as_bytes()).is_some() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsupported encoding: {enc}"),
        ))
    }
}

fn validate_output_path<P: AsRef<Path>>(path: P) -> io::Result<()> {
    let path = path.as_ref();

    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Output path cannot be empty",
        ));
    }

    if path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Output path is a directory: {}", path.display()),
        ));
    }

    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        let metadata = std::fs::metadata(parent).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "Cannot access output directory {}: {error}",
                    parent.display()
                ),
            )
        })?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Output parent is not a directory: {}", parent.display()),
            ));
        }
    }

    Ok(())
}

fn validate_distinct_input_output<I: AsRef<Path>, O: AsRef<Path>>(
    input: I,
    output: O,
) -> io::Result<()> {
    let input_path = input.as_ref();
    let output_path = output.as_ref();

    if input_path == output_path {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Input and output refer to the same file: {}",
                output_path.display()
            ),
        ));
    }

    if output_path.exists() {
        if let (Ok(input), Ok(output)) = (
            std::fs::canonicalize(input_path),
            std::fs::canonicalize(output_path),
        ) {
            if output == input {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Input and output refer to the same file: {}",
                        output_path.display()
                    ),
                ));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_rejects_invalid_encoding_and_output_paths() {
        assert_eq!(
            validate_input_encoding("definitely-not-an-encoding")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            validate_output_path("").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            validate_output_path(std::env::temp_dir())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn validation_rejects_same_input_and_output() {
        let path = Path::new("same.txt");
        assert_eq!(
            validate_distinct_input_output(path, path)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn text_converter_applies_normalize_convert_detofu_pipeline() {
        let opencc = OpenCC::new();

        let converter = create_text_converter(
            &opencc,
            TextConverterOptions {
                config: "t2s",
                punctuation: false,
                normalization: NormalizationMode::CompatExtended,
                detofu: true,
            },
        );

        assert_eq!(converter.convert("聼𧜗"), "听䘞");
    }

    #[test]
    fn cli_normalization_borrows_when_disabled() {
        let opencc = OpenCC::new();
        let input = "普通文本";

        assert!(matches!(
            normalize_cli_input(&opencc, input, false, false),
            Cow::Borrowed("普通文本")
        ));
    }

    #[test]
    fn cli_normalization_applies_basic_compat() {
        let opencc = OpenCC::new();

        assert_eq!(normalize_cli_input(&opencc, "金庸", true, false), "金庸");
    }

    #[test]
    fn cli_normalization_extended_takes_precedence() {
        let opencc = OpenCC::new();

        assert_eq!(normalize_cli_input(&opencc, "聼金", true, true), "聽金");
    }
}
