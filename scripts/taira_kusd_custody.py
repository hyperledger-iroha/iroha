"""Public consistency checks for the isolated OVH host pair before first install.

The native CLI must separately authenticate the capability and its signature.
This module has no remote commands, signer, service control or secret inputs.
"""
import hashlib
from pathlib import Path
import re

OWNER = 'taira-kusd-edge'
HOME = '/home/' + OWNER
BASE = HOME + '/.local/share/iroha/taira'
CUSTODY = BASE + '/public-reset-v1'
CONFIG = BASE + '/nginx'
PUBLICATION = CONFIG + '/conf.d/taira-kusd.conf'
GUEST = '/data/taira-kusd/var/lib/taira/.public-reset-control-v1'
DISPATCH = '/usr/local/libexec/iroha-taira-kusd-public-reset-v1'
HELPERS = ('taira_native_nginx_check.py', 'taira_native_nginx_apply.py',
           'taira_native_validator_routes.py', 'taira_native_edge_completion.py')
OPERATOR = 'ed01203444EB71EFED8D715F87C0BE69927FD66F7FD92E37C15D5B1A9906191A81C0B8'


def need(value, why):
    if not value:
        raise ValueError(why)


def digest(value, length=64):
    need(type(value) is str and re.fullmatch('[0-9a-f]{%d}' % length, value)
         and value != '0' * length, 'invalid public digest')
    return value


def closure(scripts):
    """Mirror the Rust helper_source_closure_sha256 over the exact four signed files."""
    sha = hashlib.sha256(b'iroha:taira:public-reset:native-helper-source:v1\0')
    for name in HELPERS:
        path = Path(scripts) / name
        need(path.is_file() and not path.is_symlink(), 'missing native source')
        source = path.read_bytes()
        need(0 < len(source) <= 1024 ** 2, 'invalid native source size')
        sha.update(name.encode('ascii') + b'\0' + len(source).to_bytes(8, 'big') + source)
    return sha.hexdigest()


def same(left, right):
    return type(left) is type(right) and left == right


def reference(item, path, uid):
    entry = item['file']
    need(entry['path'] == path and same(entry['identity']['uid'], uid),
         'unrelated public file or owner')
    return digest(item['sha256'])


def check(capability, *, host_id, line_hash, pair_hash, helpers, rendered_sha256):
    """Check an already decoded native record against independently selected pins.

    The caller must obtain rendered_sha256 by rendering the approved 9445-only
    candidate from the pinned roster and paths. No claimed hash is a trust root.
    """
    for value in (host_id, line_hash, pair_hash, helpers, rendered_sha256):
        digest(value)
    hosts = capability['captured_hosts']
    need(capability['schema'] == 'iroha.taira.public-reset.native-edge-capability.v1'
         and hosts['schema'] == 'iroha.taira.public-reset.host-pair.v1'
         and hosts['provider'] == 'ovh' and capability['host_pair_sha256'] == pair_hash
         and capability['helper_source_closure_sha256'] == helpers,
         'unexpected host pair or helper sources')
    vg, edge = hosts['validator_guest'], hosts['native_edge']
    for host, user, home, custody, dispatcher, kvm in (
        (vg, 'root', '/root', GUEST, DISPATCH, 12),
        (edge, OWNER, HOME, CUSTODY, CUSTODY + '/dispatcher/iroha', 0),
    ):
        endpoint, platform = host['endpoint'], host['platform']
        need(endpoint['hostname'] == '51.161.218.175' and same(endpoint['port'], 2222)
             and endpoint['user'] == user and endpoint['host_identity_sha256'] == host_id
             and endpoint['known_host_line_sha256'] == line_hash
             and platform['os'] == 'linux' and platform['arch'] == 'x86_64'
             and same(platform['kvm_api_version'], kvm) and host['owner_home'] == home
             and host['custody_root'] == custody and host['dispatcher_path'] == dispatcher,
             'wrong guest, owner or custody path')
        digest(host['dispatcher_sha256'])
        digest(host['guard_sha256'])
        key = host['capture_public_key']
        need(type(key) is str and re.fullmatch('ed0120[A-Fa-f0-9]{64}', key)
             and key.lower() != OPERATOR.lower(), 'invalid or reused capture key')
    uid, gid = edge['owner_uid'], edge['owner_gid']
    need(all(type(n) is int and 0 < n < 2**32 - 1 for n in (uid, gid))
         and same(vg['owner_uid'], 0) and same(vg['owner_gid'], 0)
         and vg['native_python'] is None and type(edge['native_python']) is dict
         and edge['native_python'] and vg['guard_sha256'] != edge['guard_sha256']
         and vg['capture_public_key'].lower() != edge['capture_public_key'].lower(),
         'missing separation of host accounts')
    claims = capability['incumbent']['claims']
    need(claims['schema'] == 'iroha.taira.public-reset.native-edge-capture.v1'
         and claims['host_pair_sha256'] == pair_hash and claims['host_identity_sha256'] == host_id
         and claims['helper_source_closure_sha256'] == helpers and claims['custody_root'] == CUSTODY
         and same(claims['owner_uid'], uid) and same(claims['owner_gid'], gid)
         and same(claims['master']['uid'], uid)
         and claims['master']['executable'] == claims['nginx']['path']
         and claims['main_configuration']['path'] == CONFIG + '/nginx.conf',
         'unrelated nginx master or capture')
    need(reference(claims['native_guard'], CUSTODY + '/taira-edge/guard.json', uid) == edge['guard_sha256']
         and reference(claims['dispatcher'], edge['dispatcher_path'], uid) == edge['dispatcher_sha256'],
         'capture and guards disagree')
    publication = claims['owned_publication']
    operation = digest(publication['operation_id'], 32)
    reference(publication['journal'], CONFIG + '/.taira-native-nginx-apply-' + operation + '.receipt.ndjson', uid)
    release = claims['release']
    need(claims['completion'] == {'kind': 'publication_only', 'value': {'publication_operation_id': operation}}
         and release['release_root'] == BASE + '/edge/releases/' + digest(release['commit'], 40)
         and release['config_sha256'] == rendered_sha256
         and reference(publication['publication'], PUBLICATION, uid) == rendered_sha256,
         'existing release or public listener differs from approved independent first publication')
    return dict(checked='isolated custody projection', port=9445, publication=PUBLICATION,
                native_signature_verified=False, deployment_authorized=False)
