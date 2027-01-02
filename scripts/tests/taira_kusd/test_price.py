"""The price command, with a small program in place of `iroha` that keeps the parameter in a file."""
import contextlib
import io
import json
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch

import taira_price as p
from taira_constants import CHAIN_ID
from taira_deploy_genesis import FEES
import taira_update_guest as guest

NETWORK = guest.REPLACEABLE_TAIRA
OTHER = dict(fee_asset_id='xor', fee_sink_account_id='sink', sponsor_vault_custody_account_id='vault', successful_claim_fee_exempt_authorities=[])
# It writes down every call. `fault` is one word that makes it fail in one way.
PROGRAM = r'''#!%s -I
import json, sys
from pathlib import Path
root = Path(%r)
words, fault = sys.argv[1:], (root / 'fault').read_text()
text = sys.stdin.read()
with (root / 'calls').open('a') as out:
    out.write(json.dumps([words, text]) + '\n')
ledger = root / 'ledger.json'
if words[-3:] == ['parameter', 'list', 'all']:
    if fault == 'silent':
        print('connection refused', file=sys.stderr)
        sys.exit(1)
    print(ledger.read_text())
elif words[-2:] == ['parameter', 'set']:
    value = json.loads(text)
    if fault == 'unknown':
        print('error: no such form', file=sys.stderr)
        sys.exit(2)
    if '--emit-instructions' in words:
        print('["AAAA"]')
        sys.exit(0)
    if fault == 'refused':
        print('error: CanSetParameters is missing', file=sys.stderr)
        sys.exit(1)
    if fault == 'somebody':
        value['Custom']['payload']['base_fee'] = '7'
    if fault != 'lost':
        found = json.loads(ledger.read_text())
        found['custom'][value['Custom']['id']] = value['Custom']
        ledger.write_text(json.dumps(found))
    if fault in ('answer', 'lost'):
        print('error: no answer in time', file=sys.stderr)
        sys.exit(1)
else:
    sys.exit(64)
'''


