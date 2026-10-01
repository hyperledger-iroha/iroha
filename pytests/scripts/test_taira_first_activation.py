"""Focused first-activation predecessor/replay contracts; no hosts, builds or signing."""
from __future__ import annotations

import base64
import copy
import importlib.util
from pathlib import Path
import stat
import sys
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts'))
import taira_update as runner
import taira_validator_unit as renderer


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    return value


def guest():
    return load(ROOT / 'scripts/taira_update_guest.py', 'first_activation_guest_test')


@pytest.fixture
def carrier():
    fixtures = load(Path(__file__).with_name('test_taira_native_carrier_build.py'),
                    'first_activation_carrier_fixtures')
    plan = fixtures.plan.__wrapped__()
    plan['source']['commit'] = '9' * 40
    plan['environment'].update(IROHA_GIT_COMMIT_HASH='9' * 40, VERGEN_GIT_SHA='9' * 40)
    native = fixtures.owner
    target = Path(plan['target_dir'])
    frozen = target / 'taira-release-sources' / runner.sha(bytes(target))[:24] / 'source'
    plan['environment']['CARGO_ZIGBUILD_ZIG_PATH'] = str(frozen / 'scripts/zig_linux_gnu.py')
    source = {key: plan['source'][key] for key in ('commit', 'tree', 'signer', 'cargo_lock_sha256')}
    source.update(checkout_snapshot_sha256='1' * 64,
                  controller_sha256={name: runner.sha(raw) for name, raw in native.LOADED_SOURCE.items()})
    artifacts = [{'name': name, 'package': package, 'path': plan['output_dir'] + '/bin/' + name,
                  'sha256': '3' * 64, 'size': 64} for name, package in native.BINARIES]
    manifest = {'schema': native.RESULT_SCHEMA, 'profile': 'dev', 'target': native.TARGET,
        'checks_run': False, 'native_release_qualified': False, 'application_ready': False,
        'deployed': False, 'jobs': 6, 'warm_target_reused': True,
        'repo_root': plan['source']['repo_root'], 'source_root': str(frozen),
        'target_dir': plan['target_dir'], 'lane_owner_repo_root': plan['lane_owner_repo_root'],
        'plan_sha256': runner.sha(runner.canonical_public(plan)), 'cwd': '/',
        'argv': native.build_command(frozen, target, plan['environment']['CARGO']),
        'environment': copy.deepcopy(plan['environment']),
        'tools': {name: dict(row, identity=[1, 2, stat.S_IFREG | 0o755, 1, 1000, 1000, row['size'], 3, 4])
                  for name, row in plan['tools'].items()},
        'source_before': copy.deepcopy(source), 'source_after': copy.deepcopy(source), 'source_final': source,
        'frozen_snapshot_sha256': '4' * 64, 'capacity_observation': [],
        'source_public_key': dict(plan['source']['public_key'],
              retained_path=plan['output_dir'] + '/source-signer-public-key.gpg'),
        'exit_code': 0, 'source_unchanged': True, 'toolchain_unchanged': True, 'artifacts': artifacts,
        'cargo_emissions': {name: fixtures.emission(name, package, frozen, target)
                            for name, package in native.BINARIES}, 'finished_ns': 200}
    return plan, manifest


