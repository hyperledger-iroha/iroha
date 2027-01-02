"""Later runs of the controller on the installed XOR and KUSD network, offline.

The network is pinned and its four seats are occupied. No commissioning packet is used here. SSH, builds,
systemd and the native programs are simulated. Selection, records, pins and refusals are the real ones.
"""
import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from unittest import TestCase, main
from unittest.mock import patch

import deploy_taira as d
import taira_deploy_host as h
import taira_validator_unit as units

NEW = d.constants.network_id_from_genesis_hash('ab' * 31 + 'ad')
OTHER = d.constants.network_id_from_genesis_hash('cd' * 31 + 'cf')
REV, OLD = 'a' * 40, 'b' * 40
PORTS = [25880, 25881, 25882, 25883]
RENDERER = hashlib.sha256((Path(units.__file__)).read_bytes()).hexdigest()
DIGESTS = {name: '%064x' % i for i, (name, _) in enumerate(h.guest.UPDATE_BINARIES, 1)}
UPDATE = 'update-' + '1' * 32


def verified(commit, network):
    """Include distinct native receipts for all mandatory public operations."""
    algorithms = list(d.founding.SIGNING_ALGORITHMS)
    transfers = {name: f"{i:064x}" for i, name in enumerate(algorithms, 10)}
    return dict(commit=commit, network_id=network, verified=True, algorithms=algorithms,
                public_nexus=dict(network_id=network, account="new-wallet",
                                  ram_lfe_affine=dict(network_id=network, challenge="a"*64, profile_identity="b"*64,
                                                      output=list(range(32)), output_level=0, galois_applications=22,
                                                      production_qualified=False),
                                  token=dict(definition="asset", transfers=transfers, registration_height=34,
                                             registered_by="another-wallet",
                                             create="1"*64, mint="2"*64, sccp="3"*64),
                                  contract=dict(address="contract", read=8, deploy="4"*64, call="5"*64)))


def installed(network=NEW):
    """The record that the host reports for a completed first installation."""
    return dict(schema='taira.runtime-deployment.v2', provider='ovh', network_id=network,
                public_origin=h.guest.public_origin(network), config_root=str(h.CONFIG), config_release=OLD,
                runtime_root=str(h.RUNTIME), state_root=str(h.STATE), ports=PORTS,
                genesis_manifest=str(h.RUNTIME / 'cutover/network/genesis.json'), roles=list(h.ROLES),
                replay_floor=120, renderer_sha256=RENDERER, config_filename='config.toml',
                kura_hash_journal=h.JOURNALS[0], current=dict(kind='observed-installation', commit=OLD, daemons={
                    role: dict(command=f'{h.CONFIG}/{role}/current/bin/iroha3d_taira',
                               resolved=f'{h.CONFIG}/{role}/releases/{OLD}/bin/iroha3d_taira',
                               size=1200000, sha256=DIGESTS['iroha3d_taira']) for role in h.ROLES}))


class Case(TestCase):
    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.on = lambda *args, **kw: stack.enter_context(patch.object(*args, **kw))
        self.root = Path(stack.enter_context(TemporaryDirectory())).resolve()


