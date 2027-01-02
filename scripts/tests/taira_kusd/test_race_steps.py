"""The command for the steps after block 1, with a small chain in place of the four validators."""
import contextlib
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
from unittest import TestCase
from unittest.mock import patch

from taira_constants import CHAIN_ID
import taira_deploy_genesis as founding
import taira_race_steps as r
import taira_update_guest as guest

NETWORK = guest.REPLACEABLE_TAIRA
COMMIT = 'c' * 40
CLOCK, ONBOARDING, FAUCET, CANARY = 'clock', 'onboarding', 'faucet', 'canary'
START = 1_800_000_000
WINDOW, NOTICE = 10_800, 1_800


def digest(*words):
    return hashlib.sha256(repr(words).encode()).hexdigest()


def planned(names_and_heights):
    """Steps as `run` takes them from genesis. Each begins with the result of the one before."""
    before, rows = digest('foundation'), []
    for name, height in names_and_heights:
        rows.append(dict(name=name, predecessor=before, successor=digest('selection', name), qualification=digest('evidence', name), effective_height=height))
        before = rows[-1]['successor']
    return rows


SIX = planned([(name, height) for name, height, _ in founding.RACE_STEPS])


class Time:
    """A clock that only the chain and the waiting move."""
    def __init__(self):
        self.now = START

    def time(self):
        return self.now

    def monotonic(self):
        return self.now

    def sleep(self, seconds):
        assert seconds >= 0
        self.now += seconds


class Chain:
    """What the four validators do with the steps, as far as the command can see it."""
    def __init__(self, steps=SIX, height=8, moves=4):
        self.steps, self.clock, self.moves = steps, Time(), moves
        self.move, self.state, self.since = digest('move'), 'Absent', None
        self.status = {row['name']: ('Scheduled', None) for row in steps}
        self.support = {row['name']: [] for row in steps}
        self.selection = steps[0]['predecessor']
        self.blocks = [[]]
        self.calls, self.signed, self.trouble, self.kinds = [], [], {}, {}
        self.committee = [f'ee01a00f{number}' for number in range(1, 5)]
        for authority in [ONBOARDING, FAUCET, CANARY, CANARY] * 9:
            if self.height < height:
                self.block(authority)

    @property
    def height(self):
        return len(self.blocks)

    def id(self, row):
        return digest('change', row['name'], NETWORK)

    def block(self, *authorities, instructions=()):
        self.clock.now += 4
        height = self.height + 1
        waiting = False
        for row in self.steps:
            name, due = row['name'], row['effective_height'] <= height
            if self.status[name][0] != 'Scheduled' or not due or waiting:
                continue
            ready = len(self.support[name]) == 4 and self.clock.now >= START + NOTICE
            if not ready or self.selection != row['predecessor']:
                waiting = True
                continue
            # A step with every confirmation that cannot become active at its height is over.
            if name in r.MOVES and self.state != dict(race_cutover='Complete', retire='Drained')[name]:
                self.status[name] = ('Lapsed', height)
                continue
            self.status[name], self.selection = ('Activated', height), row['successor']
            if name in ('start', 'race_cutover'):
                self.state, self.since = dict(start='Running', race_cutover='CutOver')[name], height
        for name, frames in instructions:
            self.support[name] = frames
        if self.state in ('Running', 'CutOver') and height - self.since >= self.moves:
            self.state, self.since = dict(Running='Complete', CutOver='Drained')[self.state], height
        self.blocks.append([(authority, digest('transaction', height, place)) for place, authority in enumerate(authorities)])

    def listing(self):
        def item(row):
            kind, height = self.status[row['name']]
            ids = [digest('definition', row['name'])] + [self.move] * (row['name'] in ('start', 'race_cutover', 'retire'))
            return dict(id_hex=self.id(row), record=dict(
                change_set=dict(network=NETWORK, root=dict(kind='Universal'), publish=[], transitions=[dict(kind='Activate', content=one) for one in ids],
                                **{name: row[name] for name in r.FIELDS}),
                status=dict(kind=kind) if height is None else dict(kind=kind, content=height), proposed_ms=START * 1000, approved_ms=START * 1000, approved_height=1,
                notice=dict(blocks=1, ms=NOTICE * 1000, approval_cushion_ms=0), support_window_blocks=WINDOW,
                attestations=[dict(attestation=dict(validator=key, change_set=self.id(row), predecessor=row['predecessor'], successor=row['successor']), signature='00')
                              for key in self.support[row['name']]]))
        return dict(selection_id_hex=self.selection, selection={}, committee=self.committee, items=[item(row) for row in self.steps])

    def attest(self, seat, change):
        """A validator's answer: one instruction, or why it does not sign."""
        row, = [row for row in self.steps if self.id(row) == change]
        name, height = row['name'], self.since if self.state not in ('Absent', 'Running') else '-'
        if text := self.trouble.get(('sign', name, seat)):
            return None, text(self) if callable(text) else text
        if self.selection != row['predecessor']:
            return None, f'migration_predecessor_mismatch migration={self.move}'
        if name in r.MOVES and self.state != dict(race_cutover='Complete', retire='Drained')[name]:
            return None, f'migration_not_ready migration={self.move} status={self.state} height={height}'
        self.signed.append((self.height, seat, name))
        return f'{name}/{seat}', None

    def send(self, words, text=''):
        """The program with the client file of the clock account."""
        self.calls.append((self.height, words, text))
        if words[0] == 'explorer':
            transactions = [dict(authority=authority, hash='hash:' + one.upper() + '#0000', block=height, created_at='', executable='Instructions', status='Committed')
                            for height, block in enumerate(self.blocks, 1) for authority, one in block]
            blocks = [dict(height=height, hash=digest(height), transactions_total=len(block), transactions_rejected=0,
                           transactions_hash=r.block_root([one for _, one in block]).upper() if block else None) for height, block in enumerate(self.blocks, 1)]
            instructions = [dict(authority=row['authority'], block=row['block'], index=at, transaction_hash=row['hash'], box=dict(wire_id=kind, instruction={}))
                            for row in transactions for at, kind in enumerate(self.kinds.get(row['authority'], ['iroha.log']))]
            items = dict(blocks=blocks, transactions=transactions, instructions=instructions)[words[1]]
            if change := self.trouble.get(words[1]):
                items = change(items)
            # As the real explorer: a page that reaches block 1 together with many other blocks needs too much memory.
            page = int(words[words.index('--limit') + 1]) if '--limit' in words else 100
            if words[1] != 'blocks' and min(page, len(self.blocks) - 1) > 22:
                return 1, json.dumps(dict(error=dict(causes=['returned HTTP 429: query_validation_failed: Reached the limit of parallel queries.'])))
            return 0, json.dumps(dict(items=items[::-1], next_cursor=None))
        assert words[:2] == ['--fee-payer', 'authority'], words
        if fault := self.trouble.get(words[3]):
            return fault(self, text)
        if words[3] == 'ping':
            self.block(CLOCK)
            return 0, '{}'
        assert words[2:] == ['tx', 'stdin'], words
        frames = [frame.split('/') for frame in json.loads(text)]
        assert [seat for _, seat in frames] == ['0', '1', '2', '3'] and len({name for name, _ in frames}) == 1, frames
        self.block(CLOCK, instructions=[(frames[0][0], self.committee)])
        return 0, '{}'

    def sent(self, name='stdin'):
        return [(height, text) for height, words, text in self.calls if name in words]


