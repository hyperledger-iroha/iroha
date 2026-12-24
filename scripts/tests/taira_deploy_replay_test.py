"""Offline Taira pre-stop replay tests. No live services or Cargo."""
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import taira_update_test as update
import taira_constants as constants


SELECTED = 'e' * 64
TIP = {'height': 200, 'hash': 'c' * 64}


def report():
    return dict(outcome='matched', tip_height=200, replayed_to=200, divergence=None,
                missing_height=None, start=dict(source='snapshot', height=199),
                taira_replay_compatibility=dict(
                    status='matched_replay', last_archived=100, tip_height=200, tip_hash=TIP['hash'],
                    diagnostic_build=dict(source_revision='a' * 40),
                    node_identity=dict(network_id=constants.NETWORK_ID, genesis_hash=constants.GENESIS_HASH)))


class PrestopReplayTests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.plan = update.plan_for()
        self.g = g = update.guest
        g.NETWORK = self.plan["network_id"] = self.plan["deployment"]["network_id"] = constants.NETWORK_ID
        g.ATTEMPT = root / 'attempt'
        g.ATTEMPT.mkdir(mode=0o700)
        g.STATE_ROOT = root / 'state'
        self.configs = []
        for role in g.ROLES:
            state = g.STATE_ROOT / role
            journal = state / g.KURA_HASH_JOURNAL
            journal.parent.mkdir(parents=True)
            journal.write_bytes(bytes.fromhex(TIP['hash']) * TIP['height'])
            (journal.parents[2] / '.kura.lock').touch()
            snapshots = state / 'snapshots'
            generation = snapshots / 'generations' / SELECTED
            generation.mkdir(parents=True)
            (snapshots / 'generations' / ('f' * 64)).mkdir()
            (snapshots / 'current').write_text(SELECTED + '\n')
            for name in g.SNAPSHOT_ARTIFACTS:
                (generation / name).write_bytes(b'fixture')
            (state / 'pq-finality').mkdir()
            config = root / (role + '.toml')
            config.write_text('fixture = true\n')
            self.configs.append(config)
        self.state = g.STATE_ROOT / g.ROLES[0]

        # Use the fixture owner's UID instead of requiring a root test process.
        self.enterContext(patch.object(g, 'stamp', side_effect=lambda path, directory=False:
                                       g.metadata(Path(path).lstat())))
        self.tip = self.enterContext(patch.object(g, 'native_kura_tip', return_value=TIP))
        self.prefix = self.enterContext(patch.object(g, 'native_kura_hash', return_value=TIP['hash']))
        self.space = dict(device=1, fragment_bytes=4096, available_bytes=32 * 1024**3,
                          available_inodes=100_000)
        capacity = g.load_capacity(self.plan, update.CAPACITY_SOURCE)
        capacity['inspect_filesystem'] = lambda path: dict(anchor=str(path), **self.space)
        self.enterContext(patch.object(g, 'load_capacity', return_value=capacity))
        # macOS sendfile accepts socket destinations only. Exercise the real syscall on Linux.
        if not sys.platform.startswith('linux'):
            self.enterContext(patch.object(g.os, 'sendfile', side_effect=lambda dest, source, offset, n:
                                           os.write(dest, os.pread(source, n, offset))))
        self.run_native = self.enterContext(patch.object(g.subprocess, 'run', side_effect=self.native))
        self.result = report()
        self.exit_code = 0

    def preflight(self):
        return self.g.prestop_replay(self.plan, update.CAPACITY_SOURCE, self.configs)

    def native(self, argv, *, stdout, stderr, cwd, env, **kwargs):
        g = self.g
        root = Path(env['TMPDIR'])
        self.assertEqual(root.parent, g.ATTEMPT)
        self.assertEqual(stat.S_IMODE(root.stat().st_mode), 0o700)
        overlay = root / 'replay.toml'
        self.assertEqual(argv, [str(g.DAEMON), '--config', str(overlay), '--genesis-manifest-json',
                                str(g.GENESIS_MANIFEST), '--sora', '--check-replay'])
        kura = (root / g.KURA_HASH_JOURNAL).parents[2]
        self.assertEqual(tomllib.loads(overlay.read_text()), dict(
            extends=str(self.configs[g.ROLES.index(cwd.name)]),
            kura={'store_dir': str(kura)}, snapshot={'store_dir': str(root / 'snapshots')}))
        self.assertFalse((root / 'pq-finality').exists())
        self.assertTrue((cwd / 'pq-finality').is_dir())
        self.assertEqual(set(os.listdir(root / 'snapshots/generations')), {SELECTED, 'f' * 64})
        self.assertEqual(set(os.listdir(root / 'snapshots/generations' / SELECTED)), g.SNAPSHOT_ARTIFACTS)
        journal = root / g.KURA_HASH_JOURNAL
        self.assertEqual(journal.read_bytes(), (cwd / g.KURA_HASH_JOURNAL).read_bytes())
        self.assertFalse((kura / '.kura.lock').samefile(
            (cwd / g.KURA_HASH_JOURNAL).parents[2] / '.kura.lock'))
        self.assertEqual(stat.S_IMODE(journal.stat().st_mode), 0o600)
        os.write(stdout, json.dumps(self.result).encode())
        return subprocess.CompletedProcess(argv, self.exit_code)

    def test_canonical_id_and_four_private_copies(self):
        self.assertEqual(self.g.ORIGINAL_TAIRA, constants.NETWORK_ID)
        self.assertEqual((self.g.RESET_ORIGIN, self.g.RESET_VALIDATOR_ORIGINS),
                         (constants.RESET_ORIGIN, constants.RESET_VALIDATOR_ORIGINS))
        self.assertEqual(self.preflight(), [{'role': role, 'kura_tip': TIP} for role in self.g.ROLES])
        self.assertEqual(self.run_native.call_count, 4)
        self.assertEqual(self.prefix.call_count, 16)
        self.assertFalse(list(self.g.ATTEMPT.glob('replay-*')))
        first = self.g.retained_public_record(self.g.ATTEMPT, 'check-replay-' + self.g.ROLES[0] + '.capacity.json')
        allocation = first['guest_plan']['allocations'][1]
        self.assertGreaterEqual(allocation['bytes'], 2 * TIP['height'] * 32)
        self.assertGreaterEqual(allocation['inodes'], 2 * len(self.g.SNAPSHOT_ARTIFACTS))

    def test_direct_storage_layout_and_unrelated_state(self):
        for role in self.g.ROLES:
            storage = self.g.STATE_ROOT / role / 'storage'
            (storage / 'kura').rename(storage.with_name('new'))
            storage.rmdir()
            storage.with_name('new').rename(storage)
        self.g.KURA_HASH_JOURNAL = 'storage/blocks/canonical/blocks.hashes'
        self.assertEqual(len(self.preflight()), 4)

    def test_direct_layout_omits_only_detached_tiered_generations(self):
        g = self.g
        storage = self.state / 'storage'
        (storage / 'kura').rename(self.state / 'direct')
        storage.rmdir()
        (self.state / 'direct').rename(storage)
        g.KURA_HASH_JOURNAL = 'storage/blocks/canonical/blocks.hashes'
        for name in ('tiered_state', 'da_wsv_snapshots'):
            tier = storage / name
            tier.symlink_to(self.state, target_is_directory=True)
            with self.assertRaisesRegex(RuntimeError, 'unsafe replay input'):
                g.replay_tree(self.state, SELECTED)
            tier.unlink()
            tier.touch()
            with self.assertRaisesRegex(RuntimeError, 'unsafe replay input'):
                g.replay_tree(self.state, SELECTED)
            tier.unlink()
            old, new = (tier / f'{i:020d}' / 'manifest' / '1.json' for i in (1, 2))
            old.parent.mkdir(parents=True)
            new.parent.mkdir(parents=True)
            old.write_bytes(b'unchanged')
            os.link(old, new)
        inputs = g.replay_tree(self.state, SELECTED)
        g.replay_tree(self.state, SELECTED, output=g.ATTEMPT, expected=inputs)
        for name in ('tiered_state', 'da_wsv_snapshots'):
            self.assertFalse((g.ATTEMPT / 'storage' / name).exists())
        journal = self.state / g.KURA_HASH_JOURNAL
        self.assertEqual((g.ATTEMPT / g.KURA_HASH_JOURNAL).read_bytes(), journal.read_bytes())
        os.link(journal, storage / 'tiered_state' / 'alias')
        with self.assertRaisesRegex(RuntimeError, 'unsafe replay input'):
            g.replay_tree(self.state, SELECTED)

    def test_insufficient_space_stops_before_copy(self):
        self.space['available_bytes'] = 0
        with self.assertRaisesRegex(RuntimeError, 'insufficient guest capacity'):
            self.preflight()
        self.run_native.assert_not_called()
        self.assertFalse(list(self.g.ATTEMPT.glob('replay-*')))

    def test_symlinks_hardlinks_and_fifos_rejected_before_copy(self):
        unsafe = self.state / 'storage/kura/escape'
        for kind in ('file', 'directory', 'hardlink', 'fifo'):
            with self.subTest(kind=kind):
                if kind == 'hardlink':
                    os.link(self.configs[0], unsafe)
                elif kind == 'fifo':
                    os.mkfifo(unsafe)
                else:
                    unsafe.symlink_to(self.state if kind == 'directory' else self.configs[0])
                with self.assertRaisesRegex(RuntimeError, 'unsafe replay input'):
                    self.preflight()
                unsafe.unlink()
        self.run_native.assert_not_called()

    def test_file_replaced_after_sizing_rejected(self):
        with self.assertRaisesRegex(RuntimeError, 'invalid replay snapshot selector'):
            self.g.replay_tree(self.state, '../pq-finality')
        inventory = self.g.replay_tree(self.state, SELECTED)
        journal = self.state / self.g.KURA_HASH_JOURNAL
        journal.write_bytes(b'new')
        with self.assertRaisesRegex(RuntimeError, 'changed'):
            self.g.replay_tree(self.state, SELECTED, output=self.g.ATTEMPT, expected=inventory)

    def test_moving_checkpoint_or_tip_stops_before_replay(self):
        selected = self.g.snapshot_selection(self.g.ROLES[0])
        with patch.object(self.g, 'snapshot_selection', side_effect=[selected, {}]):
            with self.assertRaisesRegex(RuntimeError, 'checkpoint changed'):
                self.preflight()
        self.run_native.assert_not_called()
        self.assertFalse(list(self.g.ATTEMPT.glob('replay-*')))

    def test_tip_move_invalidates_copy(self):
        self.tip.side_effect = [TIP, dict(TIP, height=201)]
        with self.assertRaisesRegex(RuntimeError, 'checkpoint changed'):
            self.preflight()
        self.run_native.assert_not_called()

    def test_replay_exit_fails_closed_and_removes_copies(self):
        self.run_native.side_effect = [subprocess.CompletedProcess([], 1)]
        with self.assertRaisesRegex(RuntimeError, 'native validation failed'):
            self.preflight()
        self.assertFalse(list(self.g.ATTEMPT.glob('replay-*')))
        self.assertFalse((self.g.ATTEMPT / 'replayed-prefixes.json').exists())

    def test_mismatched_candidate_or_history_is_refused(self):
        for key, bad in [('outcome', 'empty'), ('replayed_to', 199), ('missing_height', 5),
                         ('taira_replay_compatibility', None), ('tip_height', 200.0),
                         ('divergence', {}), ('start.height', 200), ('start.source', 'genesis'),
                         ('taira_replay_compatibility.status', 'pending'),
                         ('taira_replay_compatibility.last_archived', 199),
                         ('taira_replay_compatibility.tip_hash', 'b' * 64),
                         ('taira_replay_compatibility.tip_height', 199),
                         ('taira_replay_compatibility.diagnostic_build.source_revision', 'f' * 40),
                         ('taira_replay_compatibility.node_identity.network_id', 'other'),
                         ('taira_replay_compatibility.node_identity.genesis_hash', '1' * 64)]:
            with self.subTest(key=key):
                data = item = report()
                *parents, field = key.split('.')
                for name in parents:
                    item = item[name]
                item[field] = bad
                with self.assertRaises(RuntimeError):
                    self.g.validate_replay(data, TIP)

    def test_live_prefix_change_rejected(self):
        self.prefix.return_value = 'b' * 64
        with self.assertRaisesRegex(RuntimeError, 'prefix hash changed'):
            self.preflight()
        self.assertFalse((self.g.ATTEMPT / 'replayed-prefixes.json').exists())

    def subsequent_network(self):
        network = constants.network_id_from_genesis_hash('1' * 64)
        self.g.NETWORK = self.plan['network_id'] = self.plan['deployment']['network_id'] = network
        del self.result['taira_replay_compatibility']
        self.result['start'] = dict(source='genesis', height=0)

    def conflict(self):
        self.exit_code = 1
        self.prefix.side_effect = lambda role, height: self.g.NETWORK[5:69].lower() if height == 1 else TIP['hash']
        self.result = dict(outcome='incompatible', reason=self.g.HISTORY_CONFLICT,
                           network_id=self.g.NETWORK, tip_height=200, tip_hash=TIP['hash'],
                           boundary_height=170, boundary_hash=TIP['hash'])

    def test_subsequent_network_must_also_prove_replay(self):
        self.subsequent_network()
        self.assertEqual(len(self.preflight()), 4)
        self.assertEqual(self.run_native.call_count, 4)

    def test_history_conflict_is_bound_to_original_ledger_and_attempt(self):
        self.conflict()
        decision = self.preflight()
        self.assertEqual(decision['decision'], 'incompatible')
        self.assertEqual(decision['reason'], 'history_boundary_requires_genesis_replay')
        self.assertEqual(decision['tips'], [dict(role=role, kura_tip=TIP) for role in self.g.ROLES])
        self.assertEqual(self.run_native.call_count, 4)
        self.assertLess(len(json.dumps(decision)), 4096)
        for field, bad in [('network_id', 'hash:invalid'), ('decision', 'unknown'), ('tips', []),
                           ('reason', 'unsupported'), ('commit', '0' * 40), ('operation', 'update-' + 'f' * 32),
                           ('deployment_sha256', '0' * 64)]:
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                self.g.validate_incompatible_decision(dict(decision, **{field: bad}), self.plan)
        self.plan['deployment']['ports'][0] += 1
        with self.assertRaises(RuntimeError):
            self.g.validate_incompatible_decision(decision, self.plan)

    def test_missing_runtime_requires_identical_selection_and_definition(self):
        self.conflict()
        self.result.update(reason=self.g.DEFINITION_CONFLICT, selection_id='a' * 64,
                           missing_definition='b' * 64)
        decision = self.preflight()
        self.assertEqual(decision['reason'], 'missing_runtime_definition')
        original = self.g.replay_conflict(self.result, TIP, self.g.ROLES[0])
        for key in ('selection_id', 'missing_definition'):
            changed = dict(self.result, **{key: 'f' * 64})
            self.assertNotEqual(original, self.g.replay_conflict(changed, TIP, self.g.ROLES[0]))
            del changed[key]
            with self.assertRaises(RuntimeError):
                self.g.replay_conflict(changed, TIP, self.g.ROLES[0])

    def test_subsequent_certified_divergence_precedes_stop(self):
        self.subsequent_network()
        self.exit_code = 1
        self.prefix.side_effect = lambda role, height: self.g.NETWORK[5:69].lower() if height == 1 else TIP['hash']
        self.result.update(outcome='diverged', replayed_to=155, divergence=dict(
            height=156, component='world_state_root', expected='a' * 64, actual='b' * 64,
            differing_components=['world_state_root']))
        decision = self.preflight()
        self.assertEqual(decision['reason'], self.g.RESULT_CONFLICT)
        self.assertEqual(self.run_native.call_count, 4)
        events, records, _, _ = update.CoordinatorTests().simulate(replay=lambda *args: decision)
        self.assertEqual(records['incompatible.json'], decision)
        self.assertNotIn('stop-intent.json', records)
        self.assertNotIn('stop-all', events)
        self.assertNotIn('config-retirement-install', events)

    def test_same_reason_different_boundary_is_not_consensus(self):
        self.conflict()

        def mixed(*args, **kwargs):
            if self.run_native.call_count == 4:
                self.result['boundary_height'] += 1
            return self.native(*args, **kwargs)

        self.run_native.side_effect = mixed
        with self.assertRaisesRegex(RuntimeError, 'validators disagree'):
            self.preflight()
        self.assertFalse((self.g.ATTEMPT / 'incompatible.json').exists())

    def test_generic_error_timeout_absence_and_corrupt_data_are_not_incompatibility(self):
        self.conflict()
        for change in [dict(outcome='missing_history'), dict(outcome='empty'), dict(outcome='matched'),
                       dict(reason='IO error'), dict(tip_height=201), dict(boundary_height=200), dict(boundary_height=1),
                       dict(boundary_hash='9' * 64), dict(network_id='other'), dict(tip_hash='9' * 64)]:
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.g.replay_conflict(dict(self.result, **change), TIP, self.g.ROLES[0])
        self.run_native.side_effect = subprocess.TimeoutExpired('fixture', 2)
        with self.assertRaises(subprocess.TimeoutExpired):
            self.preflight()
        self.assertFalse((self.g.ATTEMPT / 'incompatible.json').exists())

    def test_unreadable_and_unknown_mismatch_reports_are_not_incompatibility(self):
        self.subsequent_network()
        for component, height in [('world_state_accumulator', 156), ('world_state_root', 155),
                                  ('world_state_root', 156),
                                  ('result', 156), ('validity', 156), ('unknown', 156)]:
            self.result.update(outcome='diverged', replayed_to=155, divergence=dict(
                height=height, component=component, expected='unreadable', actual='other',
                differing_components=[component]))
            with self.subTest(component=component), self.assertRaises(RuntimeError):
                self.g.replay_conflict(self.result, TIP, self.g.ROLES[0])

    def test_only_a_readable_genesis_certificate_can_prove_genesis_divergence(self):
        self.subsequent_network()
        self.result.update(outcome='diverged', replayed_to=0, divergence=dict(
            height=1, component='result', expected='a' * 64, actual='a different genesis result',
            differing_components=['result']))
        conflict = self.g.replay_conflict(self.result, TIP, self.g.ROLES[0])
        self.assertEqual(conflict[0], self.g.RESULT_CONFLICT)
        self.result['divergence']['expected'] = 'unreadable'
        with self.assertRaisesRegex(RuntimeError, 'unverified genesis'):
            self.g.replay_conflict(self.result, TIP, self.g.ROLES[0])

    def test_apply_failure_precedes_stop_or_config_installation(self):
        replay = Mock(side_effect=RuntimeError('unknown replay outcome'))
        events, records, _, _ = update.CoordinatorTests().simulate('replay', replay=replay)
        replay.assert_called_once()
        self.assertIn('verify-units', events)
        self.assertNotIn('stop-intent.json', records)
        self.assertNotIn('stop-all', events)
        self.assertNotIn('config-retirement-install', events)

    def test_first_update_accepts_only_the_consumed_token_on_an_original_process(self):
        g, row = self.g, self.plan['units'][0]
        props = dict(ActiveState='active', SubState='running', ControlPID='0', MainPID='1000')
        cmd = g.unit_command(g.base64.b64decode(row['before']))
        argv = ('\0'.join([*cmd, '--sumeragi-assert-fresh-key']) + '\0').encode()
        with patch.object(g, 'systemd', return_value=props), \
             patch.object(g, 'retained_identity', return_value=dict(executable=cmd[0])), \
             patch.object(g, 'public_identity', return_value=TIP), \
             patch.object(g.os, 'readlink', return_value=cmd[0]), patch.object(Path, 'read_bytes', return_value=argv):
            with self.assertRaisesRegex(RuntimeError, 'argv differs'):
                g.observe(row)
            with patch.object(g, 'INITIAL_DAEMONS', {row['role']: {}}):
                self.assertEqual(g.observe(row)['public'], TIP)
                with self.assertRaisesRegex(RuntimeError, 'argv differs'):
                    g.observe(row, after=True)
                (self.state / 'sumeragi-first-boot').touch()
                with self.assertRaisesRegex(RuntimeError, 'argv differs'):
                    g.observe(row)


if __name__ == '__main__':
    unittest.main()
