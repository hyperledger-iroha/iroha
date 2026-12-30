#!/usr/bin/env python3
"""Install completed Taira artifacts while preserving the current ledger and custody.

Use handoff --help for the separate offline four-validator migration workflow.
Use --plan-only for an offline preview or --deploy to stage the complete
signed-source build and update all four validators. The phased workflow uses
--prepare-artifacts followed by --apply-prepared with the same operation ID.
No secret files are read. Failed attempts are never overwritten.
For staging and installation, use the same independently pinned --expected-signer
as preparation. Use --failed-start-chain only with --plan-only for offline review.
Exit 42 reports a confirmed incompatibility before any service stop.
The deployment controller also stops before replacing any occupied ledger.
The OVH validator and unprivileged edge accounts must pin the same host. Storage admission runs
before transfers and again before apply; no cleanup or alternate route is inferred.
--bind-edge-route authors a new local deployment record from an explicit
pinned service account route on that host; it contacts no host.
--observe-installation captures a v2 initial cohort without stopping validators.
--installed-observation binds that actual capture for the first preserved-state
update; it makes no claim that an earlier update or checkpoint receipt exists.
--retained-renderer selects an explicit public renderer source whose exact digest
must equal the unchanged deployment and predecessor pins, independently of this
controller checkout. The new plan retains that source path and rechecks it at apply.
"""
import argparse
import ast
import contextlib
import fcntl
from urllib.parse import urlsplit
import taira_retry as retry
from taira_update_guest import (COHORT_MAX_TIMEOUT_SECONDS, MAX_FAILED_START_ATTEMPTS,
                                reject_retired_worker_plan, validate_update_plan_shape,
                                OVH_TARGET, UPDATE_BINARIES, artifact_identity, require_ovh_elf,
                                kura_growth_allocations, retained_kura_pins)
import base64
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import threading
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
# Four sequential original-Taira replays precede the cohort restart deadline.
GUEST_OPERATION_TIMEOUT_SECONDS = 5 * COHORT_MAX_TIMEOUT_SECONDS + 60 * 60 + MAX_FAILED_START_ATTEMPTS * 4 * 20
GUEST_PROGRESS_SECONDS = 30
UPDATE_NAMES = tuple(name for name, _ in UPDATE_BINARIES)
# This is a diagnostic outcome for the Taira deployment controller. The
# standalone updater never changes genesis and never reports this as success.
INCOMPATIBLE_EXIT = 42


def need(value, reason):
    if not value:
        raise RuntimeError(reason)


def guest_progress(output, started, status, **fields):
    """Report progress and the private log path without exposing command output."""
    value = {'phase':'guest-apply', 'status':status,
             'elapsed_seconds':round(time.monotonic() - started, 3),
             'private_log':str(output), **fields}
    try:
        print(json.dumps(value, sort_keys=True), file=sys.stderr, flush=True)
    except (BrokenPipeError, OSError):
        # A disconnected observer must not stop an already submitted update.
        pass


@contextlib.contextmanager
def guest_update_heartbeat(output, started):
    stopped = threading.Event()
    guest_progress(output, started, 'started')

    def heartbeat():
        while not stopped.wait(GUEST_PROGRESS_SECONDS):
            guest_progress(output, started, 'running')

    watcher = threading.Thread(target=heartbeat, daemon=True)
    watcher.start()
    try:
        yield
    finally:
        stopped.set()
        watcher.join(timeout=1)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def read_public(path):
    return retry.public_record(path)


def write_new(path, raw):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, 'wb') as output:
        output.write(raw)
        output.flush()
        os.fsync(output.fileno())


