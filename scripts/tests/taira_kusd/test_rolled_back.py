"""An attempt that was applied and completely rolled back. No server, SSH, service or real key is used."""
import contextlib
from copy import deepcopy
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest import TestCase, main
from unittest.mock import patch

import deploy_taira as d
import taira_deploy_host as h
import taira_deploy_reset as reset
import taira_kusd_commission as a
from . import test_commission as base
from .test_reconcile import TestReconciliation

NONCE, AUTH = '7' * 32, '8' * 64
OPERATION = 'cutover-' + '2' * 32
SPARE = ('completed', 'deployment-proven', 'aborted-before-mutation')


class RolledBack(TestCase):
    """The files that the native rollback leaves, as read in taira_public_reset_host.rs."""

    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.on = lambda *args, **kw: stack.enter_context(patch.object(*args, **kw))
        self.root = Path(stack.enter_context(TemporaryDirectory())).resolve()
        TestReconciliation.setUp(self)
        self.saved = a.marker(self.sel, self.commit, OPERATION)
        self.now = 1100
        self.on(a.time, 'time', side_effect=lambda: self.now)
        self.runtime, self.state, self.service, self.units, self.life = (
            self.root / name for name in ('runtime', 'state', 'service', 'units', 'lifecycle'))
        for module in (h, reset):
            for key, path in (('RUNTIME', self.runtime), ('STATE', self.state), ('UNITS', self.units)):
                self.on(module, key, path)
        self.on(h, 'CONFIG', self.service)
        self.on(reset, 'SERVICE', self.service)
        self.on(a, 'AUTHORITY', self.runtime / 'authority')
        self.on(a, 'LIFECYCLE', self.life)
        real = a.retry.public_record
        self.on(a.retry, 'public_record', side_effect=lambda path, expected=None, **kw: real(
            path, expected, **{**kw, 'owner': None}))   # Our fixture belongs to the test user, not to root.
        self.on(h.guest, 'deployment_locks', side_effect=lambda _: contextlib.nullcontext())
        self.on(a, 'inspect', return_value={})
        self.on(a, 'recheck')
        self.on(h.socket, 'socket')
        self.on(h.guest, 'command', side_effect=lambda argv, **kw: self.load(argv[-1]).encode() + b'\n')
        self.on(h.guest, 'stamp', side_effect=lambda path, directory=False: list(self.info(path)))
        self.on(reset.subprocess, 'run', side_effect=self.systemctl)
        self.active, self.stop_after = set(), None
        self.fill()

    def put(self, path, body, mode=0o600):
        for parent in [*reversed(path.parent.relative_to(self.root).parents), path.parent.relative_to(self.root)]:
            (self.root / parent).mkdir(mode=0o700, exist_ok=True)
        path.write_bytes(body if type(body) is bytes else json.dumps(body).encode())
        path.chmod(mode)
        return path

    def fill(self):
        self.folder, self.journal = self.runtime / OPERATION, self.runtime / 'journal-v1'
        rows = []
        for index, role in enumerate(h.ROLES, 1):
            body = f'unit {index}'.encode()
            name = h.unit_path(role).name
            original = self.put(self.folder / 'units-initial' / name, body, 0o644)
            self.put(self.units / name, body, 0o644)
            digest = hashlib.sha256(body).hexdigest()
            rows.append(dict(slug=role, systemd_unit=name, systemd_unit_sha256=digest, artifacts=[
                dict(role='validator_unit', local_path=str(original), sha256=digest)]))
            (self.state / role).mkdir(mode=0o700, parents=True)
            (self.service / role / 'releases').mkdir(mode=0o700, parents=True)
            self.put(self.service / role / '.public-reset-upload-v1' / NONCE / 'iroha3d', b'program ' + body)
            control = self.state / '.public-reset-control-v1' / role
            self.put(control / 'guard.json', {})
            self.put(control / 'rollback' / NONCE / 'fresh-state.after/storage/block', b'old block')
        self.loaded = {path.name for path in self.units.iterdir()}
        self.inventory = dict(deployment_id='taira-public-x-' + NONCE, qualification_scope='full_inrou',
                              authorization_nonce=NONCE, revision=dict(commit=self.commit), validators=rows)
        raw = self.put(self.folder / 'assembly/inventory.json', self.inventory).read_bytes()
        self.put(self.folder / 'assembly/authorization.json', {})
        self.put(self.folder / 'authorization-started.json', {})
        self.put(self.folder / 'deployment.log', b'')
        self.put(self.folder / 'network/runtime/a-key', b'not a real key')
        self.inventory_sha = hashlib.sha256(raw).hexdigest()
        self.put(self.folder / 'native/preflight/stdout', dict(
            schema='iroha.taira.public-reset.report.v1', command='preflight', status='ok',
            qualification_scope='full_inrou', deployment_id=self.inventory['deployment_id'], revision=self.commit,
            inventory_sha256=self.inventory_sha, authorization_sha256=AUTH))
        self.put(self.folder / 'apply-started.json', a.retry.preflight_identity(self.folder, self.inventory))
        self.put(self.journal / 'public-reset.lock', b'')
        for name in (*SPARE, 'rolled-back', 'staged-artifacts-v1', 'runtime-stage-v1', 'local-receipts-v1'):
            (self.journal / name).mkdir(mode=0o700)
        self.receipt = dict(
            schema='iroha.taira.public-reset.journal.v1', qualification_scope='full_inrou',
            deployment_id=self.inventory['deployment_id'], inventory_sha256=self.inventory_sha,
            authorization_sha256=AUTH, authorization_nonce=NONCE, status='rolled_back', phase='rolled_back',
            next_step=a.retry.qualification_steps('full_inrou').index('canary'), recovery_intent=None,
            touched_validators=list(h.ROLES), edge_touched=False, edge_rollback_complete=False,
            rollback_next_validator=4, failure_summary='phase=rollback', rollback_failures=[])
        self.receipt_path = self.put(self.journal / 'rolled-back' / (AUTH + '.json'), self.receipt)
        self.life.mkdir(mode=0o700)
        self.restored = self.put(self.life / f'reset-{NONCE}-restored.json', dict(
            schema='iroha.taira.deployment.reset-owner.v1', authorization_nonce=NONCE,
            inventory_sha256=self.inventory_sha))
        (self.runtime / 'authority').mkdir(mode=0o700)

    def stop_at(self, step, touched=4, *, lost=False):
        """Leave what the native program leaves if `step` fails before the edge (execute_plan, taira_public_reset.rs).

        `touched` seats are named in its journal. `lost` takes the first upload of the last one away.
        """
        self.receipt.update(next_step=a.retry.qualification_steps('full_inrou').index(step),
                            touched_validators=list(h.ROLES[:touched]), rollback_next_validator=touched)
        self.put(self.receipt_path, self.receipt)
        for role in h.ROLES[touched - lost:]:
            shutil.rmtree(self.upload(role))
        if not touched:   # The host writes its records with the first action on a seat.
            self.restored.unlink()

    def upload(self, role):
        return self.service / role / '.public-reset-upload-v1' / NONCE

    @staticmethod
    def info(path):
        info = Path(path).lstat()
        return info.st_dev, info.st_ino, info.st_mode, 0, 0, info.st_nlink, info.st_size, 0, 0

    def load(self, name):
        return 'loaded' if name in self.loaded else 'not-found'

    def systemctl(self, argv, **kw):
        if argv[1] == 'daemon-reload':
            self.loaded = {path.name for path in self.units.iterdir()}
            return SimpleNamespace(returncode=0)
        name, there = argv[-1], self.load(argv[-1]) == 'loaded'
        on = name in self.active
        rows = dict(ActiveState='active' if on else 'inactive', SubState='running' if on else 'dead',
                    MainPID='9' if on else '0', ControlPID='0', Job='', ControlGroup='', DropInPaths='',
                    LoadState=self.load(name), FragmentPath=str(self.units / name) if there else '')
        return SimpleNamespace(returncode=0, stdout=''.join(f'{k}={v}\n' for k, v in rows.items()))

    def request(self):
        return base.request(TestReconciliation.renewed(self, 'rolled-back'))

    def retire(self):
        return h.retire_rollback(a.PORTS, self.commit, self.request(), self.saved)

    def files(self, folder):
        return {str(path.relative_to(folder)): path.read_bytes() for path in folder.rglob('*') if path.is_file()}

    def seats(self):
        return self.files(self.service), self.files(self.units), sorted(self.loaded)


