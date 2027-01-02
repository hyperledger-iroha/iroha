"""Additional first-install requirements for the separate four-seat OVH test network.

Called only from a reviewed signed controller. No service changes here. Native
ownership, authorizations, custody and full_inrou admission remain mandatory.
"""
import hashlib
import json
import os
from pathlib import Path
import time

import taira_kusd_capacity as c
import taira_kusd_incumbents as neighbours
import taira_kusd_mounts as mounts
import taira_kusd_paired_inputs as inputs
import taira_kusd_custody as edge
import taira_kusd_original as original
import taira_retry as retry
import taira_kusd_public_routes as public

PORTS = [25880, 25881, 25882, 25883]
ROOT = Path(c.ROOT)
AUTHORITY = ROOT / 'private/runtime/taira-public-reset/authority'
SCHEMA = 'tonswap.taira-dual.commission.v1'
LIFECYCLE = ROOT / 'var/lib/taira-deployment'
# What a first attempt that installed nothing can be proven as. After each of them one second attempt is possible.
NOT_APPLIED = ('expired-before-start', 'stopped-before-authorization', 'stopped-before-apply')
# Native apply starts a new operation only within 15 minutes of the signature (MAX_AUTHORIZATION_LIFETIME_MS).
SIGNATURE_SPENT = 20 * 60
# The installer starts native apply only this long after it asked for the signature. Later, native apply could refuse,
# and by then the attempt counts as started, which no command can take back.
APPLY_WITHIN = 12 * 60
# How many of the four validators make their one-time keys at once: 4 in one round, or 2 in each of two.
XMSS_AT_ONCE = 4
XMSS_ROUNDS = {4: 1, 2: 2}[XMSS_AT_ONCE]
# The longest that one round may take, and a second one also gets what the first has left. The founding script stops them
# then. 4 hours are eight times the longest estimate, and leave most of the 24 after which the readings of a packet are
# too old for a founding.
XMSS_TIMEOUT = 4 * 60 * 60
# A founding must end before its review expires. The signature and apply take up to 2 more hours.
FOUNDING_TIME = XMSS_ROUNDS * XMSS_TIMEOUT + 2 * 60 * 60
# The controller asks for this much more, so that the host does not refuse an attempt that is already recorded.
HANDOVER_TIME = 30 * 60


def check(raw, expected_sha256, commit, build_sha256, now):
    """Re-evaluate a finite public packet selected outside the candidate itself."""
    c.digest(expected_sha256, 'commissioning packet')
    c.require(type(raw) is bytes and 0 < len(raw) <= 1024**2
              and hashlib.sha256(raw).hexdigest() == expected_sha256, 'wrong commissioning packet')
    packet = json.loads(raw.decode('utf-8'), object_pairs_hook=c.unique)
    optional = tuple(name for name in ('renewal', 'prior_terminal_sha256') if name in packet)
    c.fields(packet, (*optional, 'schema', 'observation', 'plan_sha256', 'services_jsonl', 'services_sha256',
                      'since', 'expires_at', 'edge', 'sccp_operator', 'capability_sha256', 'public_commits'), 'commissioning')
    c.require(packet['schema'] == SCHEMA and packet['sccp_operator'] == edge.OPERATOR,
              'unreviewed commissioning mode or SCCP operator')
    c.digest(packet['capability_sha256'], 'native edge capability')
    c.require(c.count(packet['since'], 'review start') <= c.count(now, 'time')
              and c.count(packet['expires_at'], 'expiry') >= packet['since'], 'invalid review time')
    if 'prior_terminal_sha256' in packet:
        c.digest(packet['prior_terminal_sha256'], 'retained decision')
    if 'renewal' in packet:
        review = packet['renewal']
        c.fields(review, ('purpose', 'marker_sha256', 'reviewed_at', 'valid_until', 'storage', 'invocations'),
                 'read-only renewal')
        c.require(review['purpose'] in ('verify', 'nonapplication', 'rolled-back') and
                  c.count(review['reviewed_at'], 'renewed') <= now <= c.count(review['valid_until'], 'until')
                  and review['valid_until'] - review['reviewed_at'] <= 86400, 'invalid renewed review')
        c.digest(review['marker_sha256'], 'prior attempt')
        c.fields(review['invocations'], c.INCUMBENTS, 'renewed invocations')
    else:
        c.require(now <= packet['expires_at'], 'review is not current')
    c.require(packet['expires_at'] - packet['since'] <= 86400, 'initial approval exceeds one day')
    o = packet['observation']
    verdict = inputs.evaluate(o, packet['services_jsonl'].encode('utf-8'),
                              services_sha256=packet['services_sha256'], plan_sha256=packet['plan_sha256'],
                              since=packet['since'], through=now)
    plan = o['plan']
    c.require(verdict['capacity_and_isolation_ok'] is True and not verdict['errors']
              and commit == plan['commit'] and plan['build_receipt_sha256'] == build_sha256,
              'insufficient capacity or different signed build')
    pins = packet['edge']
    c.fields(pins, ('host_id', 'line_hash', 'pair_hash', 'helpers', 'rendered_sha256'), 'edge pins')
    for name, value in pins.items():
        c.digest(value, name)
    c.require(pins['host_id'] == plan['host_id'], 'different capacity and edge hosts')
    c.require(public.expected_routes(packet['public_commits']) == plan['baseline']['routes'],
              'different public incumbent pin')
    if 'renewal' in packet:
        effective(packet)
    return packet


