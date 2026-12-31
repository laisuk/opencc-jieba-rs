"""
Office and EPUB package conversion helpers.

This module provides an engine-independent conversion pipeline for ZIP-based
Office formats and EPUB. Callers supply an ``OfficeTextConverter`` callable that
owns text transformation policy, while this module owns package streaming and
rebuild, target-part selection, XLSX inline-string handling, optional font
preservation, EPUB packaging rules, ZIP-path safety, output validation, and
transactional publication.

Supported formats
-----------------
``docx``, ``xlsx``, ``pptx``, ``odt``, ``ods``, ``odp``, and ``epub``.

Author
------
https://github.com/laisuk
"""
from __future__ import annotations

import os
import stat
import uuid
from contextlib import contextmanager, suppress
import re
import shutil
import tempfile
import zipfile
from pathlib import Path
from typing import Callable, Dict, Generator, List, Match, Optional, Tuple

# Global list of supported Office document formats
OFFICE_FORMATS: List[str] = [
    "docx",  # Word
    "xlsx",  # Excel
    "pptx",  # PowerPoint
    "odt",  # OpenDocument Text
    "ods",  # OpenDocument Spreadsheet
    "odp",  # OpenDocument Presentation
    "epub",  # eBook (XHTML-based)
]

_XLSX_INLINE_STRING_CELL_RE: re.Pattern[str] = re.compile(
    r"<c\b(?=[^>]*\bt=(?:\"inlineStr\"|'inlineStr'))[^>]*>.*?</c>",
    re.DOTALL,
)

_XLSX_TEXT_NODE_RE: re.Pattern[str] = re.compile(
    r"(<t\b[^>]*>)(.*?)(</t>)",
    re.DOTALL,
)

OfficeTextConverter = Callable[[str], str]


def convert_office_doc(
    input_path: str,
    output_path: Optional[str],
    office_format: str,
    office_text_converter: OfficeTextConverter,
    keep_font: bool = False,
) -> Tuple[bool, str]:
    """
    Convert an Office or EPUB package with a caller-supplied text transformer.

    The document layer is independent of any specific OpenCC implementation.
    ``office_text_converter`` is invoked only for selected text-bearing package
    content. Package structure, archive handling, format-specific part selection,
    XLSX inline-string rules, optional font preservation, EPUB conformance, and
    output publication remain owned by this module.

    Existing output is not replaced until a complete candidate archive has been
    created and validated successfully.

    Parameters
    ----------
    input_path:
        Path to the source ``.docx``, ``.xlsx``, ``.pptx``, ``.odt``, ``.ods``,
        ``.odp``, or ``.epub`` package.
    output_path:
        Destination path. If ``None``, a sibling file named
        ``<input-stem>_converted<original-extension>`` is used.
    office_format:
        Logical package format. Matching is case-insensitive.
    office_text_converter:
        Callable receiving selected text and returning its transformed replacement.
        The callable must return a string.
    keep_font:
        Preserve recognized font-family attributes with temporary markers while
        conversion is performed.

    Returns
    -------
    Tuple[bool, str]
        ``(True, message)`` on success, otherwise ``(False, error_message)``.
    """
    input_path = str(Path(input_path))
    output_path = _normalize_output_path(input_path, output_path, office_format)
    office_format = office_format.lower()

    try:
        with _candidate(Path(output_path)) as target:
            with _closing(zipfile.ZipFile(input_path)) as source:
                entries = source.infolist()
                names = set()
                for entry in entries:
                    name = entry.filename
                    if (entry.orig_filename != name or "\\" in name or ":" in name
                            or ".." in name.split("/") or name.startswith("/")):
                        raise ValueError(f"Unsafe ZIP path detected: {name}")
                    if name in names:
                        raise ValueError(f"Duplicate ZIP entry: {name}")
                    names.add(name)

                if office_format == "epub":
                    if "mimetype" not in names:
                        raise ValueError("Missing EPUB mimetype")
                    entries.sort(key=lambda item: item.filename != "mimetype")

                converted_count = 0
                prefix = f"__F_O_N_T_{uuid.uuid4().hex}_"
                for entry in entries:
                    if entry.is_dir():
                        continue
                    path = Path(entry.filename)
                    if _is_target(office_format, path):
                        converted = _convert_part(
                            source.read(entry).decode("utf-8"), path, office_format,
                            office_text_converter, keep_font, prefix,
                        )
                        target.writestr(entry.filename, converted)
                        converted_count += 1
                    else:
                        stored = (
                            office_format == "epub" and entry.filename == "mimetype"
                        )
                        with _closing(source.open(entry)) as reader:
                            _copy_entry(
                                target,
                                reader,
                                entry.filename,
                                entry.file_size,
                                stored,
                            )

                if not converted_count:
                    raise ValueError(f"Unsupported or invalid format: {office_format}")

        return True, (f"✅ Successfully converted {converted_count} fragment(s) in "
                      f"{office_format} document.")

    except Exception as ex:
        return False, f"❌ Conversion failed: {ex}"