@pytest.fixture
def planned(carrier, monkeypatch):
    fixtures = load(Path(__file__).with_name('test_taira_adoption.py'), 'first_activation_adoption_fixtures')
    adopted = fixtures.plan.__wrapped__()
    originals, observations, peers = [], [], []
    for index, row in enumerate(adopted['roles']):
        role = row['role']
        row['argv'][2] = row['argv'][2].replace('config.toml', 'beacon.toml')
        raw = renderer.render(role, '/private/role-key', '/private/role-seed').encode()
        raw = raw.replace(f'/srv/taira/{role}/current/bin/iroha3d_taira'.encode(), row['daemon']['path'].encode(), 1)
        raw = raw.replace(b'/config/config.toml', b'/config/beacon.toml')
        row['unit'] = fixtures.ref(row['unit']['path'], raw)
        originals.append({'role': role, 'bytes': base64.b64encode(raw).decode(), 'sha256': runner.sha(raw)})
        observations.append({'role': role, 'systemd': {'InvocationID': str(index + 1) * 32,
            'ActiveState': 'active', 'SubState': 'running', 'MainPID': '123', 'ControlPID': '0',
            'NRestarts': '0', 'Job': ''}, 'selector_stamp': [1] * 9,
            'selector_target': row['selector']['target'], 'files': {},
            'store': [{'path': '/var/lib/taira/' + role, 'stamp': [1] * 9}]})
        peers.append({'role': role, 'height': 8, 'tip_hash': '8' * 64, 'context_id': '7' * 64})
    plan_sha = runner.sha(runner.canonical_public(adopted))
    baseline = {'schema': 'taira.ledger-adoption.baseline.v1', 'operation': adopted['operation'],
        'commit': adopted['source']['commit'], 'network_id': adopted['genesis']['network_id'],
        'authorization': {'owner_signer': adopted['owner_signer'], 'plan_sha256': plan_sha,
                          'signature_sha256': 'a' * 64, 'owner_key_sha256': 'b' * 64,
                          'exact_plan_signature_verified': True},
        'authorization_originals': {'plan': {'path': '/srv/taira/adoption/intent.json',
                    'sha256': plan_sha, 'size': len(runner.canonical_public(adopted))},
            'signature': {'path': '/srv/taira/adoption/intent.sig', 'sha256': 'a' * 64, 'size': 1},
            'owner_public_key': {'path': '/srv/taira/adoption/owner-public.gpg', 'sha256': 'b' * 64, 'size': 1}},
        'inspection': {}, 'peers': peers, 'before': copy.deepcopy(observations), 'after': observations,
        'release_classification': adopted['release_classification'], 'signed_genesis_stamp': [1] * 9,
        'current_state_invariance_verified': True, 'baseline_published': True,
        'native_release_qualified': False, 'runtime_update_complete': False,
        'historical_stop_or_restore_claimed': False, 'application_ready': False,
        'read_only_observation': True, 'reset_owner_preserved': True, 'observation_lease': {},
        'validator_state_mutated': False, 'transaction_submitted': False, 'published_at_ns': 101}
    deployment = {'schema': 'taira.runtime-deployment.v1', 'guest_ssh': {}, 'backing_ssh': {},
        'backing_path': '/approved/mac/guest', 'runtime_root': '/srv/taira', 'state_root': '/var/lib/taira',
        'config_root': '/srv/taira', 'config_release': adopted['source']['commit'],
        'genesis_manifest': adopted['genesis']['artifact']['path'],
        'network_id': adopted['genesis']['network_id'], 'public_origin': 'https://test.example',
        'roles': [row['role'] for row in adopted['roles']], 'ports': [8080, 8081, 8082, 8083],
        'replay_floor': 1, 'renderer_sha256': runner.sha((ROOT / 'scripts/taira_validator_unit.py').read_bytes()),
        'current': {'commit': adopted['source']['commit'], 'attempt_name': adopted['operation'],
                    'plan_schema': adopted['schema'], 'result_schema': baseline['schema'],
                    'local_plan': '/owner/adoption-plan.json', 'local_plan_sha256': plan_sha,
                    'local_baseline': '/owner/baseline.json',
                    'local_baseline_sha256': runner.sha(runner.canonical_public(baseline))}}
    monkeypatch.setattr(runner.retry, 'validate_ssh', lambda _: ['/usr/bin/ssh'])
    carrier_plan, manifest = carrier
    worker = guest()
    value = runner.make_first_activation_plan(manifest, carrier_plan, deployment, adopted, baseline,
        {'schema': 'taira.first-activation.unit-originals.v1', 'units': originals},
        worker, 'update-' + 'f' * 32, adopted['owner_signer'], now_ns=300)
    return value, worker


def test_exact_dev_carrier_keeps_both_binaries_and_unqualified_flags(carrier):
    plan, manifest = carrier
    assert runner.validate_native_carrier(manifest, plan) == manifest['artifacts']


