"""Exercise the native measured allocation model with a public fixture, no files on the host."""
import ast, sys, os
from unittest import TestCase, main
from unittest.mock import patch
from pathlib import Path
from copy import deepcopy
from .test_commission import a, d, fixtures, json
scripts = d / 'scripts'
import taira_disk_capacity as disk
c = a.c
inputs_path = scripts / 'tests/taira_retry_test.py'
nodes = [n for n in ast.parse(inputs_path.read_bytes()).body if isinstance(n, ast.FunctionDef) and n.name == 'measured_inputs']
if len(nodes) != 1:
    raise RuntimeError('missing upstream public capacity fixture')
ns = dict(retry=a.retry)
exec(compile(ast.Module(body=nodes, type_ignores=[]), str(inputs_path), 'exec'), ns)

class Stage(TestCase):

    def setUp(self):
        p = fixtures.Pair()
        p.setUp()
        self.sample = sample = p.obj['sample']
        plan = p.obj['plan']
        self.sel = {'observation': p.obj}
        self.inputs, self.runtime = ns['measured_inputs']()
        self.bin = a.AUTHORITY.parent / 'release-import-dummy/artifacts/bin'
        self.inv = dict(qualification_scope='full_inrou', edge={'service_root': c.EDGE_SERVICE}, revision={'commit': plan['commit']}, validators=[dict(slug=r, service_root=str(a.ROOT / 'srv/taira' / r), state_root=str(a.ROOT / 'var/lib/taira' / r)) for r in ['taira-validator-' + str(i) for i in range(1, 5)]])
        self.build = dict(commit=plan['commit'], source_unchanged=True, toolchain_unchanged=True, target='x86_64-unknown-linux-gnu', profile='release', jobs=6, deployed=False, release_qualified=False, artifacts=[dict(name=k, size=v) for k, v in plan['binary_bytes'].items()])
        for row in self.inputs['artifacts']:
            if row['role'] in c.BINARIES:
                row['bytes'] = plan['binary_bytes'][c.BINARIES[row['role']]]
        self.plan = plan
        real = disk.derive_capacity

        def apply(*args, **kwargs):
            result = real(*args, **kwargs)
            plan.update(deepcopy(result))
            for row in result['guest_plan']['allocations']:
                sample['targets'][row['path']] = '8:2' if row['label'].startswith('edge ') else '259:7'
            paths = {c.ROOT, c.EDGE_HOME, *[r['path'] for r in result['guest_plan']['allocations'] + list(plan['extra'].values())]}
            sample['targets'] = {k: v for k, v in sample['targets'].items() if k in paths}
            return result
        for row in sample['filesystems'].values():
            row.update(available_bytes=100 * c.GIB, available_inodes=10 ** 7)
        with patch.object(disk, 'derive_capacity', side_effect=apply):
            self.check()

    def check(self):

        def fs(path):
            dev = os.makedev(8, 2) if not str(path).startswith(c.ROOT) else os.makedev(3, 7)
            return dict(device=dev, fragment_bytes=4096, available_bytes=100 * c.GIB, available_inodes=10 ** 7)
        major = os.major
        with patch.object(os, 'major', side_effect=lambda dev: 259 if major(dev) == 3 else major(dev)), patch.object(disk, 'inspect_filesystem', side_effect=fs), patch.object(disk, 'evaluate', side_effect=lambda plan: evaluate(plan, inspect=fs)), patch.object(a.retry, 'measured_capacity_inputs', return_value=(self.inputs, self.runtime)), patch.object(a.retry, 'public_record', return_value=json.dumps(self.build).encode()):
            return a.staged(self.sel, self.inv, self.runtime['source_stage'], self.bin, self.build['commit'])

    def test_allocations(self):
        result = self.check()
        self.assertTrue(result['report']['passed'])
        self.assertEqual(len(result['report']['filesystems']), 2)
        self.assertEqual(len(result['measured']['guest_plan']['allocations']), 16)
        self.assertFalse(result['deployment_authorized'])

    def test_lease_growth(self):
        self.runtime['lease_volumes'][0]['max_total_bytes'] += 1
        with self.assertRaises(ValueError):
            self.check()

    def test_issuer(self):
        self.inv['edge']['service_root'] = '/etc/nginx'
        with self.assertRaises(ValueError):
            self.check()

    def test_fresh_bindings(self):
        del self.inputs['native_sf1_manifest_bindings']['discovery']
        with self.assertRaises((ValueError, KeyError)):
            self.check()

    def test_changed_artifact(self):
        self.build['artifacts'][0]['size'] += 1
        with self.assertRaises(ValueError):
            self.check()
evaluate = disk.evaluate
if __name__ == '__main__':
    main()