def packet(request, commit, build_sha256):
    c.fields(request, ('raw', 'digest'), 'pinned request')
    return check(request['raw'], request['digest'], commit, build_sha256, int(time.time()))


def inspect(request, commit, build_sha256):
    """Check the eight independent incumbent units and their published anchors."""
    selection = packet(request, commit, build_sha256)
    sample, expected = effective(selection)
    c.require(os.path.samefile('/proc/self/ns/mnt', '/proc/1/ns/mnt'), 'observer outside host mounts')
    before = mounts.inspect_namespace(original.guest, retry, Path('/proc/self'))
    c.require(before == expected and ROOT.lstat().st_dev == Path('/data').lstat().st_dev
              and not ROOT.is_symlink() and ROOT.is_dir() and ROOT.resolve(strict=True) == ROOT,
              'candidate filesystem has changed')
    current = neighbours.observe(original, anchors=sample['incumbents']['validators'])
    for name, prior in sample['heights'].items():
        c.require(current['heights'][name] >= prior, 'an incumbent ledger regressed')
    c.require(mounts.inspect_namespace(original.guest, retry, Path('/proc/self')) == before,
              'host mounts changed during checks')
    current['public'] = public.observe(sample, selection['public_commits'])
    return current


def verify_route(directory, capability, ports, selection):
    """Bind the isolated include, its native owner and the live predecessor."""
    c.require(directory == AUTHORITY and ports == PORTS, 'wrong authority or seat order')
    raw = retry.public_record(directory / 'native-edge-capability.json',
                              selection['capability_sha256'], owner=0, limit=128 * 1024)
    c.require(c.canonical_sha256(retry.decode(raw)) == c.canonical_sha256(capability),
              'different capability selected')
    pins = selection['edge']
    edge.check(capability, **pins)
    uid = capability['captured_hosts']['native_edge']['owner_uid']
    live = retry.public_record(Path(edge.PUBLICATION), pins['rendered_sha256'], owner=uid, limit=1024**2)
    retained = retry.public_record(directory / 'taira.conf', pins['rendered_sha256'], owner=0, limit=1024**2)
    c.require(live == retained and live, 'dedicated publication would change')