@contextmanager
def _closing(resource):
    """Propagate close errors only when processing succeeded."""
    try:
        yield resource
    except BaseException:
        with suppress(Exception):
            resource.close()
        raise
    else:
        resource.close()


def _copy_entry(
    archive: zipfile.ZipFile,
    reader,
    name: str,
    size: int,
    stored: bool,
) -> None:
    """Supply the size so zipfile can select ZIP64 before streaming."""
    info = zipfile.ZipInfo(name)
    info.file_size = size
    info.compress_type = zipfile.ZIP_STORED if stored else zipfile.ZIP_DEFLATED
    with _closing(archive.open(info, "w")) as writer:
        shutil.copyfileobj(reader, writer, 1024 * 1024)


@contextmanager
def _candidate(
    destination: Path,
) -> Generator[zipfile.ZipFile, None, None]:
    """Avoid buffered write retries and close handles before publication."""
    path = _sibling_temp_output_path(destination)
    try:
        with _closing(open(path, "wb", buffering=0)) as raw:
            with _closing(zipfile.ZipFile(raw, "w", zipfile.ZIP_DEFLATED)) as archive:
                yield archive
        _validate_zip_file(path)
        os.replace(str(path), str(destination))
    finally:
        with suppress(OSError):
            path.unlink()


def _convert_part(
    xml_content: str, relative_path: Path, office_format: str,
    office_text_converter: OfficeTextConverter, keep_font: bool,
    prefix: str,
) -> str:
    """Mask recognized fonts for this fragment before invoking the converter."""
    while prefix in xml_content:
        prefix = f"__F_O_N_T_{uuid.uuid4().hex}_"
    font_map: Dict[str, str] = {}
    if keep_font and _should_mask_fonts(office_format, relative_path):
        pattern = _get_font_regex_pattern(office_format)
        font_counter = 0

        if pattern is not None:
            def replace_font(match: Match[str]) -> str:
                nonlocal font_counter
                font_key = f"{prefix}{font_counter}__"
                original_value = match.group(2)
                font_map[font_key] = original_value
                font_counter += 1

                group3 = match.group(3)
                suffix = group3 if group3 is not None else ""

                return f"{match.group(1)}{font_key}{suffix}"

            xml_content = pattern.sub(replace_font, xml_content)

    converted: str
    if office_format == "xlsx":
        converted = _convert_xlsx_xml_part(
            xml_content,
            relative_path,
            office_text_converter,
        )
    else:
        converted = _apply_text_converter(office_text_converter, xml_content)

    if keep_font and font_map:
        converted = _restore_fonts(converted, font_map)

    return converted


def _restore_fonts(converted: str, font_map: Dict[str, str]) -> str:
    """Check order and count in one pass. Exact locations cannot be verified."""
    if not font_map:
        return converted
    prefix = next(iter(font_map)).rsplit("_", 3)[0] + "_"
    expected = iter(font_map)

    def restore(match: Match[str]) -> str:
        key = match.group()
        if key != next(expected, None):
            raise ValueError("Unexpected, duplicated or reordered font marker")
        return font_map[key]

    result = re.sub(re.escape(prefix) + r"[0-9]+__", restore, converted)
    if next(expected, None) is not None:
        raise ValueError("Missing font marker")
    return result


