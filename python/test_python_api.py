"""Regression checks for the Python C ABI facade and CLI.

Run: python -m unittest discover -s python -p test_python_api.py -v
Set OPENCC_JIEBA_TEST_LIBRARY to a freshly built native library to exercise
additive exports without replacing a bundled platform binary.
"""
import contextlib
import ctypes
import io
import json
import os
import tempfile
import unittest
from unittest import mock
import zipfile
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from opencc_jieba_rs import OpenCC, Token, _TokenBuffer
from opencc_jieba_rs.__main__ import main, parse_custom_dict_spec


def setUpModule():
    # Test the freshly built C ABI without replacing a checked-in platform library.
    library = os.environ.get("OPENCC_JIEBA_TEST_LIBRARY")
    if library:
        patcher = mock.patch(
            "opencc_jieba_rs.opencc_jieba_rs.DLL_FILE",
            str(Path(library).resolve(strict=True)),
        )
        patcher.start()
        unittest.addModuleCleanup(patcher.stop)


class PythonApiTests(unittest.TestCase):
    def test_config_and_normalization(self):
        cc = OpenCC('T2S')
        self.assertEqual(cc.convert('漢語'), '汉语')
        with self.assertRaises(ValueError):
            cc.config = 'invalid'
        cc.set_config('invalid')
        self.assertEqual(cc.config, 's2t')
        self.assertEqual(cc.normalize_compat('神'), '神')
        self.assertEqual(cc.normalize_unicode_compat('神聼'), '神聽')
        with self.assertRaises(ValueError):
            cc.convert('a\0b')

    def test_customization_replay_and_atomic_failure(self):
        cc = OpenCC.from_dicts(
            specs=[
                {
                    'slot': ' stcharacters.TXT ',
                    'mode': ' APPEND ',
                    'pairs': [('猫', '狗')],
                },
            ],
        )
        cc.add_word('量子测试词', 100000, 'nz')
        cc.load_custom_dicts([{'slot': 'STCharacters', 'pairs': [('狗', '牛')]}])
        self.assertEqual(cc.convert('猫狗'), '狗牛')
        self.assertEqual(cc.jieba_tag('量子测试词'), [('量子测试词', 'nz')])
        with self.assertRaises(ValueError):
            cc.load_user_dict_entries([{'word': 'bad word', 'freq': 10}])
        self.assertEqual(cc.convert('猫狗'), '狗牛')
        cc.load_custom_dicts([
            {'slot': 'STCharacters', 'mode': 'override', 'pairs': [('猫', '羊')]},
        ])
        self.assertEqual(cc.convert('猫狗'), '羊狗')

    def test_dictionary_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            mappings = path / 'mapping.txt'
            mappings.write_text('\ufeff# mappings\n猫\t狗 犬\n', encoding='utf-8')
            words = path / 'words.txt'
            words.write_text('量子测试词 100000 nz\n', encoding='utf-8')
            cc = OpenCC.from_user_dict_files(files=[str(words)])
            cc.load_custom_dict_files([
                {'slot': 'STCharacters', 'files': [str(mappings)]},
            ])
            self.assertEqual(cc.convert('猫'), '狗')
            self.assertEqual(cc.jieba_cut('量子测试词'), ['量子测试词'])
            words.write_text('broken\n', encoding='utf-8')
            with self.assertRaises(ValueError):
                cc.load_user_dict(str(words))
            self.assertEqual(cc.convert('猫'), '狗')

    def test_detofu_custom_precedence_and_threshold(self):
        cc = OpenCC()
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'fallback.txt'
            path.write_text('𣭲\tＡ\tExtB\n猫\t犬\tExtI\n', encoding='utf-8')
            self.assertEqual(cc.detofu_with_custom_file('𣭲猫', 'all', str(path)), 'Ａ犬')
            self.assertEqual(
                cc.detofu_with_custom_file('𣭲猫', 'ExtI', str(path)),
                '𣭲犬',
            )
        self.assertEqual(cc.detofu('𣭲', 'all'), '氄')
        with self.assertRaises(ValueError):
            cc.detofu('text', 'ExtJ')

    def test_segmentation_and_keywords(self):
        cc = OpenCC()
        text = '中国科学院的科学家正在研究人工智能。'
        for mode in ('cut', 'search', 'full', 'tag'):
            self.assertTrue(cc.jieba_segment_join(text, mode=mode))
        self.assertEqual(cc.jieba_segment_join(text, delim=''), text)
        self.assertEqual(
            cc.jieba_cut_and_join(text, True, '/'),
            cc.jieba_cut_and_join(text, '/'),
        )
        self.assertEqual(
            cc.jieba_cut_and_join(text, '/', hmm=False),
            '/'.join(cc.jieba_cut(text, False)),
        )
        self.assertEqual(
            cc.jieba_cut_and_join(text=text, hmm=False, delimiter='|'),
            '|'.join(cc.jieba_cut(text, False)),
        )
        self.assertEqual(
            cc.jieba_cut_and_join(text, False),
            ', '.join(cc.jieba_cut(text, False)),
        )
        self.assertEqual(cc.convert(text='汉语'), '漢語')
        for algorithm in ('textrank', 'tfidf'):
            extract = getattr(cc, 'jieba_keyword_extract_' + algorithm)
            weighted = getattr(cc, 'jieba_keyword_weight_' + algorithm)
            words = extract(text, 5, ['n', 'nz'])
            self.assertEqual(
                words,
                [word for word, _ in weighted(text, 5, ['n', 'nz'])],
            )
            self.assertEqual(extract('', 0), [])
            self.assertEqual(cc.jieba_join_str(['', '中国'], '/'), '/中国')