def recheck(request, commit, build_sha256, prior):
    now = inspect(request, commit, build_sha256)
    c.require(all(now['public']['heights'][port] >= prior['public']['heights'][port] for port in c.ROUTES),
              'prior public height regressed')
    c.require(all(now['heights'][unit] >= prior['heights'][unit] for unit in c.INCUMBENTS)
              and now['validators'] == prior['validators'], 'incumbent changed during first installation')


def staged(selection, inventory, stage, bin_dir, commit):
    """Re-derive full native demand from the actual assembly before authorization.

    The earlier signed-build model bounds sizes. Fresh genesis changes the
    discovery manifest. The native measurement validates all three actual SF1
    hashes against assembled inventory, without substituting the model hashes.
    """
    import taira_disk_capacity as disk
    plan = selection['observation']['plan']
    sample = selection['observation']['sample']
    c.require(inventory['qualification_scope'] == 'full_inrou' and plan['commit'] == commit
              and inventory['revision']['commit'] == commit, 'non-native candidate')
    c.require(inventory['edge']['service_root'] == c.EDGE_SERVICE, 'wrong edge service')
    state = ROOT / 'var/lib/taira'
    service = ROOT / 'srv/taira'
    runtime = AUTHORITY.parent
    hosts = inventory['validators']
    roles = ['taira-validator-' + str(i) for i in range(1, 5)]
    for host, role in zip(hosts, roles, strict=True):
        c.require(host['slug'] == role and host['state_root'] == str(state / role)
                  and host['service_root'] == str(service / role), 'wrong assembled role')
    build = retry.decode(retry.public_record(bin_dir.parents[1] / 'preparation/result.json',
                                            plan['build_receipt_sha256'], owner=0))
    c.require({row['name']: row['size'] for row in build['artifacts']} == plan['binary_bytes'],
              'build metadata differs')
    inputs, limits = retry.measured_capacity_inputs(inventory, stage)
    measured = disk.derive_capacity(
        inputs, limits, build, expected_commit=commit, coordinator_path=str(runtime / 'journal-v1'),
        upload_path=str(service), service_path=str(service), guest_headroom_path=str(runtime),
        store_paths=[str(state / name / 'sorafs-data') for name in roles],
        runtime_paths=[str(state / name / 'inrou-data') for name in roles],
        edge_service_path=c.EDGE_SERVICE)
    current = measured['guest_plan']
    retry.validate_full_capacity(vars(disk), current, 'full_inrou')
    c.deployment(dict(plan, guest_plan=current, derivation=measured['derivation']))
    c.require(measured['derivation']['native_sf1_manifest_bindings'] == inputs['native_sf1_manifest_bindings'],
              'assembly changed its SF1 bindings')
    bounds = {row['label']: row for row in plan['guest_plan']['allocations']}
    for row in current['allocations']:
        bound = bounds.pop(row['label'])
        c.require(all(row[key] <= bound[key] for key in ('bytes', 'inodes')),
                  'fresh assembly exceeds the reviewed budget')
    c.require(not bounds, 'missing allocations')
    verdict = disk.evaluate(current)
    c.require(verdict['passed'] is True and not verdict['errors'], 'insufficient actual native capacity')
    # Keep every originally protected reserve and the additional provisions,
    # including logs and live ledger growth. Count even space already used.
    demand, errors = c.budget(plan, sample)
    c.require(not errors, 'insufficient budget')
    for path, expected in sample['targets'].items():
        space = disk.inspect_filesystem(Path(path))
        dev = space['device']
        c.require(f'{os.major(dev)}:{os.minor(dev)}' == expected and space['fragment_bytes'] == c.BLOCK,
                  'changed mount or fragment size')
        for item in ('bytes', 'inodes'):
            c.require(space['available_' + item] >= demand[expected][item]
                      + sample['filesystems'][expected]['protected_' + item], 'protected space unavailable')
    return dict(measured=measured, report=verdict, deployment_authorized=False)


