"""Walk the accepted first installation from the controller to the native coordinator, offline.

The older catalog8 units are present throughout, as they are on the shared host. Genesis generation, the
native coordinator, neighbour observation and the system commands are simulated; they have their own tests.
"""
import contextlib
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest import TestCase, main
from unittest.mock import patch

import deploy_taira as d
import taira_deploy_genesis as generator
import taira_deploy_host as h
import taira_deploy_reset as reset
import taira_kusd_commission as a
from . import test_commission as base
from .test_reconcile import TestReconciliation

NEW = d.constants.network_id_from_genesis_hash('ab' * 31 + 'ad')
DIGESTS = {name: '%064x' % i for i, (name, _) in enumerate(h.guest.UPDATE_BINARIES, 1)}
ORIGINS = tuple(f'https://kusd-{i}.sorafs.taira.sora.org:9445/' for i in range(1, 5))


class TestFirstInstall(TestCase):
    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.on = lambda *args, **kw: stack.enter_context(patch.object(*args, **kw))
        self.root = Path(stack.enter_context(TemporaryDirectory())).resolve()
        fixture = base.TestCommission()
        fixture.setUp()
        self.receipt = self.root / 'result.json'
        self.build = d.retry.write_public(self.receipt, {'fictional': True})
        fixture.build = fixture.x['observation']['plan']['build_receipt_sha256'] = self.build
        plan = a.c.canonical_sha256(fixture.x['observation']['plan'])
        fixture.x['plan_sha256'] = fixture.p.lines[-1]['plan_sha256'] = plan
        body = base.encode(fixture.p.lines)
        fixture.x.update(services_jsonl=body.decode(), services_sha256=base.digest(body), expires_at=100 + 86400)
        self.fixture, self.x, self.commit = fixture, fixture.x, fixture.commit
        self.req = base.request(self.x)
        for key in ('RUNTIME', 'STATE', 'CONFIG', 'UNITS'):
            path = self.root / key
            path.mkdir(mode=0o700)
            self.on(h, key, path)
        self.on(a, 'AUTHORITY', h.RUNTIME / 'authority')
        (h.RUNTIME / 'authority').mkdir(mode=0o700)
        for role in h.ROLES:
            (h.STATE / role).mkdir(mode=0o700)
            (h.CONFIG / role).mkdir()
            guard = h.STATE / '.public-reset-control-v1' / role
            guard.mkdir(parents=True)
            (guard / 'guard.json').write_text('{}')
        for name in h.CATALOG_UNITS:
            (h.UNITS / name).write_text('the older validators keep running')
        self.imported = h.RUNTIME / f'release-import-{self.commit}-{self.build}'
        (self.imported / 'source/source').mkdir(parents=True)
        (self.imported / 'completed.json').write_text('{}')
        self.steps, self.now = [], 104
        note = lambda name, result=None: lambda *args, **kw: self.steps.append(name) or result
        self.on(a.time, 'time', side_effect=lambda: self.now)
        self.on(h.guest, 'deployment_locks', side_effect=lambda _: contextlib.nullcontext())
        self.on(h.guest, 'require_ovh_host')
        self.on(h.guest, 'native_digest', side_effect=lambda path: DIGESTS[path.name])

        def stamp(path, directory=False):
            info = Path(path).lstat()
            return [info.st_dev, info.st_ino, info.st_mode, 0, 0, info.st_nlink, info.st_size, 0, 0]
        self.on(h.guest, 'stamp', side_effect=stamp)
        self.system = b'not-found\n'
        self.on(h.guest, 'command', side_effect=lambda args, **kw: (
            self.commit.encode() + b'\n' if 'rev-parse' in args else b'' if 'status' in args else self.system))
        self.bind = self.on(h.socket, 'socket').return_value.__enter__.return_value.bind
        self.on(a, 'inspect', side_effect=note('inspect', {'prior': 1}))
        self.recheck = self.on(a, 'recheck', side_effect=note('recheck'))
        self.on(h.subprocess, 'run', side_effect=note('source'))
        self.options = self.on(reset, 'check_programs', side_effect=note('options'))
        self.on(reset, 'check_vote_carriers', side_effect=note('votes'))
        self.vacant = self.on(reset, 'check_vacant', side_effect=note('vacant'))
        self.genesis = self.on(generator, 'prepare_genesis', side_effect=note('genesis', {'network_id': NEW}))
        self.report = dict(completed=True, commit=self.commit, network_id=NEW, qualification_scope='full_inrou')
        self.apply = self.on(reset, 'deploy_reset', side_effect=lambda *args, **kw:
                             self.steps.append('apply') or dict(self.report, inventory='private'))
        self.on(sys, 'path', sys.path.copy())
        stack.callback(os.chdir, Path.cwd())

    def initialize(self, operation='1', **changed):
        return h.initialize(self.commit, self.build, 'cutover-' + operation * 32, DIGESTS,
                            **{'commission': self.req, **changed})

    def test_accepted_installation_beside_the_older_validators(self):
        self.assertEqual(h.inspect_host(None, a.PORTS, 'f' * 64, self.commit, self.req), {'action': 'initialize'})
        self.steps.clear()
        self.assertEqual(self.initialize(), self.report)
        self.assertEqual(self.steps, ['options', 'votes', 'inspect', 'vacant', 'source', 'genesis', 'recheck', 'apply', 'recheck'])
        self.options.assert_called_once_with(self.imported / 'artifacts/bin')
        output = h.RUNTIME / ('cutover-' + '1' * 32)
        self.assertEqual(self.genesis.call_args.kwargs, dict(
            base_port=25880, public_origins=ORIGINS, sccp_operator=a.edge.OPERATOR))
        self.assertEqual(self.genesis.call_args.args[0], output)
        self.assertEqual(self.apply.call_args.kwargs, dict(
            apply=True, selection=self.x, prior={'prior': 1}, commission=self.req))
        self.assertEqual({call.args[0] for call in self.bind.call_args_list},
                         {('127.0.0.1', p) for p in (*range(25880, 25884), *range(25337, 25341))})
        for name in h.CATALOG_UNITS:
            self.assertEqual((h.UNITS / name).read_text(), 'the older validators keep running')

    def test_nothing_is_applied_when_anything_moves_during_genesis(self):
        prior = h.guest.ORIGINAL_TAIRA
        seat = h.STATE / h.ROLES[2] / 'ledger'
        cases = {
            'existing network': (lambda: None, prior, 'cannot be either existing network'),
            'second network': (lambda: None, h.guest.REPLACEABLE_TAIRA, 'cannot be either existing network'),
            'occupied seat': (seat.touch, NEW, 'retained state'),
            'registered unit': (lambda: setattr(self, 'system', b'loaded\n'), NEW, 'systemd definition'),
            'busy port': (lambda: setattr(self.bind, 'side_effect', OSError('in use')), NEW, 'cannot bind'),
            'neighbour': (lambda: setattr(self.recheck, 'side_effect', ValueError('incumbent changed')), NEW, 'incumbent'),
        }
        for number, (name, (move, network, message)) in enumerate(cases.items(), 1):
            def generate(*args, **kw):
                move()
                return {'network_id': network}
            self.genesis.side_effect = generate
            with self.subTest(name), self.assertRaisesRegex((RuntimeError, ValueError), message):
                self.initialize(str(number))
            seat.unlink(missing_ok=True)
            self.system, self.bind.side_effect = b'not-found\n', None
            self.recheck.side_effect = lambda *args: None
        self.apply.assert_not_called()

    def test_incomplete_or_altered_import_stops_before_genesis(self):
        done = self.imported / 'completed.json'
        with self.subTest('missing program'), self.assertRaisesRegex(RuntimeError, 'incomplete signed release'):
            h.initialize(self.commit, self.build, 'cutover-' + '1' * 32, dict(list(DIGESTS.items())[1:]),
                         commission=self.req)
        with self.subTest('changed program'), patch.object(h.guest, 'native_digest', return_value='0' * 64), \
                self.assertRaisesRegex(RuntimeError, 'changed after transfer'):
            self.initialize('2')
        for number, label, answers in (('3', 'other commit', (b'0' * 40, b'')),
                                       ('4', 'dirty source', (self.commit.encode(), b' M x'))):
            with self.subTest(label), patch.object(h.guest, 'command', side_effect=answers), \
                    self.assertRaisesRegex(RuntimeError, 'imported signed source changed'):
                self.initialize(number)
        done.unlink()
        with self.subTest('unfinished import'), self.assertRaises(FileNotFoundError):
            self.initialize('5')
        self.genesis.assert_not_called()
        self.apply.assert_not_called()

    def refusals(self):
        """What can refuse before the genesis, and how each says so."""
        other = lambda *args, **kw: b' M x' if 'status' in args[0] else self.commit.encode()
        yield 'program', (h.guest, 'native_digest', dict(return_value='0' * 64)), 'changed after transfer'
        yield 'source', (h.guest, 'command', dict(side_effect=other)), 'imported signed source changed'
        yield 'option', (reset, 'check_programs', dict(side_effect=RuntimeError('does not know `iroha3d_taira enroll`'))), 'does not know'
        yield 'vote carrier', (reset, 'check_vote_carriers', dict(side_effect=RuntimeError('not all there. Install them first'))), 'not all there'
        yield 'older validator', (a, 'inspect', dict(side_effect=ValueError('incumbent service changed'))), 'incumbent'
        yield 'seat', (h, 'require_empty_seats', dict(side_effect=RuntimeError('retained state'))), 'retained state'
        yield 'owner key', (reset, 'check_vacant', dict(side_effect=FileNotFoundError('owner-signing-key'))), 'owner-signing-key'
        yield 'port', (h, 'check_free_ports', dict(side_effect=RuntimeError('cannot bind'))), 'cannot bind'

    def files(self):
        return {path: path.stat().st_mtime_ns for path in self.root.rglob('*')}

    def test_the_question_before_the_record_refuses_everything_and_writes_nothing(self):
        ask = lambda: h.ready(self.commit, self.build, DIGESTS, a.PORTS[0], self.req)
        before = self.files()
        for label, (owner, name, change), reason in self.refusals():
            with self.subTest(label), patch.object(owner, name, **change), \
                    self.assertRaisesRegex((OSError, RuntimeError, ValueError), reason):
                ask()
        self.steps.clear()
        h.guest.command.reset_mock()
        self.assertEqual(ask(), {'prior': 1})
        # Only the status of the whole source may take longer than usual.
        self.assertEqual([('status' in call.args[0], call.kwargs['timeout']) for call in h.guest.command.call_args_list
                          if 'timeout' in call.kwargs and 'systemctl' not in str(call.args[0])], [(True, 300)])
        self.assertEqual(self.steps, ['options', 'votes', 'inspect', 'vacant'])
        self.assertEqual(self.vacant.call_args.args, (h.RUNTIME / 'authority', a.PORTS, self.x))
        self.assertEqual(h.guest.deployment_locks.call_count, len(list(self.refusals())) + 1)
        self.assertEqual(self.files(), before)
        self.genesis.assert_not_called()

    def test_a_refusal_before_the_genesis_leaves_the_second_attempt(self):
        """Its folder proves that the worker has ended. One that still checks is never taken for one that has ended."""
        self.addCleanup(os.umask, os.umask(0o077))   # As the controller starts the worker.
        self.sel = self.x
        reconcile = lambda: h.inspect_host(None, a.PORTS, 'f' * 64, self.commit, base.request(
            TestReconciliation.renewed(self, 'nonapplication')), self.saved, True)
        for number, (label, (owner, name, change), reason) in enumerate(self.refusals(), 1):
            self.now, operation = 104, 'cutover-' + str(number) * 32
            self.saved = a.marker(self.x, self.commit, operation)

            def refuse(*args, **kw):
                with self.assertRaises(BlockingIOError):
                    a._negative(h.RUNTIME, self.saved, self.now)
                if change.get('side_effect') is None:
                    return change['return_value']
                if isinstance(change['side_effect'], Exception):
                    raise change['side_effect']
                return change['side_effect'](*args, **kw)
            with self.subTest(label):
                with patch.object(owner, name, side_effect=refuse), \
                        self.assertRaisesRegex((OSError, RuntimeError, ValueError), reason):
                    self.initialize(str(number))
                self.assertEqual([path.name for path in (h.RUNTIME / operation).iterdir()], ['deployment.log'])
                with self.assertRaises(FileExistsError):   # A worker that arrives late finds the folder.
                    self.initialize(str(number))
                self.now = 1100
                outcome = reconcile()
                self.assertEqual((outcome['reason'], outcome['applied']), ('stopped-before-authorization', False))
                self.now = 104
                second = base.request(dict(self.x, prior_terminal_sha256=a.c.canonical_sha256(outcome)))
                a.next_marker(self.saved, outcome, a.packet(second, self.commit, self.build))
        self.genesis.assert_not_called()
        self.assertEqual(self.initialize('9', commission=second), self.report)

    def test_expired_review_and_repeated_operation_create_nothing(self):
        self.now = self.x['expires_at'] + 1
        with self.assertRaisesRegex(ValueError, 'not current|expired'):
            self.initialize()
        self.assertFalse((h.RUNTIME / ('cutover-' + '1' * 32)).exists())
        self.now = 104
        self.initialize()
        with self.assertRaises(FileExistsError):
            self.initialize()
        self.assertEqual(self.apply.call_count, 1)

    def test_only_a_complete_first_installation_is_reported(self):
        for number, change in enumerate((dict(previous_network_id=NEW), dict(bpng_archive={}), dict(completed=False),
                                         dict(commit='0' * 40), dict(network_id='other'),
                                         dict(qualification_scope='core_only')), 1):
            self.apply.side_effect = lambda *args, **kw: dict(self.report, **change)
            with self.subTest(change), self.assertRaisesRegex(RuntimeError, 'did not prove full'):
                self.initialize(str(number))

    def controller(self, results):
        """Run main() with the real packet, marker and anchor rules. Remote calls answer from `results`."""
        state = self.root / '.iroha/taira-kusd-deploy'
        if not state.exists():
            state.mkdir(mode=0o700, parents=True)
            d.retry.write_public_bytes(state / ('commission-' + self.req['digest'] + '.json'), self.req['raw'])
        calls = []

        def remote(_transport, _attempt, label, function, *args):
            calls.append((label, (state / 'commission-attempt.json').exists(), (state / 'network.json').exists()))
            value = results[label]
            if isinstance(value, Exception):
                raise value
            return value(args) if callable(value) else value
        with contextlib.ExitStack() as on:
            for args, kw in (((Path, 'home'), dict(return_value=self.root)), ((d, 'progress'), {}),
                             ((d.build, 'signed_head'), dict(return_value=(self.commit, 'fixture'))),
                             ((d, 'signed_sources'), {}), ((d, 'routes'), dict(return_value={'guest_ssh': {}})),
                             ((d, 'local'), {}), ((d, 'remote'), dict(side_effect=remote)),
                             ((d, 'approve_settings'), dict(return_value=dict(
                                 signer='fixture', base_port=a.PORTS[0], zig_sha256='0' * 64,
                                 cargo_zigbuild_sha256='0' * 64))),
                             ((d.build, 'build_release'), dict(return_value=SimpleNamespace(
                                 result=self.receipt, commit=self.commit, digests=DIGESTS))),
                             ((generator, 'BRIDGE_SELECTION'), dict(new='6' * 64)), ((generator, '_race_steps'), {}),
                             ((generator, 'CLOCK_KEY'), dict(new='ed0120' + '7B' * 32)),
                             ((sys, 'argv'), dict(new=['deploy_taira.py', '--commission-sha256', self.req['digest']]))):
                on.enter_context(patch.object(*args, **kw))
            try:
                d.main()
            finally:
                self.calls = calls
        return state

    def test_controller_pins_the_network_only_after_every_proof(self):
        done = {'inspection': {'action': 'initialize'}, 'ready': {}, 'first-install': self.report,
                'verify': dict(commit=self.commit, network_id=NEW, verified=True),
                'installed': {'action': 'adopt', 'commissioning': {'network_id': NEW}}}
        for label, bad in (('verify', dict(commit=self.commit, network_id=NEW, verified=False)),
                           ('installed', {'action': 'adopt', 'commissioning': {'network_id': 'other'}}),
                           ('first-install', dict(self.report, qualification_scope='core_only'))):
            with self.subTest(label), TemporaryDirectory() as other:
                keep, self.root = self.root, Path(other).resolve()
                with self.assertRaises(RuntimeError):
                    self.controller(done | {label: bad})
                state = self.root / '.iroha/taira-kusd-deploy'
                self.assertTrue((state / 'commission-attempt.json').exists())
                self.assertFalse((state / 'network.json').exists())
                self.root = keep
        state = self.controller(done)
        self.assertEqual(self.calls, [('inspection', False, False), ('ready', False, False), ('first-install', True, False),
                                      ('verify', True, False), ('installed', True, False)])
        self.assertEqual(json.loads((state / 'network.json').read_text()), {'network_id': NEW})

    def test_lost_connection_never_starts_a_second_genesis(self):
        with self.assertRaises(ConnectionError):
            self.controller({'inspection': {'action': 'initialize'}, 'ready': {}, 'first-install': ConnectionError('lost')})
        with self.assertRaisesRegex(RuntimeError, 'never replay a prior commission'):
            self.controller({'inspection': {'action': 'initialize'}})
        self.assertEqual([label for label, *_ in self.calls], ['inspection'])


if __name__ == '__main__':
    main()
