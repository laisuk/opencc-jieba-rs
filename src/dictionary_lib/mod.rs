mod dict_map;
mod dict_slots;

#[cfg(feature = "dictionary-build")]
use std::fs::File;
#[cfg(feature = "dictionary-build")]
use std::io;
#[cfg(feature = "dictionary-build")]
use std::io::{BufRead, BufReader, BufWriter, Write};
#[cfg(feature = "dictionary-build")]
use std::path::Path;

pub(crate) use crate::dictionary_lib::dict_map::DictMap;
pub use crate::dictionary_lib::dict_slots::{
    CustomDictFileSpec, CustomDictMode, CustomDictSpec, DictSlot,
};
use crate::zstd::decompress;
use serde::{Deserialize, Serialize};

pub(crate) const SCHEMA_VERSION: u16 = 3;

/// Serializes a [`DictMap`] with its JSON object entries sorted lexicographically by key.
///
/// The helper preserves the existing serialized representation of [`DictMap`] and
/// only imposes deterministic ordering on the entries of that JSON object. It does
/// not modify the underlying runtime map or change the declaration order of fields
/// in [`Dictionary`].
///
/// This keeps exported dictionaries easier to inspect and edit by hand, produces
/// stable source-control diffs, and makes dictionary builds reproducible without
/// replacing the runtime map with an ordered map.
///
/// # Serialization behavior
///
/// Given a `DictMap` whose serialized entries would otherwise appear in arbitrary
/// order, for example:
///
/// ```json
/// {
///   "中": "中",
///   "一": "壹",
///   "二": "貳"
/// }
/// ```
///
/// this helper emits:
///
/// ```json
/// {
///   "一": "壹",
///   "中": "中",
///   "二": "貳"
/// }
/// ```
///
/// Only map-entry order is affected. Top-level dictionary slots such as
/// `st_characters`, `st_phrases`, and `ts_characters` remain in the order declared
/// by [`Dictionary`].
fn serialize_dict_map_sorted<S>(map: &DictMap, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    use std::collections::BTreeMap;

    let value = serde_json::to_value(map).map_err(serde::ser::Error::custom)?;

    let serde_json::Value::Object(entries) = value else {
        return value.serialize(serializer);
    };

    let sorted: BTreeMap<_, _> = entries.into_iter().collect();
    sorted.serialize(serializer)
}

/// Represents a collection of various Chinese character and phrase mappings
/// used for conversion between Simplified, Traditional, Taiwanese, Hong Kong,
/// and Japanese variants.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Dictionary {
    pub(crate) schema_version: u16,
    /// Simplified to Traditional character mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) st_characters: DictMap,
    /// Simplified to Traditional phrase mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) st_phrases: DictMap,
    /// Traditional to Simplified character mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) ts_characters: DictMap,
    /// Traditional to Simplified phrase mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) ts_phrases: DictMap,
    /// Taiwanese phrase mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) tw_phrases: DictMap,
    /// Reverse Taiwanese phrase mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) tw_phrases_rev: DictMap,
    /// Hong Kong phrase mappings.
    #[serde(default, serialize_with = "serialize_dict_map_sorted")]
    pub(crate) hk_phrases: DictMap,
    /// Reverse Hong Kong phrase mappings.
    #[serde(default, serialize_with = "serialize_dict_map_sorted")]
    pub(crate) hk_phrases_rev: DictMap,
    /// Taiwanese variant phrase mappings.
    #[serde(default, serialize_with = "serialize_dict_map_sorted")]
    pub(crate) tw_variants_phrases: DictMap,
    /// Taiwanese variant mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) tw_variants: DictMap,
    /// Reverse Taiwanese variant mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) tw_variants_rev: DictMap,
    /// Reverse Taiwanese variant phrase mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) tw_variants_rev_phrases: DictMap,
    /// Hong Kong variant phrase mappings.
    #[serde(default, serialize_with = "serialize_dict_map_sorted")]
    pub(crate) hk_variants_phrases: DictMap,
    /// Hong Kong variant mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) hk_variants: DictMap,
    /// Reverse Hong Kong variant mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) hk_variants_rev: DictMap,
    /// Reverse Hong Kong variant phrase mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) hk_variants_rev_phrases: DictMap,
    /// Japanese Shinjitai character mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) jps_characters: DictMap,
    /// Reverse Japanese Shinjitai character mappings.
    #[serde(default, serialize_with = "serialize_dict_map_sorted")]
    pub(crate) jps_characters_rev: DictMap,
    /// Japanese Shinjitai phrase mappings.
    #[serde(serialize_with = "serialize_dict_map_sorted")]
    pub(crate) jps_phrases: DictMap,
    /// Legacy schema-2 Traditional-to-Japanese mappings.
    #[serde(default, rename = "jp_variants", skip_serializing)]
    pub(crate) legacy_jp_variants: DictMap,
    /// Legacy schema-2 Japanese-to-Traditional mappings.
    #[serde(default, rename = "jp_variants_rev", skip_serializing)]
    pub(crate) legacy_jp_variants_rev: DictMap,
}