class FakeHost(r.Host):
    """Everything of `Host` except the two ways to a validator."""
    def __init__(self, chain):
        super().__init__('/attempt', '/bin', 1)
        self.chain = chain
        self.listings = {}

    def height(self, seat):
        change = self.chain.trouble.get(('height', seat), lambda height: height)
        return change(self.chain.height), self.chain.trouble.get(('commit', seat), COMMIT)

    def ask(self, seat, *words):
        if words[-2] == '--id':
            assert words[:-1] == ('--emit-instructions', 'ops', 'runtime', 'upgrade', 'attest', '--id')
            frame, refused = self.chain.attest(seat, words[-1])
            # The CLI carries the HTTP response body as JSON inside the error message or a cause.
            deferred = refused and refused.startswith('transaction_admission_deferred: ')
            status = '503 Service Unavailable' if deferred else '400 Bad Request'
            code = 'transaction_admission_deferred' if deferred else 'query_validation_failed'
            body = json.dumps(dict(code=code, message=refused))
            detail = f'Failed to attest runtime upgrade: {status} {body}'
            long = json.dumps(dict(error=dict(exit_code=1, kind='command', message='operation failed' if seat else detail,
                                              causes=[detail] if seat else [])))
            return subprocess.CompletedProcess(words, 0 if frame else 1, json.dumps([frame]) if frame else '', '' if frame else long)
        if words[-1] == 'list':
            value = self.chain.listing()
        else:
            # Use this seat's view, including when one validator is catching up.
            listing = self.listings[seat]
            scheduled, kinds = [], {item['id_hex']: item['record']['status']['kind'] for item in listing['items']}
            engine = next((row for row in self.chain.steps if row['name'] == 'lifecycle'), None)
            for item in listing['items']:
                change = item['record']['change_set']
                if item['record']['status']['kind'] == 'Scheduled':
                    # As the real program answered in the founding trial of 2 January 2027.
                    if engine and kinds.get(self.chain.id(engine)) == 'Scheduled' and change['effective_height'] > engine['effective_height']:
                        scheduled.append(dict(id_hex=item['id_hex'], effective_height=change['effective_height'], successor=None,
                                              unresolved='Iroha invariant violation: runtime transition requires unimplemented migration execution'))
                        continue
                    scheduled.append(dict(id_hex=item['id_hex'], effective_height=change['effective_height'],
                                          successor=dict(selection_id_hex=change['successor'], supported=True), unresolved=None))
            value = dict(release_digest_hex='ab' * 32, scheduled=scheduled,
                         selection=dict(selection_id_hex=listing['selection_id_hex'], supported=True))
        if change := self.chain.trouble.get((words[-1], seat)):
            value = change(value)
        if words[-1] == 'list':
            self.listings[seat] = value
        return subprocess.CompletedProcess(words, 0, json.dumps(value), '')