def marker(selection, commit, operation):
    import re
    c.require(type(operation) is str and re.fullmatch('cutover-[0-9a-f]{32}', operation),
              'invalid commissioning operation')
    initial = {key: value for key, value in selection.items() if key != 'renewal'}
    return dict(commit=commit, expires_at=selection['expires_at'], initial_sha256=c.canonical_sha256(initial),
                plan_sha256=selection['plan_sha256'],
                capability_sha256=selection['capability_sha256'], operation=operation,
                services_sha256=selection['services_sha256'],
                sample_sha256=c.canonical_sha256(selection['observation']['sample']))


def validate_recovery(record, selection, commit, saved):
    if 'renewal' in selection:
        renewable(selection, saved, 'verify')
    operation = saved['operation']
    c.require(saved == marker(selection, commit, operation), 'different commissioning attempt or baseline')
    c.require(record['action'] == 'adopt', 'not an initial installation')
    deployment = record['deployment']
    proof = record['commissioning']
    manifest = AUTHORITY.parent / operation / 'network/genesis.json'
    c.require(proof['commit'] == deployment['config_release'] == commit
              and proof['network_id'] == deployment['network_id']
              and proof['network_id'] not in c.NETWORKS.values()
              and deployment['genesis_manifest'] == str(manifest), 'different first-install completion')
    c.digest(proof['receipt_sha256'], 'native completion')


def renewable(selection, saved, purpose):
    """A review renewal can inspect an existing attempt. It never initiates one."""
    renewal = selection.get('renewal')
    c.require(renewal and renewal['purpose'] == purpose and
              renewal['marker_sha256'] == c.canonical_sha256(saved) and
              saved == marker(selection, saved['commit'], saved['operation']),
              'renewal needs the independently selected original attempt')


def start_only(selection):
    c.require('renewal' not in selection and int(time.time()) <= selection['expires_at'],
              'expired or read-only review cannot begin installation')


def start_founding(selection, spare=0):
    """Refuse before the hours of work, and not after them, when the review would expire on the way."""
    start_only(selection)
    left, needed = selection['expires_at'] - int(time.time()), FOUNDING_TIME + spare
    c.require(left >= needed, f'a founding needs {needed // 60} minutes, but its review expires in {left // 60}')


def effective(selection):
    """Preserve all history, build and storage pins except explicitly re-observed neighbours and invocations."""
    from copy import deepcopy
    sample = deepcopy(selection['observation']['sample'])
    census = inputs._receipt(selection['services_jsonl'].encode('utf-8'), selection['services_sha256'])['storage_after']
    if 'renewal' in selection:
        renewal = selection['renewal']
        census = inputs.verify_storage(renewal['storage'])
        rows = sample['incumbents']['validators']
        for name in rows:
            rows[name]['invocation_id'] = renewal['invocations'][name]
        c.preservation(sample['incumbents'], sample)
    return sample, census


def exists(path):
    """Permission failures and malformed parents must never be interpreted as absence."""
    import stat
    try:
        info = path.lstat()
    except FileNotFoundError:
        return False
    c.require(not stat.S_ISLNK(info.st_mode), 'symlink in pending attempt')
    return True