def _normalize_output_path(
    input_path: str,
    output_path: Optional[str],
    office_format: str,
) -> str:
    if output_path is not None:
        return str(Path(output_path))

    input_file = Path(input_path)
    input_ext = input_file.suffix or f".{office_format.lower()}"
    return str(input_file.with_name(f"{input_file.stem}_converted{input_ext}"))


def _is_target(fmt: str, path: Path) -> bool:
    name = path.as_posix()
    if fmt == "docx":
        return name == "word/document.xml"
    if fmt == "xlsx":
        return name == "xl/sharedStrings.xml" or _is_xlsx_worksheet_path(path)
    if fmt == "pptx":
        return _is_pptx_target_xml_path(path)
    if fmt in ("odt", "ods", "odp"):
        return name == "content.xml"
    return fmt == "epub" and path.suffix.lower() in (".xhtml", ".html", ".opf", ".ncx")


def _is_pptx_target_xml_path(relative_path: Path) -> bool:
    """
    Return whether a PPTX XML part is intended for text conversion.

    Matching uses normalized package-relative paths rather than broad filename
    substring tests so unrelated XML parts are left untouched.
    """
    normalized = relative_path.as_posix().lower()

    if not normalized.endswith(".xml"):
        return False

    return (
            normalized.startswith("ppt/slides/")
            or normalized.startswith("ppt/notesslides/")
            or normalized.startswith("ppt/slidemasters/")
            or normalized.startswith("ppt/slidelayouts/")
            or normalized.startswith("ppt/comments/")
            or normalized == "ppt/commentauthors.xml"
    )


def _sibling_temp_output_path(output_path: Path) -> Path:
    """
    Create a unique candidate-output path beside the final destination.

    Keeping the temporary archive in the same directory allows ``os.replace``
    to publish it without crossing filesystems.
    """
    final_path = Path(os.path.abspath(str(output_path)))
    final_path.parent.mkdir(parents=True, exist_ok=True)

    fd, temp_name = tempfile.mkstemp(
        prefix=f".{final_path.name}.",
        suffix=".tmp",
        dir=str(final_path.parent),
    )
    try:
        os.close(fd)
    except OSError:
        with suppress(OSError):
            os.unlink(temp_name)
        raise

    return Path(temp_name)


def _validate_zip_file(path: Path) -> None:
    """
    Validate that ``path`` is a readable ZIP archive with no CRC failures.

    Raises ``zipfile.BadZipFile`` when the candidate archive is unreadable or a
    member fails its CRC check.
    """
    with zipfile.ZipFile(path, "r") as archive:
        bad_member = archive.testzip()
        if bad_member is not None:
            raise zipfile.BadZipFile(
                f"CRC check failed for ZIP entry: {bad_member}",
            )


def _should_mask_fonts(office_format: str, relative_path: Path) -> bool:
    """
    Returns whether font masking should be applied for the given part.

    For XLSX, masking is limited to sharedStrings.xml only.
    """
    if office_format != "xlsx":
        return True

    normalized = relative_path.as_posix()
    return normalized.lower() == "xl/sharedstrings.xml"


def _is_xlsx_worksheet_path(relative_path: Path) -> bool:
    normalized = relative_path.as_posix()
    return normalized.startswith("xl/worksheets/") and normalized.endswith(".xml")


def _convert_xlsx_xml_part(
    xml_content: str,
    relative_path: Path,
    office_text_converter: OfficeTextConverter,
) -> str:
    """
    Converts an XLSX XML part using narrow rules:
    - sharedStrings.xml -> whole-file conversion
    - worksheet XML -> only inline-string cell text nodes
    - other XLSX XML parts -> unchanged
    """
    normalized = relative_path.as_posix()

    if normalized.lower() == "xl/sharedstrings.xml":
        return _apply_text_converter(office_text_converter, xml_content)

    if _is_xlsx_worksheet_path(relative_path):
        def replace_cell(cell_match: Match[str]) -> str:
            cell_xml = cell_match.group(0)

            def replace_text(text_match: Match[str]) -> str:
                open_tag = text_match.group(1)
                inner_text = text_match.group(2)
                close_tag = text_match.group(3)

                if not inner_text:
                    return text_match.group(0)

                converted_text = _apply_text_converter(
                    office_text_converter,
                    inner_text,
                )
                return f"{open_tag}{converted_text}{close_tag}"

            return _XLSX_TEXT_NODE_RE.sub(replace_text, cell_xml)

        return _XLSX_INLINE_STRING_CELL_RE.sub(replace_cell, xml_content)

    return xml_content