class TestRaceSteps(TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def work(self, chain, output='race-steps.json'):
        host = FakeHost(chain)
        work = r.Steps(lambda request, **kwargs: json.loads(json.dumps(host.answer(request))), Path('/iroha'), Path('/client'),
                       {CLOCK, ONBOARDING, FAUCET, CANARY}, chain.steps, NETWORK, chain.steps[0]['predecessor'], self.root / output)

        def ask(*words, text='', timeout=360):
            code, out = chain.send(list(words), text)
            return subprocess.CompletedProcess(words, code, out if code == 0 else '', out if code else '')
        work.ask = ask
        return work

    def drive(self, chain, work=None):
        self.said = io.StringIO()
        with patch.object(r, 'time', chain.clock), contextlib.redirect_stdout(self.said):
            return (work or self.work(chain)).drive()

    def stops(self, chain, message, confirmations=0, **values):
        with self.assertRaisesRegex(ValueError, message):
            self.drive(chain, **values)
        self.assertEqual(len(chain.sent()), confirmations)

    def test_every_step_becomes_active_and_only_one_after_the_other(self):
        # Any number of steps, whatever their names are.
        for steps in (SIX, SIX[:1], SIX[:3], planned([(f'step_{number}', 20 + 7 * number) for number in range(11)])):
            chain = Chain(steps)
            with self.subTest(len(steps)):
                states = self.drive(chain)
                self.assertEqual([row['state'] for row in states], ['Activated'] * len(steps))
                # Four signatures and one transaction for each step, and never before the step before is active.
                self.assertEqual([(seat, name) for _, seat, name in chain.signed], [(seat, row['name']) for row in steps for seat in range(4)])
                self.assertEqual(len(chain.sent()), len(steps))
                since = [chain.status[row['name']][1] for row in steps]
                for (height, _), before in zip(chain.sent()[1:], since):
                    self.assertGreaterEqual(height, before)
                self.assertEqual([height for height in since[1:]], [max(row['effective_height'], before + 2) for row, before in zip(steps[1:], since)])
                # The chain ends with the last step, so no small transaction was sent in vain.
                self.assertEqual(chain.height, since[-1])
                found = json.loads((self.root / 'race-steps.json').read_text())
                self.assertTrue(found['complete'])
                self.assertEqual((found['network_id'], found['foundation'], found['schema']), (NETWORK, steps[0]['predecessor'], 'iroha.taira.race-steps.v1'))
                for row, step, height in zip(found['steps'], steps, since, strict=True):
                    self.assertEqual(row, dict(step, id_hex=chain.id(step), activated_height=height, planned={name: step[name] for name in r.FIELDS}))
                (self.root / 'race-steps.json').unlink()

    def test_it_confirms_as_late_as_it_can(self):
        """A step with all confirmations ends if something is in its way at its height. Without them it only waits."""
        chain = Chain()
        self.drive(chain)
        for (height, _), row in zip(chain.sent(), SIX, strict=True):
            self.assertEqual(height, max(row['effective_height'] - 2, height if row is SIX[0] else 0))
        # The notice of 30 minutes is over before the first confirmation, and waiting for it makes no blocks.
        self.assertEqual(chain.sent()[0][0], 24)
        self.assertIn('Step kernel can become active in', self.said.getvalue())

    def test_small_transactions_are_few_and_keep_their_distance(self):
        chain, times = Chain(), []
        block = chain.block
        chain.block = lambda *words, **more: (times.append(chain.clock.now), block(*words, **more))
        work = self.work(chain)
        self.drive(chain, work)
        self.assertGreaterEqual(min(after - before for before, after in zip(times, times[1:])), 4)
        self.assertEqual(work.sent, len(chain.sent('ping')))
        self.assertEqual(work.sent + len(chain.sent()) + 8, chain.height)
        self.assertEqual({tuple(words) for _, words, _ in chain.calls if 'ping' in words}, {('--fee-payer', 'authority', 'tx', 'ping', '--msg', 'block')})

    def test_it_waits_only_for_a_state_that_can_still_become_the_right_one(self):
        # The move of data takes longer than the steps are apart.
        chain = Chain(moves=40)
        self.drive(chain)
        self.assertEqual({kind for kind, _ in chain.status.values()}, {'Activated'})
        self.assertIn('the move of data before it is: Running', self.said.getvalue())
        self.assertIn('the move of data before it is: CutOver', self.said.getvalue())
        sentence = 'migration_not_ready migration={} status={} height={}'
        for step, rows in dict(
                race_cutover=[('Absent', '-'), ('CutOver', 7), ('Drained', 7), ('Faulted', 7), ('StaleWrite', 7), ('Replaced', 7), ('Complete', 7), ('Running', 7), ('Else', 7)],
                retire=[('Absent', '-'), ('Running', '-'), ('Complete', 7), ('Faulted', 7), ('StaleWrite', 7), ('Replaced', 7), ('Drained', 7), ('CutOver', '-')],
                kernel=[('Running', '-'), ('CutOver', 7), ('Faulted', 7)]).items():
            before = [row['name'] for row in SIX].index(step)
            for state, height in rows:
                chain = Chain()
                chain.trouble['sign', step, 0] = sentence.format(chain.move if step != 'kernel' else digest('definition', 'kernel'), state, height)
                with self.subTest(step=step, state=state, height=height):
                    self.stops(chain, f'the move of data before step {step} is {state} .height {height}.. It does not become ready', before)
                    self.assertNotIn(step, [name for _, _, name in chain.signed])

    def test_everything_else_that_a_validator_says_stops_it(self):
        chain = Chain()
        other = digest('another move')
        for step, text, message in (
                ('race_cutover', f'migration_not_ready migration={other} status=Running height=-', 'does not belong to step race_cutover'),
                ('race_cutover', f'migration_not_ready migration={chain.move} status=Running height=- migration_not_ready migration={other} status=Running height=-', 'several moves'),
                ('race_cutover', f'migration_not_ready migration={chain.move.upper()} status=Running height=-', 'does not sign for step race_cutover'),
                ('race_cutover', f'migration_not_ready migration={chain.move} status=Running', 'does not sign for step race_cutover'),
                ('race_cutover', f'migration_not_ready migration={chain.move} status=Running height=-junk', 'does not sign for step race_cutover'),
                ('race_cutover', f'migration_not_ready migration={chain.move} status=Running height=- migration_predecessor_mismatch migration={chain.move}', 'does not sign for step race_cutover'),
                ('kernel', 'unexpected transaction_admission_deferred substring', 'does not sign for step kernel'),
                ('retire', f'migration_predecessor_mismatch migration={chain.move}', 'does not sign for step retire: .*migration_predecessor_mismatch'),
                ('retire', f'migration_predecessor_mismatch migration={chain.move}; transaction_admission_deferred: retry', 'does not sign for step retire'),
                ('kernel', 'this node is not in the committee', 'does not sign for step kernel: .*not in the committee'),
                ('kernel', '', 'does not sign for step kernel')):
            for seat in range(4):
                chain = Chain()
                chain.trouble['sign', step, seat] = text or 'error'
                with self.subTest(step=step, text=text, seat=seat):
                    self.stops(chain, message, [row['name'] for row in SIX].index(step))

    def test_a_validator_that_is_not_done_with_its_check_is_asked_again(self):
        chain, asked = Chain(), []

        def busy(chain):
            asked.append(chain.height)
            if len(asked) == 3:
                del chain.trouble['sign', 'cutover', 2]
            return 'transaction_admission_deferred: Local readiness or resources prevented transaction admission; retry_after_seconds=1'
        chain.trouble['sign', 'cutover', 2] = busy
        self.drive(chain)
        # Asking again makes no block.
        self.assertEqual(asked, [48, 48, 48])
        chain = Chain()
        chain.trouble['sign', 'cutover', 2] = 'transaction_admission_deferred: later'
        self.stops(chain, 'validator 3 does not sign for step cutover after 0 more blocks. The last state: not checked yet', 1)
        self.assertLess(chain.clock.now - START, r.WAIT_SECONDS * 2 + 600)

    def test_a_move_of_data_that_takes_too_long_stops_it(self):
        chain = Chain(moves=10_000)
        self.stops(chain, f'does not sign for step race_cutover after {r.WAIT_BLOCKS} more blocks. The last state: Running', 4)
        self.assertEqual(chain.status['race_cutover'], ('Scheduled', None))
        chain = Chain(moves=10_000)
        with patch.object(r, 'WAIT_SECONDS', 60):
            self.stops(chain, 'The last state: Running', 4)

    def test_nothing_is_sent_when_the_chain_has_changed_since_the_signatures(self):
        for change, message in (
                (lambda chain: setattr(chain, 'selection', digest('something else')), 'does not run with the result of the step before cutover. Nothing was sent'),
                (lambda chain: chain.status.update(cutover=('Lapsed', 49)), 'step cutover is Lapsed and can never become active'),
                (lambda chain: chain.status.update(cutover=('Cancelled', 49)), 'step cutover is Cancelled and can never become active'),
                (lambda chain: chain.status.update(lifecycle=('Activated', 74)), 'step cutover is not the next one'),
                (lambda chain: chain.block('stranger'), 'holds a transaction of another account: stranger')):
            chain = Chain()
            attest = chain.attest

            def after(seat, change_id, attest=attest, chain=chain, change=change):
                found = attest(seat, change_id)
                if found[0] == 'cutover/3':
                    change(chain)
                return found
            chain.attest = after
            with self.subTest(message):
                self.stops(chain, message, 1)

    def test_every_validator_signs_for_itself(self):
        chain = Chain()
        chain.attest = lambda seat, change: ('kernel/0', None)
        self.stops(chain, 'validator 2 has not signed exactly one confirmation of its own')

    def test_other_transactions_stop_it_before_anything_is_signed(self):
        def hidden(rows):
            return [row | dict(transactions_total=row['transactions_total'] + (row['height'] == 5)) for row in rows]

        def unnamed(rows):
            """The reader sees one transaction less, and the count agrees with that. Only the root shows it."""
            return [row | dict(transactions_hash=digest('more')) if row['height'] == 5 else row for row in rows]
        for name, change, message in (
                ('blocks', lambda rows: [], 'do not show one and the same last block'),
                ('blocks', lambda rows: rows[:-1], 'do not show one and the same last block'),
                ('transactions', lambda rows: rows + [dict(block=9)], 'outside the inspected blocks'),
                ('transactions', lambda rows: rows + [dict(block=5)], 'transaction has no authority'),
                ('blocks', hidden, 'block 5 holds a transaction that is not shown'), ('blocks', unnamed, 'block 5 holds a transaction that is not shown'),
                ('transactions', lambda rows: [row for row in rows if row['block'] != 6], 'block 6 holds a transaction that is not shown'),
                ('blocks', lambda rows: [row for row in rows if row['height'] != 6], 'do not show one and the same last block'),
                ('blocks', lambda rows: rows + rows[-1:], 'do not show one and the same last block'),
                ('blocks', lambda rows: rows[:-2] + rows[-1:] * 2, 'does not show every block'),
                ('transactions', lambda rows: [row | dict(hash='x') for row in rows], 'form that this release does not know'),
                ('transactions', lambda rows: [row | dict(authority=None) for row in rows], 'another account: None')):
            chain = Chain()
            chain.trouble[name] = change
            with self.subTest(message):
                self.stops(chain, message)
                self.assertEqual(chain.signed, [])
                self.assertEqual(chain.sent('ping'), [])
        chain = Chain()
        chain.block('stranger', CLOCK)
        self.stops(chain, 'block 9 holds a transaction of another account: stranger. .*Find out what it did')
        # The heartbeat that each validator sends once a day is no fault, alone and beside one of ours. Anything else is.
        chain = Chain()
        chain.kinds['keeper'] = [r.KEEPALIVE]
        chain.block('keeper')
        chain.block('keeper', CLOCK)
        self.drive(chain)
        self.assertIn('instructions', [words[1] for _, words, _ in chain.calls if words[0] == 'explorer'])
        for kinds in ([r.KEEPALIVE] * 2, [r.KEEPALIVE, 'iroha.log'], ['iroha.chain.keepalive.v2'], []):
            chain = Chain()
            chain.kinds['keeper'] = kinds
            chain.block('keeper')
            with self.subTest(kinds):
                self.stops(chain, 'block 9 holds a transaction of another account: keeper')
        for change, message in ((lambda rows: [dict(block=9)], 'instructions in a form that this release does not know'),
                                (lambda rows: rows[1:], 'another account: keeper')):
            chain = Chain()
            chain.kinds['keeper'] = [r.KEEPALIVE]
            chain.block('keeper')
            chain.trouble['instructions'] = lambda rows: change([row for row in rows if row['authority'] == 'keeper'])
            with self.subTest(message):
                self.stops(chain, message)
        # Two of ours in one block, and a block without any, are no fault.
        chain = Chain()
        chain.block(CLOCK, CANARY, CLOCK)
        chain.block()
        self.drive(chain)

    def test_quiet_requires_one_stable_tip_even_when_resuming(self):
        chain = Chain()
        chain.trouble['height', 2] = lambda height: height - 1
        self.stops(chain, 'do not show one and the same last block')
        self.assertEqual(chain.sent('ping'), [])
        # One validator, or its list of blocks, is a moment behind. That is no reason to stop.
        for name in (('height', 2), 'blocks'):
            chain, late = Chain(), iter([1, 1, 1])
            chain.trouble[name] = lambda value: value if not next(late, 0) else value - 1 if type(value) is int else value[:-1]
            self.drive(chain)
        chain = Chain()
        def concurrent(rows):
            chain.block('stranger')
            return rows
        chain.trouble['transactions'] = concurrent
        before = chain.clock.now
        self.stops(chain, 'another account: stranger')
        self.assertLess(chain.clock.now - before, r.BLOCK_SECONDS)
        self.assertEqual(chain.sent('ping'), [])
        chain = Chain()
        chain.support['kernel'] = chain.committee
        chain.block('stranger')
        self.stops(chain, 'another account: stranger')
        self.assertEqual(chain.sent('ping'), [])

    def test_history_has_one_deadline_even_if_the_last_answer_agrees(self):
        chain = Chain()
        work = self.work(chain)
        host, ask, limits = work.host, work.ask, []

        def slow_host(request, *, timeout=300):
            if request['do'] == 'heights':
                limits.append(timeout)
                chain.clock.sleep(1 if len(limits) == 1 else timeout)
            return host(request)

        def slow_read(*words, **kwargs):
            limits.append(kwargs['timeout'])
            chain.clock.sleep(1)
            return ask(*words, **kwargs)

        work.host, work.ask = slow_host, slow_read
        self.stops(chain, 'do not show one and the same last block', work=work)
        self.assertEqual(limits, [r.BLOCK_SECONDS - n for n in range(4)])
        self.assertEqual(chain.signed, [])
        self.assertEqual(chain.sent('ping'), [])

    def test_another_network_or_another_plan_stops_it(self):
        def change(place, **values):
            def changed(listing):
                listing['items'][place]['record']['change_set'].update(values)
                return listing
            return changed
        for trouble, message in (
                ({('list', 2): change(1, network='hash:other')}, 'validator 3 belongs to another network'),
                *(({('list', 1): change(4, **{name: value})}, 'step race_cutover at validator 2 is not the one that genesis has planned') for name, value in (
                    ('predecessor', 'a' * 64), ('successor', 'a' * 64), ('qualification', 'a' * 64), ('effective_height', 123))),
                ({('list', 0): lambda listing: listing | dict(items=listing['items'][:-1])}, 'validator 1 has 5 steps, and genesis has planned 6'),
                ({('list', 0): lambda listing: listing | dict(items=listing['items'] * 2)}, 'validator 1 has 12 steps, and genesis has planned 6'),
                ({('list', 3): lambda listing: listing | dict(items=listing['items'][:5] + [listing['items'][5] | dict(id_hex='b' * 64)])}, 'step retire at validator 4'),
                ({('commit', 3): 'd' * 40}, 'the validators run different programs'),
                ({('release', 3): lambda value: dict(release_digest_hex='cd' * 32)}, 'the validators run different programs'),
                ({('list', 1): lambda listing: {}}, 'validator 2 gives no usable answer')):
            chain = Chain()
            chain.trouble.update(trouble)
            with self.subTest(message):
                self.stops(chain, message)
                self.assertEqual(chain.sent('ping'), [])

    def test_support_for_the_current_and_all_future_selections_is_required_before_the_first_block(self):
        def alter(edit):
            def edited(release):
                edit(release['selection'], release['scheduled'])
                return release
            return edited
        for edit in (
                lambda current, rows: current.update(supported=False),
                lambda current, rows: current.update(selection_id_hex=digest('wrong')),
                lambda current, rows: rows.pop(),
                lambda current, rows: rows[-1].update(id_hex=rows[0]['id_hex']),
                lambda current, rows: rows[-1].update(effective_height=999),
                lambda current, rows: rows[-1].update(unresolved='projection failed', successor=None),
                lambda current, rows: rows[-1].update(unresolved=None),
                lambda current, rows: rows[-1].update(successor=dict(selection_id_hex=digest('wrong'), supported=True)),
                lambda current, rows: rows[2].update(unresolved=rows[3]['unresolved'], successor=None),
                lambda current, rows: rows[0].update(unresolved=rows[3]['unresolved'], successor=None),
                lambda current, rows: rows[2]['successor'].update(supported=False),
                lambda current, rows: rows[2]['successor'].update(supported='true'),
                lambda current, rows: rows[2]['successor'].update(missing_definition_hex=digest('missing')),
                lambda current, rows: rows[2]['successor'].update(selection_id_hex=digest('wrong'))):
            chain = Chain()
            chain.trouble['release', 3] = alter(edit)
            with self.subTest(line=edit.__code__.co_firstlineno):
                self.stops(chain, 'validator 4 does not')
                self.assertEqual(chain.sent('ping'), [])
                self.assertEqual(chain.signed, [])

    def test_the_explorer_is_read_in_small_pages(self):
        """On 2 January 2027 a trial stopped at block 24, because one page with all blocks down to block 1 was refused."""
        self.assertLessEqual(r.PAGE_ROWS, 8)
        chain = Chain(SIX[:1])
        self.drive(chain)
        pages = [words for _, words, _ in chain.calls if words[0] == 'explorer']
        self.assertEqual({tuple(words[2:5]) for words in pages}, {('--all', '--limit', '8')})
        self.assertGreater(len(chain.blocks), 23)
        # No other place of the two commands asks the explorer.
        for script, times in (('taira_race_steps.py', 1), ('taira_parliament_opening.py', 0)):
            source = (Path(r.__file__).with_name(script)).read_text()
            self.assertEqual(len(re.findall(r"""ask\(["']explorer["']""", source)), times, script)
            self.assertEqual(len(re.findall(r"""["']explorer["']|["']--all["']""", source)), 2 * times, script)
        with patch.object(r, 'PAGE_ROWS', 100):
            self.stops(Chain(SIX[:1]), 'cannot read the transactions of the network: .*429')

    def test_the_later_steps_need_support_as_soon_as_their_engine_is_active(self):
        chain = Chain()

        def still(release):
            if chain.status['lifecycle'][0] == 'Activated' and release['scheduled']:
                release['scheduled'][-1].update(successor=None, unresolved=r.NO_ENGINE)
            return release
        chain.trouble['release', 2] = still
        self.stops(chain, 'validator 3 does not confirm support for step', confirmations=3)
        self.assertEqual([name for name, (kind, _) in chain.status.items() if kind == 'Activated'], ['kernel', 'cutover', 'lifecycle'])

    def test_release_support_is_checked_again_before_sending_the_signatures(self):
        chain = Chain()

        def lost(release):
            if len(chain.signed) == 4:
                release['scheduled'][0]['successor']['supported'] = False
            return release
        chain.trouble['release', 1] = lost
        self.stops(chain, 'validator 2 does not confirm support for step')
        self.assertEqual(len(chain.signed), 4)

    def test_a_step_is_done_only_when_all_four_say_so(self):
        """One validator is behind. The next step does not begin before it has caught up."""
        chain, asked = Chain(), []

        def behind(listing):
            if chain.status['kernel'][0] == 'Activated' and len(asked) < 5:
                asked.append(chain.height)
                listing['items'][0]['record']['status'] = dict(kind='Scheduled')
            return listing
        chain.trouble['list', 2] = behind
        self.drive(chain)
        self.assertEqual(len(asked), 5)
        self.assertEqual({kind for kind, _ in chain.status.values()}, {'Activated'})
        # All four must also name the same height.
        states = [dict(height=30, commit='', release='', selection='', committee=[], steps=[FakeHost(chain).seat(0)['steps'][0] | dict(height=26 + (seat == 2))]) for seat in range(4)]
        self.assertEqual(r.compare(SIX[:1], NETWORK, states)[0]['state'], 'differs')

    def test_it_can_be_stopped_at_any_moment_and_started_again(self):
        chain = Chain()
        self.drive(chain)
        whole = len(chain.calls)
        for stop in range(1, whole, 13):
            chain = Chain()
            send, left = chain.send, [stop]

            def stopping(words, text=''):
                found = send(words, text)
                left[0] -= 1
                if left[0] == 0:
                    raise KeyboardInterrupt
                return found
            chain.send = stopping
            with self.assertRaises(KeyboardInterrupt):
                self.drive(chain)
            self.drive(chain)
            with self.subTest(stop):
                self.assertEqual({kind for kind, _ in chain.status.values()}, {'Activated'})
                # A confirmation that is on the ledger already is not sent a second time.
                self.assertEqual(len(chain.sent()), len(SIX))
        before = len(chain.calls)
        self.drive(chain)
        self.assertEqual(len(chain.calls), before)

    def test_only_the_ledger_decides_about_an_answer_that_got_lost(self):
        def lost(name, happens):
            def answer(chain, text):
                del chain.trouble[name]
                if happens:
                    chain.send(['--fee-payer', 'authority', 'tx', name], text)
                return 1, 'no answer in time'
            return answer
        for name in ('ping', 'stdin'):
            chain = Chain()
            chain.trouble[name] = lost(name, True)
            self.drive(chain)
            self.assertEqual({kind for kind, _ in chain.status.values()}, {'Activated'})
        chain = Chain()
        chain.trouble['ping'] = lost('ping', False)
        self.stops(chain, 'no new block at all four validators within 180 seconds after block 8. The last small transaction: no answer in time')
        chain = Chain()
        chain.trouble['stdin'] = lost('stdin', False)
        self.stops(chain, 'the four confirmations of step kernel are not on the ledger. Their transaction: no answer in time', 1)

    def test_a_confirmation_counts_only_for_this_step_and_from_these_four(self):
        chain = Chain()
        work = self.work(chain)
        work.look()
        row = dict(id_hex='1', predecessor='2', successor='3')
        whole = [[key, '1', '2', '3'] for key in chain.committee]
        self.assertTrue(work.confirmed(row | dict(confirmed=whole[::-1])))
        for wrong in ([], whole[:3], whole[:3] + whole[:1], whole[:3] + [['another', '1', '2', '3']],
                      *([*whole[:3], [chain.committee[3], *rest]] for rest in (['x', '2', '3'], ['1', 'x', '3'], ['1', '2', 'x']))):
            self.assertFalse(work.confirmed(row | dict(confirmed=wrong)))

    def test_it_says_how_many_blocks_are_left(self):
        chain = Chain()
        self.drive(chain)
        self.assertIn('Step kernel: the chain is at 8. The last possible height is 10,825, so 10,817 blocks are left.', self.said.getvalue())
        self.assertNotIn('WARNING', self.said.getvalue())
        # The warning follows what the open steps still need, not a fixed number.
        work = self.work(Chain())
        for end, warns in ((1_000, False), (300, True)):
            with patch.object(r, 'time', work and Time()), contextlib.redirect_stdout(io.StringIO()) as said:
                states = work.look()
                work.room(3, [row | dict(end=end) for row in states])
            self.assertEqual('WARNING' in said.getvalue(), warns)
        with self.assertRaisesRegex(ValueError, 'step start had to be active before height 10, and the chain is at 8'):
            work.room(3, [row | dict(end=10) for row in work.look()])

    def test_the_root_of_a_block_is_that_of_the_ledger(self):
        one, two, three = (digest(number) for number in range(3))
        def node(tag, *parts):
            found = bytearray(hashlib.blake2b(tag + b'\x00' + b''.join(parts), digest_size=32).digest())
            found[31] |= 1
            return bytes(found)
        leaves = [node(b'iroha:merkle:leaf:v1', bytes.fromhex(value)) for value in (one, two, three)]
        self.assertEqual(r.block_root([one]), leaves[0].hex())
        pair = node(b'iroha:merkle:internal:v1', *leaves[:2])
        self.assertEqual(r.block_root([one, two]), pair.hex())
        # The last one without a partner goes up as it is.
        self.assertEqual(r.block_root([one, two, three]), node(b'iroha:merkle:internal:v1', pair, leaves[2]).hex())


class TestProgram(TestCase):
    """The validators must run a program that looks at the move of data before it signs."""
    SOURCE = Path(founding.__file__).resolve().parents[1] / r.CHECK

    def test_this_tree_has_the_check(self):
        self.assertTrue(r.check_source(self.SOURCE.read_text()), 'this tree lacks bf675919b2. The steps cannot be brought into force with a program from it')

    def test_a_source_without_the_whole_check_is_refused(self):
        whole = '\n'.join([*r.CHECK_TEXTS, 'fn migration_not_ready(', ') -> Error {', *(f'        Some({name}(h)) => ("{name}", Some(h)),' for name in sorted(r.CHECK_STATES)), '}',
                           'fn check_migration_support(', ') {', '    super::migration::blocking_migration(change)', '}',
                           'pub fn sign_support(', ') {', '    check_migration_support(world, &record, &projection)?;', '}', ''])
        self.assertTrue(r.check_source(whole))
        for old, new in ((r.CHECK_TEXTS[0], r.CHECK_TEXTS[0].replace('status=', 'state=')), (r.CHECK_TEXTS[1], ''), ('"Faulted"', '"Broken"'),
                         ('        Some(Replaced(h)) => ("Replaced", Some(h)),\n', ''), ('    check_migration_support(world, &record, &projection)?;\n', ''),
                         ('    check_migration_support(world', '    // check_migration_support(world'), ('blocking_migration(', 'none('),
                         ('pub fn sign_support(', 'pub fn sign_other(')):
            with self.subTest(new or old):
                self.assertEqual(whole.count(old), 1)
                self.assertFalse(r.check_source(whole.replace(old, new)))

    def test_the_names_are_those_of_the_steps(self):
        self.assertLessEqual(r.MOVES.keys(), {name for name, _, _ in founding.RACE_STEPS})
        self.assertLessEqual(set(r.MOVES.values()), r.CHECK_STATES)
        self.assertEqual(r.PARAMETER, founding.RACE_PARAMETER)
        self.assertEqual(r.PLAN_FIELDS, {name: tuple(fields[2:]) for name, fields in founding.RACE_PLACES.items()})


class TestCommands(TestCase):
    """The whole command as it is started, with a program in place of `iroha` and four small servers for `/status`."""
    PROGRAM = "#!%s -I\nimport json, os, sys, urllib.request\n" \
              "body = json.dumps([sys.argv[1:], os.environ.get('TORII_URL'), sys.stdin.read()]).encode()\n" \
              "code, out = json.load(urllib.request.urlopen('http://127.0.0.1:%d/', body))\n" \
              "print(out, file=sys.stderr if code else sys.stdout)\nsys.exit(code)\n"
    KEY, CANARY_KEY = 'ed0120' + '7B' * 32, 'ed0120' + '8C' * 32

    def serve(self, port, answer):
        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                self.reply(answer(None))

            def do_POST(self):
                self.reply(answer(json.loads(self.rfile.read(int(self.headers['Content-Length'])))))

            def reply(self, value):
                body = json.dumps(value).encode()
                self.send_response(200)
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass
        server = ThreadingHTTPServer(('127.0.0.1', port), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return server

    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        heights = dict(kernel=12, cutover=15)
        self.steps = planned(heights.items())
        self.chain = Chain(self.steps)
        host, self.outside = FakeHost(self.chain), []

        def program(request):
            words, address, text = request
            self.assertEqual(words[0], '--machine')
            if words[1] == 'tools':
                self.assertIsNone(address)
                return 0, json.dumps(dict(i105=dict(value={self.KEY: CLOCK, self.CANARY_KEY: CANARY}[words[4]], network_prefix=int(words[6]))))
            if '--operator-private-key-file' in words:
                # At the validators: the client file of the founding, and the address of one of the four.
                self.assertEqual(words[1:5], ['--config', str(self.root / 'attempt/clients/runtime-client.toml'), '--operator-private-key-file', str(self.root / 'attempt/operator.key')])
                child = host.ask(int(address.rstrip('/').rsplit(':', 1)[1]) - self.port, *words[5:])
                return child.returncode, child.stdout or child.stderr
            self.assertEqual((words[1:3], address), (['--config', str(self.root / 'clock.toml')], None))
            self.outside.append(words[3:])
            return self.chain.send(words[3:], text)
        control = self.serve(0, program).server_port
        for self.port in range(21_000 + os.getpid() % 20_000, 60_000, 7):
            try:
                for seat in range(4):
                    self.serve(self.port + seat, lambda _: dict(blocks=self.chain.height, build=dict(git_commit_sha=COMMIT)))
                break
            except OSError:
                continue
        fields = {}
        for row in self.steps:
            for place, value in zip(founding.RACE_PLACES[row['name']][2:], (row['effective_height'], row['qualification'], row['successor'])):
                fields[place] = value
        plan = dict(fields, baseline=self.steps[0]['predecessor'], schema='5' * 64)
        for name, text in {
                'bin/iroha': self.PROGRAM % (sys.executable, control),
                'attempt/network/genesis.signed.nrt': 'signed', 'attempt/network/genesis.expected_hash': NETWORK + '\n',
                'attempt/network/genesis.json': json.dumps(dict(transactions=[dict(parameters=dict(custom={r.PARAMETER: dict(id=r.PARAMETER, payload=plan)}))])),
                'attempt/configs/peer0.toml': f'private_key = "TOPSECRET"\n[torii.account_onboarding]\nauthority = "{ONBOARDING}"\n[torii.faucet]\nauthority = "{FAUCET}"\n',
                'attempt/canary-key/public.key': self.CANARY_KEY + '\n', 'attempt/operator.key': 'TOPSECRET',
                'clock.toml': self.client()}.items():
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            (self.root / name).write_text(text)
        (self.root / 'bin/iroha').chmod(0o755)
        self.enterContext(patch.multiple(founding, CLOCK_KEY=self.KEY, BRIDGE_SELECTION=self.steps[0]['predecessor'],
                                         _race_steps=lambda: [(row['name'], row['effective_height'], row['qualification']) for row in self.steps]))
        self.enterContext(patch.object(r, 'time', self.chain.clock))
        self.source = self.enterContext(patch.object(r, '_source', return_value='source'))
        self.check = self.enterContext(patch.object(r, 'check_source', return_value=True))
        # An address in the shell of the person who starts this must not count.
        self.enterContext(patch.dict(os.environ, TORII_URL='http://127.0.0.1:1/', NO_PROXY='*'))

    def client(self, **values):
        config = dict(chain=CHAIN_ID, network_id=NETWORK, torii_url='http://127.0.0.1:25880/', key=self.KEY) | values
        return ''.join(f'{name} = "{config[name]}"\n' for name in ('chain', 'network_id', 'torii_url')) + f'[account]\npublic_key = "{config["key"]}"\nprivate_key = "TOPSECRET"\n'

    def run_it(self, *words, code=0):
        out, err = io.StringIO(), io.StringIO()
        place = ['--attempt', self.root / 'attempt', '--bin-dir', self.root / 'bin']
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            found = r.main([str(word) for word in ('run', *place, '--iroha', self.root / 'bin/iroha', '--clock-client', self.root / 'clock.toml',
                                                   '--output', self.root / 'race-steps.json', *words)])
        text = out.getvalue() + err.getvalue()
        self.assertEqual(found, code, text)
        for word in ('TOPSECRET', 'ridge', str(len(founding.RACE_STEPS)) + ' steps'):
            self.assertNotIn(word, text)
        return text

    def test_a_validator_that_is_busy_for_a_moment_is_asked_again(self):
        """On 2 January 2027 a trial stopped between two steps, because one validator answered 503 once: `status_state_busy`."""
        answers = []

        class Busy(BaseHTTPRequestHandler):
            def do_GET(self):
                code = answers.pop(0) if answers else 200
                body = json.dumps(dict(blocks=9, build=dict(git_commit_sha=COMMIT)) if code == 200 else dict(code='status_state_busy')).encode()
                self.send_response(code)
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass
        server = ThreadingHTTPServer(('127.0.0.1', 0), Busy)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        host = r.Host(str(self.root / 'attempt'), str(self.root / 'bin'), server.server_port - 2)
        for codes, good in (([], True), ([503], True), ([503] * 14, True), ([503] * 15, False), ([500], False), ([503, 429], False)):
            answers[:] = codes
            with self.subTest(codes):
                if good:
                    self.assertEqual(host.height(2), (9, COMMIT))
                else:
                    with self.assertRaisesRegex(ValueError, f'HTTP {codes[-1]} for its status'):
                        host.height(2)
                self.assertEqual(answers, [])

    def status(self, code, port=None):
        """Started as a program of its own, as the server does it. It may load nothing of this tree."""
        file = self.root / 'alone/taira_race_steps.py'
        file.parent.mkdir(exist_ok=True)
        file.write_text(Path(r.__file__).read_text())
        child = subprocess.run([sys.executable, '-I', file, 'status', '--attempt', self.root / 'attempt', '--bin-dir', self.root / 'bin',
                                '--base-port', str(port or self.port), '--steps', self.root / 'race-steps.json'], text=True, capture_output=True)
        self.assertEqual(child.returncode, code, child.stderr)
        return json.loads(child.stdout) if code != 1 else self.assertEqual(child.stdout, '') or child.stderr

    def test_the_dry_run_sends_nothing_and_names_everything(self):
        text = self.run_it('--base-port', self.port)
        for words in (f'Network {NETWORK}, program {COMMIT}, block 8.', 'one step after the other, for kernel, cutover:', 'the clock account sends the four together',
                      'carry the chain to block 16', 'the opening of Parliament is a command of its own', 'NOTHING WAS SENT', f"--send --network '{NETWORK}'"):
            self.assertIn(words, text)
        self.assertEqual({tuple(words[:1]) for words in self.outside}, {('explorer',)})
        self.assertEqual((self.chain.height, self.chain.signed), (8, []))
        self.assertFalse((self.root / 'race-steps.json').exists())
        self.chain.block('stranger')
        self.assertIn('STOPPED: block 9 holds a transaction of another account: stranger', self.run_it('--base-port', self.port, code=1))

    def test_the_whole_way_and_what_the_server_reads_of_it(self):
        send = ('--base-port', self.port, '--send', '--network', NETWORK)
        text = self.run_it(*send)
        self.assertIn('Every step is active at all four validators. 5 small transactions were sent.', text)
        self.assertEqual(self.chain.status, dict(kernel=('Activated', 12), cutover=('Activated', 15)))
        found = self.status(0)
        self.assertEqual(found, dict(network_id=NETWORK, height=15, complete=True, steps=[
            dict(name='kernel', state='Activated', height=12), dict(name='cutover', state='Activated', height=15)]))
        # Again: nothing is left to do, with or without --send.
        calls = len(self.outside)
        self.assertIn('Every step is active at all four validators.', self.run_it(*send))
        self.assertIn('Every step is active at all four validators.', self.run_it('--base-port', self.port))
        self.assertEqual(len(self.outside), calls)
        # What comes later and from elsewhere does not matter to the server.
        self.chain.steps = self.steps + [planned([('later', 900)])[0]]
        self.chain.status['later'], self.chain.support['later'] = ('Scheduled', None), []
        self.status(0)
        self.chain.steps = self.steps
        # One that is not active, one that is another step, and a validator that does not answer: never 0.
        for state in (('Scheduled', None), ('Lapsed', 15), ('Cancelled', 15)):
            self.chain.status['cutover'] = state
            self.assertFalse(self.status(3)['complete'])
        self.assertIn('validator 4 gives no usable answer', self.status(1, self.port + 1))
        self.chain.steps = [self.steps[0], self.steps[1] | dict(qualification='a' * 64)]
        self.assertIn('step cutover at validator 1 is not the one', self.status(1))
        self.chain.steps = self.steps
        document = json.loads((self.root / 'race-steps.json').read_text())
        for change in (dict(schema='other'), dict(steps=[]), dict(foundation='0' * 64), dict(network_id='other'),
                       dict(steps=document['steps'][:1]), dict(steps=[document['steps'][0] | dict(name='retire'), *document['steps'][1:]])):
            (self.root / 'race-steps.json').write_text(json.dumps(document | change))
            with self.subTest(change):
                self.status(1)
        (self.root / 'race-steps.json').unlink()
        self.status(1)

    def test_it_refuses_the_wrong_place(self):
        send = ('--base-port', self.port, '--send', '--network', NETWORK)
        other = 'hash:' + NETWORK[5:]
        for values, message in ((dict(key='ed0120' + '9D' * 32), 'not that of the clock account of this release'), (dict(chain='other'), 'does not belong to a Taira network'),
                                (dict(network_id='other'), 'cannot use the client file')):
            (self.root / 'clock.toml').write_text(self.client(**values))
            self.assertIn(message, self.run_it(*send, code=1))
        (self.root / 'clock.toml').write_text(self.client())
        self.assertIn(f'--send needs --network {other}', self.run_it('--base-port', self.port, '--send', code=1))
        self.assertIn(f'--send needs --network {other}', self.run_it('--base-port', self.port, '--send', '--network', 'another', code=1))
        with patch.object(founding, 'CLOCK_KEY', None):
            self.assertIn('not that of the clock account', self.run_it(*send, code=1))
        self.check.return_value = False
        self.assertIn(f'the program {COMMIT} signs for a step without looking at the move of data before it', self.run_it(*send, code=1))
        self.source.assert_called_with(COMMIT)
        self.check.return_value = True
        (self.root / 'attempt/network/genesis.signed.nrt').unlink()
        self.assertIn('genesis is not signed yet', self.run_it(*send, code=1))
        (self.root / 'attempt/network/genesis.signed.nrt').write_text('signed')
        (self.root / 'race-steps.json').write_text(json.dumps(r.record(SIX, NETWORK, SIX[0]['predecessor'])))
        self.assertIn('belongs to another founding. Move it away first', self.run_it(*send, code=1))
        self.assertEqual((self.chain.height, self.chain.signed), (8, []))

    def test_on_the_server_it_takes_the_fixed_route(self):
        import deploy_taira
        profile = dict(base_port=self.port, identity='key')
        (self.root / 'state').mkdir()
        (self.root / 'state/operator.json').write_text(json.dumps(profile))
        with patch.object(deploy_taira, 'routes', return_value=dict(guest_ssh=dict(argv=[sys.executable, '-I', '-']))) as routes:
            self.assertIn('NOTHING WAS SENT', self.run_it('--state-dir', self.root / 'state'))
            self.assertIn('have other ports', self.run_it('--state-dir', self.root / 'state', '--base-port', 1, code=1))
        routes.assert_called_with(profile)
        self.assertIn('--base-port is missing', self.run_it(code=1))

    def test_an_unknown_program_is_refused(self):
        with patch.object(r, '_source', self._real_source):
            self.assertIn(f'this copy of the source does not know the program {COMMIT}', self.run_it('--base-port', self.port, code=1))

    _real_source = staticmethod(r._source)
