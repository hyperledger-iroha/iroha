"""The command that opens Parliament, with a small chain in place of the four validators."""
import contextlib
import copy
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch

import taira_parliament_opening as o
import taira_race_steps as r

START, NOTICE, H = 1_800_000_000, 1800, 60
NETWORK = 'hash:' + 'AB' * 32 + '#0000'
COMMITTEE = [f'ee01a00f{number}' for number in range(1, 5)]
PING = ['tx', 'ping', '--msg', 'block']


def digest(*words):
    return hashlib.sha256(repr(words).encode()).hexdigest()


CHANGE = dict(network=NETWORK, root=dict(kind='Universal'), publish=[], predecessor=digest('old'), successor=digest('new'),
              qualification=digest('evidence'), effective_height=H, transitions=[])
ID = digest('change')


class Time:
    """A clock that only the chain and the waiting move."""
    def __init__(self):
        self.now = START

    def time(self):
        return self.now

    monotonic = time

    def sleep(self, seconds):
        assert seconds > 0
        self.now += seconds


class Chain:
    """The rule of the validators: the plan starts at exactly one block, with all confirmations and after the notice."""
    def __init__(self, height=40, sent=True):
        self.clock, self.height, self.status, self.confirmed = Time(), height, ('Scheduled', None), []
        self.known, self.calls, self.trouble, self.seats = sent, [], {}, {}

    def block(self, foreign=0):
        for _ in range(1 + foreign):
            self.clock.now += 4
            self.height += 1
            if self.known and self.status[0] == 'Scheduled' and self.height >= H:
                good = self.height == H and len(self.confirmed) == 4 and self.clock.now >= START + NOTICE
                self.status = ('Activated', H) if good else ('Lapsed', self.height)

    @property
    def selection(self):
        return CHANGE['successor'] if self.status[0] == 'Activated' else CHANGE['predecessor']

    def listing(self):
        kind, height = self.status
        old = dict(id_hex=digest('retire'), record=dict(change_set=dict(CHANGE, effective_height=20), status=dict(kind='Activated', content=22)))
        plan = dict(id_hex=ID, record=dict(
            change_set=CHANGE, status=dict(kind=kind) if height is None else dict(kind=kind, content=height), support_window_blocks=1,
            proposed_ms=START * 1000, approved_ms=START * 1000, notice=dict(blocks=1, ms=NOTICE * 1000, approval_cushion_ms=0),
            attestations=[dict(signature='00', attestation=dict(validator=key, change_set=ID, predecessor=CHANGE['predecessor'], successor=CHANGE['successor'])) for key in self.confirmed]))
        return dict(selection_id_hex=self.selection, committee=COMMITTEE[::-1], items=[old] + [plan] * self.known)

    def release(self):
        waiting = self.known and self.status[0] == 'Scheduled'
        return dict(release_digest_hex='ab' * 32, selection=dict(selection_id_hex=self.selection, supported=True),
                    scheduled=[dict(id_hex=ID, effective_height=H, unresolved=None, successor=dict(selection_id_hex=CHANGE['successor'], supported=True))] * waiting)

    def send(self, words, text):
        """The program with the client file of the clock account."""
        self.calls.append((self.height, words))
        if fault := self.trouble.get(words[1]):
            if answer := fault(self):
                return answer
        if words == PING:
            self.block()
        else:
            assert words == ['tx', 'stdin'] and json.loads(text) == [f'seat {seat}' for seat in range(4)], (words, text)
            self.confirmed = list(COMMITTEE)
            self.block()
        return 0, ''

    def pings(self):
        return [height for height, words in self.calls if words == PING]


class FakeHost(o.Host):
    """Everything of `Host` except the two ways to a validator."""
    def __init__(self, chain):
        super().__init__('/attempt', '/bin', 1)
        self.chain = chain

    def height(self, seat):
        return self.chain.trouble.get(('height', seat), lambda height: height)(self.chain.height), self.chain.trouble.get(('commit', seat), 'c' * 40)

    def ask(self, seat, *words):
        if words[:2] == ('--emit-instructions', 'ops'):
            assert words[1:] == ('ops', 'runtime', 'upgrade', 'attest', '--id', ID)
            if text := self.chain.trouble.get(('sign', seat)):
                return subprocess.CompletedProcess(words, 1, '', text() if callable(text) else text)
            return subprocess.CompletedProcess(words, 0, json.dumps([f'seat {seat}']), '')
        # The program knows no `runtime` without `ops`.
        assert words[:2] == ('ops', 'runtime'), words
        if words[2:] == ('upgrade', 'list'):
            name, value = 'list', self.chain.listing()
        elif words[2:] == ('release',):
            name, value = 'release', self.chain.release()
        else:
            assert words[2:] == ('upgrade', 'draft', '--addition', o.MODULE, '--effective-height', str(H), '--qualification', CHANGE['qualification']), words
            name, value = 'draft', CHANGE
        value = copy.deepcopy(value)
        if change := self.chain.trouble.get((name, seat)):
            change(value)
        return subprocess.CompletedProcess(words, 0, json.dumps(value), '')