def _negative(runtime, saved, now):
    """Read only while the caller holds both native deployment locks."""
    import fcntl
    import stat
    operation = saved['operation']
    folder = runtime / operation
    journal = runtime / 'journal-v1'
    if exists(journal):
        c.require(journal.is_dir(), 'journal layout changed')
        for entry in journal.iterdir():
            c.require(entry.name in ('completed', 'failed') and exists(entry)
                      and entry.is_dir() and not any(entry.iterdir()), 'native journal evidence exists')
    if not exists(folder):
        c.require(now > saved['expires_at'], 'original worker can still arrive')
        return 'expired-before-start'
    c.require(folder.is_dir() and folder.resolve(strict=True) == folder,
              'unexpected attempt directory')
    path = folder / 'deployment.log'
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    try:
        data = os.fstat(fd)
        c.require(stat.S_ISREG(data.st_mode) and stat.S_IMODE(data.st_mode) == 0o600
                  and data.st_nlink == 1 and data.st_uid == os.geteuid(), 'unrecognized deployment log')
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        c.require(os.path.samestat(data, path.lstat()), 'attempt log changed')
        for parent in ('assembly', 'native'):
            directory = folder / parent
            if exists(directory):
                c.require(directory.is_dir(), 'unexpected admission layout')
        # The installer writes apply-started.json durably before it starts native apply, and native apply
        # writes a journal entry before it changes a seat. Without both, it has never changed a seat.
        # Native authorize writes one file in this folder, and native preflight only reads. The installer
        # itself may have left more on the host: a loaded AppArmor profile, which the second attempt of the
        # same release takes as it is, and after a hard stop or a failed clean-up unit files. inspect_host refuses those.
        for item in ('apply-started.json', 'native/apply', 'completed.json', 'result.json', 'owner-decision.json'):
            c.require(not exists(folder / item), 'apply may have started')
        c.require(not exists(LIFECYCLE / '.reset-owner.json'), 'a native operation holds this host')
        traces = [folder / item for item in ('authorization-started.json', 'assembly/authorization.json',
                                             'native/authorize', 'native/preflight') if exists(folder / item)]
        if traces:
            c.require(now >= SIGNATURE_SPENT + max(trace.lstat().st_mtime for trace in traces),
                      'the signature of this attempt may still be valid. Ask again 20 minutes after its last trace')
            return 'stopped-before-apply'
        return 'stopped-before-authorization'
    finally:
        os.close(fd)


def negative(selection, saved, runtime):
    renewable(selection, saved, 'nonapplication')
    c.require(runtime == AUTHORITY.parent and saved['commit'] == selection['observation']['plan']['commit'],
              'different host target or release')
    reason = _negative(runtime, saved, int(time.time()))
    return dict(schema='tonswap.taira-dual.nonapplication.v1', reason=reason,
                marker_sha256=c.canonical_sha256(saved), review_sha256=c.canonical_sha256(selection),
                operation=saved['operation'], applied=False, deployment_authorized=False)


def _rolled_back(runtime, saved):
    """Prove from native records that this exact attempt was applied and completely rolled back.

    Reads only, while the caller holds both native deployment locks. A pending journal, a touched
    edge, another authorization or any completed or proven record is refused.
    """
    import fcntl
    import stat
    folder, journal = runtime / saved['operation'], runtime / 'journal-v1'
    c.require(exists(folder) and folder.is_dir() and folder.resolve(strict=True) == folder, 'unexpected attempt directory')
    held = []
    try:
        # The installer holds its log for its whole life, the native coordinator its journal lock.
        for path in (folder / 'deployment.log', journal / 'public-reset.lock'):
            held.append(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC))
            data = os.fstat(held[-1])
            c.require(stat.S_ISREG(data.st_mode) and stat.S_IMODE(data.st_mode) == 0o600
                      and data.st_nlink == 1 and data.st_uid == os.geteuid(), 'unrecognized attempt lock')
            fcntl.flock(held[-1], fcntl.LOCK_EX | fcntl.LOCK_NB)
            c.require(os.path.samestat(data, path.lstat()), 'attempt lock changed')
        inventory = retry.decode(retry.public_record(folder / 'assembly/inventory.json', owner=0, private=True))
        frontier = retry.decode(retry.public_record(folder / 'apply-started.json', owner=0, private=True))
        c.require(frontier == retry.preflight_identity(folder, inventory), 'durable apply identity differs')
        c.require(not list(journal.glob('*.journal.json')) and not list(journal.glob('.*')),
                  'native journal is still open')
        name = frontier['authorization_sha256'] + '.json'
        for kind, wanted in (('completed', []), ('deployment-proven', []), ('aborted-before-mutation', []),
                             ('rolled-back', [name])):
            c.require(sorted(entry.name for entry in (journal / kind).iterdir()) == wanted,
                      'the native journal does not hold exactly this one completed rollback')
        raw = retry.public_record(journal / 'rolled-back' / name, owner=0, private=True)
        value = retry.decode(raw)
        retry._retire_validate_terminal(inventory, value, expected_commit=saved['commit'],
                                        expected_deployment=inventory['deployment_id'], any_step=True)
        c.require(value['schema'] == 'iroha.taira.public-reset.journal.v1' and value['edge_touched'] is False
                  and all(value[key] == frontier[key] for key in
                          ('inventory_sha256', 'authorization_sha256', 'authorization_nonce')),
                  'rollback of another authorization, or the edge was already touched')
        owner = dict(schema='iroha.taira.deployment.reset-owner.v1', inventory_sha256=frontier['inventory_sha256'],
                     authorization_nonce=frontier['authorization_nonce'])
        intent, sealed, restored = (LIFECYCLE / f"reset-{frontier['authorization_nonce']}-{name}.json"
                                    for name in ('intent', 'sealed', 'restored'))
        # The host writes its records with its first action on a seat. Without a seat in the journal there is none.
        c.require(not exists(LIFECYCLE / '.reset-owner.json') and (
                  retry.decode(retry.public_record(restored, owner=0, private=True)) == owner
                  if value['touched_validators'] else not any(map(exists, (intent, sealed, restored)))),
                  'host rollback is not finished')
        return inventory, value, hashlib.sha256(raw).hexdigest()
    finally:
        for fd in held:
            os.close(fd)