class TestPrice(TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.iroha, self.client = self.root / 'iroha', self.root / 'client.toml'
        self.iroha.write_text(PROGRAM % (sys.executable, str(self.root)))
        self.iroha.chmod(0o755)
        (self.root / 'network').write_text(NETWORK + '\n')
        self.write()
        self.ledger('races')
        self.fault()

    def write(self, **values):
        config = dict(chain=CHAIN_ID, network_id_file='network', torii_url='http://127.0.0.1:25880/') | values
        self.client.write_text(''.join(f'{name} = "{value}"\n' for name, value in config.items() if value) + '[account]\nprivate_key = "TOPSECRET"\n')

    def ledger(self, choice='races', **values):
        entry = dict(id=p.NAME, payload={**OTHER, **FEES[choice]} | values)
        (self.root / 'ledger.json').write_text(json.dumps(dict(sumeragi={}, custom={'other_v1': dict(id='other_v1', payload=1), p.NAME: entry})))

    def fault(self, word=''):
        (self.root / 'fault').write_text(word)
        (self.root / 'calls').write_text('')

    def payload(self):
        return json.loads((self.root / 'ledger.json').read_text())['custom'][p.NAME]['payload']

    def calls(self):
        return [json.loads(line) for line in (self.root / 'calls').read_text().splitlines()]

    def run_it(self, *words, code=0):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(p.main(['--client', str(self.client), '--iroha', str(self.iroha), *words]), code, out.getvalue() + err.getvalue())
        self.assertNotIn('TOPSECRET', out.getvalue() + err.getvalue())
        return out.getvalue() if not code else err.getvalue()

    def sent(self):
        return [words for words, _ in self.calls() if words[-1] == 'set' and '--emit-instructions' not in words]

    def test_without_send_nothing_changes(self):
        before = (self.root / 'ledger.json').read_bytes()
        text = self.run_it()
        self.assertEqual((self.root / 'ledger.json').read_bytes(), before)
        self.assertEqual(self.sent(), [])
        self.assertIn(f"NOTHING WAS SENT. The same command with these words at the end sends it:\n  --send --network '{NETWORK}'", text)
        self.assertIn(NETWORK, text)
        self.assertRegex(text, r'per byte +0 +0\.000182465\n')
        self.assertRegex(text, r'per instruction +0\.0001 +0\n')
        # 524,288 bytes at 0.000182465 and 1,000 units at 0.000000051.
        self.assertRegex(text, r'one of 524,288 bytes +0\.000105 +95\.66426092\n')
        for part in ('pay at most 0.0125 XOR for one action', 'time limits go on.', 'Close the entry to new races first.', 'can be paid out later', 'The notes for operators say more.'):
            self.assertIn(part, text)

    def test_send_writes_all_four_prices_and_nothing_else(self):
        text = self.run_it('--send', '--network', NETWORK)
        self.assertIn('The new prices are on the ledger.', text)
        self.assertEqual(self.payload(), {**OTHER, **FEES['bytes']})
        self.assertEqual(self.sent(), [['--machine', '--config', str(self.client), '--fee-payer', 'authority', 'ledger', 'parameter', 'set']])
        # The program checked the same text before.
        (first, tried), (second, real) = [(words, text) for words, text in self.calls() if words[-1] == 'set']
        self.assertIn('--emit-instructions', first)
        self.assertEqual(tried, real)
        self.assertEqual(json.loads(real), {'Custom': dict(id=p.NAME, payload={**OTHER, **FEES['bytes']})})
        # Again is harmless, and back is the same command.
        self.fault()
        self.assertIn('The network has these prices already. Nothing was sent.', self.run_it('--send', '--network', NETWORK))
        self.assertEqual(self.sent(), [])
        text = self.run_it('--fees', 'races', '--send', '--network', NETWORK)
        self.assertEqual(self.payload(), {**OTHER, **FEES['races']})
        self.assertNotIn('Races while this price holds', text)

    def test_other_prices_are_shown_and_replaced_as_a_whole(self):
        self.ledger(base_fee='3', per_byte_fee='0.5')
        text = self.run_it('--send', '--network', NETWORK)
        self.assertRegex(text, r'per transaction +3 +0\n')
        self.assertEqual(self.payload(), {**OTHER, **FEES['bytes']})

    def test_send_names_its_network(self):
        for words in (('--send',), ('--send', '--network', NETWORK[:-1] + '3'), ('--send', '--network', '')):
            with self.subTest(words):
                self.fault()
                self.assertIn(f'--send needs --network {NETWORK}', self.run_it(*words, code=1))
                self.assertEqual(self.calls(), [])

    def test_a_client_file_of_something_else_is_refused(self):
        for values in (dict(chain='other'), dict(chain=''), dict(network_id_file=''), dict(network_id_file='missing'), dict(network_id='hash:1#2'), dict(torii_url='')):
            with self.subTest(values):
                self.write(**values)
                self.assertIn('the client file', self.run_it(code=1))
                self.assertEqual(self.calls(), [])
        self.client.unlink()
        self.assertIn('cannot use the client file', self.run_it(code=1))
        self.write(network_id_file='', network_id=NETWORK)
        self.run_it()

    def test_fees_of_an_unknown_form_are_not_touched(self):
        good = json.loads((self.root / 'ledger.json').read_text())
        def broken(change):
            value = json.loads(json.dumps(good))
            change(value)
            return json.dumps(value)
        fees = lambda value: value['custom'][p.NAME]
        for text in ('', '[]', 'null', '{}', broken(lambda v: v['custom'].pop(p.NAME)), broken(lambda v: fees(v).update(more=1)), broken(lambda v: fees(v).update(id='other')),
                     broken(lambda v: fees(v)['payload'].pop('base_fee')), broken(lambda v: fees(v)['payload'].update(base_fee='x')),
                     broken(lambda v: fees(v)['payload'].update(base_fee='-1')), broken(lambda v: fees(v)['payload'].update(base_fee='NaN')),
                     broken(lambda v: fees(v).update(payload=None))):
            with self.subTest(text[:60]):
                (self.root / 'ledger.json').write_text(text)
                self.fault()
                self.assertIn('no fees in the form that this release knows', self.run_it('--send', '--network', NETWORK, code=1))
                self.assertEqual(self.sent(), [])

    def test_only_the_ledger_says_whether_it_worked(self):
        for fault, code, says in (('silent', 1, 'cannot read the parameters of the network: connection refused'),
                                  ('unknown', 1, 'the program does not accept the new prices: error: no such form'),
                                  ('refused', 1, 'the old prices still count.*CanSetParameters is missing'), ('lost', 1, 'the old prices still count'),
                                  ('somebody', 1, 'somebody else has changed the fees'), ('answer', 0, 'The new prices are on the ledger')):
            with self.subTest(fault):
                self.ledger('races')
                self.fault(fault)
                self.assertRegex(self.run_it('--send', '--network', NETWORK, code=code), says)
                self.assertEqual(len(self.sent()), 0 if fault in ('silent', 'unknown') else 1)
                self.assertEqual(self.payload()['per_byte_fee'], FEES['bytes' if fault in ('somebody', 'answer') else 'races']['per_byte_fee'])

    def test_a_program_that_hangs_leaves_the_question_open(self):
        with patch.object(p.subprocess, 'run', side_effect=subprocess.TimeoutExpired(['iroha', 'TOPSECRET'], 1)):
            text = self.run_it('--send', '--network', NETWORK, code=1)
        self.assertIn('did not answer in time', text)
        self.assertIn('Run the command without --send to see which prices count now', text)

    def test_the_limit_of_the_wallet_is_that_of_the_program(self):
        source = Path(p.__file__).resolve().parents[1] / 'crates/iroha_data_model/src/nexus/stock_race_fees.rs'
        self.assertEqual(re.findall(r'STOCK_RACE_FEE_CAP: &str = "([^"]+)"', source.read_text()), [str(p.RACE_CAP)])
        # The reason for the text on races.
        fees = {**OTHER, **FEES['bytes']}
        self.assertGreater(p.cost(fees, 1_000, 1, 0), p.RACE_CAP)
