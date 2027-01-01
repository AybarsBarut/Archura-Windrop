# SPDX-License-Identifier: GPL-2.0-only
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock
import card_lab as lab


class Lab(unittest.TestCase):
    def test_matrix(self):
        data = lab.table()
        for hwid, level, *family in json.loads(lab.read("sdk/radio/cases.json")):
            with self.subTest(hwid=hwid):
                if level == "invalid":
                    with self.assertRaises(ValueError):
                        lab.assess(hwid, data)
                    continue
                result = lab.assess(hwid, data)
                self.assertEqual(result["level"], level)
                if family:
                    self.assertEqual(result["family"], family[0])
                for name in result.get("inspect", []):
                    self.assertTrue((lab.ROOT/name).is_file(), name)

    def test_observation(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory)/"run.log"
            log.write_text("radio: firmware alive\nradio: ready on channel 149\nrx: 7 frames, 0 awdl\n")
            self.assertEqual(lab.progress(log)["next"], "awdl_rx")
            log.write_text("radio: ready on channel 44\nrx: 50 frames, 1 AWDL action frames\n")
            self.assertEqual(lab.progress(log)["next"], "confirm_tx_on_peer")
            log.write_text("radio: ready on channel 44\nrx: 5 frames, 1 awdl\nradio: ready on channel 6\n")
            self.assertEqual(lab.progress(log)["next"], "awdl_rx")

    def test_scaffold(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)/"lab-demo"
            lab.scaffold(path)
            manifest = json.loads((path/"radio.json").read_text())
            self.assertEqual(manifest["hardware"], [])
            with self.assertRaises(FileExistsError):
                lab.scaffold(path)

    def test_board_only_manifest_rejects_extra_unscoped_inf_id(self):
        original = lab.read
        for suffix in ("", "&REV_01"):
            with self.subTest(suffix=suffix):
                extra = r"%DeviceDescQca% = RegProxy, PCI\VEN_17CB&DEV_1107" + suffix

                def fake_read(name):
                    text = original(name)
                    return text + "\n" + extra + "\n" if name == lab.PCI else text

                with mock.patch.object(lab, "read", side_effect=fake_read):
                    with self.assertRaisesRegex(ValueError, "SUBSYS disagree for PCI:17CB:1107"):
                        lab.table()

    def test_multiple_verified_boards_same_device_id(self):
        orig_read = lab.read
        def fake_read(name):
            text = orig_read(name)
            if name == "qcaradio/radio.json":
                doc = json.loads(text)
                second = dict(doc["adapters"][0])
                second["subsystemPattern"] = "SUBSYS_ABCD105B"
                second["familyName"] = "WCN7850 (Test OEM)"
                doc["adapters"].append(second)
                return json.dumps(doc)
            if name == lab.PCI:
                return text + "\n%DeviceDesc% = RegProxy, PCI\\VEN_17CB&DEV_1107&SUBSYS_ABCD105B\n"
            return text
        with mock.patch.object(lab, "read", side_effect=fake_read):
            data = lab.table()
        verified = data["bindings"]["PCI:17CB:1107"]["verifiedBoards"]
        self.assertEqual(set(verified), {"E0F7105B", "80001EAC", "E0E617AA", "ABCD105B"})
        self.assertEqual(lab.assess(r"PCI\VEN_17CB&DEV_1107&SUBSYS_ABCD105B", data)["level"], "listed")
        self.assertEqual(lab.assess(r"PCI\VEN_17CB&DEV_1107&SUBSYS_99999999", data)["level"], "unsupported-board")


if __name__ == "__main__":
    unittest.main()