class TestRetire(RolledBack):
    def test_a_rolled_back_attempt_is_a_dead_end_today(self):
        # Each of the three traces is refused on its own.
        with self.assertRaisesRegex(RuntimeError, 'retained state or a unit'):
            h.require_empty_seats()
        for path in list(self.units.iterdir()):
            path.unlink()
        with self.assertRaisesRegex(RuntimeError, 'existing service or upload'):
            h.require_empty_seats()
        for role in h.ROLES:
            os.rename(self.service / role / '.public-reset-upload-v1' / NONCE, self.root / role)
        with self.assertRaisesRegex(RuntimeError, 'already has a systemd definition'):
            h.require_empty_seats()
        with self.assertRaisesRegex(ValueError, 'native journal evidence exists'):
            a._negative(self.runtime, self.saved, 200)

    def test_complete_rollback_frees_the_seats_and_loses_nothing(self):
        before, state = self.files(self.folder), self.files(self.state)
        journal, uploads = self.files(self.journal), self.files(self.service)
        result = self.retire()
        h.require_empty_seats()
        self.assertEqual(result, dict(
            schema='tonswap.taira-dual.rolled-back.v1', reason='rolled-back-completely', operation=OPERATION,
            marker_sha256=a.c.canonical_sha256(self.saved), applied=True, deployment_authorized=False,
            review_sha256=a.c.canonical_sha256(a.packet(self.request(), self.commit, self.build)),
            native_receipt_sha256=hashlib.sha256(self.receipt_path.read_bytes()).hexdigest()))
        after = self.files(self.folder)
        moved = {key: after.pop(key) for key in list(after) if key.startswith('retired-uploads/')}
        self.assertEqual((after, self.files(self.state), self.files(self.journal)), (before, state, journal))
        self.assertEqual(sorted(moved.values()), sorted(uploads.values()))
        self.assertEqual((self.files(self.units), self.loaded), ({}, set()))
        self.assertEqual(self.retire(), result)   # A lost answer can be asked for again.

    def test_explicitly_abandoned_attempt_ends_in_the_same_state(self):
        self.put(self.journal / 'abandoned' / (AUTH + '.json'), {})
        self.assertEqual(self.retire()['reason'], 'rolled-back-completely')
        h.require_empty_seats()

    @property
    def build(self):
        return self.sel['observation']['plan']['build_receipt_sha256']

    def test_interruption_at_every_change(self):
        rename, unlink = os.rename, Path.unlink
        for stop in range(8):
            with self.subTest(stop=stop):
                self.tearDownFiles()
                self.fill()
                left = [stop]
                with patch.object(reset.os, 'rename', self.cut(rename, left)), \
                        patch.object(Path, 'unlink', self.cut(unlink, left)), self.assertRaises(KeyboardInterrupt):
                    self.retire()
                self.retire()
                h.require_empty_seats()

    @staticmethod
    def cut(real, left):
        def call(*args, **kw):
            if not left[0]:
                raise KeyboardInterrupt
            left[0] -= 1
            return real(*args, **kw)
        return call

    def tearDownFiles(self):
        for path in (self.runtime, self.state, self.service, self.units, self.life):
            shutil.rmtree(path)

    def test_anything_but_this_one_complete_rollback_is_refused_before_any_change(self):
        def receipt(**changed):
            return lambda: self.put(self.receipt_path, dict(self.receipt, **changed))
        open_journal = self.inventory['deployment_id'] + '.journal.json'
        cases = {
            'pending journal': lambda: self.put(self.journal / open_journal, {}),
            'half written journal': lambda: self.put(self.journal / ('.' + open_journal + '.next'), {}),
            'no receipt': self.receipt_path.unlink,
            'second receipt': lambda: self.put(self.journal / 'rolled-back' / ('9' * 64 + '.json'), self.receipt),
            **{kind: (lambda kind=kind: self.put(self.journal / kind / (AUTH + '.json'), {})) for kind in SPARE},
            'missing record folder': (self.journal / 'completed').rmdir,
            'rolling back': receipt(status='rolling_back', phase='rollback'),
            'three of four seats': receipt(rollback_next_validator=3),
            'open mutation': receipt(recovery_intent={}),
            'edge touched': receipt(edge_touched=True, edge_rollback_complete=True),
            'other nonce': receipt(authorization_nonce='1' * 32),
            'other inventory': receipt(inventory_sha256='1' * 64),
            'other authorization': receipt(authorization_sha256='1' * 64),
            'other deployment': receipt(deployment_id='other'),
            'reset owner': lambda: self.put(self.life / '.reset-owner.json', {}),
            'host not restored': self.restored.unlink,
            'restored for another': lambda: self.put(self.restored, {}),
            'apply never started': (self.folder / 'apply-started.json').unlink,
            'other apply': lambda: self.put(self.folder / 'apply-started.json', {}),
            'changed inventory': lambda: self.put(self.folder / 'assembly/inventory.json', dict(self.inventory, x=1)),
            'no log': (self.folder / 'deployment.log').unlink,
            'active unit': lambda: self.active.add(h.unit_path(h.ROLES[3]).name),
            'changed unit': lambda: self.put(self.units / h.unit_path(h.ROLES[3]).name, b'other', 0o644),
            'changed original': lambda: self.put(self.folder / 'units-initial' / h.unit_path(h.ROLES[3]).name,
                                                 b'other', 0o644),
            'foreign upload': lambda: self.put(self.service / h.ROLES[3] / '.public-reset-upload-v1/x/y', b''),
        }
        one = 'exactly this one completed rollback'
        whole, other = 'complete native rollback', 'another authorization, or the edge'
        reasons = dict(zip(cases, (
            'still open', 'still open', one, one, one, one, one, 'completed', whole, whole, whole, other, other, other,
            other, whole, 'not finished', 'restored.json', 'not finished', 'apply-started', 'apply identity differs',
            'preflight identity differs', 'deployment.log', 'is active', 'changed after the rollback',
            'record digest differs', 'upload of another attempt'), strict=True))
        for name, change in cases.items():
            with self.subTest(name):
                self.tearDownFiles()
                self.active.clear()
                self.fill()
                change()
                before = self.seats()
                with self.assertRaisesRegex(Exception, reasons[name]):
                    self.retire()
                self.assertEqual(self.seats(), before)

    # `stage` names one seat after the other, each before its first upload. From `stop` on all four are named.
    STOPS = [('preflight', 0, False), ('stage', 0, False),
             *(('stage', count, lost) for count in range(1, 5) for lost in (False, True)),
             *((step, 4, False) for step in ('stop', 'install', 'reset', 'preseed', 'start', 'canary',
                                             'convergence', 'edge_stage'))]

    def refill(self, step, touched, lost):
        self.tearDownFiles()
        self.active.clear()
        self.fill()
        self.stop_at(step, touched, lost=lost)

    def test_complete_rollback_from_every_step_frees_the_seats(self):
        steps = a.retry.qualification_steps('full_inrou')
        self.assertEqual([step for step in steps if step in {stop[0] for stop in self.STOPS}],
                         list(steps[:steps.index('edge_stage') + 1]))
        for step, touched, lost in self.STOPS:
            with self.subTest(step=step, touched=touched, lost=lost):
                self.refill(step, touched, lost)
                uploads, state, journal = self.files(self.service), self.files(self.state), self.files(self.journal)
                result = self.retire()
                h.require_empty_seats()
                self.assertEqual((result['reason'], result['native_receipt_sha256']), (
                    'rolled-back-completely', hashlib.sha256(self.receipt_path.read_bytes()).hexdigest()))
                retired = self.files(self.folder / 'retired-uploads')
                self.assertEqual(sorted(retired.values()), sorted(uploads.values()))
                self.assertEqual((self.files(self.state), self.files(self.journal)), (state, journal))
                self.assertEqual(self.retire(), result)

    def wrong_states(self, step, touched, lost):
        """Every change that a complete rollback of `touched` seats in `step` cannot explain."""
        named, sure = list(h.ROLES[:touched]), h.ROLES[:touched - (step == 'stage' and touched > 0)]
        whole, upload = 'complete native rollback', 'upload of another attempt'

        def receipt(**changed):
            return lambda: self.put(self.receipt_path, dict(self.receipt, **changed))

        def seats(names, count):
            return receipt(touched_validators=names, rollback_next_validator=count)
        yield 'one seat less is rolled back', receipt(rollback_next_validator=touched - 1), whole
        yield 'one seat more is rolled back', receipt(rollback_next_validator=touched + 1), whole
        yield 'no whole number', receipt(rollback_next_validator=float(touched)), whole
        yield 'still rolling back', receipt(status='rolling_back', phase='rollback'), whole
        yield 'open mutation', receipt(recovery_intent={}), whole
        for cursor in (-1, 12, None, False):
            yield f'next step {cursor}', receipt(next_step=cursor), whole
        yield 'no list of seats', receipt(touched_validators=None), whole
        yield 'foreign seat', seats([*named, 'x'], touched + 1), whole
        yield 'not from the first seat', seats(list(h.ROLES[1:touched + 1]) or [h.ROLES[1]], max(touched, 1)), whole
        if touched > 1:
            yield 'other order', seats(named[::-1], touched), whole
        for count in range(5):
            # Only `stage` can stop with a part of the seats, and then the uploads must fit.
            if count != touched and step != 'stage':
                yield f'{count} seats', seats(list(h.ROLES[:count]), count), whole
        yield 'edge touched', receipt(edge_touched=True, edge_rollback_complete=True), 'the edge was already'
        for key, value in dict(authorization_nonce='1' * 32, inventory_sha256='1' * 64,
                               authorization_sha256='1' * 64).items():
            yield 'other ' + key, receipt(**{key: value}), 'another authorization'
        yield 'pending journal', lambda: self.put(self.journal / 'x.journal.json', {}), 'still open'
        yield 'reset owner', lambda: self.put(self.life / '.reset-owner.json', {}), 'not finished'
        if touched:
            yield 'host not restored', lambda: self.restored.unlink(), 'restored.json'
            yield 'restored for another', lambda: self.put(self.restored, {}), 'not finished'
        else:
            for name in ('intent', 'sealed', 'restored'):
                path = self.restored.with_name(f'reset-{NONCE}-{name}.json')
                yield 'host record ' + name, lambda path=path: self.put(path, {}), 'not finished'
        for role in (h.ROLES[0], h.ROLES[3]):
            unit, retired = h.unit_path(role).name, self.folder / 'retired-uploads' / role / 'y'
            yield 'active ' + unit, lambda unit=unit: self.active.add(unit), 'is active'
            yield 'changed ' + unit, lambda unit=unit: self.put(self.units / unit, b'other', 0o644), 'changed after'
            yield 'foreign upload ' + role, lambda role=role: self.put(
                self.upload(role).with_name('x') / 'y', b''), upload
            if role not in named:
                yield 'unnamed upload ' + role, lambda role=role: self.put(self.upload(role) / 'y', b''), upload
            if role in sure:
                yield 'missing upload ' + role, lambda role=role: shutil.rmtree(self.upload(role)), upload
            if role not in named or self.upload(role).exists():
                yield 'retired before ' + role, lambda retired=retired: self.put(retired, b''), upload

    def test_every_step_refuses_what_its_journal_does_not_say(self):
        # One stop of each kind: the steps from `stop` on leave the same seats.
        for step, touched, lost in (('preflight', 0, False), ('stage', 0, False), ('stage', 1, True),
                                    ('stage', 3, False), ('stage', 4, True), ('stop', 4, False), ('reset', 4, False),
                                    ('edge_stage', 4, False)):
            self.refill(step, touched, lost)
            clean = self.files(self.root)
            for name, change, reason in list(self.wrong_states(step, touched, lost)):
                with self.subTest(name, step=step, touched=touched, lost=lost):
                    change()
                    before = self.files(self.root)
                    with self.assertRaisesRegex(Exception, reason):
                        self.retire()
                    self.assertEqual(self.files(self.root), before)
                self.active.clear()
                self.put(self.receipt_path, self.receipt)
                if self.files(self.root) != clean:
                    self.refill(step, touched, lost)

    def test_interruption_with_a_part_of_the_uploads(self):
        rename, unlink = os.rename, Path.unlink
        for lost in (False, True):
            for stop in range(3 - lost + 4):
                with self.subTest(lost=lost, stop=stop):
                    self.tearDownFiles()
                    self.fill()
                    self.stop_at('stage', 3, lost=lost)
                    left = [stop]
                    with patch.object(reset.os, 'rename', self.cut(rename, left)), \
                            patch.object(Path, 'unlink', self.cut(unlink, left)), self.assertRaises(KeyboardInterrupt):
                        self.retire()
                    self.retire()
                    h.require_empty_seats()
                    self.assertEqual(len(list((self.folder / 'retired-uploads').iterdir())), 3 - lost)

    def test_live_installer_or_native_program(self):
        for path in (self.folder / 'deployment.log', self.journal / 'public-reset.lock'):
            with self.subTest(path.name), path.open('r') as active:
                fcntl.flock(active, fcntl.LOCK_EX | fcntl.LOCK_NB)
                before = self.seats()
                with self.assertRaises(BlockingIOError):
                    self.retire()
                self.assertEqual(self.seats(), before)

    def test_the_keys_of_a_rolled_back_attempt_stay_where_they_are(self):
        """The installer puts them aside with the state. No later attempt may find or use them."""
        role = h.ROLES[0]
        aside = self.state / f'.public-reset-control-v1/{role}/rollback/{NONCE}/fresh-state.after/pq-finality/custody/execution.seed'
        left = self.folder / 'pq' / h.ROLES[1] / 'pq-finality/custody/execution.seed'   # Cut off before its move.
        for path in (aside, left):
            self.put(path, b'private')
        before = {path: path.lstat().st_ino for path in (aside, left)}
        self.retire()
        h.require_empty_seats()
        self.assertEqual({path: path.lstat().st_ino for path in (aside, left)}, before)
        self.assertEqual([path for path in self.root.rglob('execution.seed') if path not in before], [])

    def test_state_left_in_a_seat_still_refuses(self):
        self.put(self.state / h.ROLES[1] / 'storage/block', b'x')
        with self.assertRaisesRegex(RuntimeError, 'retained state'):
            self.retire()

    def test_other_reviews_do_not_authorize_this(self):
        for purpose in ('verify', 'nonapplication'):
            request = base.request(TestReconciliation.renewed(self, purpose))
            with self.subTest(purpose), self.assertRaises(ValueError):
                h.retire_rollback(a.PORTS, self.commit, request, self.saved)
        with self.assertRaises(ValueError):
            h.retire_rollback(a.PORTS, self.commit, self.request(), dict(self.saved, operation='cutover-' + '3' * 32))

    def test_attempt_that_changes_while_the_seats_are_cleared(self):
        # The second proof reads the native receipt again after the last change.
        def clear(*args):
            reset_retire(*args)
            value = json.loads(self.receipt_path.read_text())
            self.receipt_path.write_text(json.dumps(value, indent=1))   # The same meaning in other bytes.
        reset_retire = reset.retire_rolled_back
        with patch.object(reset, 'retire_rolled_back', side_effect=clear):
            with self.assertRaisesRegex(RuntimeError, 'attempt changed'):
                self.retire()