impl Default for Dictionary {
    /// Creates a new, empty `Dictionary` with all mappings initialized.
    fn default() -> Self {
        Dictionary {
            schema_version: 0,
            st_characters: DictMap::default(),
            st_phrases: DictMap::default(),
            ts_characters: DictMap::default(),
            ts_phrases: DictMap::default(),
            tw_phrases: DictMap::default(),
            tw_phrases_rev: DictMap::default(),
            hk_phrases: DictMap::default(),
            hk_phrases_rev: DictMap::default(),
            tw_variants_phrases: DictMap::default(),
            tw_variants: DictMap::default(),
            tw_variants_rev: DictMap::default(),
            tw_variants_rev_phrases: DictMap::default(),
            hk_variants_phrases: DictMap::default(),
            hk_variants: DictMap::default(),
            hk_variants_rev: DictMap::default(),
            hk_variants_rev_phrases: DictMap::default(),
            jps_characters: DictMap::default(),
            jps_characters_rev: DictMap::default(),
            jps_phrases: DictMap::default(),
            legacy_jp_variants: DictMap::default(),
            legacy_jp_variants_rev: DictMap::default(),
        }
    }
}

impl Dictionary {
    /// Loads the built-in dictionary from an embedded, Zstd-compressed JSON file.
    ///
    /// This constructor reads `dictionary.json.zst` bundled at compile time via
    /// [`include_bytes!`], decompresses it using the vendored Zstd decoder, and
    /// deserializes it into a [`Dictionary`] structure.
    ///
    /// # Behavior
    ///
    /// - The dictionary is loaded entirely in memory from a baked-in byte slice.
    /// - This method is intended for applications that ship with a fixed dictionary
    ///   set and do not require external configuration.
    /// - If deserialization fails, a default, empty [`Dictionary`] is returned and
    ///   a diagnostic message is printed to stderr.
    /// - After loading, the dictionary schema version is checked for compatibility.
    ///
    /// # Panics
    ///
    /// This function will panic if:
    ///
    /// - Decompression of `dictionary.json.zst` fails.
    /// - The loaded dictionary uses a `schema_version` newer than [`SCHEMA_VERSION`].
    pub(crate) fn new() -> Self {
        const DICTIONARY_JSON_ZSTD: &[u8] = include_bytes!("dicts/dictionary.json.zst");

        let json_data =
            decompress(DICTIONARY_JSON_ZSTD).expect("Failed to decompress dictionary.json.zst");

        let dict: Dictionary = serde_json::from_slice(&json_data).unwrap_or_else(|e| {
            eprintln!("Error: Failed to deserialize dictionary JSON: {e}");
            Dictionary::default()
        });

        assert!(
            dict.schema_version <= SCHEMA_VERSION,
            "Unsupported future dictionary schema_version"
        );

        dict
    }

