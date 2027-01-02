"""Use only synthetic public receipts, disposable roots and the review-only modules."""
from pathlib import Path
from unittest import TestCase, main
from unittest.mock import patch
from contextlib import nullcontext
from copy import deepcopy
import sys, types, hashlib, json, os, re
d = Path(__file__).resolve().parents[3]
import taira_kusd_commission as a, taira_deploy_host as h, taira_deploy_reset as r, taira_deploy_genesis as g
from . import test_paired_inputs as fixtures
from .test_paired_inputs import encode, digest
from . import test_custody as edge

def request(x):
    raw = json.dumps(x).encode()
    return dict(raw=raw, digest=digest(raw))

class TestCommission(TestCase):

    def setUp(self):
        p = fixtures.Pair()
        p.setUp()
        self.p = p
        plan = p.obj['plan']
        sample = p.obj['sample']
        self.commit = plan['commit']
        self.build = plan['build_receipt_sha256']
        self.routes = dict.fromkeys(a.c.ROUTES, 'a' * 40)
        for key in (plan['baseline'], sample['incumbents']):
            key['routes'] = a.public.expected_routes(self.routes)
        p.plan_pin = a.c.canonical_sha256(plan)
        p.lines[-1]['plan_sha256'] = p.plan_pin
        self.x = dict(public_commits=self.routes, schema=a.SCHEMA, observation=p.obj, plan_sha256=p.plan_pin, services_jsonl=encode(p.lines).decode(), services_sha256=digest(encode(p.lines)), since=100, expires_at=105, edge=dict(edge.PINS, host_id=plan['host_id']), sccp_operator=a.edge.OPERATOR, capability_sha256='4' * 64)

    def runcheck(self, now=104, item=None, commit=None, build=None):
        body = request(self.x) if item is None else item
        return a.check(body['raw'], body['digest'], commit or self.commit, build or self.build, now)

    def test_projection(self):
        self.assertEqual(self.runcheck(), self.x)
        self.assertEqual(a.original.CONFIG, Path('/srv/taira'))
        self.assertEqual(a.original.STATE, Path('/var/lib/taira'))
        self.assertEqual(h.CONFIG, a.ROOT / 'srv/taira')
        self.assertEqual(a.AUTHORITY, h.RUNTIME / 'authority')
        self.assertEqual(r.GUARDS, Path(a.edge.GUEST))

    def test_pin(self):
        for mutate in [dict(digest='a' * 64), dict(raw=b'{}'), dict(raw=b'')]:
            with self.assertRaises(ValueError):
                self.runcheck(item=dict(request(self.x), **mutate))
        for field in ('schema', 'sccp_operator', 'capability_sha256', 'plan_sha256', 'services_sha256'):
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.runcheck(item=request(dict(self.x, **{field: 'wrong'})))
        for kw in [dict(now=99), dict(now=106), dict(now=101), dict(commit='6' * 40), dict(build='4' * 64)]:
            with self.subTest(kw=kw), self.assertRaises(ValueError):
                self.runcheck(**kw)

    def test_ambiguous(self):
        original = request(self.x)['raw']
        raw = b'{"schema":"fake",' + original[1:]
        with self.assertRaises(ValueError):
            self.runcheck(item=dict(raw=raw, digest=digest(raw)))

    def test_other_host(self):
        self.x['edge']['host_id'] = '7' * 64
        with self.assertRaises(ValueError):
            self.runcheck()

    def test_insufficient_host(self):
        self.x['observation']['sample']['memory_bytes'] = 1
        with self.assertRaises(ValueError):
            self.runcheck()

    def test_routes(self):
        cap = edge.fixture()
        raw = json.dumps(cap).encode()
        self.x['capability_sha256'] = digest(raw)
        self.x['edge'] = edge.PINS

        def verify():
            a.verify_route(a.AUTHORITY, cap, a.PORTS, self.x)
        with patch.object(a.retry, 'public_record', side_effect=[raw, b'new only', b'new only']) as read:
            verify()
            self.assertEqual(read.call_args_list[1].args, (Path(a.edge.PUBLICATION), edge.PINS['rendered_sha256']))
            self.assertEqual(read.call_args_list[1].kwargs['owner'], 521)
        with patch.object(a.retry, 'public_record', side_effect=[raw, b'one', b'changed']), self.assertRaises(ValueError):
            verify()
        with self.assertRaises(ValueError):
            a.verify_route(a.AUTHORITY, cap, [18880, 18881, 18882, 18883], self.x)
        with self.assertRaises(ValueError):
            a.verify_route(Path('/private/runtime/taira-public-reset/authority'), cap, a.PORTS, self.x)

    def test_replacement_unreachable(self):
        for opts in (dict(), dict(replacement={}), dict(decision={}), dict(base_port=28880)):
            with self.assertRaises(RuntimeError):
                h.initialize(self.commit, self.build, 'cutover-' + '7' * 32, {}, **opts)

    @patch.object(a.time, 'time', return_value=104)
    def test_inspect(self, _clock):
        req = request(self.x)

        def inspect(network=None, ports=a.PORTS):
            return h.inspect_host(network, ports, 'f' * 64, self.commit, req)
        with patch.object(h.guest, 'deployment_locks', return_value=nullcontext()), patch.object(a, 'inspect') as seen, patch.object(h, 'check_free_ports') as check, patch.object(h, 'require_empty_seats') as empty:
            self.assertEqual(inspect(), {'action': 'initialize'})
            seen.assert_called_once_with(req, self.commit, self.build)
            empty.assert_called_once()
            check.assert_called_once_with(a.PORTS, 25337)
            for identity in (h.guest.ORIGINAL_TAIRA, h.guest.REPLACEABLE_TAIRA, 'unrelated'):
                with self.assertRaises(RuntimeError):
                    inspect(identity)
            with self.assertRaises(RuntimeError):
                inspect(None, list(range(28880, 28884)))
            empty.side_effect = RuntimeError('occupied')
            with self.assertRaisesRegex(RuntimeError, 'occupied'):
                inspect()
            check.assert_called_once()

    def test_a_founding_must_end_before_its_review_expires(self):
        # The same numbers for both. The founding script stops the keys at the limit that the review has to leave room for.
        self.assertEqual((g.XMSS_TIMEOUT, g.XMSS_AT_ONCE), (a.XMSS_TIMEOUT, a.XMSS_AT_ONCE))
        needed = a.FOUNDING_TIME // 60
        for spare in (0, a.HANDOVER_TIME):
            selection = dict(self.x, expires_at=104 + a.FOUNDING_TIME + spare)
            with patch.object(a.time, 'time', return_value=104):
                a.start_founding(selection, spare)
            with patch.object(a.time, 'time', return_value=105), self.assertRaisesRegex(
                    ValueError, f'a founding needs {needed + spare // 60} minutes, but its review expires in {needed - 1 + spare // 60}$'):
                a.start_founding(selection, spare)
        with patch.object(a.time, 'time', return_value=104), self.assertRaisesRegex(ValueError, 'read-only review'):
            a.start_founding(dict(self.x, expires_at=2**40, renewal={}))

    def test_a_founding_needs_the_time_of_every_round_of_one_time_keys(self):
        source = Path(a.__file__).read_text()
        line, = re.findall(r'^XMSS_AT_ONCE = .*$', source, re.M)
        for at_once, rounds in ((4, 1), (2, 2)):
            release = dict(__name__='release')
            exec(source.replace(line, f'XMSS_AT_ONCE = {at_once}'), release)
            self.assertEqual(release['FOUNDING_TIME'], rounds * release['XMSS_TIMEOUT'] + 2 * 60 * 60)
        for wrong in (1, 3, 0, 8, None):
            with self.subTest(wrong), self.assertRaises(KeyError):
                exec(source.replace(line, f'XMSS_AT_ONCE = {wrong}'), dict(__name__='release'))

    def test_regression(self):
        end = self.p.lines[-1]['end']
        end['public'] = dict(heights=dict.fromkeys(a.c.ROUTES, 23))
        for field in ('validators', 'heights'):
            broken = deepcopy(end)
            broken[field][self.p.name] = 1
            with patch.object(a, 'inspect', return_value=broken), self.assertRaises(ValueError):
                a.recheck(request(self.x), self.commit, self.build, end)

    def test_recovery(self):
        sel = self.runcheck()
        marker = a.marker(sel, self.commit, 'cutover-' + 'a' * 32)
        net = 'fixture'
        row = dict(action='adopt', commissioning=dict(network_id=net, commit=self.commit, receipt_sha256='9' * 64), deployment=dict(network_id=net, config_release=self.commit, genesis_manifest=str(a.AUTHORITY.parent / marker['operation'] / 'network/genesis.json')))
        a.validate_recovery(row, sel, self.commit, marker)
        for field in marker:
            changed = dict(marker, **{field: '5' * 64})
            self.assertNotEqual(marker, changed)
            with self.assertRaises(ValueError):
                a.validate_recovery(row, sel, self.commit, changed)
        for net in a.c.NETWORKS.values():
            row['commissioning']['network_id'] = row['deployment']['network_id'] = net
            with self.assertRaises(ValueError):
                a.validate_recovery(row, sel, self.commit, marker)

    def test_public_regression(self):
        end = self.p.lines[-1]['end']
        end['public'] = dict(heights=dict.fromkeys(a.c.ROUTES, 23))
        now = deepcopy(end)
        now['public']['heights']['443'] = 22
        with patch.object(a, 'inspect', return_value=now), self.assertRaises(ValueError):
            a.recheck(request(self.x), self.commit, self.build, end)

    def test_source_closure(self):
        pattern = "    exec(compile(source,name+'.py','exec'),m.__dict__)"
        self.assertIn(pattern, (d / 'scripts/deploy_taira.py').read_text())
        for name in ['taira_update_guest', 'taira_constants', 'taira_retry', *[f'taira_kusd_{x}' for x in ('capacity', 'mounts', 'incumbents', 'paired_inputs', 'custody', 'public_routes', 'original', 'commission')]]:
            body = Path(sys.modules[name].__file__).read_bytes()
            m = types.ModuleType(name)
            exec(compile(body, name + '.py', 'exec'), m.__dict__)
if __name__ == '__main__':
    main()
