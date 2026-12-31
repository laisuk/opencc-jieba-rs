"""Focused font restoration tests; no conversion engine or native module needed."""
import tempfile
import unittest
from unittest.mock import patch
import zipfile
from pathlib import Path


from opencc_jieba_rs import office_helper


class TestOfficeFontRestoration(unittest.TestCase):
    def test_marker_integrity(self):
        first, second = "__F_O_N_T_0__", "__F_O_N_T_10__"
        fonts = {first: "Arial", second: "Song"}
        self.assertEqual(office_helper._restore_fonts(first + second, fonts), "ArialSong")
        for text in ("", first, second + first, first + first + second):
            with self.assertRaises(ValueError):
                office_helper._restore_fonts(text, fonts)

    def test_restoration_is_nonrecursive(self):
        fonts = {"__F_O_N_T_0__": "__F_O_N_T_1__", "__F_O_N_T_1__": "__F_O_N_T_0__"}
        self.assertEqual(
            office_helper._restore_fonts("__F_O_N_T_0____F_O_N_T_1__", fonts),
            "__F_O_N_T_1____F_O_N_T_0__",
        )

    def test_empty_map_empty_input_and_plain_text(self):
        fonts = {"__F_O_N_T_0__": "宋体"}
        self.assertEqual(office_helper._restore_fonts("__F_O_N_T_0__", {}), "__F_O_N_T_0__")


        self.assertEqual(office_helper._restore_fonts("__F_O_N_T_0__", {"__F_O_N_T_0__": ""}), "")

    def test_docx_conversion_restores_fonts_without_recursion(self):
        xml = '<w:rFonts w:ascii="__F_O_N_T_1__" w:eastAsia="宋体"/><w:t>__F_O_N_T_0__汉语</w:t>'
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "input.docx"
            output = Path(directory) / "output.docx"
            with zipfile.ZipFile(source, "w") as archive:
                archive.writestr("word/document.xml", xml)
            success, message = office_helper.convert_office_doc(
                str(source), str(output), "docx", lambda text: text.replace("汉语", "漢語"), keep_font=True,
            )
            self.assertTrue(success, message)
            with zipfile.ZipFile(output) as archive:
                self.assertEqual(archive.read("word/document.xml").decode("utf-8"), xml.replace("汉语", "漢語"))