def rolled_back(selection, saved, runtime):
    renewable(selection, saved, 'rolled-back')
    c.require(runtime == AUTHORITY.parent and saved['commit'] == selection['observation']['plan']['commit'],
              'different host target or release')
    inventory, journal, receipt = _rolled_back(runtime, saved)
    return inventory, journal, dict(
        schema='tonswap.taira-dual.rolled-back.v1', reason='rolled-back-completely',
        marker_sha256=c.canonical_sha256(saved), review_sha256=c.canonical_sha256(selection),
        operation=saved['operation'], native_receipt_sha256=receipt, applied=True, deployment_authorized=False)


def next_marker(first, terminal, selection):
    """Allow one explicitly repinned fresh review after a retained negative decision."""
    if type(terminal) is dict and terminal.get('schema') == 'tonswap.taira-dual.rolled-back.v1':
        c.fields(terminal, ('schema', 'reason', 'marker_sha256', 'review_sha256', 'operation', 'native_receipt_sha256',
                            'applied', 'deployment_authorized'), 'terminal rollback')
        c.digest(terminal['review_sha256'], 'rollback review')
        c.digest(terminal['native_receipt_sha256'], 'native rollback receipt')
        c.require(terminal['reason'] == 'rolled-back-completely' and terminal['applied'] is True
                  and terminal['marker_sha256'] == c.canonical_sha256(first)
                  and terminal['operation'] == first['operation'] and terminal['deployment_authorized'] is False
                  and selection.get('prior_terminal_sha256') == c.canonical_sha256(terminal),
                  'new operation lacks a reviewed terminal decision')
        return
    c.fields(terminal, ('schema', 'reason', 'marker_sha256', 'review_sha256', 'operation',
                        'applied', 'deployment_authorized'), 'terminal nonapplication')
    c.digest(terminal['review_sha256'], 'nonapplication review')
    c.require(terminal['schema'] == 'tonswap.taira-dual.nonapplication.v1'
              and terminal['reason'] in NOT_APPLIED
              and terminal['marker_sha256'] == c.canonical_sha256(first)
              and terminal['operation'] == first['operation'] and terminal['applied'] is False
              and terminal['deployment_authorized'] is False and selection.get('prior_terminal_sha256')
              == c.canonical_sha256(terminal), 'new operation lacks a reviewed terminal decision')