def _apply_text_converter(
    office_text_converter: OfficeTextConverter,
    text: str,
) -> str:
    """Apply the text converter and reject an invalid ``None`` result."""
    converted: Optional[str] = office_text_converter(text)
    if converted is None:
        raise ValueError("Office text converter returned None.")
    return converted


def _get_font_regex_pattern(office_format: str) -> Optional[re.Pattern[str]]:
    """
    Returns a regex pattern to match font-family attributes for the given format.

    Args:
        office_format: The document format.

    Returns:
        Compiled regex pattern or None if not applicable.
    """
    pattern_map: Dict[str, str] = {
        "docx": r'(w:(?:eastAsia|ascii|hAnsi|cs)=")([^"]+)(")',
        "xlsx": r'(val=")(.*?)(")',
        "pptx": r'(typeface=")(.*?)(")',
        "odt": r'((?:style:font-name('
               r'?:-asian|-complex)?|svg:font-family|style:name)=["\'])([^"\']+)(['
               r'"\'])',
        "ods": r'((?:style:font-name('
               r'?:-asian|-complex)?|svg:font-family|style:name)=["\'])([^"\']+)(['
               r'"\'])',
        "odp": r'((?:style:font-name('
               r'?:-asian|-complex)?|svg:font-family|style:name)=["\'])([^"\']+)(['
               r'"\'])',
        "epub": r'(font-family\s*:\s*)([^;"\']+)([;"\'])?',
    }
    pattern = pattern_map.get(office_format)
    return re.compile(pattern) if pattern is not None else None


def _output_in_source(source_dir: Path, output_path: Path) -> bool:
    try:
        root = source_dir.resolve()
        destination = output_path.resolve()
    except OSError as error:
        if getattr(error, "winerror", None) != 1:
            raise
        # Some Windows RAM disks lack GetFinalPathNameByHandle. Compare
        # directory identities instead, rejecting redirects or unusable IDs.
        root_stat = source_dir.stat()
        if not root_stat.st_ino:
            raise
        destination = Path(os.path.abspath(str(output_path)))
        for path in (destination, *destination.parents):
            try:
                info = path.lstat()
            except FileNotFoundError:
                continue
            if (getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
                    or stat.S_ISLNK(info.st_mode)):
                raise ValueError("Cannot verify EPUB output through a reparse point")
            if not info.st_ino:
                raise
            if os.path.samestat(root_stat, info):
                return True
        return False
    return root in destination.parents or root == destination


def create_epub_zip_with_spec(source_dir: Path, output_path: Path) -> Tuple[bool, str]:
    """
    Create an EPUB-compliant ZIP package.

    The EPUB ``mimetype`` entry is written first and stored without compression.
    All remaining package files are written with deflate compression.

    Publish atomically after validation. Output must be outside the source tree.

    Parameters
    ----------
    source_dir:
        Root directory containing the unpacked EPUB package.
    output_path:
        Path of the ZIP/EPUB archive to create.

    Returns
    -------
    Tuple[bool, str]
        ``(True, message)`` on success, otherwise ``(False, error_message)``.
    """
    mime_path = source_dir / "mimetype"

    try:
        if not mime_path.is_file():
            return False, ("❌ 'mimetype' file is missing. EPUB requires it as the "
                           "first entry.")

        if _output_in_source(source_dir, output_path):
            raise ValueError("EPUB output must be outside the source directory")

        files = sorted(source_dir.rglob("*"))
        with _candidate(output_path) as epub:
            files.remove(mime_path)
            files.insert(0, mime_path)
            for file in files:
                if not file.is_file():
                    continue
                if output_path.exists() and file.samefile(output_path):
                    raise ValueError("EPUB output aliases a source file")
                name = file.relative_to(source_dir).as_posix()
                with _closing(file.open("rb")) as reader:
                    _copy_entry(
                        epub,
                        reader,
                        name,
                        file.stat().st_size,
                        file == mime_path,
                    )

        return True, "✅ EPUB archive created successfully."
    except Exception as ex:
        return False, f"❌ Failed to create EPUB: {ex}"