def module(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    return value


def validate_deployment(value):
    """Admit one explicit owner-public first-release Taira installation."""
    modern = value.get('schema') == 'taira.runtime-deployment.v2'
    need(set(value) == {'schema', 'provider', 'guest_ssh', 'edge_ssh',
         'runtime_root', 'state_root', 'config_root',
         'config_release', 'genesis_manifest', 'network_id', 'public_origin', 'roles',
         'ports', 'replay_floor', 'renderer_sha256', 'current'}
         | ({'config_filename', 'kura_hash_journal'} if modern else set()), 'deployment fields differ')
    need(modern or value['schema'] == 'taira.runtime-deployment.v1', 'deployment schema differs')
    need(value['provider'] == 'ovh', 'OVH deployment required')
    if modern:
        need(value['config_filename'] in ('config.toml', 'beacon.toml'), 'unsupported retained config name')
        need(value['kura_hash_journal'] in ('storage/blocks/canonical/blocks.hashes',
                                           'storage/kura/blocks/canonical/blocks.hashes'),
             'explicit canonical Kura hash journal required')
    for key in ('runtime_root', 'state_root', 'config_root', 'genesis_manifest'):
        raw = value[key]
        need(isinstance(raw, str) and raw.startswith('/') and str(Path(os.path.normpath(raw))) == raw
             and not re.search(r'[\x00-\x1f\x7f]', raw), 'invalid public runtime path')
    need(re.fullmatch('[0-9a-f]{40}', value['config_release']) is not None,
         'exact retained config release required')
    need(isinstance(value['network_id'], str) and value['network_id'].startswith('hash:'),
         'exact retained NetworkId required')
    origin = urlsplit(value['public_origin'])
    need(origin.scheme == 'https' and origin.hostname and not origin.username and not origin.password
         and not origin.query and not origin.fragment and not origin.path,
         'canonical public HTTPS origin required')
    need(value['roles'] == [f'taira-validator-{i}' for i in range(1,5)]
         and len(value['ports']) == 4 and len(set(value['ports'])) == 4
         and all(type(port) is int and 1 <= port <= 65535 for port in value['ports']),
         'exact four-validator Taira layout required')
    need(type(value['replay_floor']) is int and value['replay_floor'] > 0,
         'explicit retained replay floor required')
    current = value['current']
    if modern and current.get('kind') == 'observed-installation':
        need(set(current) == {'kind', 'commit', 'daemons'}
             and re.fullmatch('[0-9a-f]{40}', current['commit'])
             and set(current['daemons']) == set(value['roles']), 'observed installation fields differ')
        for role, row in current['daemons'].items():
            need(set(row) == {'command', 'resolved', 'sha256', 'size'}
                 and row['command'] == str(Path(value['config_root']) / role / 'current/bin/iroha3d_taira')
                 and row['resolved'] == str(Path(value['config_root']) / role / 'releases'
                                           / value['config_release'] / 'bin/iroha3d_taira')
                 and re.fullmatch('[0-9a-f]{64}', row['sha256'])
                 and type(row['size']) is int and 1_000_000 < row['size'] < 1024**3,
                 'observed per-role daemon identity differs')
        need(re.fullmatch('[0-9a-f]{64}', value['renderer_sha256']), 'renderer digest missing')
        retry.validate_ovh_routes(value['guest_ssh'], value['edge_ssh'])
        return value
    if modern:
        need(current.get('kind') == 'completed-update', 'v2 requires an explicit predecessor kind')
    need(set(current) == {'commit', 'daemon', 'attempt_name', 'plan_schema', 'result_schema',
                         'local_plan', 'local_plan_sha256'} | ({'kind'} if modern else set()),
         'current installation fields differ')
    need(re.fullmatch('[0-9a-f]{40}', current['commit']) is not None
         and re.fullmatch('[a-zA-Z0-9][a-zA-Z0-9_-]{0,127}', current['attempt_name']) is not None,
         'exact current installation required')
    daemon = Path(current['daemon'])
    need(daemon.is_absolute() and daemon.is_relative_to(Path(value['runtime_root']))
         and '..' not in daemon.parts, 'current daemon escapes approved runtime root')
    for key in ('plan_schema', 'result_schema'):
        need(isinstance(current[key], str) and re.fullmatch(r'taira\.[a-z0-9.-]+\.v[12]', current[key])
             and (modern or current[key].endswith('.v1')),
             'explicit retained receipt schema required')
    for digest in (value['renderer_sha256'], current['local_plan_sha256']):
        need(re.fullmatch('[0-9a-f]{64}', digest) is not None, 'public evidence digest missing')
    retry.validate_ovh_routes(value['guest_ssh'], value['edge_ssh'])
    return value



def bind_edge_route(args):
    """Author the OVH edge binding locally without altering its source record."""
    raw = read_public(args.deployment)
    value = retry.decode(raw)
    need(isinstance(value, dict) and 'edge_ssh' not in value and value.get('provider') == 'ovh',
         'edge authoring requires an unbound OVH deployment')
    value['edge_ssh'] = retry.decode(read_public(args.edge_route))
    validate_deployment(value)
    parent = args.output.parent
    info = parent.lstat()
    need(args.output.is_absolute() and parent.resolve() == parent and stat.S_ISDIR(info.st_mode)
         and info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o700,
         'fresh output below owner-private directory required')
    # Exclusive publication also refuses the source path and existing/symlink outputs.
    write_new(args.output, (json.dumps(value, sort_keys=True) + '\n').encode())
    print(json.dumps({'deployment': str(args.output), 'source_sha256': sha(raw),
                      'host_contacted': False, 'runtime_mutated': False}))


def signed_preparation_tree(commit, signer):
    """Keep updater modules outside the release controller's restricted interpreter."""
    code = """
import sys
from pathlib import Path
root = Path.cwd()
sys.path.insert(0, str(root / 'scripts'))
import taira_release
print(taira_release.verify_signed_source(root, sys.argv[1], sys.argv[2]))
"""
    need(isinstance(commit, str) and re.fullmatch('[0-9a-f]{40}', commit)
         and isinstance(signer, str), 'expected exact source and signer')
    result = subprocess.run([sys.executable, '-IBS', '-c', code, commit, signer],
                            cwd=ROOT, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, timeout=120, check=False)
    need(result.returncode == 0 and re.fullmatch(rb'[0-9a-f]{40}\n', result.stdout),
         'signed preparation verification failed; check the commit, key and controller sources')
    return result.stdout.decode('ascii').strip()


def check_release_input(build, deployment, signer, *, installing):
    """Bind the prepared tree to the independent preparation key before host contact."""
    if installing:
        # The current CLI maintenance_scope rejects legacy plans after stop_all.
        # Refuse them here, before even staging a release on the host.
        need(deployment['schema'] == 'taira.runtime-deployment.v2',
             'native stopped-owner maintenance requires a v2 deployment; review v1 history offline')
    need(signer and signer == build.get('signer_fingerprint'),
         'use the independently selected --expected-signer from signed preparation')
    tree = signed_preparation_tree(build['commit'], signer)
    need(tree == build.get('tree'), 'prepared tree differs from the signed source')


def validate_build(build, commit):
    need(re.fullmatch('[0-9a-f]{40}', commit) is not None and commit != '0' * 40,
         'exact approved source commit required')
    need(build.get('commit') == commit and build.get('target') == OVH_TARGET
         and build.get('profile') == 'release' and build.get('jobs') == 6
         and build.get('source_unchanged') is True and build.get('toolchain_unchanged') is True
         and build.get('deployed') is False and build.get('release_qualified') is False
         and build.get('native_check_scope') in ('build-only', 'basic', 'full') and 'exit_code' not in build,
         'completed maintained preparation required')
    rows = build.get('artifacts', [])
    need(isinstance(rows, list) and len(rows) == len(UPDATE_NAMES)
         and all(isinstance(row, dict) and row.get('name') in UPDATE_NAMES for row in rows),
         'complete Taira release required')
    by_name = {row['name']: row for row in rows}
    need(len(by_name) == len(UPDATE_NAMES), 'duplicate Taira release artifact')
    selected = [by_name[name] for name in UPDATE_NAMES]
    artifact_identity(selected)
    return selected


def failed_start_inputs(reference, deployment, prior, guest, operation, candidate):
    """Resolve a complete ancestry of digest-bound public failed-attempt records."""
    budget = guest.FailedStartRecordBudget()

    def read_ref(ref):
        raw = retry.public_record(ref['path'], ref['sha256'])
        budget.consume(raw)
        return retry.decode(raw)

    def load_attempt(ref):
        failed = read_ref(ref['plan'])
        records = {name: read_ref(value) for name, value in ref['records'].items()}
        return failed, records

    installed, entries = guest.validate_failed_start_chain(
        reference, deployment, prior, operation, load_attempt, candidate=candidate)
    return dict(reference, installed=installed), entries[-1][0]


def make_plan(build, deployment, prior, guest, operation, failed_start=None, *, retained_renderer=None):
    reject_retired_worker_plan(prior)
    commit = build['commit']
    artifacts = validate_build(build, commit)
    current = deployment['current']
    initial = current.get('kind') == 'observed-installation'
    modern = deployment['schema'] == 'taira.runtime-deployment.v2'
    need(not (modern and failed_start is not None),
         'v2 failed starts require explicit reconciliation; v1 lineage is not reused')
    need(commit != current['commit'], 'candidate is already the current runtime')
    need(re.fullmatch('update-[0-9a-f]{32}', operation), 'invalid operation directory')
    need(operation != current.get('attempt_name'), 'fresh operation directory required')
    if initial:
        need(failed_start is None, 'first adoption does not reinterpret a failed startup as an observation')
        guest.validate_installation_observation(prior, deployment)
    else:
        need(prior.get('schema') == current['plan_schema'] and prior.get('commit') == current['commit']
             and prior.get('network_id') == deployment['network_id'], 'installed predecessor plan differs')
    renderer = Path(retained_renderer) if retained_renderer is not None else ROOT / 'scripts/taira_validator_unit.py'
    need(renderer.is_absolute() and str(renderer) == os.path.normpath(str(renderer)),
         'retained renderer requires an absolute canonical source path')
    need(sha(read_public(renderer)) == deployment['renderer_sha256']
         == prior['renderer_sha256'], 'reviewed custody renderer changed')
    need([row['role'] for row in prior['units']] == deployment['roles'], 'predecessor cohort differs')
    value = {'schema':'taira.daemon-update.plan.v2' if modern else 'taira.daemon-update.plan.v1', 'commit':commit,
             'network_id':deployment['network_id'], 'artifacts':artifacts,
             'operation':operation, 'deployment':deployment}
    if retained_renderer is not None:
        value['retained_renderer_path'] = str(renderer)
    installed_plan = prior
    if failed_start is not None:
        value['failed_start'], installed_plan = failed_start_inputs(
            failed_start, deployment, prior, guest, operation, value)
    guest.validate_candidate_transition(commit, artifacts, current['commit'], installed_plan)
    guest.configure(value)
    units = []
    for row in installed_plan['units']:
        installed = row['installed' if initial else 'after']
        raw = base64.b64decode(installed, validate=True)
        need(sha(raw) == row['installed_sha256' if initial else 'after_sha256'],
             'installed predecessor unit digest differs')
        after = guest.replace_daemon(raw, row['role'])
        units.append({'role':row['role'], 'before':installed, 'after':base64.b64encode(after).decode(),
                      'before_sha256':sha(raw), 'after_sha256':sha(after)})
    predecessor = ({'schema':'taira.observed-installation-predecessor.v1', 'observation':prior,
                    'observation_sha256':sha(json.dumps(prior, sort_keys=True, separators=(',', ':')).encode())}
                   if initial else {'attempt_name':current['attempt_name'],
                    'intent_sha256':sha(json.dumps(prior, sort_keys=True, separators=(',', ':')).encode())})
    value.update(units=units, retained_predecessor=predecessor,
        guest_sha256=sha(read_public(HERE / 'taira_update_guest.py')),
        capacity_sha256=sha(read_public(HERE / 'taira_disk_capacity.py')),
        runner_sha256=sha(read_public(HERE / 'taira_update.py')),
        renderer_sha256=deployment['renderer_sha256'], secret_contents_read=False,
        transaction_submission=False,
        python_transaction_submission=False)
    validate_update_plan_shape(value)
    return value


def release_name(plan):
    """Keep every operation's staging independent, including the same candidate."""
    return 'release-' + plan['commit'] + '-' + plan['operation']


def successor_deployment(plan, raw, output):
    """Publish the exact installed operation as the next update's predecessor."""
    successor = json.loads(json.dumps(plan['deployment']))
    successor['current'] = {'commit':plan['commit'],
        'daemon':str(Path(successor['runtime_root']) / release_name(plan) / 'bin/iroha3d_taira'),
        'attempt_name':plan['operation'], 'plan_schema':'taira.daemon-update.plan.v1',
        'result_schema':'taira.daemon-update.result.v1',
        'local_plan':str(output / 'plan.json'), 'local_plan_sha256':sha(raw)}
    if successor['schema'] == 'taira.runtime-deployment.v2':
        successor['current'].update(kind='completed-update', plan_schema='taira.daemon-update.plan.v2',
                                    result_schema='taira.daemon-update.result.v2')
    return successor


def validate_kura_growth(plan, admission):
    """Bind every migration allowance to its retained path and evaluated device."""
    verified = retained_kura_pins(plan['deployment'])
    need(verified == admission.get('retained_kura_sha256'), 'retained Kura proof differs')
    expected = kura_growth_allocations(plan, verified=verified)
    if not expected:
        return []
    allocations = admission['guest_plan']['allocations']
    filesystems = admission['guest_capacity']['filesystems']
    for row in expected:
        charged = [device['device'] for device in filesystems
                   for allocation in device['allocations'] if allocation == row]
        observed = admission['guest_filesystems'].get(row['path'])
        need(allocations.count(row) == 1 and observed is not None
             and charged == [observed['device']],
             'guest storage admission omitted or misplaced a Kura growth allocation')
    return expected


def transfer_kura_check(plan):
    """Run the identical receipt verifier after locking each transfer, before opening its output."""
    deployment = plan['deployment']
    pins = retained_kura_pins(deployment)
    if pins is None:
        return ''
    # Only include the reviewed helpers. The single -c argument is bounded, and
    # the transport's stdin belongs to the artifact throughout the transfer.
    source = reviewed_guest_source(plan).decode()
    required = {'stamp', 'metadata', 'need', 'retained_public_record', 'valid_config_stamp',
                'retained_kura_pins', 'verify_retained_kura'}
    helpers = ['import re,json']
    for item in ast.parse(source).body:
        if isinstance(item, ast.FunctionDef) and item.name in required:
            helpers.append(ast.unparse(item))
            required.remove(item.name)
        if (isinstance(item, ast.Assign) and len(item.targets) == 1
                and isinstance(item.targets[0], ast.Name)
                and item.targets[0].id == 'CONFIG_RETIREMENT_FIELDS'):
            helpers.append(ast.unparse(item))
    need(not required, 'retained Kura transfer verifier is incomplete')
    public = {key: deployment[key] for key in (
        'schema', 'network_id', 'runtime_root', 'state_root', 'kura_hash_journal',
        'config_root', 'config_release', 'config_filename', 'roles')}
    public['current'] = {key: deployment['current'][key] for key in (
        'kind', 'commit', 'attempt_name', 'local_plan_sha256', 'plan_schema', 'result_schema', 'daemon')}
    helpers.append(f"need(verify_retained_kura({public!r}) == {pins!r}, 'retained Kura proof changed')")
    return '\n'.join(helpers)


def transfer_code(name, create_release, plan, admission):
    need(name in UPDATE_NAMES, 'unexpected transfer artifact')
    source = capacity_source(plan)
    need(admission['operation'] == plan['operation'] and admission['commit'] == plan['commit']
         and admission['phase'] == 'prepare' and admission['capacity_sha256'] == plan['capacity_sha256'],
         'artifact storage admission differs')
    validate_kura_growth(plan, admission)
    # Earlier successful transfers already consume their allocation. Keep every
    # remaining artifact and all evidence/reserve charges until its own write.
    earlier = UPDATE_NAMES[:UPDATE_NAMES.index(name)]
    guest_plan = dict(admission['guest_plan'], allocations=[row for row in admission['guest_plan']['allocations']
                      if row['label'] not in {'candidate artifact ' + item for item in earlier}])
    # stdin is inherited directly from the local artifact descriptor. Python
    # controls descriptors/paths only; /bin/cat owns the binary stream.
    return f'''
import os,stat,fcntl,base64,hashlib,platform
from pathlib import Path
base=Path({plan['deployment']['runtime_root']!r})
assert platform.system()=='Linux' and platform.machine()=='x86_64' and {plan['deployment']['provider']!r}=='ovh'
assert os.geteuid()==0 and base.resolve()==base
for ancestor in [base,*base.parents]:
 s=ancestor.lstat();assert stat.S_ISDIR(s.st_mode) and s.st_uid==0 and not s.st_mode&0o022
state=Path('/var/lib/taira-deployment')
for ancestor in state.parents:
 s=ancestor.lstat();assert stat.S_ISDIR(s.st_mode) and s.st_uid==0 and not s.st_mode&0o022
s=state.lstat();assert state.resolve()==state and stat.S_ISDIR(s.st_mode) and s.st_uid==s.st_gid==0 and stat.S_IMODE(s.st_mode)==0o700
lock_path=state/'.deployment.lock'
lock=os.open(lock_path,os.O_RDWR|os.O_NOFOLLOW)
s=os.fstat(lock);assert stat.S_ISREG(s.st_mode) and s.st_uid==s.st_gid==0 and s.st_nlink==1 and stat.S_IMODE(s.st_mode)==0o600
fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
t=lock_path.lstat();assert (s.st_dev,s.st_ino)==(t.st_dev,t.st_ino)
assert not os.path.lexists(state/'.reset-owner.json')
assert not os.path.lexists('/var/lib/taira-epoch-supervisor'),'retired epoch worker state must be reconciled before update'
assert not os.path.lexists('/etc/systemd/system/iroha-taira-epoch-supervisor.service'),'retired epoch worker service must be reconciled before update'
{transfer_kura_check(plan)}
capacity_source=base64.b64decode({base64.b64encode(source).decode()!r},validate=True)
assert hashlib.sha256(capacity_source).hexdigest()=={plan['capacity_sha256']!r}
capacity={{'__name__':'taira_update_capacity'}}
exec(compile(capacity_source,'<maintained-taira-capacity>','exec'),capacity)
for path,expected in {admission['guest_filesystems']!r}.items():
 observed=capacity['inspect_filesystem'](Path(path))
 assert observed['device']==expected['device'] and observed['fragment_bytes']==expected['fragment_bytes'],'guest storage filesystem changed'
 if path in {tuple(row['path'] for row in kura_growth_allocations(plan))!r}:
  assert observed['anchor']==path,'retained canonical Kura directory unavailable before transfer'
observed=capacity['evaluate']({guest_plan!r})
assert observed['passed'],'insufficient guest capacity before artifact transfer: '+'; '.join(observed['errors'])
os.set_inheritable(lock,True)
release=base/{release_name(plan)!r}
bins=release/'bin'
if {create_release!r}:
 release.mkdir(mode=0o700);bins.mkdir(mode=0o700)
else:
 for p in (release,bins):
  s=p.lstat();assert p.resolve()==p and stat.S_ISDIR(s.st_mode) and s.st_uid==0 and stat.S_IMODE(s.st_mode)==0o700
fd=os.open(bins/{name!r},os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o755)
os.fchmod(fd,0o755)
os.dup2(fd,1);os.close(fd)
os.execv('/bin/cat',['/bin/cat'])
'''


def artifact_transfer_argv(approved, source):
    need(approved[0] == '/usr/bin/ssh' and approved[-1] == retry.OVH_VALIDATOR_COMMAND,
         'qualified SSH validator launcher differs')
    return [approved[0], '-C', *approved[1:-1], retry.ovh_validator_command(source)]


def retained_artifacts(artifacts):
    """Admit local immutable producer outputs without reading binary bodies."""
    retained = []
    for artifact in artifacts:
        path = Path(artifact['path'])
        info = path.lstat()
        need(path.resolve() == path and stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
             and info.st_nlink == 1 and not info.st_mode & 0o222 and info.st_size == artifact['size'],
             'candidate must be the retained read-only build artifact')
        with path.open('rb') as stream:
            require_ovh_elf(stream.fileno())
        digest = subprocess.check_output(['/usr/bin/shasum', '-a', '256', str(path)], text=True).split()[0]
        need(digest == artifact['sha256'], 'retained candidate artifact differs')
        retained.append((artifact, path))
    return retained


def reviewed_guest_source(plan):
    """Check the exact bytes that will be sent, even after a long transfer."""
    source = read_public(HERE / 'taira_update_guest.py')
    need(sha(source) == plan['guest_sha256'], 'reviewed guest controller changed')
    return source


def verify_prepared_remote(plan, argv, output):
    source = reviewed_guest_source(plan)
    payload = source + b'\nverify_prepared_artifacts(' + repr(plan).encode() + b')\n'
    with (output / 'prepared-artifacts.stdout.json').open('xb') as out, \
         (output / 'prepared-artifacts.stderr').open('xb') as err:
        result = subprocess.run(argv, input=payload, stdout=out, stderr=err, timeout=300)
    need(result.returncode == 0, 'preprovisioned candidate verification failed; no missing-file fallback')
    report = retry.decode(read_public(output / 'prepared-artifacts.stdout.json'))
    need(report == {'schema': 'taira.prepared-update-artifacts.v1',
        'operation': plan['operation'], 'commit': plan['commit'],
        'artifacts': plan['artifacts'], 'runtime_mutated': False},
        'native prepared artifact verification receipt differs')
    return report


def capacity_source(plan):
    source = read_public(HERE / 'taira_disk_capacity.py')
    need(sha(source) == plan['capacity_sha256'], 'reviewed capacity checker changed')
    return source


def storage_remote(route, payload, output, name):
    """Retain bounded, metadata-only capacity observations on the exact pinned route."""
    argv = retry.validate_ovh_guest(route)
    with (output / (name + '.stdout.json')).open('xb') as out, \
         (output / (name + '.stderr')).open('xb') as err:
        result = subprocess.run(argv, input=payload, stdout=out, stderr=err, timeout=60)
    need(result.returncode == 0, name + ' failed; no transfer or runtime mutation admitted')
    return retry.decode(read_public(output / (name + '.stdout.json')))


def admit_storage(plan, phase, output):
    """Charge each filesystem on the single pinned OVH host, including its reserve."""
    source = capacity_source(plan)
    deployment = plan['deployment']
    guest = module(HERE / 'taira_update_guest.py', 'update_storage_admission')
    sizes = sum(row[3] for row in guest.artifact_identity(plan['artifacts'])) if phase == 'prepare' else 0
    guest_source = reviewed_guest_source(plan)
    request = dict(plan=plan, phase=phase, capacity_source=base64.b64encode(source).decode())
    payload = guest_source + b'\nstorage_capacity_locked(' + repr(request).encode() + b')\n'
    admission = storage_remote(deployment['guest_ssh'], payload, output, 'guest-capacity-' + phase)
    need(admission.get('schema') == 'taira.update-storage-admission.v1'
         and admission.get('operation') == plan['operation'] and admission.get('commit') == plan['commit']
         and admission.get('phase') == phase and admission.get('capacity_sha256') == plan['capacity_sha256']
         and admission.get('guest_capacity', {}).get('passed') is True
         and admission['guest_capacity'].get('errors') == [],
         'guest storage admission differs from the exact update')
    # The checker owns grouping by actual filesystem, including one reserve per
    # device. Existing files are already charged; only new allocation is added.
    checked_growth = validate_kura_growth(plan, admission)
    required = sum(row['bytes'] for row in admission['guest_plan']['allocations'])
    growth = sum(row['bytes'] for row in checked_growth)
    need(type(required) is int and required >= sizes + growth + 64 * 1024**2 + 2 * 1024**3,
         'guest storage admission omitted required allocation')
    return admission


def prepare_artifacts(args, deployment, build_raw):
    """Explicit create-new artifact phase before the reviewed runtime update."""
    build = retry.decode(build_raw)
    artifacts = validate_build(build, build['commit'])
    need(re.fullmatch('update-[0-9a-f]{32}', args.operation)
         and args.operation != deployment['current'].get('attempt_name')
         and build['commit'] != deployment['current']['commit'], 'fresh candidate operation required')
    need(not args.output.exists(), 'fresh artifact preparation output required')
    plan = {'schema': 'taira.update-artifact-preparation.v1', 'operation': args.operation,
        'commit': build['commit'], 'deployment': deployment, 'artifacts': artifacts,
        'build_result_path': str(args.prepared_result), 'build_result_sha256': sha(build_raw),
        'runner_sha256': sha(read_public(HERE / 'taira_update.py')),
        'capacity_sha256': sha(read_public(HERE / 'taira_disk_capacity.py')),
        'guest_sha256': sha(read_public(HERE / 'taira_update_guest.py'))}
    retained = retained_artifacts(artifacts)
    argv = retry.validate_ovh_guest(deployment['guest_ssh'])
    args.output.mkdir(mode=0o700)
    write_new(args.output / 'artifact-preparation.json', (json.dumps(plan, sort_keys=True) + '\n').encode())
    started = time.monotonic()
    admission = admit_storage(plan, 'prepare', args.output)
    for index, (artifact, path) in enumerate(retained):
        name = artifact['name']
        remote = transfer_code(name, index == 0, plan, admission)
        log = args.output / (name + '-transfer.stderr')
        guest_progress(args.output, started, 'uploading', phase='artifact-transfer',
                       artifact=name, index=index + 1, total=len(retained))
        with path.open('rb') as source, log.open('xb') as error:
            try:
                result = subprocess.run(artifact_transfer_argv(argv, remote), stdin=source,
                    stdout=subprocess.DEVNULL, stderr=error, timeout=300)
            except subprocess.TimeoutExpired:
                raise RuntimeError(f'{name} transfer timed out. Inspect {log} before retrying') from None
        need(result.returncode == 0, f'{name} transfer failed. Inspect {log} before retrying')
        write_new(args.output / (artifact['name'] + '-transfer.json'),
            json.dumps({'exit_code': 0, 'name': artifact['name'], 'size': artifact['size']}).encode())
    return verify_prepared_remote(plan, argv, args.output)


def apply_plan(args, *, stage=False):
    raw = read_public(args.plan)
    need(sha(raw) == args.plan_sha256, 'reviewed plan digest differs')
    plan = retry.decode(raw)
    reject_retired_worker_plan(plan)
    validate_update_plan_shape(plan)
    need(plan['schema'] == 'taira.daemon-update.plan.v2', 'only v2 update plans can be applied')
    validate_deployment(plan['deployment'])
    build_raw = read_public(Path(plan['build_result_path']))
    need(sha(build_raw) == plan['build_result_sha256'], 'bound preparation result changed')
    need(validate_build(retry.decode(build_raw), plan['commit']) == plan['artifacts'],
         'plan artifacts differ from the bound completed preparation')
    for name, field in [('taira_update_guest.py', 'guest_sha256'), ('taira_update.py', 'runner_sha256'),
                        ('taira_disk_capacity.py', 'capacity_sha256')]:
        need(sha(read_public(HERE / name)) == plan[field], 'reviewed coordinator source changed')
    renderer = Path(plan.get('retained_renderer_path', ROOT / 'scripts/taira_validator_unit.py'))
    need(sha(read_public(renderer)) == plan['renderer_sha256'],
         'reviewed custody renderer changed')
    need(args.output.is_absolute() and args.output.parent.resolve() == args.output.parent
         and not args.output.exists(), 'fresh absolute local output required')
    argv = retry.validate_ovh_guest(plan['deployment']['guest_ssh'])
    args.output.mkdir(mode=0o700)
    write_new(args.output / 'plan.json', raw)
    if stage:
        # Use only the already bound inputs. A failed transfer leaves its evidence
        # here and cannot fall through to the validator stop/start operation.
        preparation = argparse.Namespace(operation=plan['operation'],
            prepared_result=Path(plan['build_result_path']), output=args.output / 'artifacts')
        prepare_artifacts(preparation, plan['deployment'], build_raw)
    else:
        retained_artifacts(plan['artifacts'])
    admit_storage(plan, 'apply', args.output)
    verify_prepared_remote(plan, argv, args.output)
    guest_source = reviewed_guest_source(plan)
    profile = read_public(HERE.parent / 'configs/soranexus/taira/inrou-ovh.apparmor.in')
    guest_source += b'\nINROU_TEMPLATE = ' + repr(profile).encode() + b'\n'
    payload = guest_source + b'\napply_locked(' + repr(plan).encode() + b',' + repr(capacity_source(plan)).encode() + b')\n'
    started = time.monotonic()
    with (args.output / 'stdout.json').open('xb') as out, (args.output / 'stderr.log').open('xb') as err:
        os.fchmod(out.fileno(), 0o600)
        os.fchmod(err.fileno(), 0o600)
        # Bound the complete guest operation beyond its individual preflight,
        # stop/start and progress-bounded catch-up/final observation budgets.
        try:
            with guest_update_heartbeat(args.output, started):
                process = subprocess.run(argv, input=payload, stdout=out, stderr=err,
                                         timeout=GUEST_OPERATION_TIMEOUT_SECONDS)
        except Exception as error:
            guest_progress(args.output, started, 'failed', error_type=type(error).__name__)
            raise
    write_new(args.output / 'exit.json', json.dumps({'exit_code': process.returncode}).encode())
    if process.returncode != 0:
        guest_progress(args.output, started, 'failed', exit_code=process.returncode)
    need(process.returncode == 0, 'guest update failed; inspect owner-private attempt '
         + str(args.output) + ', never blindly reapply')
    result = retry.decode(read_public(args.output / 'stdout.json'))
    if result.get('schema') == 'taira.replay-decision.v1':
        from taira_update_guest import validate_incompatible_decision
        validate_incompatible_decision(result, plan)
        print('Candidate cannot replay the installed history. Validators are unchanged. '
              f'Replay evidence in {args.output}', file=sys.stderr)
        raise SystemExit(INCOMPATIBLE_EXIT)
    need(result.get('runtime_update_complete') is True and result.get('commit') == plan['commit']
         and result.get('network_id') == plan['network_id']
         and result.get('canary_applied_verified') is False, 'guest result differs')
    successor = successor_deployment(plan, raw, args.output)
    retry.write_public(args.output / 'next-deployment.json', successor)
    print(json.dumps(result | {'next_deployment':str(args.output / 'next-deployment.json')}))


def observe_installation(args, deployment):
    """Capture the existing cohort through the pinned guest route, without a stop."""
    need(deployment['schema'] == 'taira.runtime-deployment.v2'
         and deployment['current']['kind'] == 'observed-installation',
         'initial observation requires an observed-installation deployment')
    need(not args.output.exists(), 'fresh observation output directory required')
    args.output.mkdir(mode=0o700)
    source = read_public(HERE / 'taira_update_guest.py')
    request = {'deployment':deployment, 'commit':deployment['current']['commit'],
               'operation':'observation-' + os.urandom(16).hex()}
    payload = source + b'\ncapture_installation(' + repr(request).encode() + b')\n'
    value = storage_remote(deployment['guest_ssh'], payload, args.output, 'installed-cohort')
    guest = module(HERE / 'taira_update_guest.py', 'runtime_update_observation_validation')
    guest.validate_installation_observation(value, deployment)
    retry.write_public(args.output / 'observation.json', value)
    print(json.dumps({'observation':str(args.output / 'observation.json'),
                      'runtime_mutated':False, 'secret_contents_read':False}))


def main():
    if sys.argv[1:2] == ['handoff']:
        from taira_update_handoff import main as handoff
        return handoff(sys.argv[2:])
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument('--deployment', type=Path, required=True)
    parser.add_argument('--prepared-result', type=Path)
    parser.add_argument('--expected-signer',
                        help='independent preparation signing fingerprint for staging and installation')
    parser.add_argument('--retained-renderer', type=Path,
                        help='explicit public renderer source matching the unchanged deployment and predecessor digest pins')
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--operation',
                        help='fresh update-<32hex> identity (generated for --plan-only and --deploy)')
    parser.add_argument('--deploy', action='store_true',
                        help='stage, verify and install the complete release in one operation')
    parser.add_argument('--apply-prepared', action='store_true',
                        help='install an already staged release with the same --operation')
    parser.add_argument('--expect-plan-sha256',
                        help='require the exact offline preview digest before deployment, with its --operation')
    parser.add_argument('--prepare-artifacts', action='store_true',
                        help='create and verify the complete release before the reviewed runtime update')
    parser.add_argument('--plan-only', action='store_true', help='write the exact local plan without SSH')
    parser.add_argument('--observe-installation', action='store_true',
                        help='capture actual public units, native identity and private metadata for first adoption; no stop')
    parser.add_argument('--installed-observation', type=Path,
                        help='actual maintained first-adoption observation; never a prior update receipt')
    parser.add_argument('--failed-start-chain', type=Path,
                        help='review ordered, digest-bound failed attempts offline with --plan-only')
    parser.add_argument('--bind-edge-route', action='store_true',
                        help='author a fresh local deployment record with the pinned OVH edge route; no SSH')
    parser.add_argument('--edge-route', type=Path,
                        help='owner-public JSON containing the approved edge SSH argv and exact host-key pins')
    args = parser.parse_args()
    need(not args.prepare_artifacts or (not args.plan_only and args.failed_start_chain is None
                                       and args.retained_renderer is None and args.installed_observation is None),
         'prepare-artifacts is separate from plan-only and recovery')
    need(sum((args.deploy, args.apply_prepared, args.prepare_artifacts, args.plan_only,
              args.observe_installation, args.bind_edge_route)) == 1,
         'choose one action: --plan-only, --deploy, --prepare-artifacts, --apply-prepared, '
         '--observe-installation or --bind-edge-route')
    need(args.expect_plan_sha256 is None or ((args.deploy or args.apply_prepared)
         and args.operation is not None and re.fullmatch('[0-9a-f]{64}', args.expect_plan_sha256)),
         'a preview digest requires its --operation and --deploy or --apply-prepared')
    need(args.expected_signer is None or args.prepared_result is not None,
         'the source signer applies only to a prepared release')
    need(args.failed_start_chain is None or args.plan_only,
         '--failed-start-chain is only available for offline review with --plan-only')
    if args.bind_edge_route:
        need(args.edge_route is not None
             and args.prepared_result is None and args.operation is None
             and args.installed_observation is None and args.retained_renderer is None,
             'edge authoring requires only deployment, edge-route and fresh output')
    elif args.observe_installation:
        need(args.prepared_result is None and args.operation is None
             and args.installed_observation is None and args.edge_route is None
             and args.retained_renderer is None,
             'initial observation is a separate read-only command')
    else:
        if args.operation is None and (args.deploy or args.plan_only):
            args.operation = 'update-' + os.urandom(16).hex()
        need(args.edge_route is None
             and args.prepared_result is not None and args.operation is not None,
             'update requires prepared-result and operation; edge authoring is a separate local command')
    os.umask(0o077)
    need(subprocess.check_output(['git', 'branch', '--show-current'], cwd=ROOT, text=True).strip()
         == 'optimizations', 'only optimizations is allowed')
    if args.bind_edge_route:
        bind_edge_route(args)
        return
    deployment = validate_deployment(retry.decode(read_public(args.deployment)))
    parent = args.output.parent
    info = parent.lstat()
    need(args.output.is_absolute() and parent.resolve() == parent and stat.S_ISDIR(info.st_mode)
         and info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o700,
         'fresh output below owner-private directory required')
    if args.observe_installation:
        observe_installation(args, deployment)
        return
    lock = os.open(args.deployment.parent / '.taira-update.lock',
                   os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        info = os.fstat(lock)
        need(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and info.st_nlink == 1
             and stat.S_IMODE(info.st_mode) == 0o600, 'invalid local deployment lock')
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        build_raw = read_public(args.prepared_result)
        if not args.plan_only or args.expected_signer is not None:
            check_release_input(retry.decode(build_raw), deployment, args.expected_signer,
                                installing=not args.plan_only)
        if args.prepare_artifacts:
            report = prepare_artifacts(args, deployment, build_raw)
            print(json.dumps(report))
            return
        if deployment['current'].get('kind') == 'observed-installation':
            need(args.installed_observation is not None, 'first adoption requires an actual maintained observation')
            prior_raw = read_public(args.installed_observation)
        else:
            need(args.installed_observation is None, 'completed updates use their retained completion')
            prior_raw = retry.public_record(deployment['current']['local_plan'],
                                            deployment['current']['local_plan_sha256'])
        guest = module(HERE / 'taira_update_guest.py', 'runtime_update_guest')
        value = make_plan(retry.decode(build_raw), deployment, retry.decode(prior_raw), guest,
                          args.operation,
                          retry.decode(read_public(args.failed_start_chain))
                          if args.failed_start_chain is not None else None,
                          retained_renderer=args.retained_renderer)
        value.update(build_result_path=str(args.prepared_result), build_result_sha256=sha(build_raw))
        raw = (json.dumps(value, sort_keys=True)+'\n').encode()
        digest = sha(raw)
        if args.plan_only:
            write_new(args.output, raw)
            print(json.dumps({'plan':str(args.output), 'plan_sha256':digest,
                              'operation':args.operation, 'host_contacted':False}))
        else:
            need(args.expect_plan_sha256 is None or args.expect_plan_sha256 == digest,
                 'update differs from the reviewed preview; generate a fresh --plan-only')
            path = parent / (value['operation']+'.plan.json')
            write_new(path, raw)
            args.plan, args.plan_sha256 = path, digest
            apply_plan(args, stage=args.deploy)
    finally:
        os.close(lock)


if __name__ == '__main__':
    try:
        main()
    except subprocess.SubprocessError as error:
        # A subprocess exception can contain the complete SSH command.
        raise SystemExit(f'Taira update failed ({type(error).__name__}). Inspect the private attempt before retrying') from None
    except (RuntimeError, OSError, ValueError) as error:
        raise SystemExit(f'Taira update failed: {error}') from None
