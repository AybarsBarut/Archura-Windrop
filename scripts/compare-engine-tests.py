# SPDX-License-Identifier: MIT
"""Compare two completed runs of the pinned engine's verbose unittest suite."""

import argparse
from collections import Counter
from pathlib import Path
import re
import sys


SUMMARY = re.compile(r'^-{70}\nRan (\d+) tests? in \S+s\n\n(OK|FAILED|NO TESTS RAN)'
                     r'(?: \(([^\n]+)\))?$', re.MULTILINE)
TEST_LINE = re.compile(r'((?:test\w*|(?:setUp|tearDown)(?:Class|Module)) \([\w.]+\))'
                       r'( \[.*?\](?: \(.*?\))?| \(.*?\))?(?: \.\.\. (.*))?')
STATUS = re.compile(r'ok|FAIL|ERROR|expected failure|unexpected success|skipped .+')
SUMMARY_KEYS = {'FAIL': 'failures', 'ERROR': 'errors', 'unexpected success': 'unexpected successes',
                'skipped': 'skipped', 'expected failure': 'expected failures'}
FAILURES = {'FAIL', 'ERROR', 'unexpected success'}


def read_results(path, exit_code):
    log = path.read_text(encoding='utf-8-sig', errors='replace')
    summary = SUMMARY.search(log)
    if summary is None:
        raise ValueError('incomplete unittest summary')

    total, outcome, details = summary.groups()
    if int(total) == 0:
        raise ValueError('no tests ran')
    expected_exit = 1 if outcome == 'FAILED' else 0
    if exit_code != expected_exit:
        raise ValueError(f'unittest reported {outcome}, which requires exit code {expected_exit}')

    results = {}
    tests = set()
    counts = Counter()
    pending = None
    # Failure tracebacks follow the verbose results. While a test is running,
    # its logs or a docstring can move the status to a later line.
    verbose_results = re.split(r'^={70}$', log[:summary.start()], maxsplit=1, flags=re.MULTILINE)[0]
    for line in verbose_results.splitlines():
        line = line.lstrip()
        test = TEST_LINE.fullmatch(line)
        if test is not None:
            parent, subtest, status = test.groups()
            pending = (parent, subtest or '')
        else:
            description, separator, remainder = line.partition(' ... ')
            status = remainder if separator else description
        if pending and status and STATUS.fullmatch(status):
            parent, subtest = pending
            if parent.startswith('test'):
                tests.add(parent)
            if subtest:
                results.setdefault(parent, 'subtest results')
            status = 'skipped' if status.startswith('skipped ') else status
            results[parent + subtest] = status
            if status in SUMMARY_KEYS:
                counts[SUMMARY_KEYS[status]] += 1
            pending = None

    if pending:
        raise ValueError(f'missing result for {"".join(pending)}')

    if len(tests) != int(total):
        raise ValueError(f'parsed {len(tests)} of {total} tests')

    reported = dict(re.findall(r'([a-z ]+)=(\d+)', details or ''))
    if counts != {name.strip(): int(count) for name, count in reported.items()}:
        raise ValueError('parsed statuses disagree with the unittest summary')
    if outcome != ('FAILED' if FAILURES.intersection(results.values()) else 'OK'):
        raise ValueError(f'parsed statuses disagree with unittest outcome {outcome}')

    print(f'{path.name}: {total} tests, exit code {exit_code}')
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('pinned_log', type=Path)
    parser.add_argument('pinned_exit', type=int)
    parser.add_argument('patched_log', type=Path)
    parser.add_argument('patched_exit', type=int)
    args = parser.parse_args()

    results = {}
    for label, log, exit_code in (('pinned', args.pinned_log, args.pinned_exit),
                                  ('patched', args.patched_log, args.patched_exit)):
        try:
            results[label] = read_results(log, exit_code)
        except (ValueError, OSError) as error:
            print(f'{label} run is invalid (exit code {exit_code}): {error}', file=sys.stderr)

    if len(results) != 2:
        return 1

    pinned, patched = results['pinned'], results['patched']
    regressions = []
    for name in sorted(pinned.keys() | patched.keys()):
        before, after = pinned.get(name, 'missing'), patched.get(name, 'missing')
        if before != after and (before == 'ok' or after in FAILURES):
            regressions.append(f'{name}: {before} -> {after}')

    if regressions:
        for regression in regressions:
            print(f'Regression: {regression}', file=sys.stderr)
        return 1
    print('No engine test regressions detected.')
    return 0


if __name__ == '__main__':
    sys.exit(main())