@pytest.mark.parametrize('mutate', [
    lambda m: m.update(profile='release'), lambda m: m.update(checks_run=True),
    lambda m: m.update(exit_code=True), lambda m: m.update(native_release_qualified=True),
    lambda m: m.update(source_unchanged=False), lambda m: m['source_final'].update(tree='0' * 40),
    lambda m: m['environment'].update(IROHA_GIT_COMMIT_HASH='0' * 40),
    lambda m: m['tools']['cargo'].update(sha256='0' * 64),
    lambda m: m['cargo_emissions']['iroha']['profile'].update(test=True),
    lambda m: m['artifacts'].append(dict(m['artifacts'][0], name='kagami')),
])
def test_dev_manifest_rejects_changed_provenance_or_promotion(carrier, mutate):
    plan, manifest = carrier
    mutate(manifest)
    with pytest.raises(RuntimeError):
        runner.validate_native_carrier(manifest, plan)


def test_plan_keeps_four_distinct_daemons_and_beacon_argv(planned):
    value, worker = planned
    worker.validate_update_plan_shape(value)
    worker.configure(value)
    assert worker.PREVIOUS_DAEMON is None
    assert len({row['daemon']['path'] for row in value['first_activation']['roles']}) == 4
    for row, predecessor in zip(value['units'], value['first_activation']['roles'], strict=True):
        before, after = (base64.b64decode(row[key]) for key in ('before', 'after'))
        assert worker.replace_daemon(before, row['role']) == after
        assert worker.unit_command(after)[1:] == predecessor['argv'][1:]
        assert worker.unit_command(after)[2].endswith('/config/beacon.toml')


@pytest.mark.parametrize('mutate', [
    lambda p: p['first_activation']['roles'][0]['tip'].update(hash='0' * 64),
    lambda p: p['first_activation']['roles'][0]['systemd'].update(InvocationID='0' * 32),
    lambda p: p['first_activation']['roles'][0]['argv'].append('--force'),
    lambda p: p.update(failed_start={}), lambda p: p['first_activation'].update(native_verified=True),
])
def test_first_activation_has_no_invented_identity_or_completed_ancestry(planned, mutate):
    value, worker = planned
    mutate(value)
    with pytest.raises(RuntimeError):
        worker.validate_update_plan_shape(value)


def test_first_activation_refuses_before_any_host_lock_or_file_mutation(planned, monkeypatch):
    value, worker = planned
    monkeypatch.setattr(worker, 'deployment_locks', lambda *_: pytest.fail('deployment lock entered'))
    monkeypatch.setattr(worker, 'configure', lambda *_: pytest.fail('guest binding entered'))
    monkeypatch.setattr(runner, 'read_public', lambda _: runner.canonical_public(value))
    monkeypatch.setattr(runner.retry, 'validate_ssh', lambda *_: pytest.fail('SSH route entered'))
    calls = [lambda: worker.apply(value, b''), lambda: worker.apply_locked(value, b''),
             lambda: worker.storage_capacity_locked({'plan': value}),
             lambda: worker.verify_prepared_artifacts(value),
             lambda: runner.apply_plan(SimpleNamespace(plan=Path('/owner/plan'),
                             plan_sha256=runner.sha(runner.canonical_public(value))))]
    for call in calls:
        with pytest.raises(RuntimeError, match='genuine same-revision C2 native'):
            call()


@pytest.fixture
def stopped(planned, monkeypatch):
    value, worker = planned
    worker.configure(value)
    predecessor = value['first_activation']['roles'][0]
    observation = {'role': predecessor['role'], 'systemd': copy.deepcopy(predecessor['systemd'])}
    state = {'ActiveState': 'inactive', 'SubState': 'dead', 'MainPID': '0',
             'ControlPID': '0', 'Job': '', 'InvocationID': predecessor['systemd']['InvocationID']}
    stop = {'unit': 'iroha3d-' + predecessor['role'] + '.service', 'systemd': state}
    monkeypatch.setattr(worker, 'systemd', lambda _: state)
    monkeypatch.setattr(worker, 'first_activation_snapshot_metadata', lambda _: {'selection': None})
    journal = [1, 2, stat.S_IFREG | 0o600, 0, 0, 1, 256, 3, 4]
    monkeypatch.setattr(worker, 'stamp', lambda _: journal)
    monkeypatch.setattr(worker, 'native_kura_tip', lambda _: {'height': 8, 'hash': '8' * 64})
    monkeypatch.setattr(worker, 'native_kura_hash', lambda _, height: 'd' * 64 if height == 1 else '8' * 64)
    monkeypatch.setattr(worker, 'snapshot_events', lambda *_: [])
    checkpoint = worker.first_stop_checkpoint(observation, predecessor, stop)
    return worker, checkpoint, state, journal