    /// Loads all conversion dictionaries from raw `.txt` files in the `dicts/` directory.
    ///
    /// This method is used by internal workspace tooling to build the full
    /// dictionary structure from source text files.
    ///
    /// The following files must exist under the `dicts/` directory:
    /// - STCharacters.txt, STPhrases.txt, TSCharacters.txt, TSPhrases.txt
    /// - TWPhrases.txt, TWPhrasesRev.txt, TWVariantsPhrases.txt, TWVariants.txt, TWVariantsRev.txt, TWVariantsRevPhrases.txt
    /// - HKPhrases.txt, HKPhrasesRev.txt, HKVariantsPhrases.txt, HKVariants.txt, HKVariantsRev.txt, HKVariantsRevPhrases.txt
    /// - JPShinjitaiCharacters.txt, JPShinjitaiCharactersRev.txt, JPShinjitaiPhrases.txt
    ///
    /// # Note
    /// - These `.txt` files are **not included** in the published crate on crates.io.
    /// - To use this function, clone the repository from GitHub and ensure the `dicts/` folder is present.
    ///
    /// # Errors
    /// Returns an I/O error if any source file is missing or fails to load.
    ///
    #[cfg(feature = "dictionary-build")]
    pub(crate) fn from_dicts() -> io::Result<Self> {
        let load = Self::load_dictionary_from_path;

        let files = [
            "dicts/STCharacters.txt",
            "dicts/STPhrases.txt",
            "dicts/TSCharacters.txt",
            "dicts/TSPhrases.txt",
            "dicts/TWPhrases.txt",
            "dicts/TWPhrasesRev.txt",
            "dicts/HKPhrases.txt",
            "dicts/HKPhrasesRev.txt",
            "dicts/TWVariantsPhrases.txt",
            "dicts/TWVariants.txt",
            "dicts/TWVariantsRev.txt",
            "dicts/TWVariantsRevPhrases.txt",
            "dicts/HKVariantsPhrases.txt",
            "dicts/HKVariants.txt",
            "dicts/HKVariantsRev.txt",
            "dicts/HKVariantsRevPhrases.txt",
            "dicts/JPShinjitaiCharacters.txt",
            "dicts/JPShinjitaiCharactersRev.txt",
            "dicts/JPShinjitaiPhrases.txt",
        ];

        let [
        st_characters,
        st_phrases,
        ts_characters,
        ts_phrases,
        tw_phrases,
        tw_phrases_rev,
        hk_phrases,
        hk_phrases_rev,
        tw_variants_phrases,
        tw_variants,
        tw_variants_rev,
        tw_variants_rev_phrases,
        hk_variants_phrases,
        hk_variants,
        hk_variants_rev,
        hk_variants_rev_phrases,
        jps_characters,
        jps_characters_rev,
        jps_phrases,
        ]: [DictMap; 19] = files
            .into_iter()
            .map(load)
            .collect::<io::Result<Vec<_>>>()?
            .try_into()
            .unwrap();

        Ok(Dictionary {
            schema_version: SCHEMA_VERSION,
            st_characters,
            st_phrases,
            ts_characters,
            ts_phrases,
            tw_phrases,
            tw_phrases_rev,
            hk_phrases,
            hk_phrases_rev,
            tw_variants_phrases,
            tw_variants,
            tw_variants_rev,
            tw_variants_rev_phrases,
            hk_variants_phrases,
            hk_variants,
            hk_variants_rev,
            hk_variants_rev_phrases,
            jps_characters,
            jps_characters_rev,
            jps_phrases,
            legacy_jp_variants: DictMap::default(),
            legacy_jp_variants_rev: DictMap::default(),
        })
    }

    /// Returns a mutable reference to the conversion dictionary for a custom slot.
    ///
    /// This helper maps a logical [`DictSlot`] to the corresponding [`DictMap`]
    /// owned by this [`Dictionary`]. It is shared by runtime post-load customization
    /// and dictionary-build tooling.
    ///
    /// # Since
    /// v0.8.0
    #[inline]
    pub(crate) fn custom_slot_mut(&mut self, slot: DictSlot) -> &mut DictMap {
        match slot {
            DictSlot::STCharacters => &mut self.st_characters,
            DictSlot::STPhrases => &mut self.st_phrases,
            DictSlot::TSCharacters => &mut self.ts_characters,
            DictSlot::TSPhrases => &mut self.ts_phrases,

            DictSlot::TWPhrases => &mut self.tw_phrases,
            DictSlot::TWPhrasesRev => &mut self.tw_phrases_rev,

            DictSlot::HKPhrases => &mut self.hk_phrases,
            DictSlot::HKPhrasesRev => &mut self.hk_phrases_rev,

            DictSlot::TWVariants => &mut self.tw_variants,
            DictSlot::TWVariantsPhrases => &mut self.tw_variants_phrases,
            DictSlot::TWVariantsRev => &mut self.tw_variants_rev,
            DictSlot::TWVariantsRevPhrases => &mut self.tw_variants_rev_phrases,

            DictSlot::HKVariants => &mut self.hk_variants,
            DictSlot::HKVariantsPhrases => &mut self.hk_variants_phrases,
            DictSlot::HKVariantsRev => &mut self.hk_variants_rev,
            DictSlot::HKVariantsRevPhrases => &mut self.hk_variants_rev_phrases,

            DictSlot::JPSCharacters => &mut self.jps_characters,
            DictSlot::JPSCharactersRev => &mut self.jps_characters_rev,
            DictSlot::JPSPhrases => &mut self.jps_phrases,
        }
    }