class TestCutBeforeApply(RolledBack):
    """The installer was killed after it wrote the four units and before apply-started.json."""

    def setUp(self):
        super().setUp()
        for path in (self.folder / 'apply-started.json', self.life / f'reset-{NONCE}-restored.json'):
            path.unlink()
        shutil.rmtree(self.journal)
        self.journal.mkdir(mode=0o700)
        for role in h.ROLES:
            shutil.rmtree(self.service / role / '.public-reset-upload-v1' / NONCE)
        for path in self.folder.rglob('*'):
            os.utime(path, (0, 0))
        self.on(a, 'SIGNATURE_SPENT', 1000)

    def reconcile(self):
        packet = base.request(TestReconciliation.renewed(self, 'nonapplication'))
        return h.inspect_host(None, a.PORTS, None, self.commit, packet, self.saved, True)

    def test_units_left_by_a_kill_hold_the_second_attempt(self):
        before = self.files(self.root)
        with self.assertRaisesRegex(RuntimeError, 'retained state or a unit'):
            self.reconcile()
        self.assertEqual(self.files(self.root), before)
        for path in list(self.units.iterdir()):
            path.unlink()
        with self.assertRaisesRegex(RuntimeError, 'already has a systemd definition'):
            self.reconcile()
        self.systemctl(['systemctl', 'daemon-reload'])
        result = self.reconcile()
        self.assertEqual((result['reason'], result['applied']), ('stopped-before-apply', False))
        a.next_marker(self.saved, result, dict(self.sel, prior_terminal_sha256=a.c.canonical_sha256(result)))