class TestPackages(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.source = self.root / "input"
        self.output = self.root / "output"
        self.output.write_bytes(b"original")

    def package(self, name):
        with zipfile.ZipFile(self.source, "w") as archive:
            archive.writestr(name, "abc")
            archive.writestr("asset", b"abc")
            archive.writestr("mimetype", "application/epub+zip")

    def convert(self, fmt="docx", converter=str.upper):
        return office_helper.convert_office_doc(self.source, self.output, fmt, converter)

    def preserved(self):
        self.assertEqual(self.output.read_bytes(), b"original")
        self.assertFalse(list(self.root.glob("*.tmp")))

    def test_formats(self):
        for fmt, name in (("docx", "word/document.xml"), ("xlsx", "xl/sharedStrings.xml"),
                          ("pptx", "ppt/slides/s.xml"), ("epub", "book.xhtml"),
                          ("odt", "content.xml"), ("ods", "content.xml"), ("odp", "content.xml")):
            with self.subTest(fmt=fmt):
                self.package(name)
                ok, message = self.convert(fmt)
                self.assertTrue(ok, message)
                with zipfile.ZipFile(self.output) as archive:
                    self.assertEqual(archive.read(name), b"ABC")
                    self.assertEqual(archive.read("asset"), b"abc")
                    if fmt == "epub":
                        first = archive.infolist()[0]
                        self.assertEqual(first.filename, "mimetype")
                        self.assertEqual(first.compress_type, zipfile.ZIP_STORED)

    def test_inline(self):
        name = "xl/worksheets/s.xml"
        with zipfile.ZipFile(self.source, "w") as archive:
            archive.writestr(name, '<c t="inlineStr"><t>abc</t></c><f>abc</f>')
        ok, message = self.convert("xlsx")
        self.assertTrue(ok, message)
        with zipfile.ZipFile(self.output) as archive:
            self.assertEqual(archive.read(name), b'<c t="inlineStr"><t>ABC</t></c><f>abc</f>')

    def test_invalid_input(self):
        self.source.write_bytes(b"broken")
        self.assertFalse(self.convert()[0])
        self.preserved()
        self.package("../unsafe")
        self.assertIn("Unsafe", self.convert()[1])
        self.preserved()

    def test_primary_error(self):
        self.package("word/document.xml")
        with patch.object(zipfile.ZipFile, "_write_end_record", side_effect=OSError("secondary")):
            ok, message = self.convert(converter=lambda text: None)
            self.assertFalse(ok)
            self.assertIn("returned None", message)
        self.preserved()

    def test_stream_cleanup(self):
        self.package("word/document.xml")
        with patch.object(office_helper.shutil, "copyfileobj", side_effect=OSError("primary")) as copy:
            with patch.object(zipfile.ZipFile, "_write_end_record", side_effect=OSError("secondary")):
                self.assertIn("primary", self.convert()[1])
            copy.assert_called_once()
        self.preserved()

    def test_failure_stages(self):
        self.package("word/document.xml")
        for obj, method in ((zipfile.ZipFile, "writestr"), (zipfile.ZipFile, "_write_end_record"),
                            (office_helper, "_validate_zip_file"), (office_helper.os, "replace")):
            with patch.object(obj, method, side_effect=OSError("failed")) as operation:
                self.assertFalse(self.convert()[0])
                operation.assert_called_once()
            self.preserved()

    def test_epub_directory(self):
        folder = self.root / "book"
        folder.mkdir()
        mime = folder / "mimetype"
        mime.write_bytes(b"mime")
        create = office_helper.create_epub_zip_with_spec
        for path in (mime, folder / "book.epub"):
            self.assertFalse(create(folder, path)[0])
        self.assertEqual(mime.read_bytes(), b"mime")
        with patch.object(office_helper.shutil, "copyfileobj", side_effect=OSError("failed")) as copy:
            ok, message = create(folder, self.output)
            copy.assert_called_once()
            self.assertFalse(ok)
            self.assertIn("failed", message)
        self.preserved()
        ok, message = create(folder, self.output)
        self.assertTrue(ok, message)

    def test_epub_unsupported_final_path(self):
        folder = self.root / "book"
        folder.mkdir()
        mime = folder / "mimetype"
        mime.write_bytes(b"mime")
        error = OSError("Incorrect function")
        error.winerror = 1
        create = office_helper.create_epub_zip_with_spec
        with patch.object(Path, "resolve", side_effect=error) as resolve:
            ok, message = create(folder, self.output)
            resolve.assert_called_once()
            self.assertTrue(ok, message)
            inside = folder / "missing" / "out.epub"
            self.assertFalse(create(folder, inside)[0])
            self.assertFalse(inside.parent.exists())
            with patch.object(Path, "samefile", return_value=True) as samefile:
                ok, message = create(folder, self.output)
                samefile.assert_called_once_with(self.output)
            self.assertFalse(ok)
            self.assertIn("aliases", message)
            self.assertEqual(mime.read_bytes(), b"mime")

    def test_epub_unavailable_identity(self):
        folder = self.root / "book"
        folder.mkdir()
        (folder / "mimetype").touch()
        error = OSError("Incorrect function")
        error.winerror = 1
        with patch.object(Path, "resolve", side_effect=error), patch.object(
            Path, "lstat", side_effect=OSError("identity unavailable")
        ):
            ok, message = office_helper.create_epub_zip_with_spec(folder, self.output)
        self.assertFalse(ok)
        self.assertIn("identity unavailable", message)
        self.preserved()


if __name__ == "__main__":
    unittest.main()