class TestController(Case):
    def setUp(self):
        super().setUp()
        self.state = self.root / '.iroha/taira-kusd-deploy'
        self.state.mkdir(mode=0o700, parents=True)
        self.anchor = self.state / 'network.json'
        d.retry.write_public(self.anchor, {'network_id': NEW})
        (self.root / 'identity').touch()
        pin = self.state / 'ovh_known_hosts'
        d.retry.write_public_bytes(pin, b'[51.161.218.175]:2222 ssh-ed25519 sample\n')
        self.profile = dict(signer='3' * 40, zig_sha256='4' * 64, cargo_zigbuild_sha256='5' * 64, base_port=PORTS[0],
                            identity=str(self.root / 'identity'), known_hosts=str(pin), edge_user='taira-kusd-edge')
        result = self.root / 'result.json'
        d.retry.write_public(result, {'commit': REV})
        self.on(Path, 'home', return_value=self.root)
        self.on(d, 'progress')
        self.on(d, 'signed_sources')
        self.on(d.founding, 'BRIDGE_SELECTION', '6' * 64)
        self.on(d.founding, '_race_steps')
        self.on(d.founding, 'CLOCK_KEY', 'ed0120' + '7B' * 32)
        self.on(d, 'approve_settings', return_value=self.profile)
        self.on(d.retry, 'validate_ovh_known_hosts')
        self.head = self.on(d.build, 'signed_head', return_value=(REV, self.profile['signer']))
        self.build = self.on(d.build, 'build_release', side_effect=lambda *a, commit, **kw: d.build.Release(
            commit, result, {}, DIGESTS))
        self.local = self.on(d, 'local', side_effect=AssertionError('no local program expected'))
        self.remote = self.on(d, 'remote')

    def run_with(self, *answers, arguments=()):
        self.remote.reset_mock()
        self.remote.side_effect = list(answers)
        with contextlib.redirect_stderr(io.StringIO()):
            d.deploy(d.parser().parse_args(['--state-dir', str(self.state), *arguments]))

    def asked(self):
        return [call.args[3] for call in self.remote.call_args_list]

    def assert_pinned_and_unfinished(self):
        self.assertEqual(d.read(self.anchor), {'network_id': NEW})
        self.assertEqual(list(self.state.glob('attempt-*/completed.json')), [])

    def test_same_release_is_only_verified(self):
        self.head.return_value = (OLD, self.profile['signer'])
        self.run_with({'action': 'adopt', 'deployment': installed()}, verified(OLD, NEW))
        self.assertEqual(self.asked(), ['inspect_host', 'verify_running'])
        inspection, verification = (call.args[4:] for call in self.remote.call_args_list)
        self.assertEqual(inspection, (NEW, PORTS, RENDERER, OLD, None, None))
        self.assertEqual(verification, (NEW, PORTS, RENDERER, OLD, DIGESTS, list(d.founding.SIGNING_ALGORITHMS)))
        done, = self.state.glob('attempt-*/completed.json')
        self.assertEqual(d.read(done), dict(commit=OLD, network_id=NEW, fresh_genesis=False))
        self.assertEqual(d.read(self.anchor), {'network_id': NEW})

    def test_incomplete_paid_exercise_keeps_anchor_without_completion(self):
        self.head.return_value = (OLD, self.profile['signer'])
        for drop in ("sccp", "transfers", "registration_height", "registered_by"):
            result = verified(OLD, NEW)
            del result["public_nexus"]["token"][drop]
            with self.subTest(drop), self.assertRaises(RuntimeError):
                self.run_with({"action": "adopt", "deployment": installed()}, result)
            self.assert_pinned_and_unfinished()
        result = verified(OLD, NEW)
        result["public_nexus"]["token"]["sccp"] = result["public_nexus"]["contract"]["call"]
        with self.assertRaisesRegex(RuntimeError, "reused"):
            self.run_with({"action": "adopt", "deployment": installed()}, result)
        self.assert_pinned_and_unfinished()

    def test_exercise_requires_nonissuer_and_checked_affine_result(self):
        result = verified(OLD, NEW)
        report = result["public_nexus"]
        report["token"]["registered_by"] = report["account"]
        with self.assertRaisesRegex(RuntimeError, "SCCP"):
            h.validate_public_receipt(report, NEW, result["algorithms"])
        for change in (None, {"network_id": OTHER}, {"production_qualified": True}, {"output": [0] * 31},
                       {"output": [257] * 32}, {"challenge": "bad"}, {"galois_applications": 0}):
            report = verified(OLD, NEW)["public_nexus"]
            if change is None:
                del report["ram_lfe_affine"]
            else:
                report["ram_lfe_affine"].update(change)
            with self.subTest(change=change), self.assertRaisesRegex(RuntimeError, "RAM-LFE"):
                h.validate_public_receipt(report, NEW, result["algorithms"])

    def test_public_exercise_uses_fresh_credentials_and_all_four_policies(self):
        result = verified(OLD, NEW)
        names = result["algorithms"]
        policy = dict(network_id=NEW, network_prefix=369, allowed_signing=names)
        read = self.on(h.guest, "public_get", return_value=policy)
        run = self.on(h.subprocess, "run")
        run.return_value.stdout = json.dumps(result["public_nexus"]).encode()
        self.assertEqual(h.verify_public(Path("/installed/iroha"), NEW, names)["public_nexus"],
                         result["public_nexus"])
        self.assertEqual([c.args for c in read.call_args_list], [(i, "/v1/accounts/capabilities") for i in range(4)])
        self.assertEqual(run.call_args.args[0], ["/installed/iroha", "taira", "verify-public", "--network-id",
                                                NEW, "--public-root", "https://taira.sora.org:9445"])
        self.assertEqual(set(run.call_args.kwargs["env"]), {"PATH", "LC_ALL"})
        run.reset_mock()
        read.side_effect = [policy] * 3 + [dict(policy, allowed_signing=names[:-1])]
        with self.assertRaisesRegex(RuntimeError, "policy differs"):
            h.verify_public(Path("/installed/iroha"), NEW, names)
        with self.assertRaisesRegex(RuntimeError, "retired"):
            h.verify_public(Path("/installed/iroha"), h.guest.REPLACEABLE_TAIRA, names)
        run.assert_not_called()

    def test_unproved_repeat_is_not_reported_as_complete(self):
        self.head.return_value = (OLD, self.profile['signer'])
        for proof in ({}, dict(commit=REV, network_id=NEW, verified=True), dict(commit=OLD, network_id=OTHER, verified=True),
                      dict(commit=OLD, network_id=NEW, verified=False)):
            with self.subTest(proof), self.assertRaisesRegex(RuntimeError, 'does not match this deployment'):
                self.run_with({'action': 'adopt', 'deployment': installed()}, proof)
        self.assert_pinned_and_unfinished()

    def updater(self, change=lambda record: None, outcome=None):
        phases = []

        def program(script, arguments, attempt, phase):
            phases.append(phase)
            self.assertEqual(script, 'taira_update.py')
            record = d.read(attempt / 'deployment.json')
            self.assertEqual((record['network_id'], record['ports'], record['runtime_root']), (NEW, PORTS, str(h.RUNTIME)))
            self.assertIn('StrictHostKeyChecking=yes', record['guest_ssh']['argv'])
            if phase == 'observe':
                return None
            self.assertEqual(arguments[arguments.index('--expected-signer') + 1], self.profile['signer'])
            path = attempt / 'update'
            path.mkdir(mode=0o700)
            plan = dict(deployment=record, commit=REV, operation=UPDATE)
            following = d.update.successor_deployment(plan, b'plan', path)
            change(following)
            d.retry.write_public(path / 'next-deployment.json', following)
            return outcome
        self.local.side_effect = program
        return phases

    def test_other_release_goes_through_the_updater(self):
        phases = self.updater()
        self.run_with({'action': 'adopt', 'deployment': installed()}, verified(REV, NEW))
        self.assertEqual((phases, self.asked()), (['observe', 'update'], ['inspect_host', 'verify_running']))
        done, = self.state.glob('attempt-*/completed.json')
        self.assertEqual(d.read(done), dict(commit=REV, network_id=NEW, fresh_genesis=False))
        self.assertEqual(d.read(self.anchor), {'network_id': NEW})

    def test_update_to_another_release_or_network_is_refused(self):
        for change in (lambda record: record['current'].update(commit='c' * 40),
                       lambda record: record.update(network_id=OTHER)):
            self.updater(change)
            with self.subTest(), self.assertRaises((RuntimeError, ValueError)):
                self.run_with({'action': 'adopt', 'deployment': installed()})
        self.assert_pinned_and_unfinished()

    def test_another_live_network_stops_before_the_build(self):
        for network in (OTHER, h.guest.ORIGINAL_TAIRA, h.guest.REPLACEABLE_TAIRA):
            with self.subTest(network), self.assertRaisesRegex(RuntimeError, 'network or installation root changed'):
                self.run_with({'action': 'adopt', 'deployment': installed(network)})
        self.build.assert_not_called()
        self.assert_pinned_and_unfinished()

    def test_empty_seats_behind_a_pinned_network_never_start_a_genesis(self):
        for action, message in (('initialize', 'reviewed commission packet'), ('catalog8-occupied', 'BPNG catalog8')):
            with self.subTest(action), self.assertRaisesRegex(RuntimeError, message):
                self.run_with({'action': action})
        self.assertEqual(self.asked(), ['inspect_host'])
        self.build.assert_not_called()
        self.assert_pinned_and_unfinished()

    def test_pin_and_commission_exclude_each_other(self):
        with self.assertRaisesRegex(RuntimeError, 'invalid first-install request'):
            self.run_with(arguments=('--commission-sha256', 'd' * 64))
        self.anchor.unlink()
        with self.assertRaisesRegex(RuntimeError, 'unanchored seats require'):
            self.run_with()
        self.remote.assert_not_called()

    def test_only_the_own_state_folder_is_used(self):
        for name in ('taira-deploy', 'other'):
            with self.subTest(name), self.assertRaisesRegex(RuntimeError, 'isolated controller state'):
                d.deploy(d.parser().parse_args(['--state-dir', str(self.root / '.iroha' / name)]))
        self.remote.assert_not_called()


