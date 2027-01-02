"""The local rehearsal as a command, up to the one-time keys of its first network. The native programs are simulated."""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from unittest import TestCase, main

import taira_deploy_genesis as g
import taira_local_rehearsal as r

VOTERS = ['ee01a00f' + digit * 3904 for digit in '3142']
# The founding script of a release, with the one step that takes long and nothing else.
SCRIPT = f"""import sys
sys.dont_write_bytecode = True
sys.path.append({str(r.SCRIPTS)!r})
exec(compile(open({g.__file__!r}).read(), {g.__file__!r}, 'exec'))
def _generate(output, programs, _api, _p2p, operator):
    (output / 'operator').write_text(operator)
    (output / 'clock').write_text(CLOCK_KEY)
    (output / 'steps').write_text(str([height for _, height, _ in _race_steps()]))
    _enroll(output, programs / 'kagami', {VOTERS!r})
"""
OPERATOR = 'ed0120' + '5C' * 32
# Makes the operator's key at once. For the one-time keys it writes down its process and its arguments, and then works for two minutes.
PROGRAM = f"""#!/bin/sh
if [ "$1" = keys ]; then mkdir "$5" && echo {OPERATOR} > "$5/public.key"; exit; fi
echo "$$ $*" > "$4.new" && mv "$4.new" "$4.call"
exec sleep 120
"""


def alive(process):
    try:
        os.kill(process, 0)
    except ProcessLookupError:
        return False
    return True


class TestRehearsal(TestCase):
    def rehearse(self, end, *options, case='replacement'):
        """Run the command until `end` stops it while all four programs are busy."""
        with TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            for name in ('bin', 'scripts'):
                (root / name).mkdir()
            for name in r.PROGRAMS:
                (root / 'bin' / name).write_text(PROGRAM)
            (root / 'scripts/taira_deploy_genesis.py').write_text(SCRIPT)
            shutil.copy(r.__file__, root / 'scripts')
            shutil.copytree(r.SCRIPTS / 'sccp_reference', root / 'scripts/sccp_reference')
            for validator in '1234':
                (root / 'stores' / validator / 'storage').mkdir(parents=True)
            needs = ('--stores', root / 'stores') if case == 'pre-cutover' else ('--former-bin', root / 'bin')
            command = subprocess.Popen(
                [sys.executable, '-I', '-B', root / 'scripts' / Path(r.__file__).name, case, *needs, '--candidate-bin', root / 'bin',
                 '--run', root / 'run', '--keep', *options], stdout=subprocess.PIPE, text=True,
                # A shell starts its background jobs with Ctrl-C ignored, and this suite may be one.
                preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL))
            deadline, calls = time.monotonic() + 60, []
            try:
                while len(calls) < r.founding.XMSS_AT_ONCE:
                    self.assertIsNone(command.poll())
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(0.05)
                    calls = [path.read_text().split() for path in (root / 'run').glob('found/xmss/*/*.call')]
                self.assertEqual((root / 'run/found/operator').read_text(), OPERATOR)
                self.assertEqual((root / 'run/found/clock').read_text(), OPERATOR)    # The program makes only this key.
                self.assertTrue((root / 'run/clock/public.key').is_file())
                self.assertEqual((root / 'run/found/steps').read_text(), '[26, 50, 74, 98, 122, 146]')
                end(command)
                shown, _ = command.communicate(timeout=60)
                self.assertEqual([call for call in calls if alive(int(call[0]))], [])
            finally:
                command.kill()
                command.communicate()
                for process, *_ in calls:
                    if alive(int(process)):
                        os.kill(int(process), signal.SIGKILL)
            self.assertEqual(command.returncode, 1)
            self.assertEqual([call[1:3] + call[-2:] for call in calls], [['xmss', 'enroll', '--tree-depth', '16']] * r.founding.XMSS_AT_ONCE)
            self.assertIn('\nopen: The one-time keys (XMSS) had depth 16 in place of 24. '
                          'This run proves nothing about the duration of a founding.\n', shown)
            return json.loads((root / 'run/evidence.json').read_text())['failure']

    def test_an_interruption_ends_the_four_programs(self):
        for number in (signal.SIGINT, signal.SIGTERM):
            with self.subTest(number):
                self.assertRegex(self.rehearse(lambda command: command.send_signal(number)), '^KeyboardInterrupt')

    def test_every_case_founds_with_an_operator(self):
        for case in ('update', 'pre-cutover'):
            with self.subTest(case):
                self.assertRegex(self.rehearse(subprocess.Popen.terminate, case=case), '^KeyboardInterrupt')

    def test_its_own_time_limit_ends_the_four_programs(self):
        self.assertRegex(self.rehearse(lambda _: None, '--patience', '0.02'), '^TimeoutExpired.*timed out after 12')


if __name__ == '__main__':
    main()