def test_first_checkpoint_requires_actual_stop_and_preserves_native_prefix(stopped):
    worker, checkpoint, state, _ = stopped
    assert checkpoint['cohort_stopped'] is True and checkpoint['selection'] == {'selection': None}
    assert checkpoint['proof_kind'] == 'native_complete_kura_replay_required'
    assert checkpoint['snapshot_authorizes_state'] is False
    state['MainPID'] = '123'
    with pytest.raises(RuntimeError, match='actual stopped'):
        worker.first_stop_checkpoint({'role': checkpoint['role'], 'systemd': {'InvocationID': checkpoint['invocation_id']}},
                                    worker.FIRST_ACTIVATION_ROLES[checkpoint['role']],
                                    {'unit': 'iroha3d-' + checkpoint['role'] + '.service', 'systemd': state})


def replay(stopped, monkeypatch, message=None):
    worker, checkpoint, _, journal = stopped
    props = {'InvocationID': 'f' * 32, 'ActiveState': 'active', 'SubState': 'running',
             'MainPID': '456', 'ControlPID': '0', 'NRestarts': '0'}
    observation = {'role': checkpoint['role'], 'systemd': props}
    monkeypatch.setattr(worker, 'systemd', lambda _: props)
    monkeypatch.setattr(worker, 'snapshot_events', lambda *_: [{'time_us': 10,
        'message': message or 'Sumeragi rebuilt the state from genesis and Kura height=8 instance=aaaaaaaa..'}])
    return worker, checkpoint, observation, journal


def test_native_replay_event_binds_new_invocation_and_retained_prefix(stopped, monkeypatch):
    worker, checkpoint, observed, _ = replay(stopped, monkeypatch)
    result = worker.first_replay_evidence(observed, checkpoint)
    assert result['restored_height'] == 8 and result['instance_debug'] == 'aaaaaaaa..'
    assert result['retained_kura_prefix_preserved'] is True
    assert result['native_signed_tip_verified'] is False


@pytest.mark.parametrize('message', [
    'Replaying authenticated complete Kura prefix height=8 instance=aaaaaaaa..',
    'Sumeragi rebuilt the state from genesis and Kura height=7 instance=aaaaaaaa..',
    'Sumeragi rebuilt the state from genesis and Kura height=8',
    'Sumeragi rebuilt the state from genesis and Kura height=8 height=9 instance=aaaaaaaa..',
])
def test_obsolete_or_incomplete_replay_log_is_not_completion(stopped, monkeypatch, message):
    worker, checkpoint, observed, _ = replay(stopped, monkeypatch, message)
    with pytest.raises(RuntimeError):
        worker.first_replay_evidence(observed, checkpoint)


@pytest.mark.parametrize('mutate', [
    lambda c, o, j: o['systemd'].update(InvocationID=c['invocation_id']),
    lambda c, o, j: o['systemd'].update(NRestarts='1'),
    lambda c, o, j: j.__setitem__(1, 999),
])
def test_replay_rejects_old_invocation_restart_or_replaced_kura(stopped, monkeypatch, mutate):
    worker, checkpoint, observed, journal = replay(stopped, monkeypatch)
    checkpoint = copy.deepcopy(checkpoint)
    mutate(checkpoint, observed, journal)
    with pytest.raises(RuntimeError):
        worker.first_replay_evidence(observed, checkpoint)


def test_replay_rejects_rewritten_retained_tip(stopped, monkeypatch):
    worker, checkpoint, observed, _ = replay(stopped, monkeypatch)
    monkeypatch.setattr(worker, 'native_kura_hash', lambda _, height: 'd' * 64 if height == 1 else '0' * 64)
    with pytest.raises(RuntimeError, match='prefix hash changed'):
        worker.first_replay_evidence(observed, checkpoint)