    /// Loads an OpenCC dictionary file.
    ///
    /// Rules:
    /// - Skip blank lines
    /// - Skip comment/header lines starting with `#` (after trimming leading whitespace)
    /// - Strip UTF-8 BOM (`\u{FEFF}`) on the first *data* line
    /// - Parse strictly `key<TAB>value(s)`
    /// - If a line is malformed, warn and skip *only that line*
    #[cfg(feature = "dictionary-build")]
    fn load_dictionary_from_path<P>(filename: P) -> io::Result<DictMap>
    where
        P: AsRef<Path>,
    {
        let path = filename.as_ref();
        let file = File::open(path)?;
        let mut dict = DictMap::default();
        let mut saw_data_line = false;

        for (lineno, line_res) in BufReader::new(file).lines().enumerate() {
            let line = line_res?;

            let Some(s) = prepare_dictionary_line(&line, &mut saw_data_line) else {
                continue;
            };

            let Some((k, v)) = s.split_once('\t') else {
                eprintln!(
                    "[warn] {}:{} skipped: missing TAB separator: {}",
                    path.display(),
                    lineno + 1,
                    s
                );
                continue;
            };

            let val = v.split_whitespace().next().unwrap_or("");

            if k.is_empty() || val.is_empty() {
                eprintln!(
                    "[warn] {}:{} skipped: empty key/value: {}",
                    path.display(),
                    lineno + 1,
                    s
                );
                continue;
            }

            let key = k.to_string();
            let val = val.to_string();
            let len_chars = key.chars().count() as u16;

            dict.insert_with_len(key, val, len_chars);
        }

        Ok(dict)
    }

    #[cfg(feature = "dictionary-build")]
    fn load_custom_dictionary_from_path<P>(filename: P, slot: DictSlot) -> io::Result<DictMap>
    where
        P: AsRef<Path>,
    {
        let path = filename.as_ref();
        let file = File::open(path)?;
        let mut dict = DictMap::default();
        let mut saw_data_line = false;

        for (lineno, line_res) in BufReader::new(file).lines().enumerate() {
            let line = line_res?;

            let Some(s) = prepare_dictionary_line(&line, &mut saw_data_line) else {
                continue;
            };

            let Some((k, v)) = s.split_once('\t') else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}:{}: missing TAB separator", path.display(), lineno + 1),
                ));
            };

            let val = v.split_whitespace().next().unwrap_or("");

            if k.is_empty() || val.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}:{}: empty key or value", path.display(), lineno + 1),
                ));
            }

            slot.validate_custom_pair(k, val).map_err(|message| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}:{}: {message}", path.display(), lineno + 1),
                )
            })?;

            let key = k.to_string();
            let value = val.to_string();

            let len_chars = u16::try_from(key.chars().count()).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{}:{}: key exceeds supported character length",
                        path.display(),
                        lineno + 1
                    ),
                )
            })?;

            dict.insert_with_len(key, value, len_chars);
        }

        Ok(dict)
    }

    /// Saves this dictionary as compressed JSON using Zstandard.
    ///
    /// The dictionary is first serialized to compact JSON and then compressed in
    /// one shot so the Zstandard frame records its uncompressed content size.
    #[cfg(feature = "dictionary-build")]
    pub(crate) fn save_json_compressed(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let json = serde_json::to_vec(self).map_err(io::Error::other)?;

        let compressed = zstd::bulk::compress(&json, 19)?;

        std::fs::write(path, compressed)
    }

    /// Saves this dictionary as compact or pretty-printed JSON.
    #[cfg(feature = "dictionary-build")]
    pub(crate) fn save_json(&self, path: impl AsRef<Path>, pretty: bool) -> io::Result<()> {
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);
        if pretty {
            serde_json::to_writer_pretty(&mut writer, self)?;
        } else {
            serde_json::to_writer(&mut writer, self)?;
        }
        writer.flush()?;
        Ok(())
    }

    #[cfg(feature = "dictionary-build")]
    pub(crate) fn from_dicts_with_custom_files<P>(
        specs: &[CustomDictFileSpec<P>],
    ) -> io::Result<Self>
    where
        P: AsRef<Path>,
    {
        let mut dictionary = Self::from_dicts()?;

        for spec in specs {
            let dict = dictionary.custom_slot_mut(spec.slot);

            if spec.mode == CustomDictMode::Override {
                dict.clear();
            }

            for file in &spec.files {
                let custom = Self::load_custom_dictionary_from_path(file, spec.slot)?;

                for (key, value) in custom.into_entries() {
                    let len_chars = key.chars().count() as u16;
                    dict.insert_with_len(key, value, len_chars);
                }
            }
        }

        Ok(dictionary)
    }
}

