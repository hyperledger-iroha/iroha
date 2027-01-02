"""Synthetic layout checks only. No signed claims are produced."""
import os
from pathlib import Path
import unittest
import taira_kusd_custody as c

PINS = dict(host_id='a'*64, line_hash='b'*64, pair_hash='c'*64,
            helpers='d'*64, rendered_sha256='e'*64)


def fixture():
    def host(edge):
        owner = c.OWNER if edge else 'root'
        return dict(owner_uid=521 if edge else 0, owner_gid=524 if edge else 0,
                    endpoint=dict(user=owner, hostname='51.161.218.175', port=2222,
                                  known_host_line_sha256=PINS['line_hash'], host_identity_sha256=PINS['host_id']),
                    owner_home=c.HOME if edge else '/root',
                    platform=dict(os='linux', arch='x86_64', kvm_api_version=0 if edge else 12),
                    dispatcher_path=c.CUSTODY + '/dispatcher/iroha' if edge else c.DISPATCH,
                    custody_root=c.CUSTODY if edge else c.GUEST, dispatcher_sha256='6'*64,
                    native_python={'fixture': True} if edge else None, guard_sha256=('a' if edge else 'b')*64,
                    capture_public_key='ed0120' + ('c' if edge else 'a')*64)

    def public(path, sha):
        return dict(file=dict(path=path, identity=dict(uid=521)), sha256=sha)
    edge = host(True)
    hosts = dict(schema='iroha.taira.public-reset.host-pair.v1', provider='ovh',
                 native_edge=edge, validator_guest=host(False))
    op = '5'*32
    release = dict(commit='f'*40, config_sha256=PINS['rendered_sha256'],
                   release_root=c.BASE + '/edge/releases/' + 'f'*40)
    publication = dict(operation_id=op, publication=public(c.PUBLICATION, PINS['rendered_sha256']),
                       journal=public(c.CONFIG + '/.taira-native-nginx-apply-' + op + '.receipt.ndjson', '7'*64))
    claims = dict(schema='iroha.taira.public-reset.native-edge-capture.v1',
                  host_pair_sha256=PINS['pair_hash'], host_identity_sha256=PINS['host_id'],
                  custody_root=c.CUSTODY, helper_source_closure_sha256=PINS['helpers'],
                  owner_uid=521, owner_gid=524, master=dict(uid=521, executable='/usr/sbin/nginx'),
                  nginx=dict(path='/usr/sbin/nginx'), main_configuration=dict(path=c.CONFIG + '/nginx.conf'),
                  release=release, owned_publication=publication,
                  completion={'kind':'publication_only', 'value':{'publication_operation_id':op}},
                  dispatcher=public(edge['dispatcher_path'], edge['dispatcher_sha256']),
                  native_guard=public(c.CUSTODY + '/taira-edge/guard.json', edge['guard_sha256']))
    return dict(schema='iroha.taira.public-reset.native-edge-capability.v1', captured_hosts=hosts,
                host_pair_sha256=PINS['pair_hash'], helper_source_closure_sha256=PINS['helpers'],
                incumbent=dict(claims=claims))


class Shape(unittest.TestCase):
    def test_no_authority(self):
        report = c.check(fixture(), **PINS)
        self.assertFalse(report['native_signature_verified'])
        self.assertFalse(report['deployment_authorized'])

    def test_independent_pins(self):
        for field in PINS:
            with self.subTest(field=field), self.assertRaises(ValueError):
                c.check(fixture(), **dict(PINS, **{field:'9'*64}))

    def test_wrong_profile(self):
        for key, replacement in (
            ('validator_guest.endpoint.hostname', 'localhost'),
            ('validator_guest.endpoint.port', 22),
            ('validator_guest.platform.kvm_api_version', 0),
            ('validator_guest.owner_uid', False),
            ('validator_guest.native_python', {}),
            ('validator_guest.dispatcher_path', '/usr/local/libexec/iroha-taira-public-reset-v1'),
            ('validator_guest.custody_root', '/var/lib/taira/.public-reset-control-v1'),
            ('native_edge.endpoint.user', 'taira-edge'),
            ('native_edge.owner_home', '/home/taira-edge'),
            ('native_edge.capture_public_key', c.OPERATOR),
            ('native_edge.capture_public_key', 'ed0120'+'A'*64),
            ('native_edge.guard_sha256', 'b'*64),
            ('native_edge.owner_uid', 0),
            ('native_edge.platform.kvm_api_version', False),
            ('claims.master.uid', 0),
            ('claims.dispatcher.file.path', '/old/dispatcher'),
            ('claims.completion.kind', 'reset_terminal'),
            ('claims.owned_publication.operation_id', '2'*32),
            ('claims.native_guard.sha256', '3'*64),
            ('claims.main_configuration.path', '/etc/nginx/nginx.conf'),
            ('claims.owned_publication.publication.file.path', '/etc/nginx/conf.d/incumbent.conf'),
            ('claims.owned_publication.journal.file.path', '/tmp/journal'),
            ('claims.release.release_root', '/home/taira-edge/.local/share/iroha/taira/edge/releases/' + 'f'*40),
            ('claims.release.config_sha256', '0'*64),
        ):
            value = fixture()
            parent = value['incumbent' if key.startswith('claims.') else 'captured_hosts']
            *steps, last = key.split('.')
            for step in steps:
                parent = parent[step]
            parent[last] = replacement
            with self.subTest(key=key), self.assertRaises(ValueError):
                c.check(value, **PINS)

    def test_native_sources(self):
        scripts = Path(__file__).resolve().parents[2]
        self.assertEqual(len(c.closure(scripts)), 64)