class TestParliamentOpening(TestCase):
    def work(self, chain, roster=COMMITTEE):
        host = FakeHost(chain)
        work = o.Opening(lambda request: json.loads(json.dumps(host.answer(request))), CHANGE, list(roster), 5, Path('/iroha'), Path('/client'))

        def ask(*words, text=''):
            code, out = chain.send(list(words), text)
            return subprocess.CompletedProcess(words, code, '', out)
        work.ask = ask
        return work

    def drive(self, chain, work=None):
        self.said = io.StringIO()
        with patch.object(o, 'time', chain.clock), contextlib.redirect_stdout(self.said):
            (work or self.work(chain)).drive()

    def stops(self, chain, message, height, work=None):
        with self.assertRaisesRegex(ValueError, message):
            self.drive(chain, work)
        self.assertEqual((chain.height, chain.status[0] == 'Activated'), (height, False))

    def test_it_runs_to_the_start_block_and_not_one_further(self):
        chain = Chain()
        self.drive(chain)
        self.assertEqual((chain.status, chain.height), (('Activated', H), H))
        # One block with the confirmations, and then one small transaction for each block, each only after the one before.
        self.assertEqual(chain.calls[0], (40, ['tx', 'stdin']))
        self.assertEqual(chain.pings(), list(range(41, H)))
        said = self.said.getvalue()
        self.assertEqual(said.strip().splitlines()[-1], 'PARLIAMENT IS ON')
        self.assertLess(said.index('The notice runs for'), said.index('READY. Now the chain runs'))
        self.assertLess(said.index(f'0 left to block {H - 1}'), said.index(f'READY at block {H - 1}'))
        self.assertNotIn('NOT TRUE', said.split('READY.')[1])

    def test_it_goes_on_from_every_point_where_it_was_stopped(self):
        for height in (41, 50, H - 2, H - 1):
            chain = Chain(height)
            chain.confirmed = list(COMMITTEE)
            with self.subTest(height):
                self.drive(chain)
                self.assertEqual((chain.status, chain.height, chain.pings()), (('Activated', H), H, list(range(height, H))))
        # A second start after the end sends nothing.
        sent = len(chain.calls)
        self.drive(chain)
        self.assertEqual((len(chain.calls), chain.height), (sent, H))
        self.assertIn('PARLIAMENT IS ON', self.said.getvalue())

    def test_nothing_moves_before_everything_is_ready(self):
        for name, seat, change, message in (
                ('list', 2, lambda value: value.update(committee=COMMITTEE[:3] + ['ee01a00f9']), 'not sent'),
                ('list', 1, lambda value: value['items'][1]['record'].update(support_window_blocks=10_800), 'not sent'),
                ('list', 3, lambda value: value['items'][1]['record'].update(status=dict(kind='Cancelled', content=41)), 'not sent'),
                ('list', 0, lambda value: value['items'].append(dict(id_hex='00', record=dict(change_set=dict(CHANGE, effective_height=9999), status=dict(kind='Scheduled')))), 'not sent'),
                ('list', 0, lambda value: value['items'].pop(), 'does not stand exactly once at all four'),
                ('list', 1, lambda value: value['items'].append(value['items'][1]), 'does not stand exactly once at all four'),
                ('release', 3, lambda value: value['scheduled'][0]['successor'].update(supported=False), 'not sent'),
                ('release', 3, lambda value: value['scheduled'].clear(), 'not sent'),
                ('release', 0, lambda value: value['selection'].update(supported=False), 'not sent'),
                ('release', 1, lambda value: value.update(release_digest_hex='cd' * 32), 'not sent')):
            chain = Chain()
            chain.trouble[name, seat] = change
            with self.subTest(name=name, seat=seat, message=message):
                self.stops(chain, message, 40)
                self.assertEqual(chain.calls, [])
        chain = Chain()
        chain.trouble['commit', 2] = 'd' * 40
        self.stops(chain, 'not sent', 40)
        chain = Chain(sent=False)
        self.stops(chain, 'Send the signed plan first', 40)
        # The four keys that signed the plan are others than the four that vote now.
        chain = Chain()
        self.stops(chain, 'not sent', 40, self.work(chain, COMMITTEE[:3] + ['ee01a00f9']))

    def test_a_validator_that_does_not_sign_stops_it_before_anything_is_sent(self):
        chain = Chain()
        chain.trouble['sign', 3] = 'this node is not in the committee'
        self.stops(chain, 'validator 4 does not sign: this node is not in the committee', 40)
        self.assertEqual(chain.calls, [])
        # One that is not done with its own check is asked again.
        chain, asked = Chain(), []

        def busy():
            asked.append(chain.height)
            if len(asked) == 3:
                del chain.trouble['sign', 1]
            body = json.dumps(dict(code=r.ASK_AGAIN, message='retry'))
            return json.dumps(dict(error=dict(exit_code=1, kind='command', message='operation failed', causes=[f'Failed to attest runtime upgrade: 503 Service Unavailable {body}'])))
        chain.trouble['sign', 1] = busy
        self.drive(chain)
        self.assertEqual((asked, chain.status), ([40] * 3, ('Activated', H)))

    def test_confirmations_that_would_come_too_late_are_not_sent(self):
        chain = Chain(H - 1)
        self.stops(chain, 'would only come with the start block', H - 1)
        self.assertEqual(chain.calls, [])
        chain = Chain(H - 2)
        chain.clock.now += NOTICE + 100
        self.drive(chain)
        self.assertEqual((chain.status, chain.pings()), (('Activated', H), [H - 1]))

    def test_lost_confirmations_stop_it_before_the_chain_moves(self):
        chain = Chain()
        chain.trouble['stdin'] = lambda chain: (1, 'insufficient funds')
        self.stops(chain, 'the confirmations are not on the ledger. Their transaction: insufficient funds', 40)
        self.assertEqual(chain.pings(), [])

    def test_a_foreign_block_stops_it_and_the_next_start_goes_on(self):
        chain = Chain()
        chain.trouble['ping'] = lambda chain: chain.block() if chain.height == 50 else None
        self.stops(chain, 'from block 50 to 52 with one small transaction, so somebody else sends too', 52)
        chain.trouble.clear()
        self.drive(chain)
        self.assertEqual((chain.status, chain.height), (('Activated', H), H))

    def test_a_change_during_the_notice_stops_it_before_the_first_small_transaction(self):
        chain = Chain()

        def late(value):
            if chain.clock.now >= START + NOTICE:
                value['scheduled'][0]['successor']['supported'] = False
        chain.trouble['release', 0] = late
        self.stops(chain, 'the chain was not moved', 41)
        self.assertEqual(chain.pings(), [])

    def test_ready_names_what_is_missing(self):
        for confirmed, later, missing in (
                (COMMITTEE, NOTICE + 60, []), (COMMITTEE, NOTICE + 59, ['the notice has passed. It needs 1 more minutes']), (COMMITTEE, 0, ['the notice has passed. It needs 31 more minutes']),
                (COMMITTEE[:3], NOTICE + 60, ['all four show the confirmations of all four']), (COMMITTEE[:3] + ['ee01a00f9'], NOTICE + 60, ['all four show the confirmations of all four'])):
            chain = Chain()
            chain.confirmed, chain.clock.now = list(confirmed), START + later
            with self.subTest(confirmed=confirmed, later=later), patch.object(o, 'time', chain.clock):
                self.assertEqual([text for good, text in self.work(chain).ready() if not good], missing)
        # A confirmation of another plan does not count, and one validator that does not show it is enough.
        for field in ('change_set', 'predecessor', 'successor'):
            chain = Chain()
            chain.confirmed, chain.clock.now = list(COMMITTEE), START + NOTICE + 60
            chain.trouble['list', 2] = lambda value: value['items'][1]['record']['attestations'][0]['attestation'].update({field: digest('other')})
            with self.subTest(field), patch.object(o, 'time', chain.clock):
                self.assertEqual([text for good, text in self.work(chain).ready() if not good], ['all four show the confirmations of all four'])

    def test_a_change_on_the_way_stops_it_one_block_before_the_start(self):
        chain = Chain()

        def late(value):
            if chain.height == H - 1:
                value['scheduled'][0]['successor']['supported'] = False
        chain.trouble['release', 2] = late
        self.stops(chain, f'the transaction for the start block {H} was not sent', H - 1)
        chain.trouble.clear()
        self.drive(chain)
        self.assertEqual((chain.status, chain.height), (('Activated', H), H))

    def test_no_block_or_a_validator_behind_stops_it(self):
        chain = Chain()
        chain.trouble['ping'] = lambda chain: (1, 'connection refused')
        self.stops(chain, 'no new block at all four validators within 180 seconds after block 41. .*connection refused', 41)
        # The answer got lost, and the block is there.
        chain = Chain()
        chain.trouble['ping'] = lambda chain: (chain.block(), (1, 'timeout'))[1]
        self.drive(chain)
        self.assertEqual((chain.status, chain.height), (('Activated', H), H))
        chain = Chain()
        chain.trouble['height', 1] = lambda height: min(height, 45)
        self.stops(chain, 'no new block at all four validators within 180 seconds after block 45', 46)

    def test_a_plan_that_was_refused_at_its_block_is_said_so(self):
        chain = Chain()
        block = chain.block

        def refuse():
            block()
            if chain.height == H:
                chain.status = ('Lapsed', H)
        chain.block = refuse
        self.stops(chain, 'PARLIAMENT IS NOT ON', H)
        self.assertIn('STOP, NOT TRUE  all four show the start at block 60', self.said.getvalue())
        self.assertNotIn('PARLIAMENT IS ON', self.said.getvalue())

    def check(self, chain):
        with contextlib.redirect_stdout(io.StringIO()) as said, patch.object(o, 'start', lambda args: (self.work(chain), NETWORK)):
            return o.check(None), said.getvalue()

    def test_check_allows_the_sending_only_if_all_is_well(self):
        code, said = self.check(Chain(sent=False))
        self.assertEqual(code, 0)
        self.assertIn('SEND NOW, but only with the yes that the owner gave to this opening', said)
        self.assertEqual(self.check(Chain(H - 5, sent=False))[0], 0)
        for message, chain in dict(
                {'4 blocks are left': Chain(H - 4, sent=False), 'this plan was never sent': Chain()},
                **{'each validator drafts exactly this plan by itself': Chain(sent=False), 'all four run the same program': Chain(sent=False), 'no other step is waiting': Chain(sent=False)}).items():
            if 'drafts' in message:
                chain.trouble['draft', 3] = lambda value: value.update(publish=['other'])
            if 'program' in message:
                chain.trouble['commit', 0] = 'd' * 40
            if 'waiting' in message:
                chain.trouble['list', 1] = lambda value: value['items'][0]['record'].update(status=dict(kind='Scheduled'))
            with self.subTest(message):
                code, said = self.check(chain)
                self.assertEqual(code, 1)
                self.assertRegex(said, f'STOP, NOT TRUE  {message}')
                self.assertTrue(said.strip().endswith('DO NOT SEND'), said)
                self.assertNotIn('SEND NOW', said)

    def test_the_plan_file_is_read_as_it_is_signed(self):
        with TemporaryDirectory() as folder:
            folder = Path(folder)
            good = dict(change_set='change.json', roster='roster.json', blocks=7)
            for name, value in (('change.json', CHANGE), ('roster.json', COMMITTEE), ('plan.json', good)):
                (folder / name).write_text(json.dumps(value))
            self.assertEqual(o.read_plan(folder / 'plan.json'), (CHANGE, COMMITTEE, 7))
            (folder / 'plan.json').write_text(json.dumps(dict(change_set='change.json', roster='roster.json')))
            self.assertEqual(o.read_plan(folder / 'plan.json')[2], 5)
            (folder / 'plan.json').write_text(json.dumps(dict(good, blocks=3)))
            self.assertEqual(o.read_plan(folder / 'plan.json')[2], 3)
            (folder / 'plan.json').write_text(json.dumps(dict(good, blocks=2)))
            self.assertRaisesRegex(ValueError, 'at least 3 blocks', o.read_plan, folder / 'plan.json')
            (folder / 'plan.json').write_text(json.dumps(good))
            (folder / 'roster.json').write_text(json.dumps(COMMITTEE[:3] * 2))
            self.assertRaisesRegex(ValueError, 'four voting keys', o.read_plan, folder / 'plan.json')

    def test_the_question_reaches_the_validators_as_text(self):
        """Both files travel over the standard input of another Python and work there."""
        with TemporaryDirectory() as folder:
            ask = o._ask_host([sys.executable, '-I', '-'], dict(attempt=folder, bin_dir=folder, base_port=1))
            self.assertRaisesRegex(ValueError, 'peer0.toml', ask, dict(do='facts'))
            self.assertRaisesRegex(ValueError, 'validator 1 gives no usable answer', ask, dict(do='opening', change=CHANGE))