class TestNextMarker(RolledBack):
    def test_only_the_exact_decision_permits_one_new_review(self):
        result = self.retire()
        new = dict(self.sel, prior_terminal_sha256=a.c.canonical_sha256(result))
        a.next_marker(self.saved, result, new)
        with self.assertRaises(ValueError):
            a.next_marker(self.saved, result, self.sel)
        for change in (dict(applied=False), dict(reason='stopped-before-authorization'), dict(operation='x'),
                       dict(marker_sha256='1' * 64), dict(native_receipt_sha256='0' * 64), dict(extra=1),
                       dict(deployment_authorized=True), dict(schema='tonswap.taira-dual.nonapplication.v1')):
            forged = dict(result, **change)
            with self.subTest(change), self.assertRaises(ValueError):
                a.next_marker(self.saved, forged, dict(self.sel, prior_terminal_sha256=a.c.canonical_sha256(forged)))


class TestController(RolledBack):
    """Mac side: record the rollback, then exactly one second operation with a new reviewed packet."""

    def setUp(self):
        super().setUp()
        self.home = self.root / '.iroha/taira-kusd-deploy'
        self.home.mkdir(mode=0o700, parents=True)
        d.retry.write_public(self.home / 'commission-attempt.json', self.saved)
        self.on(Path, 'home', return_value=self.root)
        self.on(d, 'progress')
        self.on(d, 'signed_sources')
        self.on(d.founding, 'BRIDGE_SELECTION', '6' * 64)
        self.on(d.founding, '_race_steps')
        self.on(d.founding, 'CLOCK_KEY', 'ed0120' + '7B' * 32)
        self.on(d.build, 'signed_head', return_value=(self.commit, 'signer'))
        self.on(d, 'approve_settings', return_value=dict(base_port=a.PORTS[0], signer='signer', zig_sha256='z',
                                                         cargo_zigbuild_sha256='c'))
        self.on(d, 'routes', return_value={})
        self.on(d.build, 'build_release', return_value=SimpleNamespace(commit=self.commit))
        self.install = self.on(d, 'initialize', side_effect=RuntimeError('reached the second installation'))
        self.calls = []

    def remote(self, transport, attempt, name, function, *args):
        self.calls.append(function)
        return getattr(h, function)(*args)

    def run_with(self, packet, *flags):
        request = base.request(packet)
        path = self.home / ('commission-' + request['digest'] + '.json')
        if not path.exists():
            d.retry.write_public_bytes(path, request['raw'])
            path.chmod(0o600)
        with patch.object(d, 'remote', side_effect=self.remote), contextlib.redirect_stderr(io.StringIO()):
            d.deploy(d.parser().parse_args(['--state-dir', str(self.home), '--commission-sha256', request['digest'],
                                            *flags]))

    def test_an_answer_that_differs_in_one_point_is_not_recorded(self):
        review, answer = TestReconciliation.renewed(self, 'rolled-back'), self.remote
        for change in (dict(applied=False), dict(operation='cutover-' + '3' * 32), dict(reason='stopped-before-authorization'),
                       dict(marker_sha256='1' * 64), dict(review_sha256='1' * 64), dict(deployment_authorized=True),
                       dict(native_receipt_sha256='short'), dict(extra=1)):
            with self.subTest(change), patch.object(self, 'remote', side_effect=lambda *args: {**answer(*args), **change}):
                with self.assertRaises((RuntimeError, ValueError)):
                    self.run_with(review, '--retire-rollback')
                self.assertFalse((self.home / 'commission-rolled-back.json').exists())
        self.run_with(review, '--retire-rollback')
        self.assertTrue((self.home / 'commission-rolled-back.json').exists())

    def test_way_back(self):
        review = TestReconciliation.renewed(self, 'rolled-back')
        with self.assertRaisesRegex(RuntimeError, 'native journal only'):   # As before: no silent restart.
            self.now = 104
            self.run_with(self.sel)
        self.now = 1100
        self.run_with(review, '--retire-rollback')
        record = json.loads((self.home / 'commission-rolled-back.json').read_text())
        self.install.assert_not_called()
        with self.assertRaises(RuntimeError):   # Only once.
            self.run_with(review, '--retire-rollback')
        self.now = 104
        with self.assertRaisesRegex(ValueError, 'reviewed terminal decision'):
            self.run_with(self.sel)
        second = dict(self.sel, prior_terminal_sha256=a.c.canonical_sha256(record), expires_at=100 + 86400)
        with self.assertRaisesRegex(RuntimeError, 'reached the second installation'):
            self.run_with(second)
        self.assertEqual(self.calls[-1], 'inspect_host')
        d.retry.write_public(self.home / 'commission-second.json', a.marker(second, self.commit, 'cutover-' + '4' * 32))
        with self.assertRaisesRegex(RuntimeError, 'native journal only'):   # No third operation.
            self.run_with(second)
        with self.assertRaises(RuntimeError):
            self.run_with(review, '--retire-rollback')
        self.now = second['expires_at'] + 1
        with self.assertRaisesRegex(ValueError, 'review is not current'):   # The first day is over.
            self.run_with(second)


if __name__ == '__main__':
    main()
