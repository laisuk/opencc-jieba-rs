use crate::cjk_encoding_detector::{detect, EncodingKind};
use encoding_rs::Encoding;
use std::io::{self, IsTerminal, Read};

/// Read and decode input for the plain-text convert commands.
///
/// Auto mode detects file encodings. Stdin defaults to UTF-8, with BOM
/// recognition for both files and stdin, including when an encoding is supplied.
pub fn read_convert_input(
    input: Option<&str>,
    encoding: Option<&str>,
    quiet: bool,
    prompt: &str,
) -> io::Result<String> {
    let label = encoding.unwrap_or("auto").trim().to_ascii_lowercase();
    let auto = label == "auto";
    let (explicit_kind, fallback_encoding) = match label.as_str() {
        "utf32" | "utf-32" | "utf32le" | "utf-32le" => {
            (EncodingKind::Utf32LeBom, encoding_rs::UTF_8)
        }
        "utf32be" | "utf-32be" => (EncodingKind::Utf32BeBom, encoding_rs::UTF_8),
        _ => {
            let label = match label.as_str() {
                "auto" => "utf-8",
                "utf16" | "utf16le" => "utf-16le",
                "utf16be" => "utf-16be",
                "shift-jis" => "shift_jis",
                _ => &label,
            };
            let encoding = Encoding::for_label(label.as_bytes()).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Unsupported encoding: {label}"),
                )
            })?;
            (EncodingKind::Unknown, encoding)
        }
    };
    let mut bytes = Vec::new();
    if let Some(path) = input {
        bytes = std::fs::read(path)?;
    } else {
        let stdin = io::stdin();
        if stdin.is_terminal() {
            eprintln!("{prompt}");
        }
        stdin.lock().read_to_end(&mut bytes)?;
    }

    let detect_file = auto && input.is_some() && !bytes.is_empty();
    let detected = if let Some(path) = input.filter(|_| detect_file) {
        let detected = detect(&bytes);
        if !detected.detected() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Could not determine the encoding of '{path}'. Specify it with --in-enc <encoding>."),
            ));
        }
        if !quiet {
            eprintln!("Detected input encoding: {detected}.");
        }
        detected
    } else {
        detect(&bytes[..bytes.len().min(4)])
    };

    let kind = if detected.has_bom() || detect_file {
        detected.encoding
    } else {
        explicit_kind
    };
    let bytes = &bytes[detected.bom_size..];
    let encoding = match kind {
        EncodingKind::Utf32LeBom | EncodingKind::Utf32BeBom => {
            let mut chunks = bytes.chunks_exact(4);
            let mut decoded = String::new();
            for chunk in &mut chunks {
                let word = [chunk[0], chunk[1], chunk[2], chunk[3]];
                let value = if kind == EncodingKind::Utf32LeBom {
                    u32::from_le_bytes(word)
                } else {
                    u32::from_be_bytes(word)
                };
                decoded.push(char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            if !chunks.remainder().is_empty() {
                decoded.push(char::REPLACEMENT_CHARACTER);
            }
            return Ok(decoded);
        }
        EncodingKind::Ascii | EncodingKind::Utf8 | EncodingKind::Utf8Bom => encoding_rs::UTF_8,
        EncodingKind::Utf16Le | EncodingKind::Utf16LeBom => encoding_rs::UTF_16LE,
        EncodingKind::Utf16Be | EncodingKind::Utf16BeBom => encoding_rs::UTF_16BE,
        EncodingKind::Big5 => encoding_rs::BIG5,
        EncodingKind::Gb18030 => encoding_rs::GB18030,
        EncodingKind::ShiftJis => encoding_rs::SHIFT_JIS,
        EncodingKind::Unknown => fallback_encoding,
    };
    Ok(encoding.decode_without_bom_handling(bytes).0.into_owned())
}