class TestHost(Case):
    """Real unit texts below a private folder, beside the units of the older validators."""

    def setUp(self):
        super().setUp()
        self.paths = {key: str(getattr(h, key)) for key in ('RUNTIME', 'STATE', 'CONFIG')}
        for key in ('RUNTIME', 'STATE', 'CONFIG', 'UNITS'):
            path = self.root / key
            path.mkdir(mode=0o700)
            self.on(h, key, path)
        for name in h.CATALOG_UNITS:
            (h.UNITS / name).write_text('the older validators keep running')
        self.on(h.guest, 'deployment_locks', side_effect=lambda _: contextlib.nullcontext())
        self.on(h.guest, 'native_digest', side_effect=lambda path: DIGESTS[path.name])
        self.identity = self.on(h.guest, 'public_identity', return_value={'height': 120})

        def stamp(path, directory=False):
            info = Path(path).lstat()
            return [info.st_dev, info.st_ino, info.st_mode, 0, 0, info.st_nlink, info.st_size, 0, 0]
        self.on(h.guest, 'stamp', side_effect=stamp)
        for name in ('ROLES', 'PORTS', 'NETWORK', 'STATE_ROOT', 'KURA_HASH_JOURNAL'):
            self.on(h.guest, name, None, create=True)
        network = h.RUNTIME / 'cutover/network'
        network.mkdir(mode=0o700, parents=True)
        (network / 'genesis.json').write_text('{}')
        for i, role in enumerate(h.ROLES):
            release = h.CONFIG / role / 'releases' / OLD
            (release / 'bin').mkdir(parents=True)
            (release / 'bin/iroha3d_taira').write_bytes(b'exe')
            (h.CONFIG / role / 'current').symlink_to(release)
            journal = h.STATE / role / h.JOURNALS[0]
            journal.parent.mkdir(parents=True)
            journal.touch()
            text = units.render(role, str(network / f'runtime/taira-runtime-signers/peer{i}.private_key'),
                                config_file='config.toml')
            self.assertIn(self.paths['CONFIG'], text)
            h.unit_path(role).write_text(text.replace(self.paths['CONFIG'], str(h.CONFIG)))

    def inspect(self, network=NEW, commit=OLD):
        return h.inspect_host(network, PORTS, RENDERER, commit)

    def select_update(self):
        for role in h.ROLES:
            unit = h.unit_path(role)
            before = unit.read_text()
            after = before.replace(f'{h.CONFIG}/{role}/current/bin/iroha3d_taira',
                                   f'{h.RUNTIME}/release-{REV}-{UPDATE}/bin/iroha3d_taira')
            self.assertNotEqual(before, after)
            unit.write_text(after)
        retained = h.RUNTIME / UPDATE
        retained.mkdir(mode=0o700)
        plan = dict(commit=REV, network_id=NEW, operation=UPDATE, deployment=installed())
        d.retry.write_public(retained / 'intent.json', plan)
        return retained, plan

    def test_running_network_is_adopted_beside_the_older_validators(self):
        record = self.inspect()
        self.assertEqual(record['action'], 'adopt')
        deployment = record['deployment']
        self.assertEqual({key: deployment[key] for key in ('network_id', 'public_origin', 'ports', 'replay_floor')}, dict(
            network_id=NEW, public_origin='https://taira.sora.org:9445', ports=PORTS, replay_floor=120))
        self.assertEqual({row['command'] for row in deployment['current']['daemons'].values()},
                         {f'{h.CONFIG}/{role}/current/bin/iroha3d_taira' for role in h.ROLES})
        for name in h.CATALOG_UNITS:
            self.assertEqual((h.UNITS / name).read_text(), 'the older validators keep running')

    def test_update_starts_from_the_lowest_native_checkpoint(self):
        def events(height):
            return [dict(message=f'Successfully created a snapshot of state at_height={height}', time_us=10)]
        self.on(h.guest, 'systemd', return_value={'InvocationID': 'a' * 32})
        self.on(h.guest, 'snapshot_events', side_effect=[*(events(n) for n in (120, 117, 119, 118)), []])
        self.assertEqual(self.inspect(commit=REV)['deployment']['replay_floor'], 117)
        with self.assertRaisesRegex(RuntimeError, 'no native positive-height'):
            self.inspect(commit=REV)

    def test_existing_networks_other_ports_and_missing_pin_are_refused(self):
        for network in (h.guest.ORIGINAL_TAIRA, h.guest.REPLACEABLE_TAIRA):
            with self.subTest(network), self.assertRaisesRegex(RuntimeError, 'approved isolated profile'):
                self.inspect(network)
        with self.assertRaisesRegex(RuntimeError, 'approved isolated profile'):
            h.inspect_host(NEW, [28880, 28881, 28882, 28883], RENDERER, OLD)
        with self.assertRaisesRegex(RuntimeError, 'require a bound attempt'):
            self.inspect(None)

    def test_mixed_seats_are_refused(self):
        (h.CONFIG / h.ROLES[2] / 'current').unlink()
        self.assertEqual(self.inspect(), {'action': 'catalog8-occupied'})
        for name in h.CATALOG_UNITS:
            (h.UNITS / name).unlink()
        with self.assertRaisesRegex(RuntimeError, 'mixed validator selectors'):
            self.inspect()

    def test_updated_network_needs_its_own_completed_record(self):
        retained, plan = self.select_update()
        with self.assertRaises(FileNotFoundError):
            self.inspect()
        done = dict(commit=REV, network_id=NEW, state_preserved=True, runtime_update_complete=True)
        for change in (dict(state_preserved=False), dict(runtime_update_complete=False), dict(commit=OLD),
                       dict(network_id=OTHER)):
            (retained / 'result.json').write_text(json.dumps(dict(done, **change)))
            (retained / 'result.json').chmod(0o600)
            with self.subTest(change), self.assertRaisesRegex(RuntimeError, 'completed update'):
                self.inspect()
        (retained / 'result.json').write_text(json.dumps(done))
        self.assertEqual(self.inspect(), {'action': 'resume', 'plan': plan})

    def verify(self, commit, digests=DIGESTS):
        return h.verify_running(NEW, PORTS, RENDERER, commit, digests)

    def test_every_live_program_and_label_is_checked(self):
        reader = os.readlink
        target = {'at': lambda role: h.CONFIG / role / 'releases' / OLD / 'bin/iroha3d_taira'}

        def readlink(path, *args, **kw):
            if str(path).startswith('/proc/'):
                return str(target['at'](h.ROLES[int(str(path).split('/')[2]) - 1]))
            return reader(path, *args, **kw)
        self.on(h.os, 'readlink', side_effect=readlink)
        probe = self.on(h.guest, 'public_probe', return_value=b'Ready')
        label = self.on(h.guest, 'require_inrou_label')
        names = []
        self.on(h.guest, 'systemd', side_effect=lambda unit: names.append(unit) or dict(
            MainPID=unit[-9], SubState='running', ActiveState='active'))
        proof = dict(commit=OLD, network_id=NEW, verified=True)
        self.assertEqual(self.verify(OLD), proof)
        self.assertEqual(set(names), {f'taira-kusd-validator-{i}.service' for i in range(1, 5)})
        self.assertEqual([call.args for call in probe.call_args_list], [(i, '/readyz') for i in range(4)])
        self.assertEqual([call.args for call in label.call_args_list],
                         [(role, i, OLD, None) for i, role in enumerate(h.ROLES, 1)])
        with self.assertRaisesRegex(RuntimeError, 'release changed'):
            self.verify(REV)
        with self.assertRaisesRegex(RuntimeError, 'installed attachment_sanitizer'):
            self.verify(OLD, dict(DIGESTS, attachment_sanitizer='0' * 64))
        with self.assertRaisesRegex(RuntimeError, 'incomplete release'):
            self.verify(OLD, dict(list(DIGESTS.items())[1:]))
        label.side_effect = RuntimeError("runs under AppArmor label 'unconfined'")
        with self.assertRaisesRegex(RuntimeError, 'unconfined'):
            self.verify(OLD)
        label.side_effect = None
        right, target['at'] = target['at'], lambda role: '/srv/taira/other/iroha3d_taira'
        with self.assertRaisesRegex(RuntimeError, 'not running the selected executable'):
            self.verify(OLD)
        target['at'] = right
        # After an update the programs run from its own release folder.
        retained, _ = self.select_update()
        d.retry.write_public(retained / 'result.json', dict(
            commit=REV, network_id=NEW, state_preserved=True, runtime_update_complete=True))
        target['at'] = lambda role: h.RUNTIME / f'release-{REV}-{UPDATE}/bin/iroha3d_taira'
        label.reset_mock()
        self.assertEqual(self.verify(REV), dict(proof, commit=REV))
        self.assertEqual([call.args for call in label.call_args_list],
                         [(role, i, REV, UPDATE) for i, role in enumerate(h.ROLES, 1)])


if __name__ == '__main__':
    main()