#[cfg(feature = "dictionary-build")]
#[inline]
fn prepare_dictionary_line<'a>(line: &'a str, saw_data_line: &mut bool) -> Option<&'a str> {
    let mut s = line.trim_end();

    if s.is_empty() {
        return None;
    }

    if s.trim_start().starts_with('#') {
        return None;
    }

    if !*saw_data_line {
        s = s.strip_prefix('\u{FEFF}').unwrap_or(s);
        *saw_data_line = true;

        if s.is_empty() {
            return None;
        }
    }

    Some(s)
}

#[cfg(all(test, feature = "dictionary-build"))]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dict_path(name: &str) -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        std::env::temp_dir().join(format!(
            "opencc-jieba-rs-dictionary-build-{name}-{nonce}.txt"
        ))
    }

    #[test]
    fn custom_build_dictionary_validates_scalars_before_merging() {
        let path = temp_dict_path("scalar");
        for invalid in ["ab\tc", "a\tbc d"] {
            fs::write(&path, format!("# comment\n{invalid}\na\tb\n")).unwrap();
            let slot = DictSlot::JPSCharactersRev;
            let err = Dictionary::load_custom_dictionary_from_path(&path, slot).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            let message = err.to_string();
            assert!(message.contains(&format!("{}:2:", path.display())));
            assert!(message.contains(slot.canonical_name()));
        }

        fs::write(&path, "𠀀\t𠀁 ignored\n").unwrap();
        let chars =
            Dictionary::load_custom_dictionary_from_path(&path, DictSlot::TWVariants).unwrap();
        assert_eq!(chars.get("𠀀"), Some("𠀁"));

        fs::write(&path, "ab\tcd ef\n").unwrap();
        let phrases = Dictionary::load_custom_dictionary_from_path(&path, DictSlot::JPSPhrases);
        let _ = fs::remove_file(&path);
        assert_eq!(phrases.unwrap().get("ab"), Some("cd"));
    }

    #[test]
    fn custom_build_dictionary_parser_rejects_malformed_line() {
        let path = temp_dict_path("malformed");
        fs::write(&path, "帕兰蒂尔\t柏蘭蒂爾\nmalformed-without-tab\n").unwrap();

        // Exercise custom-input validation without loading base plaintext
        // dictionaries, which are not shipped in the published crate.
        let result = Dictionary::load_custom_dictionary_from_path(&path, DictSlot::STPhrases);

        let _ = fs::remove_file(&path);

        let err = match result {
            Ok(_) => panic!("malformed custom dictionary must be rejected"),
            Err(err) => err,
        };

        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let message = err.to_string();
        assert!(message.contains("missing TAB separator"));
        assert!(message.contains(":2:"));
    }
}
