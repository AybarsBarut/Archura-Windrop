# SPDX-License-Identifier: GPL-2.0-only
import errno
import subprocess
import sys
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path, PureWindowsPath
from unittest import mock

import regproxy_win11 as lab


class Win11Inf(unittest.TestCase):
    def setUp(self):
        self.source = lab.INF.read_text(encoding="ascii")

    def test_only_target_service_and_unused_name_change(self):
        variant = lab.render(self.source)
        self.assertEqual(variant.count("NTamd64.10.0.1..22000"), 2)
        self.assertNotIn(lab.OLD, variant)
        self.assertNotIn("WudfRdDisplayName", variant)
        start = "[RegProxy.NT.Services]\n"
        end = "[RegProxy.NT.Wdf]\n"
        prefix, rest = variant.split(start)
        service, suffix = rest.split(end)
        self.assertEqual(service, "Include = WUDFRD.inf\nNeeds = WUDFRD.NT.Services\n\n")
        # Compare every other line, including ClassInstall32, ACLs and all PCI IDs.
        before, after = self.source.split(start)
        self.assertEqual(prefix.replace(lab.NEW, lab.OLD), before)
        expected = after.split(end)[1].splitlines(keepends=True)
        self.assertEqual(suffix, "".join(s for s in expected if not s.startswith("WudfRdDisplayName =")))

    def test_windows_line_endings(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / lab.INF.name
            crlf = self.source.replace("\n", "\r\n").encode("ascii")
            source.write_bytes(crlf)
            with mock.patch.object(lab, "INF", source):
                output = lab.write_fixture(Path(tmp) / "offline")
                self.assertEqual(output.read_bytes(), lab.render(self.source).encode("ascii"))
            self.assertEqual(source.read_bytes(), crlf)

    def test_refuse_source_drift(self):
        for changed in (
            self.source.replace("ErrorControl  = 1", "ErrorControl  = 2"),
            self.source.replace("[RegProxy.NT.Wdf]", "AddReg = Extra\n[RegProxy.NT.Wdf]"),
            self.source + "[RegProxy.NT.Services]\n",
            self.source + "[manufacturer] ; duplicate\n",
            self.source + "Other = %WudfRdDisplayName%\n",
            self.source + "[Models.NTamd64]\n",
            self.source.replace("WudfRdDisplayName =", "OtherName ="),
            self.source.replace("...19041", "...22000"),
            lab.render(self.source),
        ):
            with self.subTest(), self.assertRaises(ValueError):
                lab.render(changed)

    def test_refuse_new_folder_inside_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve() / "repo"
            (root / "driver").mkdir(parents=True)
            with mock.patch.object(lab, "ROOT", root):
                for name in ("repo", "REPO"):
                    alias = root.with_name(name)
                    if alias.exists() and alias.samefile(root):
                        with self.subTest(name=name), self.assertRaises(ValueError):
                            lab.write_fixture(alias / "driver" / "win11-fixture")
            self.assertFalse((root / "driver" / "win11-fixture").exists())

    def test_cli_error_omits_private_path(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "private-directory"
            directory.mkdir()
            result = subprocess.run(
                [sys.executable, "-IB", lab.__file__, str(directory)], capture_output=True, text=True
            )
            self.assertEqual(result.returncode, 2)
            self.assertNotIn(directory.name, result.stderr)
            self.assertIn(f"[Errno {errno.EEXIST}] Create output directory", result.stderr)
            self.assertTrue(directory.is_dir())

    def test_resolve_error_omits_private_path(self):
        with mock.patch.object(Path, "resolve", side_effect=RuntimeError("loop in private-directory")):
            with self.assertRaisesRegex(ValueError, "^Cannot resolve output directory$"):
                lab.write_fixture(Path("private-directory"))

    def test_non_ascii_names_only_source_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / lab.INF.name
            source.write_bytes(b"; \xff")
            directory = Path(tmp) / "offline"
            with mock.patch.object(lab, "INF", source), self.assertRaises(ValueError) as caught:
                lab.write_fixture(directory)
            self.assertEqual(str(caught.exception), f"{source.name} contains non-ASCII bytes")
            self.assertFalse(directory.exists())

    def test_use_checked_parent_even_if_alias_changes(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp).resolve()
            checked, alias = base / "checked", base / "alias"
            checked.mkdir()
            alias.mkdir()
            resolve = Path.resolve

            # Model a directory link retargeted after resolution, without link privileges.
            def redirect(path, *args, **kwargs):
                if path == alias:
                    return checked
                return resolve(path, *args, **kwargs)

            with mock.patch.object(Path, "resolve", redirect):
                output = lab.write_fixture(alias / "offline")
            self.assertEqual(output, checked / "offline" / lab.INF.name)
            self.assertTrue(output.is_file())
            self.assertEqual(list(alias.iterdir()), [])

    def test_reject_drive_in_final_component(self):
        # Exercise Windows join semantics on every host, without touching a drive.
        parent = PureWindowsPath("C:/staging")
        with mock.patch.object(Path, "resolve", return_value=parent):
            for name in ("C:offline", "D:offline"):
                with self.subTest(name=name), self.assertRaisesRegex(ValueError, "directory name"):
                    lab.write_fixture(Path("staging/" + name))

    def test_interrupted_write_cleans_up_and_propagates(self):
        real_open = Path.open

        @contextmanager
        def interrupted(path, mode):
            with real_open(path, mode) as stream:
                if mode != "xb":
                    yield stream
                    return
                stream.write(b"partial")
                failed = mock.Mock(wraps=stream)
                failed.write.side_effect = KeyboardInterrupt
                yield failed

        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "offline"
            with mock.patch.object(Path, "open", interrupted), self.assertRaises(KeyboardInterrupt):
                lab.write_fixture(directory)
            self.assertFalse(directory.exists())

    def test_first_fstat_error_cleans_up_only_verified_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            for recover in (True, False):
                directory = Path(tmp) / str(recover)
                failure = OSError(errno.EIO, "metadata unavailable", str(directory))
                retry = mock.DEFAULT if recover else PermissionError(errno.EACCES, "still unavailable")
                with mock.patch.object(lab, "fstat", wraps=lab.fstat, side_effect=[failure, retry]):
                    with self.assertRaises(OSError) as caught:
                        lab.write_fixture(directory)
                self.assertEqual(caught.exception.errno, errno.EIO)
                self.assertIsNone(caught.exception.filename)
                if recover:
                    self.assertFalse(directory.exists())
                else:
                    self.assertEqual((directory / lab.INF.name).read_bytes(), b"")

    def test_partial_write_only_removes_our_file(self):
        real_open = Path.open

        @contextmanager
        def disk_full(path, mode):
            if mode != "xb":
                with real_open(path, mode) as stream:
                    yield stream
                return
            # Simulate replacement before the first stat, even where open files cannot move.
            with real_open(path.with_suffix(".moved") if swapped else path, mode) as stream:
                if swapped:
                    path.write_bytes(b"other")
                stream.write(b"partial")
                failed = mock.Mock(wraps=stream)
                failed.write.side_effect = OSError(errno.ENOSPC, "disk full", str(path))
                yield failed

        with tempfile.TemporaryDirectory() as tmp:
            for swapped in (False, True):
                directory = Path(tmp) / str(swapped)
                with mock.patch.object(Path, "open", disk_full), self.assertRaises(OSError) as caught:
                    lab.write_fixture(directory)
                self.assertEqual(caught.exception.errno, errno.ENOSPC)
                self.assertEqual(caught.exception.strerror, "Write test INF")
                self.assertIsNone(caught.exception.filename)
                if swapped:
                    self.assertEqual((directory / lab.INF.name).read_bytes(), b"other")
                else:
                    self.assertFalse(directory.exists())

    def test_open_failure_removes_only_empty_directory(self):
        real_open = Path.open

        def denied(path, mode):
            if mode == "xb":
                if collision:
                    path.write_bytes(b"other")
                raise PermissionError(errno.EACCES, "denied", str(path))
            return real_open(path, mode)

        with tempfile.TemporaryDirectory() as tmp:
            for collision in (False, True):
                directory = Path(tmp) / str(collision)
                with mock.patch.object(Path, "open", denied), self.assertRaises(PermissionError):
                    lab.write_fixture(directory)
                if collision:
                    self.assertEqual((directory / lab.INF.name).read_bytes(), b"other")
                else:
                    self.assertFalse(directory.exists())

    def test_new_directory_only(self):
        original = lab.INF.read_bytes()
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "offline"
            output = lab.write_fixture(directory)
            self.assertEqual(list(directory.iterdir()), [directory / lab.INF.name])
            self.assertEqual(output.read_bytes(), lab.render(self.source).encode("ascii"))
            with self.assertRaises(FileExistsError):
                lab.write_fixture(directory)
        self.assertEqual(lab.INF.read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
