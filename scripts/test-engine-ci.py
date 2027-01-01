# SPDX-License-Identifier: MIT
"""Exercise the CI comparison against representative unittest logs."""

from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


COMPARATOR = Path(__file__).with_name('compare-engine-tests.py')
PASS = 'test_basic (test_engine.EngineTest.test_basic) ... ok\n'
KNOWN_FAILURE = 'test_known (test_engine.EngineTest.test_known) ... FAIL\n'


def complete(results, count, outcome='OK'):
    return f'{results}\n{"-" * 70}\nRan {count} tests in 0.010s\n\n{outcome}\n'


class EngineComparison(unittest.TestCase):
    def compare(self, pinned, patched, *, pinned_exit=0, patched_exit=0):
        with TemporaryDirectory() as work:
            pinned_log = Path(work) / 'pinned.log'
            patched_log = Path(work) / 'patched.log'
            pinned_log.write_text(pinned, encoding='utf-8')
            patched_log.write_text(patched, encoding='utf-8')
            return subprocess.run(
                [sys.executable, '-I', str(COMPARATOR), str(pinned_log), str(pinned_exit),
                 str(patched_log), str(patched_exit)],
                capture_output=True, text=True,
            )

    def assert_rejected(self, result, detail):
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(detail, result.stdout + result.stderr)

    def test_passing_test_now_fails(self):
        failed = PASS.replace('... ok', '... FAIL')
        result = self.compare(complete(PASS, 1), complete(failed, 1, 'FAILED (failures=1)'),
                              patched_exit=1)
        self.assert_rejected(result, 'test_engine.EngineTest.test_basic')

    def test_patched_only_error(self):
        error = 'test_extra (test_engine.EngineTest.test_extra) ... ERROR\n'
        result = self.compare(complete(PASS, 1), complete(PASS + error, 2, 'FAILED (errors=1)'),
                              patched_exit=1)
        self.assert_rejected(result, 'test_engine.EngineTest.test_extra')

    def test_passing_test_disappears(self):
        other = 'test_other (test_engine.EngineTest.test_other) ... ok\n'
        result = self.compare(complete(PASS + other, 2), complete(PASS, 1))
        self.assert_rejected(result, 'test_engine.EngineTest.test_other')

    def test_process_quits_before_footer(self):
        result = self.compare(complete(PASS, 1), PASS, patched_exit=1)
        self.assert_rejected(result, 'incomplete unittest summary')

    def test_both_have_the_same_known_failure(self):
        both = complete(PASS + KNOWN_FAILURE, 2, 'FAILED (failures=1)')
        result = self.compare(both, both, pinned_exit=1, patched_exit=1)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_all_pass_with_interleaved_logging(self):
        interleaved = PASS.replace('... ok', '... WARNING:root:log from inside a test\nok')
        result = self.compare(complete(PASS, 1), complete(interleaved, 1))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_skip_reason_can_include_the_verbose_output_separator(self):
        skipped = "test_known (test_engine.EngineTest.test_known) ... skipped 'upstream ... disabled'\n"
        both = complete(PASS + skipped, 2, 'OK (skipped=1)')
        result = self.compare(both, both)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_failure_changes_to_error(self):
        original = complete(PASS + KNOWN_FAILURE, 2, 'FAILED (failures=1)')
        error = complete(PASS + KNOWN_FAILURE.replace('FAIL', 'ERROR'), 2, 'FAILED (errors=1)')
        self.assert_rejected(self.compare(original, error, pinned_exit=1, patched_exit=1),
                             'test_engine.EngineTest.test_known')

    def test_abnormal_exit_after_valid_footer(self):
        passed = complete(PASS, 1)
        self.assert_rejected(self.compare(passed, passed, pinned_exit=7), 'exit code 7')

    def test_summary_exposes_unparsed_result(self):
        self.assert_rejected(self.compare(complete(PASS, 1), complete(PASS, 2)),
                             'parsed 1 of 2 tests')

    def test_zero_discovered_tests_fail(self):
        empty = complete('', 0, 'NO TESTS RAN')
        result = self.compare(empty, empty, pinned_exit=5, patched_exit=5)
        self.assert_rejected(result, 'no tests ran')


if __name__ == '__main__':
    unittest.main()
