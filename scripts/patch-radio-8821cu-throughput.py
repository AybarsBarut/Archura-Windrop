# RTL8821CU throughput fixes for the winawdl radio daemon.
# Runs AFTER patch-radio-8821cu.py and patch-radio-c821.py in build-radio-rtl.ps1.
#
# The patch it applies:
# - decline an ADDBA request (status 37) when the card has no receive-side
#   Block Ack responder, instead of leaving the iPhone repeating requests;
# - cap how often a peer-ended Block Ack session is renewed, with a quiet
#   period restoring the allowance, so DELBA/ADDBA does not run per burst;
# - use 62 hardware retries for the RTL8821CU high-throughput VHT rate
#   (7 are exhausted inside the iPhone's 100-600 ms AWDL pauses).
#
# Idempotent; exits with an error when the source no longer matches.
import os
import pathlib
import subprocess
import sys
import tempfile

root = pathlib.Path(sys.argv[1])
repo = pathlib.Path(__file__).resolve().parent
patch = repo / 'patches' / 'winawdl-radio-8821cu-throughput.patch'
session = root / 'radio' / 'outgoing_session.h'
if 'kMostRenewals' in session.read_text(encoding='utf-8'):
    print('winawdl radio: RTL8821CU throughput fixes already applied')
    sys.exit(0)
if not patch.exists():
    sys.exit('winawdl radio throughput patch missing: ' + str(patch))
env = dict(os.environ)
env['GIT_CEILING_DIRECTORIES'] = str(root.parent.resolve())
# A Windows checkout converts the .patch to CRLF (core.autocrlf=true) while
# some winawdl files stay LF, so exact context matching fails.  Apply an
# LF-normalized copy of the patch instead.
lf_patch = patch.read_bytes().replace(b'\r\n', b'\n')
with tempfile.TemporaryDirectory() as td:
    lf_path = pathlib.Path(td) / patch.name
    lf_path.write_bytes(lf_patch)
    check = subprocess.run(['git', '-C', str(root), 'apply', '--check', str(lf_path)],
                           capture_output=True, text=True, env=env)
    if check.returncode != 0:
        sys.exit('winawdl radio throughput patch does not apply: ' + (check.stderr or check.stdout))
    done = subprocess.run(['git', '-C', str(root), 'apply', str(lf_path)],
                          capture_output=True, text=True, env=env)
    if done.returncode != 0:
        sys.exit('winawdl radio throughput patch failed: ' + (done.stderr or done.stdout))
print('winawdl radio: applied RTL8821CU throughput fixes (BA decline, DELBA renewals, 62 retries)')