class TokenizationTests(unittest.TestCase):
    def tokenizing_instance(self):
        cc = OpenCC()
        if not (hasattr(cc.lib, "opencc_jieba_tokenize") and
                hasattr(cc.lib, "opencc_jieba_token_buffer_free")):
            if os.environ.get("OPENCC_JIEBA_TEST_LIBRARY"):
                self.fail("The test library must export both tokenization functions")
            self.skipTest(
                "Bundled library predates tokenization; set OPENCC_JIEBA_TEST_LIBRARY",
            )
        return cc

    def test_tokenize_offsets_and_order(self):
        cc = self.tokenizing_instance()
        cc.add_word("甲-乙", 100000, "nz")
        sample = "南京市长江大桥與軟體，甲-乙 WES-5.4.5 C++ C# foo_bar api-v2 Rust-1.75.0\r\n𠀀🙂\t!"
        inputs = [sample]
        for size in (16383, 16384, 16385):
            text = sample * (size // len(sample.encode("utf-8")))
            inputs.append(text + "x" * (size - len(text.encode("utf-8"))))

        for text in inputs:
            encoded = text.encode("utf-8")
            byte_offsets = [0]
            for char in text:
                byte_offsets.append(byte_offsets[-1] + len(char.encode("utf-8")))
            for mode in ("default", "search"):
                for hmm in (False, True):
                    with self.subTest(size=len(encoded), mode=mode, hmm=hmm):
                        tokens = cc.tokenize(text, mode, hmm)
                        words = [text[token.start:token.end] for token in tokens]
                        legacy = cc.jieba_cut(
                            text,
                            hmm,
                        ) if mode == "default" else cc.jieba_cut_for_search(text, hmm)
                        self.assertEqual(words, legacy)
                        self.assertIn("甲-乙", words)
                        for token, word in zip(tokens, words):
                            self.assertEqual(
                                token.byte_start,
                                byte_offsets[token.start],
                            )
                            self.assertEqual(token.byte_end, byte_offsets[token.end])
                            self.assertEqual(
                                encoded[token.byte_start:token.byte_end].decode(
                                    "utf-8",
                                ),
                                word,
                            )
                        self.assertEqual(
                            any(b.start < a.end for a, b in zip(tokens, tokens[1:])),
                            mode == "search",
                        )

    def test_tokenize_embedded_nul_and_empty(self):
        cc = self.tokenizing_instance()
        text = "𠀀\0\r\n"
        expected = [Token(0, 1, 0, 4), Token(1, 2, 4, 5), Token(2, 4, 5, 7)]
        for mode in ("DEFAULT", "search"):
            for hmm in (False, True):
                retained = cc.tokenize(text, mode, hmm)
                self.assertEqual(retained, expected)
                self.assertEqual(cc.tokenize("", mode, hmm), [])
                self.assertEqual(retained, expected)
                self.assertEqual(
                    [text[t.start:t.end] for t in retained],
                    ["𠀀", "\0", "\r\n"],
                )

                before = cc.tokenize("南京市", mode, hmm)
                after = cc.tokenize("南京市𠀀", mode, hmm)
                shifted = [
                    Token(t.start + 4, t.end + 4, t.byte_start + 10, t.byte_end + 10)
                    for t in after]
                self.assertEqual(
                    cc.tokenize("南京市\0南京市𠀀", mode, hmm),
                    before + [Token(3, 4, 9, 10)] + shifted,
                )

    def test_tokenize_cleanup_on_success_and_failure(self):
        cc = self.tokenizing_instance()
        with mock.patch.object(
                cc.lib, "opencc_jieba_token_buffer_free",
                wraps=cc.lib.opencc_jieba_token_buffer_free,
        ) as release:
            self.assertTrue(cc.tokenize("南京市"))
            with mock.patch("opencc_jieba_rs.Token", side_effect=MemoryError):
                with self.assertRaises(MemoryError):
                    cc.tokenize("南京市")
            with mock.patch.object(cc, "opencc_instance", None):
                with self.assertRaisesRegex(ValueError, "instance/input is NULL"):
                    cc.tokenize("南京市")
            for call in tuple(release.call_args_list):
                buffer = (
                    ctypes.cast(call.args[0], ctypes.POINTER(_TokenBuffer)).contents
                )
                self.assertFalse(buffer.data)
                self.assertEqual((buffer.len, buffer.capacity), (0, 0))
            self.assertEqual(release.call_count, 3)
        self.assertTrue(cc.tokenize("南京市"))

    def test_tokenize_invalid_arguments_and_older_library(self):
        cc = OpenCC()
        with self.assertRaises(TypeError):
            cc.tokenize(b"text")
        with self.assertRaises(TypeError):
            cc.tokenize("text", 2)
        with self.assertRaisesRegex(ValueError, "Unsupported tokenize mode"):
            cc.tokenize("text", "full")
        incomplete_library = mock.Mock(spec=["opencc_jieba_tokenize"])
        with mock.patch.object(cc, "lib", incomplete_library):
            with self.assertRaisesRegex(RuntimeError, "rebuild or update"):
                cc.tokenize("text")
            incomplete_library.opencc_jieba_tokenize.assert_not_called()


def run_cli(args):
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(
            io.StringIO(),
    ) as err:
        status = main(args)
    return status, err.getvalue()


class CliTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_convert_segment_and_errors(self):
        source, target = self.root / 'input.txt', self.root / 'output.txt'
        source.write_text('汉语神', encoding='utf-8')
        self.assertEqual(
            run_cli([
                'convert', '-i', str(source), '-o', str(target), '-E', '--detofu',
            ])[0],
            0,
        )
        self.assertEqual(target.read_text(encoding='utf-8'), '漢語神')
        self.assertEqual(
            run_cli(['segment', '-i', str(source), '-o', str(target), '-d', ''])[0],
            0,
        )
        self.assertEqual(target.read_text(encoding='utf-8'), '汉语神')
        self.assertEqual(
            run_cli(['convert', '-i', str(source), '-o', str(source)])[0],
            1,
        )
        self.assertEqual(source.read_text(encoding='utf-8'), '汉语神')
        self.assertEqual(run_cli(['convert', '-c', 'invalid'])[0], 1)
        self.assertEqual(run_cli(['convert', '--detofu-file', 'missing'])[0], 1)
        self.assertEqual(
            run_cli([
                'convert', '-i', str(source), '--detofu', '--detofu-file', 'missing',
            ])[0],
            1,
        )

    def test_segment_offsets_native_parity(self):
        text = "南京市长江大桥𠀀 A+B C# foo_bar\r\n\t\0\\\r末尾\n"
        cc = OpenCC()
        for mode in ("cut", "search"):
            for hmm in (True, False):
                args = ["segment", "--show-offsets", "--mode", mode]
                if not hmm:
                    args.append("--no-hmm")
                with mock.patch("sys.stdin", io.StringIO(text)), \
                        contextlib.redirect_stdout(io.StringIO()) as output:
                    self.assertEqual(main(args), 0)
                lines = output.getvalue().split("\n")
                self.assertEqual(lines[0], "word\tstart\tend\tbyte_start\tbyte_end")
                self.assertEqual(lines[-1], "")
                rows = []
                for line in lines[1:-1]:
                    word, *offsets = line.split("\t")
                    rows.append((json.loads('"' + word + '"'), tuple(map(int, offsets))))
                expected = [
                    (text[token.start:token.end], tuple(token))
                    for token in cc.tokenize(
                        text, mode="default" if mode == "cut" else "search", hmm=hmm,
                    )
                ]
                self.assertEqual(rows, expected)
        with mock.patch("sys.stdin", io.StringIO("")), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(main(["segment", "--show-offsets"]), 0)
        self.assertEqual(output.getvalue(), "word\tstart\tend\tbyte_start\tbyte_end\n")

    def test_segment_offsets_invalid_combinations(self):
        for options in (
                ["--mode", "full"], ["--mode", "tag"],
                ["--delim", " "], ["-d", ""], ["--separator", "/"], ["-s", "/"],
        ):
            with mock.patch("opencc_jieba_rs.__main__.build_jieba") as build, \
                    mock.patch("opencc_jieba_rs.__main__.read_text_input") as read:
                status, error = run_cli(["segment", "--show-offsets", *options])
            self.assertEqual(status, 1)
            self.assertIn("--show-offsets", error)
            build.assert_not_called()
            read.assert_not_called()

    def test_segment_offsets_file_normalization_and_dictionary(self):
        source, target = self.root / "input.txt", self.root / "output.tsv"
        dictionary = self.root / "words.txt"
        text = "神㍿南京市长江大桥𠀀\r\n"
        source.write_bytes(text.encode("utf-8-sig"))
        dictionary.write_text("南京市长江大桥 100000000 n\n", encoding="utf-8")
        cc = OpenCC.from_user_dict_files(files=[str(dictionary)])
        for flag, normalized in (
                ("--norm-compat", cc.normalize_compat(text.replace("\r\n", "\n"))),
                ("--norm-compat-extended", cc.normalize_compat_extended(text.replace("\r\n", "\n"))),
        ):
            status, error = run_cli([
                "segment", "--show-offsets", "--mode", "search", "--no-hmm",
                "-i", str(source), "-o", str(target), "-U", str(dictionary),
                "--in-enc", "utf-8-sig", "--out-enc", "utf-16", flag,
            ])
            self.assertEqual(status, 0, error)
            lines = target.read_text(encoding="utf-16").split("\n")
            self.assertEqual(lines[0], "word\tstart\tend\tbyte_start\tbyte_end")
            expected = [
                "\t".join([
                    json.dumps(normalized[token.start:token.end], ensure_ascii=False)[1:-1],
                    *map(str, token),
                ])
                for token in cc.tokenize(normalized, mode="search", hmm=False)
            ]
            self.assertEqual(lines[1:], expected + [""])

    def test_office_pipeline_and_filename(self):
        source = self.root / '汉语.docx'
        with zipfile.ZipFile(source, 'w') as package:
            package.writestr(
                'word/document.xml',
                '<w:document '
                'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006'
                '/main"><w:p><w:r><w:t>汉语神</w:t></w:r></w:p></w:document>',
            )
        status, message = run_cli([
            'office',
            '-i',
            str(source),
            '-c',
            's2t',
            '-F',
            '-E',
            '-k',
        ])
        self.assertEqual(status, 0, message)
        output = self.root / '漢語_converted.docx'
        with zipfile.ZipFile(output) as package:
            self.assertIn('漢語神', package.read('word/document.xml').decode('utf-8'))
        self.assertEqual(
            run_cli(['office', '-i', str(source), '-o', str(source)])[0],
            1,
        )

    def test_windows_dictionary_path_parser(self):
        path = self.root / 'dict.txt'
        path.write_text('猫\t狗\n', encoding='utf-8')
        spec = parse_custom_dict_spec(f'STCharacters:append:{path}')
        self.assertEqual(spec['files'], [str(path)])


if __name__ == '__main__':
    unittest.main()
