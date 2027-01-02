"""Offline routine-update contracts; no Cargo, SSH or runtime signing inputs.

Run from a normal checkout with python3 scripts/tests/taira_update_test.py.
"""
import argparse
import ast
import base64
from contextlib import ExitStack, redirect_stderr, redirect_stdout
import copy
import fcntl
import importlib.util
import io
import itertools
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import taira_update as runner
import taira_validator_unit as renderer

# In a normal checkout these resolve to the same scripts directory. Keeping
# dependencies module-owned also permits an isolated source overlay in review.
ROOT = Path(renderer.__file__).resolve().parents[1]
runner.ROOT = ROOT
GUEST_FILE = SCRIPTS / 'taira_update_guest.py'
OPERATION = 'update-' + '1' * 32
SIGNER = 'D' * 40
TREE = 'e' * 40
CAPACITY_SOURCE = (SCRIPTS / 'taira_disk_capacity.py').read_bytes()
# The KUSD network keeps its own tree on the data disk, and its units have their own names.
DATA = '/data/taira-kusd'


def unit_name(role):
    return role.replace('taira-validator-', 'taira-kusd-validator-', 1) + '.service'


def unit_role(name):
    return name.removesuffix('.service').replace('taira-kusd-validator-', 'taira-validator-', 1)


def fresh_guest():
    spec = importlib.util.spec_from_file_location('taira_update_guest_test', GUEST_FILE)
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    value.platform = SimpleNamespace(system=lambda: 'Linux', machine=lambda: 'x86_64')
    return value


OVH_ELF = b'\x7fELF\x02\x01\x01' + bytes(9) + b'\x03\x00\x3e\x00'
ARM_ELF = OVH_ELF[:-2] + b'\xb7\x00'


def deployment():
    return {'schema':'taira.runtime-deployment.v1', 'provider': 'ovh',
        'guest_ssh':{'argv':['/usr/bin/ssh', '-p', '2222', runner.retry.OVH_DESTINATION, runner.retry.OVH_VALIDATOR_COMMAND], 'pins':[]},
        'edge_ssh':{'argv':['/usr/bin/ssh', '-p', '2222', runner.retry.OVH_DESTINATION, '/usr/bin/sudo -n -H -u edge -- /usr/bin/python3 -I -'], 'pins':[]},
        'runtime_root':DATA+'/private/runtime/taira', 'state_root':DATA+'/var/lib/taira',
        'config_root':DATA+'/srv/taira', 'config_release':'a'*40,
        'genesis_manifest':DATA+'/private/runtime/taira/genesis/genesis.json',
        'network_id':'hash:fixture', 'public_origin':'https://test.example',
        'roles':[f'taira-validator-{i}' for i in range(1,5)], 'ports':[8080,8081,8082,8083],
        'replay_floor':146, 'renderer_sha256':runner.sha((ROOT/'scripts/taira_validator_unit.py').read_bytes()),
        'current':{'commit':'b'*40, 'daemon':DATA+'/private/runtime/taira/selected/bin/iroha3d_taira',
          'attempt_name':'retained', 'plan_schema':'taira.daemon-update.plan.v1',
          'result_schema':'taira.daemon-update.result.v1', 'local_plan':'/owner/prior.json',
          'local_plan_sha256':'c'*64}}


def current_deployment():
    value = deployment()
    value.update(schema='taira.runtime-deployment.v2', config_filename='config.toml',
                 kura_hash_journal='storage/kura/blocks/canonical/blocks.hashes')
    value['current'].update(kind='completed-update', plan_schema='taira.daemon-update.plan.v2',
                            result_schema='taira.daemon-update.result.v2')
    return value


def installed_unit(role):
    raw=renderer.render(role, '/fixture/retained/key', '/fixture/retained/seed').encode()
    old=f'{DATA}/srv/taira/{role}/current/bin/iroha3d_taira'.encode()
    return raw.replace(old, deployment()['current']['daemon'].encode(), 1)


def fixture(value=None):
    value = deployment() if value is None else value
    build={'commit':'a'*40, 'target':'x86_64-unknown-linux-gnu', 'profile':'release',
        'environment_sha256':'e'*64,
        'jobs':6, 'source_unchanged':True, 'toolchain_unchanged':True,
        'deployed':False, 'release_qualified':False, 'native_check_scope':'basic',
        'artifacts':[{'name':name,'package':package,'path':'/public/'+name,
                      'sha256':'b'*64,'size':2_000_000}
            for name, package in reversed(runner.UPDATE_BINARIES)]}
    prior={'schema':value['current']['plan_schema'], 'commit':value['current']['commit'],
        'network_id':value['network_id'], 'renderer_sha256':value['renderer_sha256'],
        'units':[{'role':role, 'after':base64.b64encode(installed_unit(role)).decode(),
                  'after_sha256':runner.sha(installed_unit(role))} for role in value['roles']]}
    return build,prior


def plan_for(build=None, prior=None, value=None, failed_start=None):
    global guest
    if build is None or prior is None:
        default_build,default_prior=fixture(value)
        build=default_build if build is None else build
        prior=default_prior if prior is None else prior
    guest=fresh_guest()
    return runner.make_plan(build, deployment() if value is None else value, prior, guest,
                            OPERATION, failed_start)


def admission_for(plan, phase='prepare', *, inspect=None):
    observer = fresh_guest()
    capacity = observer.load_capacity(plan, CAPACITY_SOURCE)
    capacity['inspect_filesystem'] = inspect or (lambda path: {
        'device': 1, 'anchor': str(path), 'fragment_bytes': 4096,
        'available_bytes': 32 * 1024**3, 'available_inodes': 100000})
    with patch.object(observer, 'load_capacity', return_value=capacity):
        return observer.storage_capacity(plan, CAPACITY_SOURCE, phase)


def failed_fixture(value=None, prior=None):
    build, default_prior = fixture()
    value = deployment() if value is None else value
    prior = default_prior if prior is None else prior
    failed = runner.make_plan(build, value, prior, fresh_guest(), 'update-' + '2' * 32)
    before = [{'role': role, 'unit_stamp': [1, 2, 0o100600, 0, 0, 1, 3, 4, 5],
               'config_stamp': [1, 4], 'state_root_identity': [1, 8], 'current_target': 'unchanged',
               'public': {'commit': value['current']['commit'], 'network_id': value['network_id'],
                          'height': 199}, 'systemd': {'InvocationID': 'e' * 32}}
              for role in value['roles']]
    checkpoints = [{'role': role, 'cohort_stopped': True, 'invocation_id': 'e' * 32,
                    'checkpoint_height': 199, 'kura_tip': {'height': 200, 'hash': 'c' * 64},
                    'selection': {'selector': 'b' * 64, 'pointer_stamp': [0] * 7 + [90_000]},
                    'native_events': [{'time_us': 100,
                                       'message': 'Successfully created a snapshot of state at_height=199'}],
                    'proof_invocation_id': 'e' * 32}
                   for role in value['roles']]
    records = {'intent.json': failed, 'before.json': before, 'checkpoint-stopped.json': checkpoints,
               'start-intent.json': {'units': [unit_name(role) for role in value['roles']],
                                    'automatic_old_binary_rollback_after_start': False},
               'failure.json': {'error': 'native startup failure', 'new_start_attempted': True,
                   'validator_stop_attempted': True, 'validator_stop_confirmed': True,
                   'installed_units': value['roles']}}
    return failed, records


def write_failed_reference(directory, records):
    directory = Path(directory).resolve()
    directory.mkdir(exist_ok=True)
    refs = {}
    for name, value in records.items():
        path = directory / name
        raw = (json.dumps(value, sort_keys=True) + '\n').encode()
        path.write_bytes(raw)
        refs[name] = {'path': str(path), 'sha256': runner.sha(raw)}
    return {'schema': 'taira.failed-start-chain.v1', 'attempts': [
        {'operation': records['intent.json']['operation'],
         'plan': refs['intent.json'], 'records': refs}]}


def failed_chain_fixture(directory, commits=('a', 'c'), historical_second=False):
    """Create actual sequential failed plans, retaining completed baseline health."""
    build, prior = fixture()
    _, template = failed_fixture()
    chain = {'schema': 'taira.failed-start-chain.v1', 'attempts': []}
    entries = []
    for index, source in enumerate(commits):
        build['commit'] = source * 40
        failed = runner.make_plan(copy.deepcopy(build), deployment(), prior, fresh_guest(),
            'update-' + f'{index + 2:032x}', copy.deepcopy(chain) if index else None)
        if historical_second and index == 1:
            first = chain['attempts'][0]
            failed['failed_start'] = {'schema': 'taira.failed-start-reference.v1',
                'plan': first['plan'], 'records': first['records'],
                'installed': failed['failed_start']['installed']}
        records = copy.deepcopy(template)
        records['intent.json'] = failed
        for before, checkpoint in zip(records['before.json'], records['checkpoint-stopped.json']):
            before['systemd']['InvocationID'] = f'{index + 10:032x}'
            checkpoint['invocation_id'] = before['systemd']['InvocationID']
            # A failed startup may reuse the same authenticated checkpoint.
            checkpoint['proof_invocation_id'] = 'e' * 32
        ref = write_failed_reference(Path(directory) / failed['operation'], records)['attempts'][0]
        chain['attempts'].append(ref)
        entries.append((failed, records))
    return build, prior, chain, entries


def local_inputs(directory, *, historical=False):
    value = deployment() if historical else current_deployment()
    build, prior = fixture(value)
    build.update(signer_fingerprint=SIGNER, tree=TREE)
    root=Path(directory).resolve()
    prior_path=root/'prior.json';prior_raw=json.dumps(prior).encode();prior_path.write_bytes(prior_raw)
    value['current'].update(local_plan=str(prior_path),local_plan_sha256=runner.sha(prior_raw))
    deployment_path=root/'deployment.json';deployment_path.write_text(json.dumps(value))
    build_path=root/'result.json';build_path.write_text(json.dumps(build))
    return value,build,deployment_path,build_path


def cli_argv(deployment_path,build_path,output):
    return ['taira_update.py','--deployment',str(deployment_path),'--prepared-result',str(build_path),
            '--output',str(output),'--operation',OPERATION,
            '--plan-only']


class InrouPolicyTests(unittest.TestCase):
    """Exercise the exact signed paths without accessing a real security profile."""

    def setUp(self):
        self.guest = fresh_guest()
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.guest.APPARMOR_DIR = root
        self.profiles = self.guest.APPARMOR_PROFILES = root / 'profiles'
        self.distro = 'bwrap (enforce)\nunpriv_bwrap (enforce)\n'
        self.profiles.write_text(self.distro)
        self.template = (ROOT / 'configs/soranexus/taira/inrou-ovh.apparmor.in').read_bytes()
        self.commit = 'a' * 40
        self.enterContext(patch.object(self.guest, 'stamp', side_effect=lambda p, *_: self.guest.metadata(p.stat())))
        self.run = self.enterContext(patch.object(self.guest.subprocess, 'run', side_effect=self.parse))

    def parse(self, cmd, **kw):
        self.assertEqual(cmd[:2], ['/usr/sbin/apparmor_parser', '-K'])
        body = Path(cmd[3]).read_text()
        self.assertNotIn('@COMMIT@', body)
        if cmd[2] == '-Q':
            return
        self.assertIn(cmd[2], ('-a', '-r'))
        parts = Path(cmd[3]).name.removeprefix('taira-inrou-')
        self.profiles.write_text(self.distro + f'taira-inrou-{parts} (enforce)\n'
                                 f'taira-inrou-{parts}//wrap (enforce)\ntaira-drop-{parts} (enforce)\n'
                                 f'taira-sanitize-{parts} (enforce)\n')

    def test_exact_fresh_and_update_bindings_are_idempotent(self):
        for op in (None, OPERATION):
            self.profiles.write_text(self.distro)
            self.run.reset_mock()
            self.guest.install_inrou_profile(self.template, self.commit, op)
            suffix = self.commit + ('-' + op if op else '')
            dst = self.guest.APPARMOR_DIR / ('taira-inrou-' + suffix)
            exe = (f'{DATA}/private/runtime/taira-public-reset/release-{suffix}/bin/iroha3d_taira' if op else
                   f'{DATA}/srv/taira/taira-validator-[1-4]/releases/{suffix}/bin/iroha3d_taira')
            self.assertEqual(dst.read_text().count(exe), 2)
            # Every profile the file defines carries this installation's own name.
            self.assertEqual(set(policy_rules(dst.read_text())), {
                f'taira-inrou-{suffix}', 'wrap', f'taira-sanitize-{suffix}', f'taira-drop-{suffix}'})
            self.guest.install_inrou_profile(self.template, self.commit, op)
            self.assertEqual(self.run.call_count, 2)
            dst.write_bytes(b'foreign')
            with self.assertRaisesRegex(RuntimeError, 'profile differs'):
                self.guest.install_inrou_profile(self.template, self.commit, op)
            self.assertEqual(dst.read_bytes(), b'foreign')

    def test_untrusted_inputs_and_missing_confinement_are_rejected(self):
        for template, commit, op in [(self.template + b' ', self.commit, None), (self.template, '*', None),
                                     (self.template, self.commit, 'update-*')]:
            with self.assertRaises(RuntimeError):
                self.guest.install_inrou_profile(template, commit, op)
        self.profiles.write_text(self.distro + 'taira-inrou-' + self.commit + ' (enforce)\n')
        with self.assertRaisesRegex(RuntimeError, 'already loaded'):
            self.guest.install_inrou_profile(self.template, self.commit)
        self.profiles.write_text('')
        with self.assertRaisesRegex(RuntimeError, 'bubblewrap'):
            self.guest.install_inrou_profile(self.template, self.commit)
        self.run.assert_not_called()

    def test_parser_failure_preserves_existing_profiles(self):
        self.run.side_effect = subprocess.CalledProcessError(1, 'apparmor_parser')
        with self.assertRaises(subprocess.CalledProcessError):
            self.guest.install_inrou_profile(self.template, self.commit)
        self.assertEqual(list(self.guest.APPARMOR_DIR.iterdir()), [self.profiles])
        self.assertEqual(self.profiles.read_text(), self.distro)

    def test_an_interrupted_load_is_replaced_from_the_retained_file(self):
        self.guest.install_inrou_profile(self.template, self.commit)
        complete = self.profiles.read_text()
        name = 'taira-inrou-' + self.commit
        for partial in (f'{name} (enforce)\n', f'taira-drop-{self.commit} (enforce)\n',
                        complete.removeprefix(self.distro).replace(f'taira-sanitize-{self.commit} (enforce)\n', '')):
            self.profiles.write_text(self.distro + partial)
            self.run.reset_mock()
            self.guest.install_inrou_profile(self.template, self.commit)
            self.assertEqual([call.args[0][1:] for call in self.run.call_args_list],
                             [['-K', '-r', self.guest.APPARMOR_DIR / name]])
            self.assertEqual(self.profiles.read_text(), complete)
        # Complete names in another mode are left to the operator, never reloaded.
        self.profiles.write_text(complete.replace(name + ' (enforce)', name + ' (complain)'))
        self.run.reset_mock()
        with self.assertRaisesRegex(RuntimeError, 'incomplete'):
            self.guest.install_inrou_profile(self.template, self.commit)
        self.run.assert_not_called()

    def check(self, runtime_root=DATA + '/private/runtime/taira-public-reset'):
        self.guest.DAEMON = Path(runtime_root) / f'release-{self.commit}-{OPERATION}/bin/iroha3d_taira'
        self.guest.check_inrou_host(self.template, self.commit, OPERATION)

    def test_host_check_parses_the_update_policy_and_changes_nothing(self):
        self.check()
        self.assertEqual(self.run.call_count, 1)
        command = self.run.call_args.args[0]
        self.assertEqual(command[:3], ['/usr/sbin/apparmor_parser', '-K', '-Q'])
        self.assertNotEqual(Path(command[3]).parent, self.guest.APPARMOR_DIR)
        self.assertFalse(Path(command[3]).exists())
        self.assertEqual(list(self.guest.APPARMOR_DIR.iterdir()), [self.profiles])
        self.assertEqual(self.profiles.read_text(), self.distro)
        # A retry after installation finds the same retained file and passes again.
        self.guest.install_inrou_profile(self.template, self.commit, OPERATION)
        self.check()

    def test_host_check_refuses_every_later_installation_failure(self):
        for profiles in ('', 'bwrap (enforce)\n', 'bwrap (complain)\nunpriv_bwrap (enforce)\n'):
            self.profiles.write_text(profiles)
            with self.assertRaisesRegex(RuntimeError, 'bubblewrap'):
                self.check()
        self.profiles.write_text(self.distro)
        with self.assertRaisesRegex(RuntimeError, 'does not name the update executable: /other/runtime/'):
            self.check('/other/runtime')
        self.run.assert_not_called()
        self.run.side_effect = subprocess.CalledProcessError(
            1, 'apparmor_parser', stderr=b'syntax error, unexpected TOK_ID\n')
        with self.assertRaisesRegex(RuntimeError, 'parser rejects .*unexpected TOK_ID$'):
            self.check()
        self.run.side_effect = self.parse
        retained = self.guest.APPARMOR_DIR / f'taira-inrou-{self.commit}-{OPERATION}'
        retained.write_bytes(b'foreign')
        with self.assertRaisesRegex(RuntimeError, 'profile differs'):
            self.check()
        self.profiles.unlink()
        with self.assertRaises(FileNotFoundError):
            self.check()

    def test_running_validator_must_carry_its_own_enforced_label(self):
        labels = {}
        with patch.object(self.guest, 'read_bounded_proc', side_effect=lambda path, _: labels[str(path)]):
            for operation, suffix in ((None, self.commit), (OPERATION, self.commit + '-' + OPERATION)):
                for label, accepted in ((f'taira-inrou-{suffix} (enforce)\n', True), ('unconfined\n', False),
                                        (f'taira-inrou-{suffix} (complain)\n', False),
                                        (f'taira-inrou-{suffix}//wrap (enforce)\n', False),
                                        (f'taira-inrou-{"b" * 40} (enforce)\n', False), ('', False)):
                    labels['/proc/42/attr/apparmor/current'] = label.encode()
                    with self.subTest(label=label):
                        if accepted:
                            self.guest.require_inrou_label('taira-validator-2', 42, self.commit, operation)
                        else:
                            with self.assertRaisesRegex(RuntimeError, 'taira-validator-2 runs under AppArmor label'):
                                self.guest.require_inrou_label('taira-validator-2', 42, self.commit, operation)

    def test_label_probe_reads_the_exited_candidate_before_reaping_it(self):
        self.guest.DAEMON = Path('/release/bin/iroha3d_taira')
        own = f'taira-inrou-{self.commit}-{OPERATION} (enforce)\n'
        exited = SimpleNamespace(si_code=os.CLD_EXITED, si_status=0)
        for label, results, error in (
                (own, [None, exited], None),
                ('unconfined\n', [exited], "candidate probe runs under AppArmor label 'unconfined'"),
                (f'taira-inrou-{"b" * 40} (enforce)\n', [exited], 'candidate probe runs under AppArmor label'),
                (own, [SimpleNamespace(si_code=os.CLD_EXITED, si_status=1)], 'probe failed'),
                (own, [SimpleNamespace(si_code=os.CLD_KILLED, si_status=9)], 'probe failed'),
                (own, itertools.repeat(None), 'did not exit')):
            calls = Mock()
            calls.Popen.return_value.pid = 4242
            calls.waitid.side_effect = results
            calls.read.return_value = label.encode()
            clock = itertools.count(0, 20)
            with self.subTest(label=label, error=error), ExitStack() as stack:
                stack.enter_context(patch.object(self.guest.subprocess, 'Popen', calls.Popen))
                stack.enter_context(patch.object(os, 'waitid', calls.waitid, create=True))
                stack.enter_context(patch.object(self.guest, 'read_bounded_proc', calls.read))
                stack.enter_context(patch.object(self.guest.time, 'monotonic', side_effect=lambda: next(clock)))
                stack.enter_context(patch.object(self.guest.time, 'sleep'))
                if error is None:
                    self.guest.probe_inrou_label(self.commit, OPERATION)
                else:
                    with self.assertRaisesRegex(RuntimeError, error):
                        self.guest.probe_inrou_label(self.commit, OPERATION)
            self.assertEqual(calls.Popen.call_args.args[0], ['/release/bin/iroha3d_taira', '--version'])
            for call in calls.waitid.call_args_list:
                self.assertEqual(call.args[:2], (os.P_PID, 4242))
                self.assertTrue(call.args[2] & os.WNOWAIT, 'the probe must stay unreaped')
            names = [name for name, _, _ in calls.mock_calls]
            self.assertEqual('read' in names, error is None or 'label' in error)
            if 'read' in names:
                self.assertEqual(calls.read.call_args.args[0], Path('/proc/4242/attr/apparmor/current'))
                self.assertLess(names.index('read'), names.index('Popen().wait'))
            self.assertEqual(names[-2:], ['Popen().kill', 'Popen().wait'])


def policy_rules(text):
    """Return each profile's own rules. This reads our fixed layout; it is not an AppArmor parser."""
    rules, stack = {}, []
    for line in map(str.strip, text.splitlines()):
        opened = re.fullmatch(r'profile (\S+)(?: /\S+)? flags=\(\S+\) \{', line)
        if opened:
            stack.append(opened[1])
            rules[opened[1]] = []
        elif line == '}':
            stack.pop()
        elif stack and not line.startswith('#'):
            rules[stack[-1]].append(line)
    return rules


def exec_rules(rules):
    """Map each program a profile may execute to its transition target, or None to inherit."""
    found = {}
    for rule in rules:
        match = re.fullmatch(r'(?:allow )?(?:[a-zA-Z]*x (/\S+)|(/\S+) [a-zA-Z]*x)(?: -> (\S+))?,', rule)
        if match:
            found[match[1] or match[2]] = match[3]
    return found


class BubblewrapPolicyCoverageTests(unittest.TestCase):
    """Hold the AppArmor template to the programs the Rust daemon starts through bwrap."""

    SANITIZER = 'crates/iroha_torii/src/zk_attachments/sanitizer.rs'
    LAUNCHER = 'crates/irohad/src/soracloud_runtime/inrou_cgroup.rs'
    NAMESPACE = 'crates/irohad/src/soracloud_runtime/inrou_namespace.rs'

    def setUp(self):
        self.rules = policy_rules((ROOT / 'configs/soranexus/taira/inrou-ovh.apparmor.in').read_text())

    def source(self, path):
        return (ROOT / path).read_text()

    def constant(self, name):
        values = re.findall(rf'const {name}: &str = "([^"]+)";', self.source(self.NAMESPACE))
        self.assertEqual(len(values), 1, name)
        return values[0]

    def launches(self):
        """Extract (whether bwrap creates a user namespace, programs in exec order) per launch."""
        sanitizer = self.source(self.SANITIZER).split('Command::new(bubblewrap)')
        self.assertEqual(len(sanitizer), 2, 'one sanitizer bwrap launch expected')
        body = sanitizer[1].split('return Ok(cmd);', 1)[0]
        programs = re.findall(r'\.arg\("(/[^"]+)"\);\s*$', body)
        self.assertEqual(len(programs), 1, 'the sanitizer program must end its bwrap arguments')
        yield '"--unshare-user"' in body, programs
        self.assertEqual(self.source(self.LAUNCHER).count('Command::new(INROU_INTERNAL_BWRAP_PATH)'), 1)
        namespace = self.source(self.NAMESPACE)
        body = namespace.split('"--".into()]);', 1)[1].split('Ok(arguments)', 1)[0]
        programs = [self.constant(name) for name in re.findall(r'arguments\.push\((\w+)\.into\(\)\)', body)]
        self.assertEqual(len(programs), 2, 'setpriv and QEMU expected')
        yield '"--unshare-user"' in namespace.split('\nmod tests {', 1)[0], programs

    def test_every_bwrap_launch_site_is_known(self):
        # A new site needs its programs in launches() and a rule in the template.
        sites = set()
        for path in (ROOT / 'crates').rglob('*.rs'):
            name = path.relative_to(ROOT)
            if 'src' not in name.parts or path.stem == 'tests' or 'tests' in name.parts:
                continue
            if re.search(r'"(?:/usr/bin/|/bin/)?bwrap"', path.read_text()):
                sites.add(str(name))
        self.assertEqual(sites, {self.SANITIZER, self.LAUNCHER, self.NAMESPACE})
        self.assertEqual(exec_rules(self.rules['taira-inrou-@COMMIT@'])['/usr/bin/bwrap'], 'wrap')

    def test_every_program_started_through_bwrap_has_an_exec_rule(self):
        for creates_userns, programs in self.launches():
            with self.subTest(programs=programs):
                # Each `-> &profile` stacks. The kernel then asks every layer.
                stack = ['wrap']
                for program in programs:
                    for profile in [name for name in stack if name in self.rules]:
                        allowed = exec_rules(self.rules[profile])
                        self.assertIn(program, allowed, f'{profile} has no exec rule for {program}')
                        self.assertRegex(allowed[program] or '', '^&', 'a transition must stack')
                    stack.append(exec_rules(self.rules[stack[-1]])[program][1:])
                self.assertEqual(stack[-1], 'taira-sanitize-@COMMIT@' if creates_userns else 'unpriv_bwrap')
                if creates_userns:
                    self.assertIn('allow userns create,', self.rules['wrap'])

    def test_sanitizer_layer_ships_in_the_template_and_grants_no_privilege(self):
        # `pix` falls back to `wrap` alone when its target is not loaded. The parser loads
        # one file as a unit, so a layer defined here is present whenever `wrap` is.
        (_, (program,)), _ = self.launches()
        layer = exec_rules(self.rules['wrap'])[program].removeprefix('&')
        self.assertIn(layer, self.rules, 'the sanitizer must not depend on a distribution profile')
        self.assertEqual(self.rules[layer], [
            'allow file rwlkm /{**,},', 'allow ptrace (readby),', 'allow signal,'])
        self.assertEqual(exec_rules(self.rules[layer]), {})

    def test_guest_workload_gains_no_namespace_or_other_program(self):
        for name, rules in self.rules.items():
            if name != 'wrap':
                self.assertFalse([rule for rule in rules if 'userns' in rule], name)
        self.assertEqual(self.rules['wrap'].count('allow userns create,'), 1)
        drop = self.rules['taira-drop-@COMMIT@']
        self.assertEqual(exec_rules(drop), {self.constant('INROU_NAMESPACE_QEMU_PATH'): '&unpriv_bwrap'})
        self.assertFalse([rule for rule in drop if re.search(r'\b(mount|umount|pivot_root)\b', rule)])
        self.assertEqual(set(exec_rules(self.rules['wrap'])),
                         {program for _, programs in self.launches() for program in programs})


class CanonicalUpdateContractTests(unittest.TestCase):
    def test_updater_installs_every_binary_from_the_release_builder(self):
        import taira_release
        import taira_disk_capacity
        import taira_release_check
        import taira_release_transfer
        import taira_retained_release

        # The guest, transfer and retirement controllers travel independently.
        # Compare actual selection order as well as role names across all three.
        self.assertEqual(taira_release.BINARIES, taira_release_transfer.BINARIES)
        self.assertEqual(tuple(runner.retry.BINARY_ROLES.items()),
                         tuple(taira_retained_release.ROLE_NAMES.items()))
        self.assertEqual(runner.retry.BINARY_ROLES, taira_disk_capacity.BINARY_ROLES)
        shipping = taira_release_check.shipping_harnesses(ROOT)
        self.assertEqual(tuple(taira_release_check.HARNESS_TARGETS[key][1] for key in shipping),
                         runner.UPDATE_NAMES)
        command = taira_release.build_command(ROOT, ROOT / 'target', 'cargo', runner.OVH_TARGET)
        self.assertEqual(command[command.index('--features') + 1].split(','),
                         list(taira_release_check.SHIPPING_FEATURES))
        self.assertEqual(tuple(runner.retry.BINARY_ROLES.values()), runner.UPDATE_NAMES)
        build, _ = fixture()
        selected = runner.validate_build(build, build['commit'])
        self.assertEqual(tuple((row['name'], row['package']) for row in selected),
                         taira_release.BINARIES)
        for key, value in (('sha256', 'invalid'), ('size', -1), ('package', 'irohad')):
            changed = copy.deepcopy(build)
            next(row for row in changed['artifacts'] if row['name'] == 'sorafs-node')[key] = value
            with self.assertRaisesRegex(RuntimeError, 'sorafs-node'):
                runner.validate_build(changed, build['commit'])

    def test_taira_docker_inventory_and_node_features_match_the_linux_release(self):
        import check_release_feature_graph as graph
        import taira_cargo_artifact
        import taira_release

        dockerfile = (ROOT / 'Dockerfile').read_text()
        graph._validate_dockerfile_cargo_scope(dockerfile, Path('Dockerfile'))
        self.assertEqual(graph.TAIRA_DOCKER_FEATURES,
                         ('iroha_torii/taira-connect-bin', *taira_cargo_artifact.TAIRA_NODE_FEATURES))
        self.assertEqual(taira_release.TAIRA_RELEASE_FEATURES,
                         ('irohad/external-software-signer-bin', *graph.TAIRA_DOCKER_FEATURES))
        selection = re.search(r'taira\)\s+profile_daemon=([a-z0-9_]+);\s+profile_binaries="([^"]+)"',
                              dockerfile.replace('\\\n', ' '))
        self.assertIsNotNone(selection)
        self.assertEqual((selection[1], *selection[2].split()), runner.UPDATE_NAMES)

    def test_small_helpers_still_require_an_elf_header_and_executed_binaries_keep_their_floor(self):
        build, _ = fixture()
        for row in build['artifacts']:
            # The root updater executes the daemon and `iroha`, never kagami or a helper.
            limit = 1_000_001 if row['name'] in ('iroha3d_taira', 'iroha') else 64
            row['size'] = limit - 1
            with self.assertRaisesRegex(RuntimeError, row['name']):
                runner.validate_build(build, build['commit'])
            row['size'] = limit
        self.assertEqual(len(runner.validate_build(build, build['commit'])), len(runner.UPDATE_NAMES))

    def test_preparation_scope_is_evidence_without_a_regression_deployment_gate(self):
        build, _ = fixture()
        for scope in ('build-only', 'basic', 'full'):
            with self.subTest(scope=scope):
                selected = runner.validate_build(dict(build, native_check_scope=scope), build['commit'])
                self.assertEqual([row['name'] for row in selected], list(runner.UPDATE_NAMES))
        for scope in ('unknown', None, False):
            with self.subTest(scope=scope), self.assertRaisesRegex(RuntimeError, 'maintained preparation'):
                runner.validate_build(dict(build, native_check_scope=scope), build['commit'])

    def test_unqualified_preparation_still_requires_release_provenance_and_artifact_identity(self):
        build, _ = fixture()
        build['native_check_scope'] = 'build-only'
        for key, value in (('profile', 'dev'), ('source_unchanged', False),
                           ('toolchain_unchanged', False), ('release_qualified', True),
                           ('target', 'aarch64-unknown-linux-gnu')):
            with self.subTest(key=key), self.assertRaisesRegex(RuntimeError, 'maintained preparation'):
                runner.validate_build(dict(build, **{key: value}), build['commit'])
        changed = copy.deepcopy(build)
        changed['artifacts'][0]['sha256'] = 'invalid'
        with self.assertRaisesRegex(RuntimeError, 'artifact identity'):
            runner.validate_build(changed, build['commit'])

    def test_retired_supervisor_option_is_rejected_before_observation_or_dispatch(self):
        with tempfile.TemporaryDirectory() as directory:
            _, _, descriptor, result = local_inputs(directory)
            with patch.object(sys, 'argv', cli_argv(descriptor, result, descriptor.parent/'out')
                              + ['--supervisor-plan', '/retired.json']), \
                 patch.object(runner.subprocess, 'check_output') as observation, \
                 patch.object(runner.subprocess, 'run') as dispatch, \
                 patch.object(runner, 'read_public') as read, \
                 __import__('contextlib').redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as error:
                    runner.main()
                self.assertEqual(error.exception.code, 2)
                observation.assert_not_called(); dispatch.assert_not_called(); read.assert_not_called()

    def test_update_contract_rejects_retired_and_unknown_fields_before_guest_action(self):
        plan = plan_for()
        for field in ('epoch_supervisor', 'epoch_supervisor_installed',
                      'epoch_supervisor_renderer_sha256', 'maintenance_admin_identity', 'unknown'):
            value = dict(plan, **{field: {}})
            observer = fresh_guest()
            with self.subTest(field=field), patch.object(observer, 'configure') as configure, \
                 patch.object(observer, 'storage_capacity') as capacity:
                with self.assertRaisesRegex(RuntimeError, 'canonical contract'):
                    observer.apply(value, CAPACITY_SOURCE)
                configure.assert_not_called(); capacity.assert_not_called()
        for field in ('secret_contents_read', 'transaction_submission', 'python_transaction_submission'):
            with self.subTest(field=field), self.assertRaisesRegex(RuntimeError, 'custody claims'):
                runner.validate_update_plan_shape(dict(plan, **{field: True}))
        self.assertFalse(plan['transaction_submission'])
        self.assertEqual(set(plan) & {'epoch_supervisor', 'epoch_supervisor_installed'}, set())


class MountPrecheckTests(unittest.TestCase):
    def setUp(self):
        plan_for()
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.proc = Path(directory.name)
        self.before = [{'role': role, 'systemd': {'MainPID': str(index)}}
                       for index, role in enumerate(guest.ROLES, 101)]
        for row, unit in zip(self.before, guest.UNITS, strict=True):
            self.process(row['systemd']['MainPID'], unit, str(guest.CONFIG_ROOT), '/private')

    def process(self, pid, group, root, mountpoint, namespace=None):
        process = self.proc / str(pid)
        (process / 'ns').mkdir(parents=True)
        (process / 'ns/mnt').symlink_to(f'mnt:[{namespace or pid}]')
        (process / 'cgroup').write_text(f'0::/system.slice/{group}\n')
        (process / 'mountinfo').write_text(f'12 11 0:1 {root} {mountpoint} rw - tmpfs tmpfs rw\n')
        return process

    def test_ignores_validator_workers_and_lookalike_paths(self):
        self.process(201, guest.UNITS[0] + '/worker', str(guest.CONFIG_ROOT), '/private')
        self.process(202, 'other.service', f'{guest.CONFIG_ROOT}-copy', f'{guest.STATE_ROOT}-backup')
        guest.precheck_foreign_mounts(self.before, self.proc)

    def test_the_carriers_of_the_votes_end_with_their_validator_and_hide_nobody(self):
        root = str(guest.STATE_ROOT)
        for pid, name in enumerate(('serve@1', 'follow@4-2'), 201):
            self.process(pid, f'system-votes.slice/taira-kusd-votes-{name}.service', root, '/private')
        guest.precheck_foreign_mounts(self.before, self.proc)
        self.process(203, 'copy.service', root, '/private', namespace=201)
        self.process(204, 'taira-kusd-votes-serve@5.service', root, '/private')
        with self.assertRaisesRegex(RuntimeError, 'foreign mount') as error:
            guest.precheck_foreign_mounts(self.before, self.proc)
        for holder in ('pid=203 unit=copy.service', 'pid=204 unit=taira-kusd-votes-serve@5.service'):
            self.assertIn(holder, str(error.exception))

    def test_reports_only_public_holders_of_bind_roots_mountpoints_and_previous_binary(self):
        self.process(201, 'cache-1.service', f'{guest.CONFIG_ROOT}/secret', '/private', namespace=101)
        self.process(202, 'cache-2.service', '/', f'{guest.STATE_ROOT}/subdir')
        self.process(203, 'plain.scope', str(guest.PREVIOUS_DAEMON), '/private')
        with self.assertRaisesRegex(RuntimeError, 'foreign mount') as error:
            guest.precheck_foreign_mounts(self.before, self.proc)
        message = str(error.exception)
        for holder in ('pid=201 unit=cache-1.service', 'pid=202 unit=cache-2.service', 'pid=203'):
            self.assertIn(holder, message)
        self.assertNotIn(str(guest.CONFIG_ROOT), message)
        self.assertNotIn('secret', message)

    def test_foreign_holder_sharing_a_worker_namespace_is_still_reported(self):
        worker = self.process(201, guest.UNITS[0] + '/worker', str(guest.CONFIG_ROOT), '/mnt')
        other = self.process(202, 'foreign.service', str(guest.CONFIG_ROOT), '/mnt', namespace=201)
        with patch.object(Path, 'iterdir', return_value=iter((worker, other))), \
             self.assertRaisesRegex(RuntimeError, 'pid=202 unit=foreign.service') as error:
            guest.precheck_foreign_mounts(self.before, self.proc)
        self.assertNotIn('pid=201', str(error.exception))

    def test_exiting_representative_does_not_hide_an_escaped_mount(self):
        exited = self.process(201, 'gone.service', '/', '/private')
        (exited / 'mountinfo').unlink()
        live = self.process(202, 'live.service', r'/srv/a\040b/config', '/private', namespace=201)
        with patch.object(guest, 'CONFIG_ROOT', Path('/srv/a b')), \
             patch.object(Path, 'iterdir', return_value=iter((exited, live))), \
             self.assertRaisesRegex(RuntimeError, 'pid=202 unit=live.service'):
            guest.precheck_foreign_mounts(self.before, self.proc)


class CoordinatorTests(unittest.TestCase):
    def setUp(self):
        plan_for()

    def test_cli_failed_start_uses_installed_units_without_promoting_failed_health(self):
        with tempfile.TemporaryDirectory() as temporary:
            value, build, descriptor, result = local_inputs(temporary, historical=True)
            prior = json.loads(Path(value['current']['local_plan']).read_bytes())
            failed, records = failed_fixture(value, prior)
            reference = write_failed_reference(descriptor.parent / 'failed', records)
            reference_path = descriptor.parent / 'failed-reference.json'
            reference_path.write_text(json.dumps(reference))
            build['commit'] = 'c' * 40
            result.write_text(json.dumps(build))
            output = descriptor.parent / 'corrective.json'
            with patch.object(sys, 'argv', cli_argv(descriptor, result, output) +
                              ['--failed-start-chain', str(reference_path)]), \
                 patch.object(runner.subprocess, 'check_output', return_value='optimizations\n'), \
                 patch.object(runner.retry, 'validate_ssh', return_value=['approved']), \
                 patch.object(runner.subprocess, 'run') as remote, \
                 patch.object(runner, 'apply_plan') as apply, redirect_stdout(io.StringIO()):
                runner.main()
            remote.assert_not_called(); apply.assert_not_called()
            plan = json.loads(output.read_bytes())
            self.assertEqual(plan['deployment'], value)
            self.assertEqual(plan['retained_predecessor'], failed['retained_predecessor'])
            self.assertEqual(plan['failed_start']['installed']['commit'], failed['commit'])
            self.assertEqual(plan['failed_start']['attempts'][-1]['records'], reference['attempts'][-1]['records'])
            for previous, current in zip(failed['units'], plan['units'], strict=True):
                self.assertEqual(current['before'], previous['after'])
                self.assertEqual(current['before_sha256'], previous['after_sha256'])
            self.assertNotIn('accepted_health', plan['failed_start'])
            self.assertNotEqual(runner.release_name(plan), runner.release_name(failed))
            with patch.object(sys, 'argv', cli_argv(descriptor, result, output) +
                              ['--failed-start-chain', str(reference_path)]), \
                 patch.object(runner.subprocess, 'check_output', return_value='optimizations\n'), \
                 patch.object(runner.retry, 'validate_ssh', return_value=['approved']), \
                 patch.object(runner.subprocess, 'run') as remote:
                with self.assertRaises(FileExistsError): runner.main()
            remote.assert_not_called()
            self.assertEqual(plan, json.loads(output.read_bytes()))

    def test_failed_start_planning_rejects_unproven_or_inconsistent_failure_lineage(self):
        for failure in ('missing', 'digest', 'predecessor', 'unit', 'artifact', 'not_started',
                        'partial_install', 'checkpoint', 'invocation', 'intent', 'same_operation', 'nested'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                build, prior = fixture()
                build['commit'] = 'c' * 40
                failed, records = failed_fixture()
                if failure == 'predecessor': failed['retained_predecessor']['intent_sha256'] = 'd' * 64
                if failure == 'unit': failed['units'][0]['before_sha256'] = 'd' * 64
                if failure == 'artifact': failed['artifacts'][0]['package'] = 'wrong'
                if failure == 'not_started': records['failure.json']['new_start_attempted'] = False
                if failure == 'partial_install': records['failure.json']['installed_units'] = []
                if failure == 'checkpoint': records['checkpoint-stopped.json'][0]['kura_tip']['height'] = 198
                if failure == 'invocation': records['checkpoint-stopped.json'][0]['invocation_id'] = 'd' * 32
                if failure == 'same_operation': failed['operation'] = OPERATION
                if failure == 'nested': failed['failed_start'] = {}
                reference = write_failed_reference(temporary, records)
                if failure == 'missing': Path(reference['attempts'][-1]['records']['failure.json']['path']).unlink()
                if failure == 'digest': reference['attempts'][-1]['records']['failure.json']['sha256'] = 'd' * 64
                if failure == 'intent': reference['attempts'][-1]['plan'] = dict(reference['attempts'][-1]['plan'], sha256='d' * 64)
                with patch.object(runner.subprocess, 'run') as remote:
                    with self.assertRaises((RuntimeError, FileNotFoundError)):
                        plan_for(build, prior, failed_start=reference)
                remote.assert_not_called()

    def test_cli_plan_only_binds_the_completed_build_and_exact_predecessor_without_ssh(self):
        with tempfile.TemporaryDirectory() as temporary:
            value,build,descriptor,result=local_inputs(temporary)
            output=descriptor.parent/'plan.json'
            with patch.object(sys,'argv',cli_argv(descriptor,result,output)), \
                 patch.object(runner.subprocess,'check_output',return_value='optimizations\n'), \
                 patch.object(runner.retry,'validate_ssh',return_value=['approved']), \
                 patch.object(runner.subprocess,'run') as remote, \
                 patch.object(runner,'apply_plan') as apply, redirect_stdout(io.StringIO()) as printed:
                runner.main()
            remote.assert_not_called();apply.assert_not_called()
            self.assertFalse(json.loads(printed.getvalue())['host_contacted'])
            plan=json.loads(output.read_bytes())
            self.assertEqual(plan['commit'],build['commit'])
            self.assertEqual(plan['build_result_path'],str(result))
            self.assertEqual(plan['build_result_sha256'],runner.sha(result.read_bytes()))
            self.assertEqual(plan['deployment'],value)
            self.assertEqual([row['name'] for row in plan['artifacts']],list(runner.UPDATE_NAMES))
            self.assertEqual([row['role'] for row in plan['units']],value['roles'])
            self.assertEqual(stat.S_IMODE(output.stat().st_mode),0o600)
            prior=json.loads(Path(value['current']['local_plan']).read_bytes())
            self.assertEqual(plan['retained_predecessor']['intent_sha256'],
                runner.sha(json.dumps(prior,sort_keys=True,separators=(',',':')).encode()))
            self.assertFalse(plan['transaction_submission'])

    def test_cli_rejects_missing_failed_or_incomplete_preparation_without_transfer(self):
        for failure in ('missing','failed','source_changed','artifact_missing'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                _,build,descriptor,result=local_inputs(temporary)
                if failure=='missing':result.unlink()
                else:
                    if failure=='failed':build['exit_code']=1
                    elif failure=='source_changed':build['source_unchanged']=False
                    else:build['artifacts'].pop()
                    result.write_text(json.dumps(build))
                output=descriptor.parent/'plan.json'
                with patch.object(sys,'argv',cli_argv(descriptor,result,output)), \
                     patch.object(runner.subprocess,'check_output',return_value='optimizations\n'), \
                     patch.object(runner.retry,'validate_ssh',return_value=['approved']), \
                     patch.object(runner.subprocess,'run') as remote, \
                     patch.object(runner,'apply_plan') as apply:
                    with self.assertRaises((RuntimeError,FileNotFoundError)):runner.main()
                remote.assert_not_called();apply.assert_not_called()
                self.assertFalse(output.exists())

    def test_cli_rejects_stale_predecessor_or_changed_custody_before_plan_publication(self):
        for failure in ('digest','commit','custody'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                value,_,descriptor,result=local_inputs(temporary)
                prior_path=Path(value['current']['local_plan'])
                prior=json.loads(prior_path.read_bytes())
                if failure=='commit':prior['commit']='e'*40
                elif failure=='custody':
                    raw=base64.b64decode(prior['units'][0]['after']).replace(b'--sora',b'--wrong')
                    prior['units'][0].update(after=base64.b64encode(raw).decode(),after_sha256=runner.sha(raw))
                else:prior['unknown']='changed after binding'
                prior_path.write_text(json.dumps(prior))
                if failure!='digest':
                    value['current']['local_plan_sha256']=runner.sha(prior_path.read_bytes())
                    descriptor.write_text(json.dumps(value))
                output=descriptor.parent/'plan.json'
                with patch.object(sys,'argv',cli_argv(descriptor,result,output)), \
                     patch.object(runner.subprocess,'check_output',return_value='optimizations\n'), \
                     patch.object(runner.retry,'validate_ssh',return_value=['approved']), \
                     patch.object(runner.subprocess,'run') as remote, \
                     patch.object(runner,'apply_plan') as apply:
                    with self.assertRaises(RuntimeError):runner.main()
                remote.assert_not_called();apply.assert_not_called()
                self.assertFalse(output.exists())

    def test_local_lock_contention_prevents_plan_or_transfer(self):
        with tempfile.TemporaryDirectory() as temporary:
            _,_,descriptor,result=local_inputs(temporary)
            output=descriptor.parent/'plan.json'
            lock=os.open(descriptor.parent/'.taira-update.lock',os.O_RDWR|os.O_CREAT,0o600)
            try:
                fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
                with patch.object(sys,'argv',cli_argv(descriptor,result,output)), \
                     patch.object(runner.subprocess,'check_output',return_value='optimizations\n'), \
                     patch.object(runner.retry,'validate_ssh',return_value=['approved']), \
                     patch.object(runner.subprocess,'run') as remote, \
                     patch.object(runner,'apply_plan') as apply:
                    with self.assertRaises(BlockingIOError):runner.main()
                remote.assert_not_called();apply.assert_not_called()
                self.assertFalse(output.exists())
            finally:os.close(lock)

    def test_indirect_or_shared_public_inputs_and_output_paths_are_rejected(self):
        for failure in ('descriptor_symlink','descriptor_hardlink','output_parent_symlink'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                _,_,descriptor,result=local_inputs(temporary)
                output=descriptor.parent/'plan.json'
                if failure=='output_parent_symlink':
                    alias=descriptor.parent/'alias';alias.symlink_to(descriptor.parent,target_is_directory=True)
                    output=alias/'plan.json'
                else:
                    alias=descriptor.with_name('alias.json')
                    if failure=='descriptor_symlink':alias.symlink_to(descriptor)
                    else:os.link(descriptor,alias)
                    descriptor=alias
                with patch.object(sys,'argv',cli_argv(descriptor,result,output)), \
                     patch.object(runner.subprocess,'check_output',return_value='optimizations\n'), \
                     patch.object(runner.retry,'validate_ssh',return_value=['approved']), \
                     patch.object(runner.subprocess,'run') as remote:
                    with self.assertRaises(RuntimeError):runner.main()
                remote.assert_not_called()
                self.assertFalse(output.exists())

    @patch.object(os, 'geteuid', return_value=0)
    def test_guest_lock_denies_contention_and_linked_lock_before_any_state_operation(self, _root_uid):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary).resolve();plan={'deployment':{'provider':'ovh', 'runtime_root':str(root)}}
            path=root/'.routine-update.lock'
            actual_fstat=os.fstat
            def root_stat(fd):
                value=actual_fstat(fd)
                return SimpleNamespace(st_mode=value.st_mode,st_uid=0,st_gid=0,st_nlink=value.st_nlink,
                                       st_dev=value.st_dev,st_ino=value.st_ino,st_size=value.st_size)
            def root_stamp(path,directory=False):
                value=Path(path).lstat()
                return [value.st_dev,value.st_ino,value.st_mode,0,0,value.st_nlink]
            guest.DEPLOYMENT_STATE_ROOT=root/'deployment'
            guest.DEPLOYMENT_STATE_ROOT.mkdir(mode=0o700)
            (guest.DEPLOYMENT_STATE_ROOT/'.deployment.lock').touch(mode=0o600)
            held=os.open(path,os.O_RDWR|os.O_CREAT,0o600)
            try:
                fcntl.flock(held,fcntl.LOCK_EX|fcntl.LOCK_NB)
                with patch.object(guest,'stamp',side_effect=root_stamp), \
                     patch.object(guest.os,'fstat',side_effect=root_stat),patch.object(guest,'apply') as apply:
                    with self.assertRaises(BlockingIOError):guest.apply_locked(plan, CAPACITY_SOURCE)
                    apply.assert_not_called()
            finally:os.close(held)
            alias=root/'shared-lock';os.link(path,alias)
            with patch.object(guest,'stamp',side_effect=root_stamp), \
                 patch.object(guest.os,'fstat',side_effect=root_stat),patch.object(guest,'apply') as apply:
                with self.assertRaisesRegex(RuntimeError,'invalid guest deployment lock'):guest.apply_locked(plan, CAPACITY_SOURCE)
                apply.assert_not_called()
                alias.unlink()
                guest.apply_locked(plan, CAPACITY_SOURCE)
                apply.assert_called_once_with(plan, CAPACITY_SOURCE)
    def test_unit_update_preserves_complete_custody_and_changes_only_daemon_path(self):
        for role in guest.ROLES:
            before = installed_unit(role)
            after = guest.replace_daemon(before, role)
            old = str(guest.PREVIOUS_DAEMON).encode()
            self.assertEqual(after.replace(str(guest.DAEMON).encode(), old), before)
            self.assertEqual(guest.unit_command(after)[1:], guest.unit_command(before)[1:])
            self.assertIn(renderer.CUSTODY.splitlines()[0].encode(), before)

    def test_unexpected_executable_or_extra_occurrence_is_rejected(self):
        raw = installed_unit(guest.ROLES[0])
        with self.assertRaisesRegex(RuntimeError, 'old unit command differs'):
            guest.replace_daemon(raw.replace(b'--sora', b'--other'), guest.ROLES[0])
        with self.assertRaisesRegex(RuntimeError, 'old unit command differs'):
            guest.replace_daemon(raw + b'\n# ' + str(guest.PREVIOUS_DAEMON).encode() + b'\n', guest.ROLES[0])

    def test_plan_selects_daemon_and_same_revision_cli_from_completed_build_and_exact_four_units(self):
        build, metadata = fixture()
        plan = plan_for(build, metadata)
        self.assertEqual([a['name'] for a in plan['artifacts']], list(runner.UPDATE_NAMES))
        self.assertEqual(len(plan['units']), 4)
        for row in plan['units']:
            self.assertEqual(guest.replace_daemon(base64.b64decode(row['before']), row['role']),
                             base64.b64decode(row['after']))
        for field, value in [('commit', deployment()['current']['commit']), ('source_unchanged', False), ('target', 'aarch64-unknown-linux-gnu')]:
            invalid = copy.deepcopy(build)
            invalid[field] = value
            with self.assertRaises(RuntimeError):
                plan_for(invalid, metadata)
        metadata['units'][0]['after_sha256'] = '0' * 64
        with self.assertRaisesRegex(RuntimeError, 'predecessor unit digest differs'):
            plan_for(build, metadata)

    def test_config_diagnostics_are_native_file_descriptors_only(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(guest, 'ATTEMPT', Path(directory)), \
                patch.object(guest, 'record'), patch.object(guest.subprocess, 'run') as run:
            run.return_value = subprocess.CompletedProcess([], 0)
            guest.native_private_command(['/native/daemon', '--config', '/private/config'], timeout=3, name='config')
            kwargs = run.call_args.kwargs
            self.assertIs(type(kwargs['stdout']), int)
            self.assertIs(type(kwargs['stderr']), int)
            self.assertNotIn('capture_output', kwargs)

    def test_transfer_creates_release_once_then_adds_same_revision_cli(self):
        plan = plan_for()
        admission = admission_for(plan)
        first = runner.transfer_code('iroha3d_taira', True, plan, admission)
        second = runner.transfer_code('iroha', False, plan, admission)
        self.assertIn('if True:', first)
        self.assertIn('if False:', second)
        self.assertIn("bins/'iroha'", second)
        compile(first, '<native-transfer-daemon>', 'exec')
        compile(second, '<native-transfer-cli>', 'exec')
        with self.assertRaises(RuntimeError):
            runner.transfer_code('../config', False, plan, admission)
        self.assertIn("release=base/" + repr(runner.release_name(plan_for())), first)


    def test_artifact_transfer_compression_preserves_the_approved_ssh_route(self):
        approved = deployment()['guest_ssh']['argv']
        transfer = runner.artifact_transfer_argv(approved, "print('binary stream')")
        self.assertEqual(transfer[:-1], [approved[0], '-C', *approved[1:-1]])
        self.assertEqual(runner.retry.shlex.split(transfer[-1]), [
            '/usr/bin/sudo', '-n', '-H', '-u', 'root', '--',
            '/usr/bin/python3', '-I', '-c', "print('binary stream')"])
        self.assertNotIn('-C', approved)
        self.assertEqual(approved[-1], runner.retry.OVH_VALIDATOR_COMMAND)
        with self.assertRaisesRegex(RuntimeError, 'launcher differs'):
            runner.artifact_transfer_argv(deployment()['edge_ssh']['argv'], "print(1)")

    def test_snapshot_journal_is_ordered_by_timestamp_before_selecting_latest(self):
        invocation = "a" * 32
        records = [
            {"_SYSTEMD_INVOCATION_ID": invocation, "__REALTIME_TIMESTAMP": str(t),
             "MESSAGE": f"Successfully created a snapshot of state at_height={h}"}
            for t, h in [(300, 217), (100, 17), (200, 180)]
        ]
        raw = "\n".join(json.dumps(row) for row in records).encode()
        with patch.object(guest.subprocess, 'run',
                          return_value=subprocess.CompletedProcess([], 0, stdout=raw, stderr=b'')):
            events = guest.snapshot_events("taira-validator-1", invocation)
        self.assertEqual([row["time_us"] for row in events], [100, 200, 300])
        self.assertIn("at_height=217", events[-1]["message"])

    def test_empty_snapshot_journal_accepts_only_clean_no_match(self):
        with patch.object(guest.subprocess, 'run') as query:
            query.return_value = subprocess.CompletedProcess([], 1, stdout=b'', stderr=b'')
            self.assertEqual(guest.snapshot_events(guest.ROLES[0], 'a' * 32), [])
            self.assertIn('_SYSTEMD_INVOCATION_ID=' + 'a' * 32, query.call_args.args[0])
            for status, out, err in [(2, b'', b''), (1, b'partial', b''),
                                     (1, b'', b'journal failure'), (1, b'', b'\n')]:
                query.return_value = subprocess.CompletedProcess([], status, stdout=out, stderr=err)
                with self.assertRaisesRegex(RuntimeError, 'snapshot journal query failed'):
                    guest.snapshot_events(guest.ROLES[0], 'a' * 32)

    def test_busy_journal_keeps_the_startup_proof_and_latest_publication(self):
        role, invocation = guest.ROLES[0], 'a' * 32
        tip = {'height': 146, 'hash': 'f' * 64}
        checkpoint = {'role': role, 'checkpoint_height': 145, 'kura_tip': tip}
        observation = {'role': role, 'systemd': {'InvocationID': invocation},
                       'public': {'height': 300, 'network_id': guest.NETWORK, 'commit': 'e' * 40},
                       'cohort_observation': {'ready': True, 'public_fresh': True}}
        startup = NativeReplayTokenBoundaryTests.events()
        publications = [{'time_us': t, 'message': f'Successfully created a snapshot of state at_height={t}'}
                        for t in range(200, 300)]

        def journal(argv, **kwargs):
            self.assertIn('_SYSTEMD_INVOCATION_ID=' + invocation, argv)
            self.assertIn(unit_name(role), argv)
            self.assertEqual(kwargs['timeout'], 15)
            pattern = argv[-1].removeprefix('--grep=')
            limit = int(argv[argv.index('-n') + 1])
            self.assertLessEqual(limit, 65)
            matches = [row for row in reversed(history) if re.search(pattern, row['message'])]
            raw = b'\n'.join(json.dumps({'_SYSTEMD_INVOCATION_ID': invocation,
                      '__REALTIME_TIMESTAMP': str(row['time_us']), 'MESSAGE': row['message']}).encode()
                             for row in matches[:limit])
            return subprocess.CompletedProcess(argv, 0 if raw else 1, stdout=raw, stderr=b'')

        with patch.object(guest.subprocess, 'run', side_effect=journal), \
             patch.object(guest, 'native_kura_hash', return_value=tip['hash']):
            for count in (61, 62, 100):
                history = startup + publications[:count]
                with self.subTest(publications=count):
                    receipt = guest.verify_restored_checkpoint(observation, checkpoint,
                                                               allow_authenticated_replay=True)
                    self.assertTrue(receipt['native_authenticated_kura_replay_verified'])
                    events = receipt['events']
                    self.assertEqual(len(events), 64)
                    self.assertEqual([e['time_us'] for e in events[:3]], [1, 2, 3])
                    self.assertEqual(guest.checkpoint_native_proof(events),
                                     (199 + count, 199 + count, 'native_publication'))
            for extra in (startup[:1], [{'time_us': 1, 'message': 'emergency Fast'}]):
                history = extra + startup + publications
                with self.subTest(extra=extra), self.assertRaises(RuntimeError):
                    guest.verify_restored_checkpoint(observation, checkpoint, allow_authenticated_replay=True)
            history = startup + [{'time_us': 4, 'message': 'Strict startup replay complete'}] * 62
            with self.assertRaisesRegex(RuntimeError, 'bound'):
                guest.snapshot_events(role, invocation)
            history = startup + publications[:1] + [
                {'time_us': 201, 'message': 'Saving latest snapshot and shutting down'},
                *[{'time_us': t, 'message': 'Deferring snapshot until commit evidence is complete'}
                  for t in range(202, 264)]]
            events = guest.snapshot_events(role, invocation)
            self.assertEqual(guest.checkpoint_native_proof(events), (200, 200, 'native_publication'))
            self.assertIn('shutting down', events[4]['message'])

    def test_saturated_snapshot_query_rejects_changed_or_incomplete_startup_evidence(self):
        invocation = 'a' * 32
        record = {'_SYSTEMD_INVOCATION_ID': invocation, '__REALTIME_TIMESTAMP': '1',
                  'MESSAGE': 'Strict startup replay complete'}
        publication = record | {'MESSAGE': 'Successfully created a snapshot of state at_height=221'}
        raw = b'\n'.join(json.dumps(row).encode() for row in [record] + [publication] * 63)
        first = subprocess.CompletedProcess([], 0, stdout=raw, stderr=b'')
        wrong = json.dumps(record | {'_SYSTEMD_INVOCATION_ID': 'b' * 32}).encode()
        for status, out, err, reason in [
                (1, b'', b'', 'startup journal changed'),
                (0, wrong, b'', 'invocation differs'),
                (2, b'', b'failed', 'query failed'),
                (0, b' ' * (1024 * 1024 - len(raw) + 1), b'', 'projection exceeds bound')]:
            followup = subprocess.CompletedProcess([], status, stdout=out, stderr=err)
            with self.subTest(reason=reason), patch.object(guest.subprocess, 'run',
                    side_effect=[first, followup]) as run, self.assertRaisesRegex(RuntimeError, reason):
                guest.snapshot_events(guest.ROLES[0], invocation)
            argv = run.call_args.args[0]
            self.assertEqual(argv[argv.index('-n') + 1], '65')
            self.assertIn('Strict startup replay complete', argv[-1])
            self.assertNotIn('Successfully created a snapshot', argv[-1])

    def test_checkpoint_retains_authenticated_pre_boundary_proof_and_later_kura_tip(self):
        obs = {'role': guest.ROLES[0], 'systemd': {'InvocationID': 'a' * 32}, 'public': {'height': 221}}
        selected = {'pointer_stamp': [0] * 7 + [90_000], 'selector': 'b' * 64}
        published = {'time_us': 100, 'message': 'Successfully created a snapshot of state at_height=215'}
        tip = {'height': 221, 'hash': 'c' * 64}
        with patch.object(guest, 'snapshot_selection', return_value=selected) as selection, \
             patch.object(guest, 'native_kura_tip', return_value=tip), \
             patch.object(guest, 'native_kura_hash', return_value=tip['hash']) as retained_hash, \
             patch.object(guest, 'snapshot_events', return_value=[published]) as logs:
            prior = guest.checkpoint_barrier(obs)
            self.assertEqual(prior['checkpoint_height'], 215)
            self.assertFalse(prior['standalone_native_manifest_verification'])
            # Failed shutdown publication does not invalidate an intact authenticated generation.
            logs.return_value = [published, {'time_us': 120, 'message': 'Failed to create a snapshot of state'}]
            stopped = guest.checkpoint_barrier(obs, stopped=True, prior=prior)
            self.assertTrue(stopped['cohort_stopped'])
            self.assertFalse(stopped['graceful_stop_observed'])
            self.assertEqual(stopped['kura_tip'], tip)
            # An invocation with no publication uses the retained proof, never invents one.
            obs['systemd']['InvocationID'] = 'd' * 32
            logs.return_value = []
            reused = guest.checkpoint_barrier(obs, stopped=True, prior=prior)
            self.assertTrue(reused['reused_checkpoint_proof'])
            self.assertEqual(reused['proof_invocation_id'], 'a' * 32)
            self.assertEqual(reused['native_events'], [published])
            # Proof remains usable across another attempt, with its original provenance.
            again = guest.checkpoint_barrier(obs, stopped=True, prior=reused)
            self.assertEqual(again['proof_invocation_id'], 'a' * 32)
            retained_hash.return_value = 'e' * 64
            with self.assertRaisesRegex(RuntimeError, 'prefix hash changed'):
                guest.checkpoint_barrier(obs, stopped=True, prior=prior)
            retained_hash.return_value = tip['hash']
            selection.return_value = dict(selected, selector='f' * 64)
            with self.assertRaisesRegex(RuntimeError, 'selection changed'):
                guest.checkpoint_barrier(obs, prior=prior)
            selection.return_value = selected
            logs.return_value = [{'time_us': 100, 'message': 'Successfully created a snapshot of state at_height=145'}]
            with self.assertRaisesRegex(RuntimeError, 'precedes affected history'):
                guest.checkpoint_barrier(obs)
            logs.return_value = []
            with self.assertRaisesRegex(RuntimeError, 'no native authenticated'):
                guest.checkpoint_barrier(obs)

    def test_new_invocation_must_restore_authenticated_checkpoint_without_historical_replay(self):
        obs = {'role': guest.ROLES[0], 'systemd': {'InvocationID': 'd' * 32}, 'public': {'height': 201}}
        cp = {'checkpoint_height': 200, 'kura_tip': {'height': 201, 'hash': 'a' * 64}}
        events = [{'message': 'Validated snapshot block hashes against Kura snapshot_height=200 kura_height=201'},
                  {'message': 'Successfully loaded the state from a snapshot at_height=200'},
                  {'message': 'Replaying authenticated complete Kura prefix start_height=201 generic_replay_height=201'}]
        with patch.object(guest, 'snapshot_events', return_value=events) as logs, \
             patch.object(guest, 'native_kura_hash', return_value='a' * 64) as native_hash:
            result = guest.verify_restored_checkpoint(obs, cp)
            self.assertEqual(result['restored_height'], 200)
            logs.assert_called_with(obs['role'], 'd' * 32)
            native_hash.assert_called_with(obs['role'], 201)
            native_hash.return_value = 'b' * 64
            with self.assertRaisesRegex(RuntimeError, 'prefix hash changed'):
                guest.verify_restored_checkpoint(obs, cp)
            native_hash.return_value = 'a' * 64
            for bad in [[], events[:1], events + [{'message': 'Failed to load state snapshot'}],
                        events[:2] + [{'message': 'Replaying authenticated complete Kura prefix start_height=146'}],
                        [{'message': 'Validated snapshot block hashes against Kura snapshot_height=145'},
                         {'message': 'Successfully loaded the state from a snapshot at_height=145'}]]:
                logs.return_value = bad
                with self.assertRaises(RuntimeError):
                    guest.verify_restored_checkpoint(obs, cp)

    def test_stopped_tip_publication_requires_local_strict_replay_through_that_tip(self):
        role = guest.ROLES[0]
        stopped = {'role': role, 'systemd': {'InvocationID': 'a' * 32}, 'public': {'height': 219}}
        started = {'role': role, 'systemd': {'InvocationID': 'b' * 32}, 'public': {'height': 228}}
        selected = {'pointer_stamp': [0] * 7 + [90_000], 'selector': 'c' * 64}
        tip = {'height': 221, 'hash': 'd' * 64}
        published = {'time_us': 100, 'message': 'Successfully created a snapshot of state at_height=221'}
        with patch.object(guest, 'snapshot_selection', return_value=selected), \
             patch.object(guest, 'native_kura_tip', return_value=tip), \
             patch.object(guest, 'snapshot_events', return_value=[published]):
            checkpoint = guest.checkpoint_barrier(stopped, stopped=True)
        self.assertEqual(checkpoint['checkpoint_height'], 221)
        messages = [
            'Validated snapshot block hashes against Kura snapshot_height=215 kura_height=221',
            'Successfully loaded the state from a snapshot at_height=215',
            'Strict startup replay complete stored_height=221 restored_height=215',
            'Sumeragi rebuilt the state from genesis and Kura height=221 instance=abc',
        ]
        events = [{'_SYSTEMD_INVOCATION_ID': 'b' * 32, '__REALTIME_TIMESTAMP': str(110 + i),
                   'MESSAGE': message} for i, message in enumerate(messages)]

        def verify(rows, cp=checkpoint, observation=started):
            raw = b'\n'.join(json.dumps(row).encode() for row in rows)
            response = subprocess.CompletedProcess([], 0, stdout=raw, stderr=b'')
            with patch.object(guest.subprocess, 'run', return_value=response) as query:
                result = guest.verify_restored_checkpoint(observation, cp, allow_authenticated_replay=True)
                self.assertIn('Strict startup replay complete', query.call_args.args[0][-1])
                return result

        with patch.object(guest, 'native_kura_hash', return_value=tip['hash']) as read:
            receipt = verify(events)
            read.assert_called_once_with(role, 221)
            self.assertEqual(receipt['strict_snapshot_height'], 215)
            self.assertEqual(receipt['restored_height'], 221)
            self.assertTrue(receipt['native_strict_checkpoint_verified'])
            self.assertNotIn('native_authenticated_kura_replay_verified', receipt)
            self.assertEqual(receipt['invocation_id'], started['systemd']['InvocationID'])
            self.assertEqual(len(receipt['events']), 4)

            def retained(row, expected=started['systemd']['InvocationID']):
                return guest.require_retained_restore_proof(
                    row, checkpoint, source='e' * 40, network=guest.NETWORK,
                    expected_invocation=expected)

            self.assertTrue(retained(receipt))
            for missing in ('checkpoint_height', 'kura_tip', 'proof_kind'):
                removed = checkpoint.pop(missing)
                try:
                    with self.subTest(missing=missing), self.assertRaises(RuntimeError):
                        retained(receipt)
                finally:
                    checkpoint[missing] = removed
            with self.assertRaises(RuntimeError):
                retained(receipt, 'f' * 32)
            incomplete = {k: v for k, v in receipt.items() if k not in ('strict_snapshot_height', 'invocation_id')}
            with self.assertRaises(RuntimeError):
                retained(incomplete)
            with self.assertRaises(RuntimeError):
                retained(incomplete | {'events': []})
            with self.assertRaises(RuntimeError):
                retained(receipt | {'events': receipt['events'][:-1] + [receipt['events'][-1] | {'invocation_id': 'a' * 32}]})
            for change in ({'strict_snapshot_height': 221}, {'restored_height': 228},
                           {'invocation_id': 'a' * 32}, {'events': receipt['events'][:-1]}):
                with self.subTest(change=change), self.assertRaises(RuntimeError):
                    retained(receipt | change)
            for change in ({'proof_kind': 'native_strict_restore'}, {'cohort_stopped': False},
                           {'proof_invocation_id': None}, {'invocation_id': None},
                           {'checkpoint_height': 220}, {'invocation_id': 'b' * 32}, {'role': guest.ROLES[1]}):
                with self.subTest(change=change), self.assertRaises(RuntimeError):
                    verify(events, checkpoint | change)
            for i in range(4):
                with self.subTest(missing=i), self.assertRaises(RuntimeError):
                    verify(events[:i] + events[i + 1:])
                with self.subTest(duplicate=i), self.assertRaises(RuntimeError):
                    verify(events + [events[i]])
                with self.subTest(mixed=i), self.assertRaisesRegex(RuntimeError, 'invocation'):
                    verify(events[:i] + [events[i] | {'_SYSTEMD_INVOCATION_ID': 'a' * 32}] + events[i + 1:])
            for i, message in [(0, messages[0].replace('221', '220')),
                               (1, messages[1].replace('215', '216')),
                               (2, messages[2].replace('215', '214')),
                               (2, messages[2].replace('221', '220')),
                               (3, messages[3].replace('221', '228')),
                               (3, messages[3] + ' height=221')]:
                with self.subTest(message=message), self.assertRaises(RuntimeError):
                    verify(events[:i] + [events[i] | {'MESSAGE': message}] + events[i + 1:])
            for invalid in ('145', '221', '222'):
                with self.subTest(invalid=invalid), self.assertRaises(RuntimeError):
                    verify([event | {'MESSAGE': event['MESSAGE'].replace('215', invalid)} for event in events])
            with self.assertRaises(RuntimeError):
                verify(events[:2] + [events[2] | {'__REALTIME_TIMESTAMP': '109'}, events[3]])
            for message in ['Kura retains the configured-primary replay floor; rebuilding state from blocks',
                            'Snapshot restore is disabled', 'emergency Fast',
                            'Replaying authenticated complete Kura prefix start_height=215']:
                with self.subTest(message=message), self.assertRaises(RuntimeError):
                    verify(events + [events[-1] | {'MESSAGE': message}])
            with self.assertRaisesRegex(RuntimeError, 'not restored'):
                verify(events, observation=started | {'public': {'height': 220}})
            read.return_value = 'f' * 64
            with self.assertRaisesRegex(RuntimeError, 'prefix hash changed'):
                verify(events)

    def test_current_invocation_strict_restore_authenticates_a_newer_selected_generation(self):
        observation = {'role': guest.ROLES[0], 'systemd': {'InvocationID': 'f' * 32},
                       'public': {'height': 221}}
        selected = {'pointer_stamp': [0] * 7 + [200_000], 'selector': 'b' * 64}
        prior = {'role': guest.ROLES[0], 'selection': {'selector': 'older-generation'},
                 'kura_tip': {'height': 219, 'hash': 'c' * 64}}
        events = [{'time_us': 300, 'message': 'Validated snapshot block hashes against Kura snapshot_height=221'},
                  {'time_us': 301, 'message': 'Successfully loaded the state from a snapshot at_height=221'}]
        with patch.object(guest, 'snapshot_selection', return_value=selected), \
             patch.object(guest, 'native_kura_tip', return_value={'height': 221, 'hash': 'd' * 64}), \
             patch.object(guest, 'native_kura_hash', return_value='c' * 64), \
             patch.object(guest, 'snapshot_events', return_value=events) as logs:
            result = guest.checkpoint_barrier(observation, stopped=True, prior=prior)
            self.assertEqual(result['proof_kind'], 'native_strict_restore')
            self.assertEqual(result['checkpoint_height'], 221)
            self.assertEqual(result['proof_invocation_id'], 'f' * 32)
            self.assertFalse(result['reused_checkpoint_proof'])
            self.assertNotIn('native_publication_height', result)
            logs.assert_called_with(guest.ROLES[0], 'f' * 32)
            logs.return_value = events[1:]
            with self.assertRaisesRegex(RuntimeError, 'authentication missing'):
                guest.checkpoint_barrier(observation, stopped=True, prior=prior)
            logs.return_value = events
            selected['pointer_stamp'][7] = 302_000
            with self.assertRaisesRegex(RuntimeError, 'replaced after native'):
                guest.checkpoint_barrier(observation, stopped=True, prior=prior)

    def test_stop_accepts_terminated_failed_services_and_records_their_failure(self):
        clean = {'ActiveState': 'inactive', 'SubState': 'dead', 'MainPID': '0',
                 'ControlPID': '0', 'Job': '', 'Result': 'success', 'ExecMainCode': '1', 'ExecMainStatus': '0'}
        failed = dict(clean, ActiveState='failed', SubState='failed', Result='exit-code', ExecMainStatus='1')
        with patch.object(guest, 'command') as command, \
             patch.object(guest, 'systemd', side_effect=[clean, failed, clean, failed]) as states, \
             patch.object(guest, 'record') as record:
            observed = guest.stop_all()
            self.assertEqual([row['clean_exit'] for row in observed], [True, False, True, False])
            self.assertEqual(observed[1]['systemd']['ExecMainStatus'], '1')
            record.assert_called_once_with('stop-observations.json', observed)
            self.assertEqual(command.call_args.args[0], ['/usr/bin/systemctl', 'stop', *guest.UNITS])
            for bad in [dict(failed, MainPID='42'), dict(failed, ControlPID='43'),
                        dict(failed, Job='123'), dict(clean, SubState='stop-sigterm')]:
                states.side_effect = [bad]
                with self.assertRaisesRegex(RuntimeError, 'cohort stop incomplete'):
                    guest.stop_all()

    def test_public_probe_errors_identify_role_endpoint_and_exit_without_native_content(self):
        private = b'never expose this response, stderr or argv'
        for route, code in (('/status', 7), ('/readyz', 56),
                            ('/v1/accounts/faucet/puzzle', 28)):
            with self.subTest(route=route, code=code), \
                 patch.object(guest.subprocess, 'run', return_value=SimpleNamespace(
                     returncode=code, stdout=private, stderr=private)):
                with self.assertRaises(RuntimeError) as failure:
                    guest.public_probe(2, route)
                self.assertEqual(str(failure.exception),
                                 f'public probe failed: role={guest.ROLES[2]} endpoint={route} curl_exit={code}')
                self.assertNotIn(private.decode(), str(failure.exception))
        with patch.object(guest.subprocess, 'run', side_effect=subprocess.TimeoutExpired(
                ['curl', private.decode()], 10, output=private, stderr=private)):
            with self.assertRaises(RuntimeError) as failure:
                guest.public_probe(1, '/readyz')
            self.assertEqual(str(failure.exception),
                             f'public probe failed: role={guest.ROLES[1]} endpoint=/readyz timeout')
        for response in (private, b'["never expose this response"]', b'\xffprivate'):
            with self.subTest(response=response), \
                 patch.object(guest, 'public_probe', return_value=response):
                with self.assertRaises(RuntimeError) as failure:
                    guest.public_get(0, '/status')
                self.assertIn(f'role={guest.ROLES[0]} endpoint=/status', str(failure.exception))
                self.assertNotIn('never expose', str(failure.exception))
                self.assertNotIn('private', str(failure.exception))

    def test_public_probe_classifies_only_transport_and_exact_503_as_transient(self):
        for status in (200, 400, 401, 403, 404, 429, 500, 502, 503, 504):
            raw = b'public body\n' + str(status).encode()
            with self.subTest(status=status), patch.object(guest.subprocess, 'run',
                    return_value=SimpleNamespace(returncode=0 if status == 200 else 22,
                                                 stdout=raw, stderr=b'private diagnostic')):
                if status == 200:
                    self.assertEqual(guest.public_probe(0, '/status'), b'public body')
                else:
                    with self.assertRaises(RuntimeError) as failed:
                        guest.public_probe(0, '/status')
                    self.assertEqual(isinstance(failed.exception, guest.StartupProbeUnavailable), status == 503)
                    self.assertIn('http_status=' + str(status), str(failed.exception))
                    self.assertNotIn('body', str(failed.exception))
                    self.assertNotIn('private', str(failed.exception))
        for code in (6, 7, 23, 28, 35, 52, 56, 60):
            with self.subTest(exit_code=code), patch.object(guest.subprocess, 'run',
                    return_value=SimpleNamespace(returncode=code, stdout=b'', stderr=b'')):
                with self.assertRaises(RuntimeError) as failed:
                    guest.public_probe(0, '/readyz')
                self.assertEqual(isinstance(failed.exception, guest.StartupProbeUnavailable),
                                 code in (7, 28, 52, 56))

    def test_malformed_http_status_and_native_tool_failures_are_permanent(self):
        for raw in (b'', b'200', b'private body\nxyz', b'body\n200\n'):
            with self.subTest(raw=raw), patch.object(guest.subprocess, 'run',
                    return_value=SimpleNamespace(returncode=0, stdout=raw, stderr=b'')):
                with self.assertRaises(RuntimeError) as failed:
                    guest.public_probe(0, '/status')
                self.assertNotIsInstance(failed.exception, guest.StartupProbeUnavailable)
                self.assertIn('HTTP status is malformed', str(failed.exception))
        with patch.object(guest.subprocess, 'run', side_effect=OSError('private diagnostics')):
            with self.assertRaises(RuntimeError) as failed:
                guest.public_probe(0, '/status')
            self.assertNotIsInstance(failed.exception, guest.StartupProbeUnavailable)
            self.assertNotIn('private diagnostics', str(failed.exception))

    def test_http200_ready_body_is_exact_native_contract(self):
        for body in (b'Ready', b'', b'NotReady', b'Ready\n', b'{"ready":true}'):
            with self.subTest(body=body), patch.object(guest.subprocess, 'run',
                    return_value=SimpleNamespace(returncode=0, stdout=body + b'\n200', stderr=b'')):
                if body == b'Ready':
                    self.assertEqual(guest.public_probe(0, '/readyz'), body)
                else:
                    with self.assertRaisesRegex(RuntimeError, 'readiness body differs') as failed:
                        guest.public_probe(0, '/readyz')
                    self.assertNotIsInstance(failed.exception, guest.StartupProbeUnavailable)

    def test_invalid_status_fails_before_transient_puzzle_can_hide_it(self):
        good = {'blocks': 220, 'build': {'target_triple': 'x86_64-unknown-linux-gnu', 'git_commit_sha': guest.CANDIDATE_COMMIT}}
        bad_statuses = [dict(good, build={'target_triple': 'x86_64-unknown-linux-gnu', 'git_commit_sha': 'f' * 40}),
                        dict(good, build=[]), dict(good, blocks=True),
                        dict(good, blocks=0), dict(good, blocks=199)]
        for status in bad_statuses:
            with self.subTest(status=status), patch.object(guest, 'public_get',
                    side_effect=[status, guest.StartupProbeUnavailable('puzzle 503')]) as read:
                with self.assertRaises(RuntimeError) as failed:
                    guest.public_identity(3, expected_commit=guest.CANDIDATE_COMMIT, minimum_height=200)
                self.assertNotIsInstance(failed.exception, guest.StartupProbeUnavailable)
                self.assertEqual(read.call_args_list, [unittest.mock.call(3, '/status')])
        with patch.object(guest, 'public_get',
                side_effect=[good, guest.StartupProbeUnavailable('puzzle 503')]):
            with self.assertRaises(guest.StartupProbeUnavailable):
                guest.public_identity(3, expected_commit=guest.CANDIDATE_COMMIT, minimum_height=200)

    def test_failed_http_observation_reports_process_restart_without_config_or_body(self):
        old = {'ActiveState': 'active', 'SubState': 'running', 'ControlPID': '0',
               'MainPID': '42', 'InvocationID': 'a' * 32, 'NRestarts': '0',
               'Result': 'success', 'ExecMainStatus': '0'}
        new = dict(old, MainPID='43', InvocationID='b' * 32, NRestarts='1',
                   Result='exit-code', ExecMainStatus='1')
        row = {'role': guest.ROLES[2], 'after': base64.b64encode(b'public unit').decode()}
        argv = ['/fixed/daemon', '--config', '/owner-private/config.toml', '--sora']
        private = b'never expose this diagnostic'
        with patch.object(guest, 'systemd', side_effect=[old, new]), \
             patch.object(guest, 'retained_identity', return_value={
                 'role': row['role'], 'executable': argv[0]}), \
             patch.object(guest, 'unit_command', return_value=argv), \
             patch.object(Path, 'read_bytes', return_value='\0'.join(argv).encode()), \
             patch.object(guest.os, 'readlink', return_value=argv[0]), \
             patch.object(guest, 'require_inrou_label') as confined, \
             patch.object(guest.subprocess, 'run', return_value=SimpleNamespace(
                 returncode=7, stdout=private, stderr=private)):
            with self.assertRaises(RuntimeError) as failure:
                guest.observe(row, after=True)
            confined.assert_called_once_with(row['role'], 42, guest.CANDIDATE_COMMIT, guest.ATTEMPT.name)
            message = str(failure.exception)
            self.assertIn(f'role={row["role"]} endpoint=/status curl_exit=7', message)
            self.assertIn('observed=ActiveState=active,SubState=running,MainPID=42', message)
            self.assertIn('current=ActiveState=active,SubState=running,MainPID=43', message)
            self.assertIn('NRestarts=1,Result=exit-code,ExecMainStatus=1', message)
            self.assertNotIn(private.decode(), message)
            self.assertNotIn(argv[2], message)
        with patch.object(guest, 'systemd', return_value=dict(new, ActiveState='failed', SubState='failed')):
            with self.assertRaisesRegex(RuntimeError, 'validator not running: taira-validator-3.*NRestarts=1'):
                guest.observe(row, after=True)
        summary = guest.process_summary(dict(new, Result='arbitrary diagnostic\nprivate token',
                                             UnrequestedField=private.decode()))
        self.assertIn('Result=invalid', summary)
        self.assertNotIn('private', summary)
        self.assertNotIn('UnrequestedField', summary)

    def test_cohort_target_is_highest_stopped_tip_and_rejects_conflicting_maximum(self):
        checkpoints = [{'role': role, 'kura_tip': {'height': height, 'hash': digest * 64}}
                       for role, height, digest in zip(guest.ROLES,
                           [1260, 1260, 1023, 1260], ['c', 'c', 'b', 'c'], strict=True)]
        self.assertEqual(guest.cohort_retained_tip(checkpoints),
                         {'height': 1260, 'hash': 'c' * 64})
        checkpoints[1]['kura_tip']['hash'] = 'd' * 64
        with self.assertRaisesRegex(RuntimeError, 'highest retained Kura tips disagree'):
            guest.cohort_retained_tip(checkpoints)
        checkpoints[1]['kura_tip']['hash'] = 'c' * 64
        checkpoints[2]['kura_tip']['height'] = guest.REPLAY_BARRIER - 1
        with self.assertRaisesRegex(RuntimeError, 'retained cohort Kura tip is invalid'):
            guest.cohort_retained_tip(checkpoints)
        with self.assertRaisesRegex(RuntimeError, 'checkpoint cohort differs'):
            guest.cohort_retained_tip(checkpoints[::-1])

    def test_stopped_cohort_checks_every_overlapping_prefix_before_startup(self):
        checkpoints = [{'role': role, 'kura_tip': {'height': height, 'hash': digest * 64}}
                       for role, height, digest in zip(guest.ROLES,
                           [1260, 1260, 1023, 1260], ['c', 'c', 'b', 'c'], strict=True)]
        with patch.object(guest, 'native_kura_hash',
                          side_effect=lambda role, height: ('b' if height == 1023 else 'c') * 64) as hashes:
            self.assertEqual(guest.verify_stopped_cohort_prefixes(checkpoints),
                             {'height': 1260, 'hash': 'c' * 64})
            self.assertEqual(hashes.call_count, 13)
            hashes.side_effect = lambda role, height: ('a' if role == guest.ROLES[0]
                                                       and height == 1023 else
                                                       'b' if height == 1023 else 'c') * 64
            with self.assertRaisesRegex(RuntimeError, 'retained Kura prefix hash changed'):
                guest.verify_stopped_cohort_prefixes(checkpoints)

    def test_cohort_final_process_sweep_rejects_restart_after_individual_observation(self):
        props = {'ActiveState': 'active', 'SubState': 'running', 'ControlPID': '0',
                 'MainPID': '42', 'InvocationID': 'a' * 32}
        observations = [{'role': role, 'systemd': dict(props)} for role in guest.ROLES]
        for changes in ({'MainPID': '43'}, {'InvocationID': 'b' * 32},
                        {'ActiveState': 'failed', 'SubState': 'failed', 'MainPID': '0'}):
            with self.subTest(changes=changes), \
                 patch.object(guest, 'systemd', return_value=dict(props, **changes)):
                with self.assertRaisesRegex(RuntimeError, 'process changed across cohort verification'):
                    guest.verify_cohort_processes(observations)
        restarted = copy.deepcopy(observations)
        restarted[2]['systemd']['InvocationID'] = 'b' * 32
        with patch.object(guest, 'systemd', return_value=props):
            with self.assertRaisesRegex(RuntimeError, 'process changed across cohort verification'):
                guest.verify_cohort_processes(restarted, observations)

    def test_observation_intent_is_published_after_start_before_completion(self):
        _, records, _, plan = self.simulate()
        intent = records['cohort-observation-intent.json']
        self.assertEqual(intent, {
            'schema': 'taira.cohort-observation-intent.v1',
            'operation': plan['operation'], 'commit': plan['commit'],
            'phase': 'cohort_observation',
            'owner': {'pid': 991, 'start_time_ticks': 1234,
                      'argv': ['/usr/bin/python3', '-I', '-'],
                      'lock': {'device': 1, 'inode': 9}},
            'automatic_restart_or_rollback_after_start': False,
            'remaining_actions': ['observe_cohort', 'verify_strict_restore',
                                  'observe_final_cohort', 'publish_completion_receipts']})
        names = list(records)
        self.assertLess(names.index('start-intent.json'), names.index('cohort-observation-intent.json'))
        self.assertLess(names.index('cohort-observation-intent.json'), names.index('after.json'))
        _, failed, _, _ = self.simulate('start')
        self.assertNotIn('cohort-observation-intent.json', failed)
        self.assertIn('failure.json', failed)

    def test_completed_cohort_reauthenticates_an_intervening_restart(self):
        plan = plan_for(value=current_deployment())
        props = {'ActiveState': 'active', 'SubState': 'running', 'ControlPID': '0',
                 'MainPID': '42', 'InvocationID': 'a' * 32, 'NRestarts': '0'}
        recorded = [dict(role=role, public=dict(height=201), systemd=dict(props),
                         unit_stamp=[1, 2, 0o100600, 0, 0, 1, 3, 4, 5], config_stamp=[2],
                         executable=str(guest.PREVIOUS_DAEMON),
                         state_root_identity=[3, 4], current_target='installed') for role in guest.ROLES]
        fresh = copy.deepcopy(recorded[0])
        fresh['public']['height'] = 220
        recorded[0]['systemd'].update(MainPID='13', InvocationID='b' * 32)
        checkpoints = [dict(role=role, kura_tip=dict(height=200, hash='d' * 64))
                       for role in guest.ROLES]
        args = (plan['units'], recorded, checkpoints, dict(artifacts=plan['artifacts']))
        with patch.object(guest, 'systemd', return_value=props), \
             patch.object(guest, 'observe', return_value=fresh) as observe, \
             patch.object(guest, 'stamp', return_value=[0] * 6 + [2_000_000]), \
             patch.object(guest, 'native_digest', return_value='b' * 64) as digest, \
             patch.object(guest, 'require_retained_tip') as prefix, \
             patch.object(guest, 'checkpoint_barrier') as barrier:
            bound = guest.bind_completed_cohort(*args)
            self.assertEqual(bound, [fresh, *recorded[1:]])
            self.assertEqual(recorded[0]['systemd']['MainPID'], '13')
            observe.assert_called_once_with(plan['units'][0], expected_commit=guest.OLD, minimum_height=201)
            prefix.assert_called_once_with(guest.ROLES[0], checkpoints[0]['kura_tip'])
            barrier.assert_called_once_with(fresh, prior=checkpoints[0])
            # A rollback writes the same unit again, as a new file.
            restored = dict(fresh, unit_stamp=[1, 9, 0o100600, 0, 0, 1, 3, 8, 8])
            observe.return_value = restored
            self.assertEqual(guest.bind_completed_cohort(*args), [restored, *recorded[1:]])
            for wrong in (dict(config_stamp=[3]), dict(executable='/other'),
                          dict(unit_stamp=[1, 2, 0o100644, 0, 0, 1, 3, 4, 5]),
                          dict(unit_stamp=[1, 2, 0o100600, 7, 0, 1, 3, 4, 5]),
                          dict(unit_stamp=[1, 2, 0o100600, 0, 0, 1, 6, 4, 5]),
                          dict(systemd=dict(props, InvocationID='c' * 32))):
                observe.return_value = dict(fresh, **wrong)
                with self.subTest(wrong=wrong), self.assertRaises(RuntimeError):
                    guest.bind_completed_cohort(*args)
            observe.return_value = fresh
            digest.return_value = 'c' * 64
            with self.assertRaisesRegex(RuntimeError, 'daemon differs'):
                guest.bind_completed_cohort(*args)

    def test_retained_attempt_binds_exact_completed_predecessor(self):
        value = current_deployment()
        build, old_plan = fixture(value)
        plan = plan_for(build, old_plan, value)
        self.assertEqual(plan['schema'], 'taira.daemon-update.plan.v2')
        props = {'ActiveState': 'active', 'SubState': 'running', 'ControlPID': '0',
                 'MainPID': '42', 'InvocationID': 'a' * 32, 'NRestarts': '0'}
        with tempfile.TemporaryDirectory() as temporary, \
             patch.object(guest, 'systemd', return_value=props), \
             patch.object(guest, 'BASE', Path(temporary)), \
             patch.object(guest, 'stamp', return_value=[0] * 6 + [100]):
            prior = Path(temporary) / deployment()['current']['attempt_name']
            prior.mkdir()
            records = {'intent.json': old_plan,
                       'result.json': {'schema': 'taira.daemon-update.result.v2',
                                       'runtime_update_complete': True, 'state_preserved': True,
                                       'retained_native_snapshot_verified': True,
                                       'retained_native_state_verified': True,
                                       'native_recovery_modes': ['native_strict_restore'] * 4,
                                       'historical_genesis_replay_supported': False,
                                       'commit': guest.OLD, 'network_id': guest.NETWORK},
                       'after.json': [{'role': role, 'systemd': props, 'public': {'commit': guest.OLD, 'network_id': guest.NETWORK}} for role in guest.ROLES],
                       'checkpoint-stopped.json': [
                           {'role': role, 'proof_kind': 'native_strict_restore',
                            'checkpoint_height': 199, 'kura_tip': {'height': 200, 'hash': 'c' * 64}}
                           for role in guest.ROLES],
                       'checkpoint-restored.json': [{'role': role, 'native_strict_checkpoint_verified': True, 'restored_height': 199} for role in guest.ROLES]}
            for name, value in records.items():
                (prior / name).write_text(json.dumps(value))
            before_bytes = {p.name: p.read_bytes() for p in prior.iterdir()}
            result = guest.retained_attempt(plan)
            self.assertEqual(result, (records['after.json'], records['checkpoint-stopped.json']))
            self.assertEqual(before_bytes, {p.name: p.read_bytes() for p in prior.iterdir()})
            changed = copy.deepcopy(plan)
            changed['units'][0]['before_sha256'] = 'd' * 64
            with self.assertRaisesRegex(RuntimeError, 'changed installed predecessor unit'):
                guest.retained_attempt(changed)
            changed = dict(plan, commit=old_plan['commit'])
            with self.assertRaisesRegex(RuntimeError, 'installed predecessor source or candidate differs'):
                guest.retained_attempt(changed)
            records['result.json']['runtime_update_complete'] = False
            (prior / 'result.json').write_text(json.dumps(records['result.json']))
            with self.assertRaisesRegex(RuntimeError, 'completion receipt differs'):
                guest.retained_attempt(plan)
            records['result.json']['runtime_update_complete'] = True
            for field in ('retained_native_state_verified', 'native_recovery_modes',
                          'historical_genesis_replay_supported'):
                missing = {name: row for name, row in records['result.json'].items() if name != field}
                (prior / 'result.json').write_text(json.dumps(missing))
                with self.subTest(missing=field), self.assertRaisesRegex(RuntimeError, 'recovery modes contradict'):
                    guest.retained_attempt(plan)
            (prior / 'result.json').write_text(json.dumps(records['result.json']))
            records['checkpoint-restored.json'][0]['native_strict_checkpoint_verified'] = False
            (prior / 'checkpoint-restored.json').write_text(json.dumps(records['checkpoint-restored.json']))
            with self.assertRaisesRegex(RuntimeError, 'Strict restoration is not verified'):
                guest.retained_attempt(plan)

    def test_retained_attempt_refuses_v1_and_failed_start_plans_before_reading_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            build, prior, chain, _ = failed_chain_fixture(directory)
            historical = plan_for(build, prior, failed_start=chain)
        plans = (historical, dict(historical, schema='taira.daemon-update.plan.v2'), plan_for())
        for plan in plans:
            with self.subTest(schema=plan['schema'], failed_start='failed_start' in plan), \
                 patch.object(guest, 'retained_public_record') as read, \
                 patch.object(guest, 'stamp') as stamp, patch.object(guest, 'observe') as observe:
                with self.assertRaisesRegex(RuntimeError, 'only v2 update plans without a failed start'):
                    guest.retained_attempt(plan)
                for action in (read, stamp, observe):
                    action.assert_not_called()

    def simulate(self, failure=None, *, recovery=False, same_artifacts=False, failed_chain_depth=1,
                 retirement_changed=True, modern=True, replay=None, cleared_invocation=False):
        build, metadata = fixture()
        if recovery:
            with tempfile.TemporaryDirectory() as temporary:
                build, metadata, reference, entries = failed_chain_fixture(
                    temporary, commits=('a',) + ('c',) * (failed_chain_depth - 1))
                failed_records = entries[-1][1]
                if not same_artifacts:
                    build['commit'] = ('c' if failed_chain_depth == 1 else 'd') * 40
                plan = plan_for(build, metadata, failed_start=reference)
        else:
            plan = plan_for(build, metadata)
        if failure == 'cli-placeholder':
            # The plan names the placeholder's own digest and size, so both match.
            next(row for row in plan['artifacts'] if row['name'] == 'iroha')['size'] = 64
        if modern and not recovery:
            plan['schema'] = 'taira.daemon-update.plan.v2'
            plan['deployment'].update(schema='taira.runtime-deployment.v2', config_filename='config.toml',
                                      kura_hash_journal='storage/kura/blocks/canonical/blocks.hashes')
            plan['deployment']['current']['kind'] = 'completed-update'
        events = []
        records = {}
        units = {row['role']: base64.b64decode(row['before']) for row in plan['units']}
        original_config = [1, 4, 0o100600, 0, 0, 1, 100, 90, 90]
        configs = {role: list(original_config) for role in guest.ROLES}

        def running(role, *, predecessor=False):
            index = guest.ROLES.index(role) + 1
            if predecessor:
                index += 4
            props = {'ActiveState': 'active', 'SubState': 'running', 'ControlPID': '0',
                     'MainPID': str(100 + index), 'InvocationID': str(index) * 32,
                     'NRestarts': '0', 'Job': ''}
            if 'checkpoint-restored' in events and role == guest.ROLES[2]:
                if failure == 'final-observation-invocation':
                    props['InvocationID'] = 'b' * 32
                if failure == 'final-observation-pid':
                    props['MainPID'] = '203'
            return props

        def native(argv, *, timeout=60, name=None):
            events.append(name or str(argv[0]))
            self.assertNotIn('doctor', argv, 'public doctor is not an update prerequisite')
            if failure is not None and name == failure:
                raise RuntimeError('injected ' + str(name))
            if name == 'candidate-version':
                return b'iroha3d 3.0.0\n'  # Real --version has no commit.
            if name == 'candidate-cli-version':
                self.assertEqual(argv, [guest.CLI, '--version'])
                return {'cli-other-program': b'iroha3d 3.0.0\n', 'cli-silent': b''}.get(
                    failure, b'iroha 3.0.0\n')
            return b''

        def identity(row, *, after=False):
            need_raw = base64.b64decode(row['after' if after else 'before'])
            self.assertEqual(units[row['role']], need_raw)
            return {'role': row['role'], 'unit_stamp': [1, 2, 0o100600, 0, 0, 1, 3, 4, 5],
                    'config_stamp': list(configs[row['role']]), 'config_sha256': 'same', 'state_root_identity': [1, 8],
                    'current_target': 'unchanged',
                    'systemd': running(row['role'], predecessor=not after),
                    'executable': str(guest.DAEMON if after else guest.PREVIOUS_DAEMON),
                    'public': {'commit': plan['commit'] if after else guest.PREDECESSOR['commit'],
                               'network_id': guest.NETWORK,
                               'height': 200 if after else 199}}

        def observe(row, *, after=False, allow_unavailable=False, **kwargs):
            if not after:
                raise AssertionError('stopped predecessor has no live Torii observation')
            events.append('observe-' + row['role'])
            if (failure in ('final-observation-http', 'failure-record')
                    and 'checkpoint-restored' in events
                    and row['role'] == guest.ROLES[2]):
                raise RuntimeError('validator no longer answers HTTP')
            return identity(row, after=after)

        def install(path, raw, expected, mode):
            role = unit_role(path.name)
            events.append('install-' + role)
            self.assertEqual(units[role], expected)
            units[role] = raw
            if failure == 'partial-install' and role == guest.ROLES[1] and raw != base64.b64decode(plan['units'][1]['before']):
                raise RuntimeError('injected installation error after atomic rename')

        original_read = Path.read_bytes

        def read(path):
            if str(path).startswith('/etc/systemd/system/'):
                return units[unit_role(path.name)]
            return original_read(path)

        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            stack.enter_context(patch.object(guest, 'configure', side_effect=lambda value: self.assertEqual(value, plan)))
            stack.enter_context(patch.object(guest, 'BASE', Path(directory)))
            stack.enter_context(patch.object(guest, 'ATTEMPT', Path(directory) / 'attempt'))
            if failure == 'attempt-exists':
                guest.ATTEMPT.mkdir()
            def host(template, commit, operation):
                self.assertEqual((commit, operation), (plan['commit'], plan['operation']))
                if failure == 'apparmor':
                    raise RuntimeError('expected OVH bubblewrap profiles missing')
            stack.enter_context(patch.object(guest, 'check_inrou_host', side_effect=host))
            stack.enter_context(patch.object(guest.os, 'geteuid', return_value=0))
            stack.enter_context(patch.object(guest, 'native_digest', return_value='b' * 64))
            stack.enter_context(patch.object(guest, 'stamp', side_effect=lambda path, *a: [
                1, 2, 0o100755, 0, 0, 1,
                64 if failure == 'cli-placeholder' and path == guest.CLI else 2_000_000]))
            # Only a public executable header is needed for verification and fsync.
            fake = Path(directory) / 'daemon'
            fake.write_bytes(OVH_ELF)
            release_paths = {guest.DAEMON.with_name(name) for name in runner.UPDATE_NAMES}
            original_open = guest.os.open
            stack.enter_context(patch.object(guest.os, 'open', side_effect=lambda path, flags, *a:
                                            original_open(fake if path in release_paths else path, flags, *a)))
            stack.enter_context(patch.object(guest, 'sync'))
            capacity_calls = [0]
            def capacity(*args):
                capacity_calls[0] += 1
                if failure == 'capacity-before-stop' and capacity_calls[0] == 2:
                    raise RuntimeError('guest capacity exhausted before stopping services')
                return {'passed': True}
            stack.enter_context(patch.object(guest, 'storage_capacity', side_effect=capacity))
            stack.enter_context(patch.object(guest, 'write_new'))
            def record(name, value):
                if failure == 'failure-record' and name == 'failure.json':
                    raise OSError(28, 'No space left on device')
                records[name] = value
                if name == 'checkpoint-restored.json':
                    events.append('checkpoint-restored')
            stack.enter_context(patch.object(guest, 'record', side_effect=record))
            stack.enter_context(patch.object(guest, 'command', side_effect=native))
            stack.enter_context(patch.object(guest, 'public_probe', return_value=b'Ready'))
            now = [0.0]
            stack.enter_context(patch.object(guest.time, 'monotonic', side_effect=lambda: now[0]))
            stack.enter_context(patch.object(guest.time, 'sleep',
                side_effect=lambda seconds: now.__setitem__(0, now[0] + seconds)))
            def check_config(argv, **kwargs):
                events.append(kwargs['name'])
                if plan['schema'].endswith('.v2'):
                    self.assertIn('config-retirement-prepared.json', records)
                    self.assertIn(str(argv[2]), [row['staged_path'] for row in records['config-retirement-prepared.json']['rows']])
                else:
                    self.assertNotIn('config-retirement-prepared.json', records)
                    self.assertIn(argv[2], [guest.retained_config(role) for role in guest.ROLES])
                if failure == 'config-check':
                    raise RuntimeError('candidate configuration validation failed')
            stack.enter_context(patch.object(guest, 'native_private_command', side_effect=check_config))
            # These synthetic cohorts have no ledger. The isolated replay suite supplies
            # real copy fixtures and exercises this pre-stop decision separately.
            def mounts(before):
                self.assertEqual(before, records['retained-entry.json'])
                event = 'mounts-before-stop' if 'probe_inrou_label' in events else 'mounts-before-replay'
                events.append(event)
                if failure == event:
                    raise RuntimeError('foreign mount')
            stack.enter_context(patch.object(guest, 'precheck_foreign_mounts', side_effect=mounts))
            stack.enter_context(patch.object(guest, 'prestop_replay', side_effect=replay, return_value=[]))
            def retire_configs(operation, action, before, prepared=None):
                events.append('config-retirement-' + action)
                self.assertEqual(operation, plan['operation'])
                if action == 'prepare':
                    self.assertIn('retained-entry.json', records)
                    self.assertNotIn('stop-all', events)
                    if failure == 'config-prepare':
                        raise RuntimeError('native configuration retirement preparation failed')
                    rows = [{'role': row['role'], 'before_stamp': list(row['config_stamp']),
                             'staged_path': '/fixture/staged/' + row['role'],
                             'changed': retirement_changed} for row in before]
                    report = {'rows': rows}
                else:
                    self.assertIn('stopped-owner-maintenance', events)
                    self.assertNotIn('start-intent.json', records)
                    rows = copy.deepcopy(prepared['rows'])
                    for index, row in enumerate(rows):
                        value = list(row['before_stamp'])
                        if retirement_changed:
                            value[1] += (100 if action == 'install' else 200) + index
                        configs[row['role']] = value
                        row['installed_stamp' if action == 'install' else 'restored_stamp'] = value
                        if failure == 'config-install' and action == 'install' and index == 1:
                            raise RuntimeError('native configuration installation failed after partial rename')
                    if action == 'restore':
                        for unit in plan['units']:
                            self.assertEqual(units[unit['role']], base64.b64decode(unit['before']))
                    report = {'rows': rows}
                stage = {'prepare': 'prepared', 'install': 'installed', 'restore': 'restored'}[action]
                records['config-retirement-' + stage + '.json'] = report
                return report
            stack.enter_context(patch.object(guest, 'retire_validator_configs', side_effect=retire_configs))
            stack.enter_context(patch.object(guest, 'observe', side_effect=observe))
            def observing_owner():
                self.assertIn('start', events)
                self.assertNotIn('after.json', records)
                return {'pid': 991, 'start_time_ticks': 1234,
                        'argv': ['/usr/bin/python3', '-I', '-'],
                        'lock': {'device': 1, 'inode': 9}}
            stack.enter_context(patch.object(guest, 'cohort_observation_owner', side_effect=observing_owner))
            def maintain_owners(operation):
                events.append('stopped-owner-maintenance')
                self.assertEqual(operation, plan['operation'])
                self.assertEqual([row['role'] for row in records['checkpoint-stopped.json']],
                                 list(guest.ROLES))
                self.assertIn('cohort-retained-tip.json', records)
                self.assertFalse(any(event.startswith('install-') for event in events))
                self.assertNotIn('start', events)
                if failure == 'stopped-owner-maintenance':
                    raise RuntimeError('native stopped-owner maintenance failed')
            stack.enter_context(patch.object(guest, 'stopped_owner_maintenance', side_effect=maintain_owners))
            prior = ([identity(row) for row in plan['units']],
                     failed_records['checkpoint-stopped.json'] if recovery else [{} for _ in guest.ROLES])
            stack.enter_context(patch.object(guest, 'retained_attempt', return_value=prior))
            stack.enter_context(patch.object(guest, 'retained_identity', side_effect=identity))
            paused = {'ActiveState': 'inactive', 'SubState': 'dead', 'MainPID': '0',
                      'ControlPID': '0', 'Job': '', 'InvocationID': 'f' * 32}
            def systemd(unit):
                events.append('systemd-' + unit)
                if 'stop-all' not in events:
                    props = running(guest.ROLES[guest.UNITS.index(unit)], predecessor=True)
                    if failure == 'pre-stop-invocation':
                        props['InvocationID'] = 'a' * 32
                    if failure == 'pre-stop-pid':
                        props['MainPID'] = '999'
                    return props
                return (running(unit_role(unit))
                        if 'start' in events and 'failed-start-stop' not in events else paused)
            stack.enter_context(patch.object(guest, 'systemd', side_effect=systemd))
            def stop_cohort():
                events.append('stop-all')
                if failure == 'partial-stop': raise RuntimeError('injected partial validator stop')
                if plan['schema'].endswith('.v2'):
                    return [{'unit': unit, 'systemd': dict(paused, InvocationID=(
                        'a' * 32 if failure == 'stopped-invocation' else
                        '' if cleared_invocation else str(index + 5) * 32))}
                        for index, unit in enumerate(guest.UNITS)]
                return [{'unit': unit, 'systemd': paused} for unit in guest.UNITS]
            stack.enter_context(patch.object(guest, 'stop_all', side_effect=stop_cohort))
            def checkpoint(row, *, stopped, prior):
                self.assertTrue(stopped)
                expected = str(guest.ROLES.index(row['role']) + 5) if plan['schema'].endswith('.v2') else 'f'
                self.assertEqual(row['systemd']['InvocationID'], expected * 32)
                if recovery:
                    self.assertEqual(prior, failed_records['checkpoint-stopped.json'][guest.ROLES.index(row['role'])])
                return {'role': row['role'], 'selection': 'selected', 'checkpoint_height': 199,
                        'cohort_stopped': True, 'invocation_id': row['systemd']['InvocationID'],
                        'kura_tip': {'height': 200, 'hash': 'c' * 64}}
            stack.enter_context(patch.object(guest, 'checkpoint_barrier', side_effect=checkpoint))
            stack.enter_context(patch.object(guest, 'snapshot_selection', return_value='selected'))
            stack.enter_context(patch.object(guest, 'native_kura_tip', return_value={'height': 200, 'hash': 'c' * 64}))
            def kura_hash(role, height):
                events.append('hash-' + role)
                self.assertEqual(height, 200)
                return ('d' if failure == 'final-observation-hash' and 'checkpoint-restored' in events
                        and role == guest.ROLES[2] else 'c') * 64
            stack.enter_context(patch.object(guest, 'native_kura_hash', side_effect=kura_hash))
            stack.enter_context(patch.object(guest, 'verify_restored_checkpoint', side_effect=lambda row, cp, **kwargs:
                {'role': row['role'], 'restored_height': 199, 'native_strict_checkpoint_verified': True}))
            stack.enter_context(patch.object(guest, 'install_inrou_profile',
                                             side_effect=lambda *_: events.append('install_inrou_profile')))
            def probe(commit, operation):
                self.assertEqual((commit, operation), (plan['commit'], plan['operation']))
                events.append('probe_inrou_label')
                if failure == 'label-probe':
                    raise RuntimeError("candidate probe runs under AppArmor label 'unconfined'")
            stack.enter_context(patch.object(guest, 'probe_inrou_label', side_effect=probe))
            stack.enter_context(patch.object(guest, 'install_unit', side_effect=install))
            stack.enter_context(patch.object(Path, 'read_bytes', read))
            with redirect_stdout(io.StringIO()):
                if plan['schema'].endswith('.v1'):
                    with self.assertRaisesRegex(RuntimeError, 'only v2 update plans can be applied'):
                        guest.apply(plan, CAPACITY_SOURCE)
                elif failure:
                    with self.assertRaises(OSError if failure == 'failure-record' else RuntimeError):
                        guest.apply(plan, CAPACITY_SOURCE)
                    self.assertEqual(guest.ATTEMPT.exists(), failure not in ('apparmor', 'cli-placeholder'))
                else:
                    guest.apply(plan, CAPACITY_SOURCE)
        return events, records, units, plan

    def test_unsuitable_apparmor_host_is_refused_before_the_attempt_exists(self):
        # simulate() also proves that no attempt directory blocks a retry.
        events, records, units, plan = self.simulate('apparmor')
        self.assertEqual((events, records), ([], {}))
        for row in plan['units']:
            self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_foreign_mount_blocks_before_replay_and_again_before_stop(self):
        for failure, calls in (('mounts-before-replay', 0), ('mounts-before-stop', 1)):
            with self.subTest(failure=failure):
                replay = Mock(return_value=[])
                events, records, units, plan = self.simulate(failure, replay=replay)
                self.assertEqual(replay.call_count, calls)
                self.assertIn(failure, events)
                self.assertNotIn('stop-intent.json', records)
                for action in ('stop-all', 'stopped-owner-maintenance', 'config-retirement-install', 'start'):
                    self.assertNotIn(action, events)
                for row in plan['units']:
                    self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_release_profile_loads_after_the_last_replay_and_before_any_stop(self):
        # A profile loaded earlier would attach to the candidate's own replays.
        events, _, _, _ = self.simulate()
        loaded = events.index('install_inrou_profile')
        self.assertLess(events.index('check-config-4'), loaded)
        self.assertLess(loaded, events.index('probe_inrou_label'))
        self.assertLess(events.index('probe_inrou_label'), events.index('stop-all'))

    def test_candidate_outside_its_profile_is_refused_while_the_old_validators_run(self):
        events, records, units, plan = self.simulate('label-probe')
        self.assertIn('probe_inrou_label', events)
        for event in ('stop-all', 'start', 'config-retirement-install'):
            self.assertNotIn(event, events)
        self.assertNotIn('stop-intent.json', records)
        for row in plan['units']:
            self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_native_config_retirement_order_and_noop_complete_without_renderer_changes(self):
        for changed in (False, True):
            with self.subTest(changed=changed):
                events, records, units, plan = self.simulate(retirement_changed=changed)
                self.assertLess(events.index('config-retirement-prepare'), events.index('check-config-1'))
                self.assertLess(events.index('check-config-4'), events.index('stop-all'))
                self.assertLess(events.index('stopped-owner-maintenance'), events.index('config-retirement-install'))
                self.assertLess(events.index('config-retirement-install'), events.index('install-' + guest.ROLES[0]))
                self.assertLess(events.index('install-' + guest.ROLES[-1]), events.index('start'))
                self.assertNotIn('config-retirement-restore', events)
                for original, row, final in zip(records['retained-entry.json'],
                        records['config-retirement-installed.json']['rows'], records['after.json']):
                    self.assertEqual(original['config_stamp'], row['before_stamp'])
                    self.assertEqual(final['config_stamp'], row['installed_stamp'])
                    self.assertEqual(row['before_stamp'] != row['installed_stamp'], changed)

    def test_v1_plan_is_refused_at_entry_before_anything_is_stopped_written_or_executed(self):
        # Native stopped-owner maintenance admits only v2, so an applied v1 plan could
        # only stop the cohort and then fail. Its history stays reviewable offline.
        for options in ({'modern': False}, {'recovery': True}):
            with self.subTest(options=options):
                events, records, units, plan = self.simulate(**options)
                self.assertEqual(plan['schema'], 'taira.daemon-update.plan.v1')
                self.assertEqual((events, records), ([], {}))
                for row in plan['units']:
                    self.assertEqual(units[row['role']], base64.b64decode(row['before']))
        actions = ('configure', 'storage_capacity', 'retained_attempt', 'stamp', 'native_digest',
                   'sync', 'record', 'write_new', 'command', 'native_private_command',
                   'install_inrou_profile', 'systemd', 'stop_all', 'install_unit')
        with tempfile.TemporaryDirectory() as directory:
            build, prior, chain, _ = failed_chain_fixture(directory)
            plans = (plan_for(), plan_for(build, prior, failed_start=chain))
        for plan in plans:
            original = copy.deepcopy(plan)
            observer = fresh_guest()
            with self.subTest(failed_start='failed_start' in plan), ExitStack() as stack:
                stack.enter_context(patch.object(observer.os, 'geteuid', return_value=0))
                untouched = [stack.enter_context(patch.object(owner, name)) for owner, names in (
                    (observer, actions), (subprocess, ('run', 'Popen')), (os, ('open', 'mkdir', 'replace')),
                ) for name in names]
                with self.assertRaisesRegex(RuntimeError, 'only v2 update plans can be applied'):
                    observer.apply(plan, CAPACITY_SOURCE)
                for action in untouched:
                    action.assert_not_called()
            self.assertEqual(plan, original)

    def test_placeholder_or_broken_cli_is_refused_before_any_validator_stops(self):
        # 'candidate-cli-version' is a CLI that exits with an error.
        for failure in ('cli-placeholder', 'candidate-cli-version', 'cli-other-program', 'cli-silent'):
            for modern in (True, False):
                with self.subTest(failure=failure, modern=modern):
                    events, records, units, plan = self.simulate(failure, modern=modern)
                    executed = modern and failure != 'cli-placeholder'
                    self.assertEqual('candidate-cli-version' in events, executed)
                    # The size floor refuses the placeholder before an attempt exists.
                    self.assertEqual('intent.json' in records, executed)
                    self.assertNotIn('stop-intent.json', records)
                    for event in ('config-retirement-prepare', 'stop-all', 'start'):
                        self.assertNotIn(event, events)
                    self.assertFalse(any(event.startswith('install-') for event in events))
                    for row in plan['units']:
                        self.assertEqual(units[row['role']], base64.b64decode(row['before']))
        events, _, _, _ = self.simulate()
        self.assertLess(events.index('candidate-version'), events.index('candidate-cli-version'))
        self.assertLess(events.index('candidate-cli-version'), events.index('config-retirement-prepare'))

    def test_config_preparation_or_validation_failure_never_stops_or_mutates_live_cohort(self):
        for failure in ('config-prepare', 'config-check'):
            with self.subTest(failure=failure):
                events, records, units, plan = self.simulate(failure)
                for event in ('stop-all', 'config-retirement-install', 'config-retirement-restore', 'start'):
                    self.assertNotIn(event, events)
                for row in plan['units']:
                    self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_partial_config_install_or_unit_failure_restores_configs_after_old_units(self):
        for failure in ('config-install', 'partial-install', 'daemon-reload'):
            with self.subTest(failure=failure):
                events, records, units, plan = self.simulate(failure)
                self.assertIn('config-retirement-restore', events)
                self.assertLess(events.index('config-retirement-restore'), events.index('rollback-reload'))
                self.assertNotIn('start-intent.json', records)
                self.assertNotIn('start', events)
                self.assertTrue(records['rollback.json']['restored_previous_stopped_cohort'])
                self.assertTrue(records['rollback.json']['config_identity_reconciliation_required'])
                self.assertFalse(records['rollback.json']['old_daemons_restarted'])
                self.assertEqual(records['rollback.json']['config_retirement_restored_receipt'],
                                 'config-retirement-restored.json')
                for row in plan['units']:
                    self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_failed_start_retains_candidate_configs_and_never_restores_old_configuration(self):
        events, records, _, _ = self.simulate('start')
        self.assertIn('start-intent.json', records)
        self.assertIn('failed-start-stop', events)
        self.assertNotIn('config-retirement-restore', events)

    def test_capacity_is_rechecked_before_any_validator_stop(self):
        events, records, _, _ = self.simulate('capacity-before-stop')
        self.assertIn('capacity-before-apply.json', records)
        self.assertNotIn('capacity-before-stop.json', records)
        for event in ('stop-all', 'start'):
            self.assertNotIn(event, events)
        self.assertFalse(any(event.startswith('install-') for event in events))

    def test_healthy_update_completes_without_public_doctor_or_fabricated_diagnostic_claims(self):
        # The command mock rejects every doctor invocation, even a renamed one.
        events, records, _, _ = self.simulate()
        self.assertNotIn('public-doctor', events)
        self.assertNotIn('public_basic_doctor',
                         records['cohort-observation-intent.json']['remaining_actions'])
        result = records['result.json']
        self.assertTrue(result['runtime_update_complete'])
        self.assertTrue(result['cohort_processes_verified_after_final_observation'])
        self.assertTrue(result['all_own_retained_tips_verified_after_final_observation'])
        self.assertNotIn('cohort_processes_verified_after_public_doctor', result)
        self.assertNotIn('all_own_retained_tips_verified_after_public_doctor', result)

    def test_full_cohort_is_stopped_before_any_unit_replacement_and_readbacks_precede_success(self):
        events, records, _, _ = self.simulate()
        self.assertLess(events.index('verify-units'), events.index('stop-all'))
        self.assertEqual(events.count('stopped-owner-maintenance'), 1)
        self.assertLess(events.index('stop-all'), events.index('stopped-owner-maintenance'))
        self.assertLess(events.index('stopped-owner-maintenance'), events.index('install-taira-validator-1'))
        self.assertLess(events.index('install-taira-validator-4'), events.index('start'))
        self.assertIn('after.json', records)
        self.assertIn('retained-entry.json', records)
        self.assertIn('checkpoint-stopped.json', records)
        self.assertIn('checkpoint-restored.json', records)
        self.assertEqual(records['cohort-retained-tip.json'], {'height': 200, 'hash': 'c' * 64})
        self.assertEqual(records['cohort-ready.json']['retained_tip'], records['cohort-retained-tip.json'])
        self.assertTrue(records['cohort-ready.json']['startup_processes_unchanged'])
        self.assertTrue(records['result.json']['cohort_processes_verified_after_final_observation'])
        self.assertTrue(records['result.json']['all_own_retained_tips_verified_after_final_observation'])
        self.assertEqual(records['result.json']['cohort_fresh_quorum_confirmations'], 2)
        self.assertEqual(len(records['cohort-initial-quorum.json']['samples']), 2)
        self.assertEqual(len(records['cohort-ready.json']['quorum_confirmations']), 2)
        restored = events.index('checkpoint-restored')
        for role in guest.ROLES:
            for event in ('observe-' + role, 'hash-' + role, 'systemd-' + unit_name(role)):
                self.assertIn(event, events[restored + 1:])
        self.assertFalse(records['result.json']['canary_applied_verified'])
        self.assertFalse(records['result.json']['application_ready'])
        self.assertNotIn('rollback-start', events)

    def test_stopped_owner_maintenance_failure_keeps_all_units_stopped_and_unchanged(self):
        events, records, units, plan = self.simulate('stopped-owner-maintenance')
        self.assertEqual(events.count('stopped-owner-maintenance'), 1)
        self.assertFalse(any(event.startswith('install-') for event in events))
        self.assertNotIn('start', events)
        self.assertNotIn('start-intent.json', records)
        self.assertNotIn('result.json', records)
        self.assertFalse(records['failure.json']['new_start_attempted'])
        self.assertTrue(records['rollback.json']['restored_previous_stopped_cohort'])
        self.assertFalse(records['rollback.json']['old_daemons_restarted'])
        for row in plan['units']:
            self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_partial_install_restores_every_old_unit_before_any_new_daemon_start(self):
        events, records, units, plan = self.simulate('partial-install')
        self.assertNotIn('start', events)
        self.assertNotIn('rollback-start', events)
        self.assertTrue(records['rollback.json']['restored_previous_stopped_cohort'])
        self.assertFalse(records['rollback.json']['old_daemons_restarted'])
        for row in plan['units']:
            self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_update_stops_the_installed_cohort_without_requiring_old_http(self):
        events, records, _, _ = self.simulate()
        self.assertIn('stop-all', events)
        self.assertIn('start', events)
        self.assertTrue(records['result.json']['state_preserved'])
        self.assertEqual(records['intent.json']['schema'], 'taira.daemon-update.plan.v2')
        self.assertEqual(records['before.json'][0]['systemd']['InvocationID'], '5' * 32)
        self.assertEqual(len(records['stopped.json']['observations']), 4)

    def test_cleared_stopped_invocation_preserves_each_verified_shutdown_journal(self):
        events, records, _, _ = self.simulate(cleared_invocation=True)
        self.assertTrue(records['result.json']['state_preserved'])
        for index, unit in enumerate(guest.UNITS):
            self.assertLess(events.index('systemd-' + unit), events.index('stop-all'))
            terminal = records['stopped.json']['observations'][index]['systemd']
            self.assertEqual((terminal['ActiveState'], terminal['InvocationID']), ('inactive', ''))
            source = records['retained-entry.json'][index]['systemd']
            self.assertEqual(records['before.json'][index]['systemd'], source)
            self.assertEqual(records['checkpoint-stopped.json'][index]['invocation_id'],
                             source['InvocationID'])

    def test_changed_invocation_or_process_never_authorizes_a_checkpoint(self):
        for failure in ('pre-stop-invocation', 'pre-stop-pid', 'stopped-invocation'):
            with self.subTest(failure=failure):
                events, records, _, _ = self.simulate(failure)
                self.assertEqual('stop-all' in events, failure == 'stopped-invocation')
                self.assertNotIn('checkpoint-stopped.json', records)
                self.assertNotIn('stopped-owner-maintenance', events)
                self.assertNotIn('start', events)
                if failure == 'stopped-invocation':
                    self.assertTrue(records['rollback.json']['restored_previous_stopped_cohort'])

    def test_failure_after_start_never_blindly_rolls_back_execution_rules(self):
        events, records, _, _ = self.simulate('final-observation-http')
        self.assertIn('start', events)
        self.assertNotIn('rollback-start', events)
        self.assertTrue(records['failure.json']['new_start_attempted'])
        self.assertNotIn('result.json', records)
        self.assertIn('failed-start-stop', events)
        self.assertTrue(records['failed-start-stopped.json']['all_four_stopped'])

    def test_failure_record_enospc_does_not_prevent_stopping_failed_candidate(self):
        events, records, _, _ = self.simulate('failure-record')
        self.assertIn('failed-start-stop', events)
        self.assertTrue(records['failed-start-stopped.json']['all_four_stopped'])
        self.assertNotIn('failure.json', records)
        self.assertNotIn('result.json', records)
        self.assertNotIn('rollback-start', events)

    def test_final_cohort_failures_cannot_report_success_or_restart_old_daemons(self):
        for failure in ('final-observation-invocation', 'final-observation-pid',
                        'final-observation-http', 'final-observation-hash'):
            with self.subTest(failure=failure):
                events, records, _, _ = self.simulate(failure)
                self.assertIn('checkpoint-restored', events)
                self.assertIn('after.json', records, 'retain the earlier startup observations')
                self.assertIn('checkpoint-restored.json', records)
                self.assertTrue(records['failure.json']['new_start_attempted'])
                self.assertNotIn('cohort-ready.json', records)
                self.assertNotIn('result.json', records)
                self.assertNotIn('rollback.json', records)
                self.assertNotIn('rollback-start', events)

    def test_actual_late_failure_records_are_reviewed_offline_without_promoting_partial_observations(self):
        for failure in ('final-observation-invocation', 'final-observation-pid',
                        'final-observation-http', 'final-observation-hash'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                # Take the records that apply() really writes for a v2 update. Only v1 history
                # has a reviewable lineage, so relabel the intent as that historical attempt.
                _, records, _, current = self.simulate(failure)
                failed = dict(copy.deepcopy(current), schema='taira.daemon-update.plan.v1',
                              deployment=deployment())
                records['intent.json'] = failed
                root = Path(temporary).resolve()
                failed_directory = root / failed['operation']
                required = {name: records[name] for name in guest.FAILED_START_RECORDS}
                reference = write_failed_reference(failed_directory, required)
                for name, value in records.items():
                    if name not in required:
                        (failed_directory / name).write_text(json.dumps(value))
                self.assertTrue((failed_directory / 'after.json').exists())
                self.assertTrue((failed_directory / 'checkpoint-restored.json').exists())
                build, prior = fixture()
                build['commit'] = 'c' * 40
                with self.assertRaisesRegex(RuntimeError, 'v2 failed starts require explicit reconciliation'):
                    runner.make_plan(build, current['deployment'], prior, fresh_guest(),
                                     'update-' + '3' * 32, reference)
                plan = runner.make_plan(build, deployment(), prior, fresh_guest(),
                                        'update-' + '3' * 32, reference)
                self.assertEqual(plan['failed_start']['installed']['commit'], failed['commit'])
                self.assertEqual(set(plan['failed_start']['attempts'][-1]['records']),
                                 set(guest.FAILED_START_RECORDS))
                self.assertEqual(records['before.json'][0]['public']['commit'],
                                 deployment()['current']['commit'])
                self.assertNotEqual(records['before.json'][0]['public']['commit'],
                                    records['after.json'][0]['public']['commit'])

    def test_update_keeps_historical_health_and_exact_rollback_boundary(self):
        for failure in (None, 'partial-install', 'start', 'final-observation-http'):
            with self.subTest(failure=failure):
                events, records, units, plan = self.simulate(failure)
                for index, row in enumerate(records['before.json']):
                    self.assertEqual(row['public']['commit'], deployment()['current']['commit'])
                    self.assertEqual(row['executable'], str(guest.PREVIOUS_DAEMON))
                    self.assertEqual(row['systemd']['InvocationID'], str(index + 5) * 32)
                if failure == 'partial-install':
                    self.assertNotIn('start', events)
                    self.assertFalse(records['rollback.json']['old_daemons_restarted'])
                    self.assertFalse(records['failure.json']['new_start_attempted'])
                    for row in plan['units']:
                        self.assertEqual(units[row['role']], base64.b64decode(row['before']))
                        self.assertEqual(guest.unit_command(units[row['role']])[0],
                                         str(guest.PREVIOUS_DAEMON))
                else:
                    self.assertIn('start', events)
                    self.assertNotIn('rollback.json', records)
                    for row in plan['units']:
                        self.assertEqual(units[row['role']], base64.b64decode(row['after']))
                if failure:
                    self.assertNotIn('result.json', records)
                else:
                    self.assertTrue(records['result.json']['runtime_update_complete'])

    def test_update_cannot_repeat_an_existing_attempt(self):
        events, records, units, plan = self.simulate('attempt-exists')
        self.assertEqual(events, [])
        self.assertEqual(records, {})
        for row in plan['units']:
            self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_deployment_metadata_and_route_are_explicit_and_closed(self):
        value=deployment()
        with patch.object(runner.retry,'validate_ssh',return_value=['fixed']) as ssh:
            self.assertIs(runner.validate_deployment(value),value)
            self.assertEqual([call.args[0] for call in ssh.call_args_list],
                             [value['guest_ssh'], value['edge_ssh']])
            for key,bad in [('replay_floor',0),('public_origin','https://test.example/'),
                            ('roles',['one']),('ports',[8080]*4),('private_key','forbidden')]:
                changed=copy.deepcopy(value);changed[key]=bad
                with self.assertRaises(RuntimeError):runner.validate_deployment(changed)

    def test_two_operations_can_stage_the_same_candidate_without_overwriting_and_bind_successors(self):
        paths=[]
        commit='d'*40
        for operation in ['update-'+'1'*32,'update-'+'2'*32]:
            value=deployment()
            original=copy.deepcopy(value)
            plan=dict(plan_for(value=value), commit=commit, operation=operation)
            local_guest=fresh_guest();local_guest.configure(plan)
            expected=value['runtime_root']+'/release-'+commit+'-'+operation+'/bin/iroha3d_taira'
            paths.append(expected)
            self.assertEqual(str(local_guest.DAEMON),expected)
            self.assertEqual(str(local_guest.CLI),str(Path(expected).with_name('iroha')))
            transfer=runner.transfer_code('iroha3d_taira',True,plan,admission_for(plan))
            self.assertIn('release=base/'+repr(Path(expected).parents[1].name),transfer)
            self.assertIn('release.mkdir(mode=0o700)',transfer)
            self.assertIn('os.O_EXCL|os.O_NOFOLLOW',transfer)
            raw=b'exact retained operation plan'
            output=Path('/owner-private')/operation
            successor=runner.successor_deployment(plan,raw,output)
            self.assertEqual(successor['current']['daemon'],expected)
            self.assertEqual(successor['current']['attempt_name'],operation)
            self.assertEqual(successor['current']['commit'],commit)
            self.assertEqual(successor['current']['local_plan'],str(output/'plan.json'))
            self.assertEqual(successor['current']['local_plan_sha256'],runner.sha(raw))
            self.assertEqual(value,original)
            self.assertEqual(str(local_guest.ATTEMPT),value['runtime_root']+'/'+operation)
            self.assertEqual(local_guest.PUBLIC_ORIGIN,value['public_origin'])
            self.assertEqual(local_guest.PORTS,tuple(value['ports']))
            with self.assertRaisesRegex(RuntimeError,'one deployment'):
                local_guest.configure({'deployment':value,'commit':commit,'operation':operation})
        self.assertEqual(len(set(paths)),2)


    def test_partial_validator_stop_requires_read_only_reconciliation(self):
        for failure in ('partial-stop',):
            with self.subTest(failure=failure):
                events, records, units, plan = self.simulate(failure)
                self.assertNotIn('start', events)
                self.assertNotIn('rollback-reload', events)
                self.assertFalse(any(name.startswith('install-') for name in events))
                self.assertEqual('stop-all' in events, failure == 'partial-stop')
                self.assertTrue(records['reconciliation-required.json']['recovery_only'])
                self.assertFalse(records['reconciliation-required.json']['automatic_manager_retry'])
                for row in plan['units']:
                    self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_failure_record_io_never_suppresses_failed_cohort_containment(self):
        events, records, _, _ = self.simulate('failure-record')
        self.assertIn('failed-start-stop', events)
        self.assertNotIn('rollback-start', events)
        self.assertNotIn('result.json', records)


class CohortProgressTests(unittest.TestCase):
    def setUp(self):
        plan_for()
        self.now = 0.0
        self.rows = [{'role': role} for role in guest.ROLES]
        self.props = [{'ActiveState': 'active', 'SubState': 'running', 'ControlPID': '0',
                       'MainPID': str(42 + index), 'InvocationID': str(index + 1) * 32}
                      for index in range(4)]
        self.before = [{'role': role, 'config_stamp': [1], 'state_root_identity': [2],
                        'current_target': 'same', 'systemd': self.props[index],
                        'public': {'height': 200, 'commit': guest.OLD}}
                       for index, role in enumerate(guest.ROLES)]

    def run_catchup(self, sample, *, target=220, timeout=6, max_timeout=30, ready=None, systemd=None,
                    minimum_heights=None, receipts=None, digest=None, replay=False,
                    verified=None, after=True):
        def observation(row, **kwargs):
            index = guest.ROLES.index(row['role'])
            result = copy.deepcopy(self.before[index])
            try:
                height = sample(index, self.now, result)
                # Exercise the real HTTP identity/floor checks with public
                # fixture responses, without procfs or a live service.
                with patch.object(guest, 'public_get', side_effect=[
                        {'blocks': height, 'build': {'target_triple': 'x86_64-unknown-linux-gnu', 'git_commit_sha': result['public']['commit']}},
                        {'network_id': guest.NETWORK, 'chain_discriminant': 369}]):
                    result['public'] = guest.public_identity(
                        index, expected_commit=kwargs['expected_commit'],
                        minimum_height=kwargs['minimum_height'])
            except guest.StartupProbeUnavailable as error:
                result['public'] = None
                result['public_unavailable'] = str(error)
            return result

        def sleep(seconds):
            self.now += seconds

        with patch.object(guest.time, 'monotonic', side_effect=lambda: self.now), \
             patch.object(guest.time, 'sleep', side_effect=sleep), \
             patch.object(guest, 'observe', side_effect=observation), \
             patch.object(guest, 'systemd', side_effect=systemd or (lambda unit: self.props[guest.UNITS.index(unit)])), \
             patch.object(guest, 'native_kura_hash', side_effect=digest, return_value='c' * 64), \
             patch.object(guest, 'public_probe', side_effect=ready, return_value=b'Ready'), \
             patch.object(guest, 'stop_all') as stop:
            try:
                return guest.wait_for_cohort(
                    self.rows, self.before, after=after, commit=guest.OLD,
                    retained_tip={'height': target, 'hash': 'c' * 64},
                    startup_processes=self.before if replay else None, verified=verified,
                    replay_tips=minimum_heights if replay else None,
                    timeout=timeout, max_timeout=max_timeout,
                    minimum_heights=minimum_heights, sample_receipts=receipts)
            finally:
                stop.assert_not_called()

    def test_observe_cohort_accepts_three_anchored_peers_and_rejects_two(self):
        current = copy.deepcopy(self.before)
        for row in current[:3]:
            row['public']['height'] = 220
        with patch.object(guest, 'observe', side_effect=lambda row, **kwargs:
                          copy.deepcopy(current[guest.ROLES.index(row['role'])])), \
             patch.object(guest, 'systemd', side_effect=lambda unit: self.props[guest.UNITS.index(unit)]), \
             patch.object(guest, 'native_kura_hash', return_value='c' * 64), \
             patch.object(guest, 'public_probe', return_value=b'Ready'):
            result = guest.observe_cohort(self.rows, self.before, after=True, commit=guest.OLD,
                                          retained_tip={'height': 220, 'hash': 'c' * 64})
            self.assertEqual(sum(row['cohort_observation']['anchored_quorum_member'] for row in result), 3)
            self.assertEqual(result[3]['public']['height'], 200)
            current[2]['public']['height'] = 200
            with self.assertRaisesRegex(RuntimeError, 'anchored retained quorum is not ready'):
                guest.observe_cohort(self.rows, self.before, after=True, commit=guest.OLD,
                                      retained_tip={'height': 220, 'hash': 'c' * 64})

    def test_startup_replay_reads_one_native_event_for_the_running_validator(self):
        row = self.before[0]
        unit = guest.UNITS[0]
        invocation = self.props[0]['InvocationID']
        pid = self.props[0]['MainPID']
        message = ('2026-12-29T05:30:21.853462Z  INFO iroha_core::sumeragi::node: '
                   'Strict startup replay progress height=8064 stored_height=8237 restored_height=0 '
                   'elapsed_ms=604341 restore_ms=58 body_read_ms=991 execution_ms=603182 retirement_ms=11')
        event = {'_SYSTEMD_UNIT': unit, '_SYSTEMD_INVOCATION_ID': invocation,
                 '_PID': pid, '_TRANSPORT': 'stdout', '__MONOTONIC_TIMESTAMP': '612345678',
                 'MESSAGE': message}

        def read(raw, *, status=0):
            response = subprocess.CompletedProcess([], status, stdout=raw, stderr=b'')
            with patch.object(guest.subprocess, 'run', return_value=response) as query:
                progress = guest.startup_replay_progress(row, 8237)
            return progress, query.call_args.args[0]

        progress, argv = read(json.dumps(event).encode())
        self.assertEqual(progress, (612345678, 0, 8064))
        self.assertEqual(argv[0], '/usr/bin/journalctl')
        self.assertEqual(argv[argv.index('-u') + 1], unit)
        self.assertEqual(argv[argv.index('-n') + 1], '1')
        self.assertEqual(argv[argv.index('-o') + 1], 'json')
        self.assertIn('_SYSTEMD_INVOCATION_ID=' + invocation, argv)
        self.assertIn('_PID=' + pid, argv)
        self.assertTrue(any(arg.startswith('--grep') for arg in argv))
        final = message.replace('height=8064', 'height=8237').replace('restored_height=0', 'restored_height=268')
        self.assertEqual(read(json.dumps(dict(event, MESSAGE=final)).encode())[0], (612345678, 268, 8237))
        self.assertIsNone(read(b'', status=1)[0])
        self.assertIsNone(read(b'{')[0])
        self.assertIsNone(read(json.dumps(event).encode() + b' ' * 65536)[0])
        for change in (
            {'_SYSTEMD_UNIT': guest.UNITS[1]}, {'_SYSTEMD_INVOCATION_ID': 'f' * 32},
            {'_PID': '999'}, {'_TRANSPORT': 'syslog'}, {'__MONOTONIC_TIMESTAMP': 'invalid'},
            {'MESSAGE': message.replace('sumeragi::node', 'another::node')},
            {'MESSAGE': message.replace('stored_height=8237', 'stored_height=8238')},
            {'MESSAGE': message.replace('height=8064', 'height=8320')},
            {'MESSAGE': message.replace('height=8064', 'height=8065')},
            {'MESSAGE': message.replace('restored_height=0', 'restored_height=8064')},
            {'MESSAGE': message.replace('height=8064', 'height=+8064')},
            {'MESSAGE': message + ' height=8192'},
        ):
            with self.subTest(change=change):
                self.assertIsNone(read(json.dumps(dict(event, **change)).encode())[0])

    def run_cold_start(self, progress, *, available=None, verified=None, after=True,
                       max_timeout=30, receipts=None):
        tips = [8192, 8192, 8192, 8190]

        def listener(index):
            if available is None or not available(index, self.now):
                raise guest.StartupProbeUnavailable('listener warming')

        def sample(index, now, row):
            listener(index)
            return 8192

        def replay(row, stopped_height):
            index = guest.ROLES.index(row['role'])
            self.assertEqual(row['systemd'], self.props[index])
            self.assertEqual(stopped_height, tips[index])
            return progress(index, int(self.now // 2))

        with patch.object(guest, 'startup_replay_progress', side_effect=replay):
            return self.run_catchup(
                sample, ready=lambda index, route: listener(index), target=8192,
                minimum_heights=tips, replay=True, after=after, verified=verified,
                max_timeout=max_timeout, receipts=receipts)

    def test_native_replay_can_outlast_startup_only_until_two_fresh_http_confirmations(self):
        receipts = []
        result = self.run_cold_start(
            lambda i, step: (100 + step, 0, 128 * (step + 1)),
            available=lambda i, now: now >= 8, receipts=receipts)
        self.assertEqual(self.now, 10)
        self.assertEqual(len(receipts), 2)
        self.assertTrue(all(r['quorum_roles'] == list(guest.ROLES) for r in receipts))
        self.assertTrue(all(row['public']['height'] == 8192 for row in result))

    def test_native_replay_time_is_per_peer_and_requires_newer_taller_same_floor_samples(self):
        for case, fourth in {
            'late first': [None, None, (3, 0, 512)],
            'repeat': [(1, 0, 256)] * 3,
            'same height': [(1, 0, 256), (2, 0, 256), (3, 0, 256)],
            'older height': [(1, 0, 512), (2, 0, 384), (3, 0, 256)],
            'stale time': [(3, 0, 256), (3, 0, 384), (2, 0, 512)],
            'changed floor': [(1, 0, 256), (2, 128, 384), (3, 256, 512)],
        }.items():
            with self.subTest(case=case):
                self.now = 0
                def progress(index, step):
                    if index == 3:
                        return fourth[min(step, 2)]
                    return (step + 1, 0, 128 * (step + 1))
                with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline'):
                    self.run_cold_start(progress)
                self.assertEqual(self.now, 6)

    def test_startup_progress_cannot_revive_an_expired_observation(self):
        def slow_read(index, step):
            if index == 3 and step == 1:
                self.now = 6
            return (100 + step, 0, 128 * (step + 1))

        with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline'):
            self.run_cold_start(slow_read, available=lambda i, now: now >= 6)
        self.assertEqual(self.now, 6)

    def test_native_progress_never_substitutes_for_readiness_or_extends_absolute_timeout(self):
        for listeners in (0, 2, 3):
            with self.subTest(listeners=listeners):
                self.now = 0
                receipts = []
                with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline.*unverified_roles'):
                    self.run_cold_start(lambda i, step: (100 + step, 0, 128 * (step + 1)),
                                        available=lambda i, now: i < listeners,
                                        max_timeout=10, receipts=receipts)
                self.assertEqual(self.now, 10)
                self.assertEqual(receipts, [])

    def test_no_native_grace_after_public_identity_or_outside_initial_candidate_start(self):
        for phase in ('listener lost', 'final check', 'predecessor'):
            with self.subTest(phase=phase):
                self.now = 0
                with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline'):
                    self.run_cold_start(
                        lambda i, step: self.fail('unexpected startup replay query'),
                        available=lambda i, now: phase == 'listener lost' and now == 0,
                        verified=self.before if phase == 'final check' else None,
                        after=phase != 'predecessor')
                self.assertEqual(self.now, 6)

    def test_startup_replay_prefix_waits_for_all_own_tips_and_fresh_anchor(self):
        receipts = []
        result = self.run_catchup(
            lambda index, now, row: (198 if now == 0 else 199) if now < 4 else 220,
            minimum_heights=[220] * 4, receipts=receipts)
        self.assertEqual(self.now, 6, 'two complete samples follow replay, not listener startup')
        self.assertEqual(len(receipts), 2)
        self.assertTrue(all(sample['quorum_roles'] == list(guest.ROLES) for sample in receipts))
        self.assertTrue(all(sample['unverified_roles'] == [] for sample in receipts))
        self.assertEqual([row['public']['height'] for row in result], [220] * 4)

    def test_startup_replay_prefix_stall_retains_original_deadline(self):
        with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline.*unverified_roles'):
            self.run_catchup(lambda index, now, row: 199)
        self.assertEqual(self.now, 6)

    def test_regression_between_replay_prefixes_is_permanent(self):
        with self.assertRaisesRegex(RuntimeError, 'committed catch-up height regressed'):
            self.run_catchup(lambda index, now, row: 199 if now == 0 else 198)
        self.assertEqual(self.now, 2)

    def test_wrong_revision_in_lower_replay_prefix_is_immediately_fatal(self):
        def sample(index, now, row):
            row['public']['commit'] = 'f' * 40
            return 199
        with self.assertRaisesRegex(RuntimeError, 'candidate revision differs'):
            self.run_catchup(sample)
        self.assertEqual(self.now, 0)

    def test_two_fresh_samples_record_each_peer_without_synthetic_height_advance(self):
        receipts = []
        result = self.run_catchup(lambda index, now, row: 220, receipts=receipts)
        self.assertEqual(self.now, 2)
        self.assertEqual(len(receipts), 2)
        for sample in receipts:
            self.assertEqual(sample['quorum_roles'], list(guest.ROLES))
            self.assertEqual(sample['missing_roles'], [])
            self.assertEqual(sample['unverified_roles'], [])
        self.assertEqual([row['public']['height'] for row in result], [220] * 4)

    def test_temporarily_missing_verified_fourth_is_reported_and_never_counted(self):
        receipts = []
        def sample(index, now, row):
            if index == 3 and now >= 2:
                raise guest.StartupProbeUnavailable('listener unavailable')
            return 220
        result = self.run_catchup(sample, receipts=receipts)
        self.assertEqual(self.now, 2)
        self.assertEqual(receipts[-1]['quorum_roles'], list(guest.ROLES[:3]))
        self.assertEqual(receipts[-1]['missing_roles'], [guest.ROLES[3]])
        self.assertEqual(result[3]['public']['height'], 220)
        self.assertFalse(result[3]['cohort_observation']['public_fresh'])
        self.assertFalse(result[3]['cohort_observation']['anchored_quorum_member'])

    def test_never_observed_fourth_cannot_borrow_predecessor_source_identity(self):
        def sample(index, now, row):
            if index == 3:
                raise guest.StartupProbeUnavailable('listener unavailable')
            return 220
        with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline.*unverified_roles'):
            self.run_catchup(sample)
        self.assertEqual(self.now, 6)

    def test_own_stopped_tip_must_be_restored_even_with_three_ready_peers(self):
        with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline.*unverified_roles'):
            self.run_catchup(lambda index, now, row: 200 if index == 3 else 220,
                             minimum_heights=[200, 200, 200, 205])
        self.assertEqual(self.now, 6)

    def test_known_fourth_may_be_unready_without_blocking_three_ready_peers(self):
        receipts = []
        def ready(index, route, **kwargs):
            if index == 3:
                raise guest.StartupProbeUnavailable('HTTP 503')
            return b''
        result = self.run_catchup(lambda index, now, row: 220, ready=ready, receipts=receipts)
        self.assertEqual(self.now, 2)
        self.assertEqual(receipts[-1]['unready_roles'], [guest.ROLES[3]])
        self.assertFalse(result[3]['cohort_observation']['anchored_quorum_member'])

    def test_missing_samples_break_confirmation_sequence_and_stale_peers_cannot_vote(self):
        receipts = []
        def sample(index, now, row):
            if now == 2 and index >= 2:
                raise guest.StartupProbeUnavailable('listener unavailable')
            return 220
        self.run_catchup(sample, receipts=receipts)
        self.assertEqual(self.now, 6, 'the failed second sample requires two new samples')
        self.assertEqual(len(receipts), 2)
        self.assertTrue(all(sample['missing_roles'] == [] for sample in receipts))

    def test_two_ready_peers_and_two_stalled_peers_cannot_form_quorum(self):
        with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline'):
            self.run_catchup(lambda index, now, row: 220 if index < 2 else 200)
        self.assertEqual(self.now, 6)

    def test_wrong_revision_or_malformed_response_on_fourth_is_immediately_fatal(self):
        for failure in ('revision', 'json'):
            with self.subTest(failure=failure):
                self.now = 0
                def sample(index, now, row):
                    if index == 3:
                        if failure == 'json':
                            raise RuntimeError('public identity is not valid JSON')
                        row['public']['commit'] = 'f' * 40
                    return 220
                with self.assertRaisesRegex(RuntimeError, 'revision differs|not valid JSON'):
                    self.run_catchup(sample)
                self.assertEqual(self.now, 0)

    def test_verified_minority_wrong_status_cannot_be_hidden_by_puzzle_503(self):
        def sample(index, now, row):
            if index == 3 and now >= 2:
                status = guest.public_identity(index, expected_commit=guest.OLD, minimum_height=220)
                row['public'].update(status)
            return 220
        with patch.object(guest, 'public_get', side_effect=[
                {'blocks': 220, 'build': {'target_triple': 'x86_64-unknown-linux-gnu', 'git_commit_sha': 'f' * 40}},
                guest.StartupProbeUnavailable('puzzle 503')]) as read:
            with self.assertRaisesRegex(RuntimeError, 'candidate revision differs'):
                self.run_catchup(sample)
        self.assertEqual(self.now, 2, 'a completed first sample must not mask the new mismatch')
        self.assertEqual(read.call_args_list, [unittest.mock.call(3, '/status')])

    def test_conflicting_anchor_on_fourth_is_immediately_fatal_even_with_quorum(self):
        with self.assertRaisesRegex(RuntimeError, 'retained Kura prefix hash changed'):
            self.run_catchup(lambda index, now, row: 220,
                digest=lambda role, height: ('d' if role == guest.ROLES[3] else 'c') * 64)
        self.assertEqual(self.now, 0)

    def test_restart_count_on_fourth_is_fatal_even_if_pid_is_unchanged(self):
        def systemd(unit):
            props = dict(self.props[guest.UNITS.index(unit)])
            if unit == guest.UNITS[3]:
                props['NRestarts'] = '1'
            return props
        with self.assertRaisesRegex(RuntimeError, 'validator process changed'):
            self.run_catchup(lambda index, now, row: 220, systemd=systemd)
        self.assertEqual(self.now, 0)

    def test_three_ready_peers_do_not_wait_for_fourth_or_empty_blocks(self):
        result = self.run_catchup(lambda index, now, row: 200 + int(now) if index == 2 else 220)
        self.assertEqual(self.now, 2)
        self.assertEqual([row['public']['height'] for row in result], [220, 220, 202, 220])
        self.assertFalse(result[2]['cohort_observation']['anchored_quorum_member'])

    def test_needed_third_advancing_peer_can_finish_without_stalled_fourth(self):
        def sample(index, now, row):
            return 200 + int(now) if index == 0 else (200 if index == 2 else 220)
        result = self.run_catchup(sample)
        self.assertEqual(self.now, 22)
        self.assertEqual(sum(row['cohort_observation']['anchored_quorum_member'] for row in result), 3)

    def test_dead_listener_cannot_borrow_another_peers_progress_budget(self):
        def sample(index, now, row):
            if index == 2 and now >= 2:
                raise RuntimeError('validator not running')
            return 200 + int(now)
        with self.assertRaisesRegex(RuntimeError, 'not running'):
            self.run_catchup(sample)
        self.assertEqual(self.now, 2)

    def test_restart_or_wrong_candidate_never_earns_more_observation_time(self):
        for change in ('restart', 'commit'):
            with self.subTest(change=change):
                self.now = 0
                def sample(index, now, row):
                    if index == 2 and now >= 2:
                        if change == 'restart':
                            row['systemd']['InvocationID'] = 'f' * 32
                        else:
                            row['public']['commit'] = 'f' * 40
                    return 200 + int(now)
                def systemd(unit):
                    index = guest.UNITS.index(unit)
                    props = dict(self.props[index])
                    if change == 'restart' and index == 2 and self.now >= 2:
                        props['InvocationID'] = 'f' * 32
                    return props
                expected_error = ('validator process changed' if change == 'restart'
                                  else 'candidate revision differs')
                with self.assertRaisesRegex(RuntimeError, expected_error):
                    self.run_catchup(sample, systemd=systemd)
                self.assertEqual(self.now, 2)

    def test_startup_restart_fails_before_any_healthy_http_observation(self):
        startup = [{'role': role, 'systemd': dict(props)}
                   for role, props in zip(guest.ROLES, self.props, strict=True)]
        def systemd(unit):
            props = dict(self.props[guest.UNITS.index(unit)])
            if self.now >= 2:
                props['MainPID'] = '999'
            return props
        def sleep(seconds):
            self.now += seconds
        def unavailable(row, **kwargs):
            result = copy.deepcopy(self.before[guest.ROLES.index(row['role'])])
            result['public'] = None
            result['public_unavailable'] = 'listener warming'
            return result
        with patch.object(guest.time, 'monotonic', side_effect=lambda: self.now), \
             patch.object(guest.time, 'sleep', side_effect=sleep), \
             patch.object(guest, 'systemd', side_effect=systemd), \
             patch.object(guest, 'public_probe', side_effect=guest.StartupProbeUnavailable('listener warming')), \
             patch.object(guest, 'observe', side_effect=unavailable) as read:
            with self.assertRaisesRegex(RuntimeError, 'validator process changed'):
                guest.wait_for_cohort(self.rows, self.before, after=True, commit=guest.OLD,
                    retained_tip={'height': 220, 'hash': 'c' * 64}, startup_processes=startup,
                    timeout=600, max_timeout=600)
        self.assertEqual(self.now, 2)
        self.assertEqual(read.call_count, 4)

    def test_advancing_but_unready_peer_does_not_extend_the_deadline(self):
        def ready(index, route, **kwargs):
            if self.now >= 2:
                raise guest.StartupProbeUnavailable('readyz 503')
            return b''
        with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline.*unready_roles'):
            self.run_catchup(lambda index, now, row: 200 + int(now), ready=ready)
        self.assertEqual(self.now, 6)

    def test_first_healthy_late_sample_alone_does_not_extend_the_deadline(self):
        def sample(index, now, row):
            if now < 4:
                raise guest.StartupProbeUnavailable('warming')
            return 219
        with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline'):
            self.run_catchup(sample)
        self.assertEqual(self.now, 6)

    def test_converged_observation_finishing_after_deadline_is_not_accepted(self):
        for deadline_kind in ('stall', 'absolute'):
            with self.subTest(deadline_kind=deadline_kind):
                self.now = 0
                def sample(index, now, row):
                    late_at = 4 if deadline_kind == 'stall' else 8
                    if now >= late_at and index == 3:
                        self.now = 7 if deadline_kind == 'stall' else 11
                    return 220 if now >= late_at else 200 + int(now)
                with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline'):
                    self.run_catchup(sample, timeout=4 if deadline_kind == 'stall' else 6,
                                     max_timeout=10)

    def test_height_regression_is_rejected_before_a_later_recovery_can_hide_it(self):
        def sample(index, now, row):
            return (202 if now == 0 else 201) if index == 2 else 220
        with self.assertRaisesRegex(RuntimeError, 'committed catch-up height regressed'):
            self.run_catchup(sample)
        self.assertEqual(self.now, 2)

    def test_continuous_progress_has_an_absolute_deadline(self):
        with self.assertRaisesRegex(RuntimeError, 'cohort observation deadline'):
            self.run_catchup(lambda index, now, row: 200 + int(now),
                             target=1000, max_timeout=10)
        self.assertEqual(self.now, 10)

    def test_deadlines_reject_unbounded_inputs_and_host_covers_guest_maximum(self):
        for timeout, maximum in ((0, 30), (6, 5), (6, guest.COHORT_MAX_TIMEOUT_SECONDS + 1)):
            with self.subTest(timeout=timeout, maximum=maximum), \
                 self.assertRaisesRegex(RuntimeError, 'time bounds are invalid'):
                self.run_catchup(lambda index, now, row: 220, timeout=timeout, max_timeout=maximum)
        self.assertEqual(guest.COHORT_STALL_TIMEOUT_SECONDS, 600)
        self.assertEqual(guest.COHORT_MAX_TIMEOUT_SECONDS, 90 * 60)
        self.assertEqual(runner.GUEST_OPERATION_TIMEOUT_SECONDS,
                         5 * guest.COHORT_MAX_TIMEOUT_SECONDS + 60 * 60 + guest.MAX_FAILED_START_ATTEMPTS * 4 * 20)
        tree = ast.parse(Path(runner.__file__).read_text())
        apply = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == 'apply_plan')
        remote = [node for node in ast.walk(apply) if isinstance(node, ast.Call)
                  and isinstance(node.func, ast.Attribute) and isinstance(node.func.value, ast.Name)
                  and node.func.value.id == 'subprocess' and node.func.attr == 'run']
        self.assertFalse(any(isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute)
                             and isinstance(node.func.value, ast.Name)
                             and node.func.value.id == 'subprocess' and node.func.attr == 'Popen'
                             for node in ast.walk(apply)))
        self.assertEqual(len(remote), 1)
        payload = next(keyword.value for keyword in remote[0].keywords if keyword.arg == 'input')
        self.assertIsInstance(payload, ast.Name)
        self.assertEqual(payload.id, 'payload')
        deadline = next(keyword.value for keyword in remote[0].keywords if keyword.arg == 'timeout')
        self.assertIsInstance(deadline, ast.Name)
        self.assertEqual(deadline.id, 'GUEST_OPERATION_TIMEOUT_SECONDS')


class ConfigRetirementReceiptTests(unittest.TestCase):
    def setUp(self):
        self.plan = plan_for()
        self.before = [{'role': role, 'config_stamp': [1, 10 + index, 0o100600, 0, 0, 1, 100, 90, 90],
                        'state_root_identity': [1, 200 + index], 'current_target': 'unchanged'}
                       for index, role in enumerate(guest.ROLES)]
        self.prepared = {'schema': 'taira.validator-config-retirement.prepared.v1',
                         'operation': self.plan['operation'], 'source_commit': self.plan['commit'],
                         'network_id': self.plan['network_id'], 'rows': []}
        for index, original in enumerate(self.before):
            source = guest.retained_config(original['role'])
            self.prepared['rows'].append({'role': original['role'], 'source_path': str(source),
                'staged_path': str(source.with_name('.' + source.name + '.' + OPERATION + '.retirement-next')),
                'original_path': str(source.with_name('.' + source.name + '.' + OPERATION + '.retirement-original')),
                'changed': True, 'source_sha256': 'a' * 64, 'output_sha256': 'b' * 64,
                'before_stamp': list(original['config_stamp']),
                'staged_stamp': [1, 30 + index, 0o100600, 0, 0, 1, 70, 95, 95]})

    def report(self, action, *, changed=True):
        value = copy.deepcopy(self.prepared)
        stage = {'prepare': 'prepared', 'install': 'installed', 'restore': 'restored'}[action]
        value['schema'] = 'taira.validator-config-retirement.' + stage + '.v1'
        for row in value['rows']:
            if not changed:
                row['changed'] = False
                row['output_sha256'] = row['source_sha256']
            if action != 'prepare':
                row[stage + '_stamp'] = list(row['staged_stamp'] if action == 'install' and changed
                                            else row['before_stamp'])
                if action == 'restore' and changed:
                    row['restored_stamp'][1] += 100
        return value

    def invoke_validation(self, report, action, prepared=None):
        metadata = {}
        for row in report['rows']:
            metadata[row['source_path']] = row[{'prepare': 'before', 'install': 'installed', 'restore': 'restored'}[action] + '_stamp']
            metadata[row['staged_path']] = row['staged_stamp']
        with patch.object(guest, 'stamp', side_effect=lambda path: metadata[str(path)]):
            return guest.validate_config_retirement(report, OPERATION, action, self.before, prepared)

    def test_config_allocation_is_explicit_for_v2_and_does_not_change_v1(self):
        plan = copy.deepcopy(self.plan)
        original = admission_for(plan, 'apply')['guest_plan']['allocations']
        self.assertFalse(any(row['label'] == 'native config retirement and rollback' for row in original))
        self.assertFalse(any(row['label'].startswith('Kura growth ') for row in original))
        plan['schema'] = 'taira.daemon-update.plan.v2'
        plan['deployment'].update(schema='taira.runtime-deployment.v2', config_filename='config.toml',
                                  kura_hash_journal='storage/kura/blocks/canonical/blocks.hashes')
        plan['deployment']['current']['kind'] = 'completed-update'
        guest.validate_update_plan_shape(plan)
        rows = admission_for(plan, 'apply')['guest_plan']['allocations']
        config = next(row for row in rows if row['label'] == 'native config retirement and rollback')
        self.assertEqual(config['path'], plan['deployment']['config_root'])
        self.assertGreaterEqual(config['bytes'], 16 * 1024**2)
        self.assertGreaterEqual(config['inodes'], 16)

    def test_exact_prepared_installed_restored_and_noop_receipts_bind_native_stamps(self):
        for changed in (False, True):
            prepared = self.report('prepare', changed=changed)
            self.invoke_validation(prepared, 'prepare')
            for action in ('install', 'restore'):
                self.invoke_validation(self.report(action, changed=changed), action, prepared)
        self.assertFalse(guest.valid_config_stamp([1, 2]))
        self.assertFalse(guest.valid_config_stamp([1, 2, 0o100622, 0, 0, 1, 1, 1, 1]))

    def test_foreign_receipt_and_row_or_stamp_tamper_are_not_config_transition_authority(self):
        for kind in ('operation', 'source_commit', 'network_id', 'schema', 'extra', 'role', 'path',
                     'before', 'digest', 'changed', 'staged', 'installed', 'noop'):
            with self.subTest(kind=kind):
                report = self.report('install')
                row = report['rows'][0]
                if kind in ('operation', 'source_commit', 'network_id', 'schema'):
                    report[kind] += 'foreign'
                elif kind == 'extra': report['extra'] = True
                elif kind == 'role': row['role'] = guest.ROLES[1]
                elif kind == 'path': row['source_path'] += '.foreign'
                elif kind == 'before': row['before_stamp'][1] += 1
                elif kind == 'digest': row['output_sha256'] = 'c' * 64
                elif kind == 'changed': row['changed'] = False
                elif kind == 'staged': row['staged_stamp'][1] += 1
                elif kind == 'installed': row['installed_stamp'][2] |= 0o022
                elif kind == 'noop': row['installed_stamp'] = list(row['before_stamp'])
                with self.assertRaises(RuntimeError):
                    self.invoke_validation(report, 'install', self.prepared)
        report = self.report('install')
        with patch.object(guest, 'stamp', return_value=report['rows'][0]['before_stamp']):
            with self.assertRaisesRegex(RuntimeError, 'metadata changed'):
                guest.validate_config_retirement(report, OPERATION, 'install', self.before, self.prepared)

    def test_only_bound_transition_changes_config_identity_and_never_state_or_selector(self):
        report = self.report('install')
        old = self.before[0]
        new = dict(old, config_stamp=report['rows'][0]['installed_stamp'])
        with patch.object(guest, 'CONFIG_RETIREMENT', report):
            guest.compare_retained_identity(old, new, allow_config_retirement=True)
            with self.assertRaises(RuntimeError): guest.compare_retained_identity(old, new)
            for key, value in (('config_stamp', old['config_stamp']),
                               ('state_root_identity', [9, 9]), ('current_target', 'foreign')):
                with self.subTest(key=key), self.assertRaises(RuntimeError):
                    guest.compare_retained_identity(old, dict(new, **{key: value}), allow_config_retirement=True)

    def test_adapter_uses_public_readonly_fd_closes_it_and_requires_native_published_receipt(self):
        owner = {'pid': 991, 'start_time_ticks': 1234,
                 'argv': ['/usr/bin/python3', '-I', '-'], 'lock': {'device': 1, 'inode': 9}}
        for malformed, mismatch in ((False, False), (True, False), (False, True)):
            with self.subTest(malformed=malformed, mismatch=mismatch), tempfile.TemporaryDirectory() as directory,                  patch.object(guest, 'ATTEMPT', Path(directory)), patch.object(guest, 'stamp'),                  patch.object(guest, 'cohort_observation_owner', return_value=owner),                  patch.object(guest, 'validate_config_retirement') as validate,                  patch.object(guest, 'retained_public_record', return_value={} if mismatch else self.prepared):
                descriptors = []
                def command(argv, **kwargs):
                    fd, = kwargs['pass_fds']; descriptors.append(fd)
                    self.assertEqual(argv, [guest.CLI, 'taira', 'retire-validator-config', '--action', 'prepare',
                                           '--request-fd', str(fd)])
                    self.assertEqual(fcntl.fcntl(fd, fcntl.F_GETFL) & os.O_ACCMODE, os.O_RDONLY)
                    request = json.loads(os.read(fd, 16384))
                    self.assertEqual(request, {'schema': 'taira.validator-config-retirement.request.v2',
                                              'operation_directory': directory, 'owner': owner})
                    return b'private-malformed-body' if malformed else json.dumps(self.prepared).encode()
                with patch.object(guest, 'command', side_effect=command) as native:
                    if malformed or mismatch:
                        with self.assertRaises(RuntimeError) as error:
                            guest.retire_validator_configs(OPERATION, 'prepare', self.before)
                        self.assertNotIn('private-malformed-body', str(error.exception))
                    else:
                        self.assertEqual(guest.retire_validator_configs(OPERATION, 'prepare', self.before), self.prepared)
                    native.assert_called_once()
                if malformed: validate.assert_not_called()
                else: validate.assert_called_once_with(self.prepared, OPERATION, 'prepare', self.before, None)
                with self.assertRaises(OSError): os.fstat(descriptors[0])


class RetainedRendererSourceTests(unittest.TestCase):
    def test_explicit_predecessor_renderer_is_digest_bound_without_source_or_deployment_rewrite(self):
        build, prior = fixture()
        value = deployment()
        before = copy.deepcopy(value)
        with tempfile.TemporaryDirectory() as directory:
            retained = Path(directory).resolve() / 'retained-renderer.py'
            retained.write_bytes((ROOT / 'scripts/taira_validator_unit.py').read_bytes())
            retained.chmod(0o600)
            with patch.object(runner, 'ROOT', Path(directory) / 'different-controller'):
                plan = runner.make_plan(build, value, prior, fresh_guest(), OPERATION,
                                        retained_renderer=retained)
            self.assertEqual(plan['retained_renderer_path'], str(retained))
            self.assertEqual(plan['renderer_sha256'], value['renderer_sha256'])
            self.assertEqual(value, before)
            retained.write_bytes(b'changed source')
            with self.assertRaisesRegex(RuntimeError, 'renderer changed'):
                runner.make_plan(build, value, prior, fresh_guest(), OPERATION,
                                 retained_renderer=retained)
            retained.unlink(); retained.symlink_to(ROOT / 'scripts/taira_validator_unit.py')
            with self.assertRaises((RuntimeError, runner.retry.RetryError)):
                runner.make_plan(build, value, prior, fresh_guest(), OPERATION,
                                 retained_renderer=retained)
        for path in ('relative.py', '/a/../renderer.py', '/a/renderer.py\n'):
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                guest.validate_update_plan_shape(dict(plan, retained_renderer_path=path))


class StoppedOwnerMaintenanceTests(unittest.TestCase):
    def setUp(self):
        self.plan = plan_for()
        self.owner = {'pid': 991, 'start_time_ticks': 1234,
                      'argv': ['/usr/bin/python3', '-I', '-'],
                      'lock': {'device': 1, 'inode': 9}}
        self.report = {'schema': 'taira.stopped-owner-maintenance.result.v1',
                       'operation': self.plan['operation'], 'all_four_stopped_owners_clean': True}

    def invoke(self, raw=None, *, exit_code=0, timeout=False, error_type=None):
        raw = json.dumps(self.report).encode() if raw is None else raw
        descriptors = []
        with tempfile.TemporaryDirectory() as directory, \
             patch.object(guest, 'ATTEMPT', Path(directory)), \
             patch.object(guest, 'stamp'), \
             patch.object(guest, 'cohort_observation_owner', return_value=self.owner) as owner:
            native_result = Path(directory) / 'stopped-owner-maintenance-result.json'
            def native(argv, **kwargs):
                fd, = kwargs['pass_fds']
                descriptors.append(fd)
                self.assertEqual(argv, [str(guest.CLI), 'taira', 'stopped-owner-maintenance',
                                        '--request-fd', str(fd)])
                self.assertEqual(kwargs['timeout'], 150)
                self.assertEqual(kwargs['stdin'], subprocess.DEVNULL)
                self.assertTrue(kwargs['capture_output'])
                self.assertEqual(fcntl.fcntl(fd, fcntl.F_GETFL) & os.O_ACCMODE, os.O_RDONLY)
                info = os.fstat(fd)
                self.assertTrue(stat.S_ISREG(info.st_mode))
                self.assertEqual(stat.S_IMODE(info.st_mode), 0o600)
                self.assertEqual(info.st_nlink, 1)
                self.assertEqual(json.loads(os.read(fd, 16_385)), {
                    'schema': 'taira.stopped-owner-maintenance.request.v1',
                    'operation_directory': directory, 'owner': self.owner})
                if timeout:
                    raise subprocess.TimeoutExpired(argv, 150)
                # The real native command owns this receipt. Python's command
                # capture must use a distinct name and must not rewrite it.
                native_result.write_bytes(b'native-owned-receipt\n')
                return subprocess.CompletedProcess(argv, exit_code, raw, b'private-native-diagnostic')
            with patch.object(guest.subprocess, 'run', side_effect=native) as run:
                if error_type:
                    with self.assertRaises(error_type) as caught:
                        guest.stopped_owner_maintenance(self.plan['operation'])
                    self.assertNotIn('private-native-diagnostic', str(caught.exception))
                    self.assertNotIn('untrusted-body', str(caught.exception))
                else:
                    guest.stopped_owner_maintenance(self.plan['operation'])
                run.assert_called_once()
            owner.assert_called_once_with()
            self.assertEqual(len(descriptors), 1)
            with self.assertRaises(OSError):
                os.fstat(descriptors[0])
            if not timeout:
                self.assertEqual(native_result.read_bytes(), b'native-owned-receipt\n')
                self.assertEqual(json.loads((Path(directory) /
                    'stopped-owner-maintenance-command.result.json').read_bytes()),
                    {'exit_code': exit_code})

    def test_candidate_cli_receives_only_readonly_public_request_and_preserves_native_receipt(self):
        self.invoke()

    def test_incomplete_foreign_or_malformed_native_report_cannot_authorize_installation(self):
        reports = [b'untrusted-body', b'[]', b' ' * 16_385]
        for field, value in (('schema', 'unknown'), ('operation', 'update-' + 'f' * 32),
                             ('all_four_stopped_owners_clean', False),
                             ('all_four_stopped_owners_clean', 1)):
            reports.append(json.dumps(dict(self.report, **{field: value})).encode())
        reports.extend((json.dumps({'schema': self.report['schema']}).encode(),
                        json.dumps(dict(self.report, extra='untrusted-body')).encode()))
        for raw in reports:
            with self.subTest(raw=raw[:120]):
                self.invoke(raw, error_type=RuntimeError)

    def test_native_failure_or_timeout_closes_request_without_retry_or_diagnostic_disclosure(self):
        self.invoke(exit_code=1, error_type=guest.NativeCommandFailure)
        self.invoke(timeout=True, error_type=subprocess.TimeoutExpired)


class CohortObservationOwnerTests(unittest.TestCase):
    def setUp(self):
        plan = plan_for()
        self.device = os.makedev(8, 1)
        self.lock = [self.device, 9, 0o100600, 0, 0, 1, 0, 0, 0]
        self.proc = {
            '/proc/991/stat': b'991 (python3) S ' + b'0 ' * 18 + b'1234',
            '/proc/991/cmdline': b'/usr/bin/python3\0-I\0-\0',
            '/proc/locks': b'77: FLOCK ADVISORY WRITE 991 08:01:9 0 EOF\n'}
        self.owner = {'pid': 991, 'start_time_ticks': 1234,
                      'argv': ['/usr/bin/python3', '-I', '-'],
                      'lock': {'device': self.device, 'inode': 9}}
        self.intent = {'schema': guest.COHORT_OBSERVATION_SCHEMA, 'operation': plan['operation'],
                       'commit': plan['commit'], 'phase': 'cohort_observation', 'owner': self.owner,
                       'automatic_restart_or_rollback_after_start': False,
                       'remaining_actions': list(guest.COHORT_REMAINING_ACTIONS)}

    def verify(self, *, terminal=None):
        def read(path, limit):
            raw = self.proc[str(path)]
            if isinstance(raw, list):
                raw = raw.pop(0)
            self.assertLessEqual(len(raw), limit)
            return raw
        with patch.object(guest, 'read_bounded_proc', side_effect=read), \
             patch.object(guest, 'stamp', return_value=self.lock), \
             patch.object(guest.os.path, 'lexists', side_effect=terminal or (lambda path: False)), \
             patch.object(fcntl, 'flock') as flock:
            try:
                return guest.verify_cohort_observation_owner(self.intent)
            finally:
                flock.assert_not_called()

    def test_live_process_and_exact_flock_are_verified_without_lock_acquisition(self):
        self.assertEqual(self.verify(), self.owner)

    def test_changed_pid_start_time_argv_and_lock_cannot_be_reused(self):
        original = dict(self.proc)
        for path, raw in (
            ('/proc/991/stat', b'991 (python3) S ' + b'0 ' * 18 + b'9999'),
            ('/proc/991/stat', b'991 (python3) Z ' + b'0 ' * 18 + b'1234'),
            ('/proc/991/cmdline', b'/usr/bin/python3\0-c\0different\0'),
            ('/proc/locks', b'77: FLOCK ADVISORY WRITE 992 08:01:9 0 EOF\n'),
            ('/proc/locks', b'77: FLOCK ADVISORY WRITE 991 08:01:10 0 EOF\n'),
            ('/proc/locks', b'77: -> FLOCK ADVISORY WRITE 991 08:01:9 0 EOF\n'),
        ):
            with self.subTest(path=path, raw=raw):
                self.proc = dict(original, **{path: raw})
                with self.assertRaises(RuntimeError):
                    self.verify()

    def test_terminal_markers_are_checked_before_and_after_owner_projection(self):
        for name in ('result.json', 'failure.json', 'rollback.json'):
            with self.subTest(name=name), self.assertRaisesRegex(RuntimeError, 'already terminated'):
                self.verify(terminal=lambda path: path.name == name)
        calls = [0]
        def terminal(path):
            calls[0] += 1
            return calls[0] > 3 and path.name == 'result.json'
        with self.assertRaisesRegex(RuntimeError, 'owner changed or terminated'):
            self.verify(terminal=terminal)

    def test_final_process_sample_must_still_be_live_and_well_formed(self):
        original = self.proc['/proc/991/stat']
        for final in (b'991 (python3) Z ' + b'0 ' * 18 + b'1234',
                      b'991 (python3) S 0', b'malformed'):
            with self.subTest(final=final):
                self.proc['/proc/991/stat'] = [original, final]
                with self.assertRaises(RuntimeError):
                    self.verify()

    def test_lock_device_inode_and_custody_are_exact(self):
        original = self.lock[:]
        for index, value in ((0, os.makedev(8, 2)), (1, 10), (2, 0o100644), (3, 1000), (5, 2)):
            with self.subTest(index=index):
                self.lock = original[:]
                self.lock[index] = value
                with self.assertRaises(RuntimeError):
                    self.verify()

    def test_wrong_operation_phase_or_candidate_cannot_claim_the_observation(self):
        for field, value in (('operation', 'update-' + 'f' * 32), ('phase', 'install'),
                             ('commit', 'f' * 40), ('automatic_restart_or_rollback_after_start', True)):
            with self.subTest(field=field):
                original = self.intent[field]
                self.intent[field] = value
                with self.assertRaisesRegex(RuntimeError, 'intent differs'):
                    self.verify()
                self.intent[field] = original

    def test_proc_projection_reads_are_bounded(self):
        with patch.object(Path, 'open', return_value=io.BytesIO(b'a' * 5)):
            with self.assertRaisesRegex(RuntimeError, 'exceeds bound'):
                guest.read_bounded_proc(Path('/proc/locks'), 4)


class FailedStartChainTests(unittest.TestCase):
    def rebind(self, directory, chain, entries):
        """Re-pin deliberately changed public evidence without hiding structural tampering."""
        result = copy.deepcopy(chain)
        for index, (failed, records) in enumerate(entries):
            records['intent.json'] = failed
            result['attempts'][index] = write_failed_reference(
                Path(directory) / failed['operation'], records)['attempts'][0]
        return result

    def test_unchanged_artifacts_failed_rollout_is_reviewed_offline_and_never_applied(self):
        for depth in (1, 2, 3):
            with self.subTest(depth=depth):
                events, records, units, plan = CoordinatorTests.simulate(
                    self, recovery=True, same_artifacts=True, failed_chain_depth=depth)
                self.assertEqual(plan['commit'], plan['failed_start']['installed']['commit'])
                self.assertEqual(len(plan['failed_start']['attempts']), depth)
                self.assertNotEqual(guest.DAEMON, guest.PREVIOUS_DAEMON)
                self.assertEqual((events, records), ([], {}))
                for row in plan['units']:
                    self.assertEqual(units[row['role']], base64.b64decode(row['before']))

    def test_chain_accepts_historical_reference_evidence_and_relocated_capture_paths(self):
        with tempfile.TemporaryDirectory() as temporary:
            build, prior, chain, entries = failed_chain_fixture(temporary, historical_second=True)
            # Embedded historical paths are not instructions or operational inputs.
            historical = entries[1][0]['failed_start']
            for ref in (historical['plan'], *historical['records'].values()):
                ref['path'] = '/inert/historical/capture/' + Path(ref['path']).name
            chain = self.rebind(temporary, chain, entries)
            plan = plan_for(build, prior, failed_start=chain)
            self.assertEqual(plan['failed_start']['installed']['attempt_name'], entries[-1][0]['operation'])
            self.assertNotEqual(entries[-1][1]['checkpoint-stopped.json'][0]['invocation_id'],
                                entries[-1][1]['checkpoint-stopped.json'][0]['proof_invocation_id'])

    def test_same_commit_binary_identity_is_enforced_for_all_release_artifacts(self):
        for index in range(len(runner.UPDATE_NAMES)):
            for field, value in (('sha256', 'd' * 64), ('size', 2_000_001), ('package', 'foreign')):
                with self.subTest(index=index, field=field), tempfile.TemporaryDirectory() as temporary:
                    build, prior, chain, _ = failed_chain_fixture(temporary)
                    build['artifacts'][index][field] = value
                    with patch.object(runner.subprocess, 'run') as remote:
                        with self.assertRaises(RuntimeError): plan_for(build, prior, failed_start=chain)
                    remote.assert_not_called()

    def test_nonadjacent_source_reuse_cannot_change_binary_identity(self):
        for artifact in range(len(runner.UPDATE_NAMES)):
            with self.subTest(artifact=artifact), tempfile.TemporaryDirectory() as temporary:
                build, prior, chain, _ = failed_chain_fixture(temporary)
                build['commit'] = 'a' * 40
                build['artifacts'][artifact]['sha256'] = 'd' * 64
                with self.assertRaisesRegex(RuntimeError, 'ancestry artifacts'):
                    plan_for(build, prior, failed_start=chain)

    def test_historical_nonadjacent_source_reuse_is_revalidated(self):
        for artifact in range(len(runner.UPDATE_NAMES)):
            with self.subTest(artifact=artifact), tempfile.TemporaryDirectory() as temporary:
                build, prior, chain, entries = failed_chain_fixture(temporary, commits=('a', 'c', 'a'))
                entries[-1][0]['artifacts'][artifact]['sha256'] = 'd' * 64
                chain = self.rebind(temporary, chain, entries)
                build['commit'] = 'd' * 40
                with self.assertRaisesRegex(RuntimeError, 'ancestry reused a source'):
                    plan_for(build, prior, failed_start=chain)

    def test_artifact_order_and_each_intermediate_unit_are_authenticated(self):
        for failure in ('artifact_order', 'unit_before', 'unit_after', 'baseline'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                build, prior, chain, entries = failed_chain_fixture(temporary)
                failed = entries[-1][0]
                if failure == 'artifact_order': failed['artifacts'].reverse()
                if failure == 'unit_before': failed['units'][1]['before'] = failed['units'][0]['before']
                if failure == 'unit_after': failed['units'][1]['after_sha256'] = 'd' * 64
                if failure == 'baseline': failed['retained_predecessor']['intent_sha256'] = 'd' * 64
                chain = self.rebind(temporary, chain, entries)
                with self.assertRaises(RuntimeError): plan_for(build, prior, failed_start=chain)

    def test_maximum_chain_is_bounded_and_remains_reusable(self):
        with tempfile.TemporaryDirectory() as temporary:
            build, prior, chain, _ = failed_chain_fixture(temporary, commits=('a',) * 16)
            plan = plan_for(build, prior, failed_start=chain)
            self.assertEqual(len(plan['failed_start']['attempts']), 16)

    def test_same_artifact_cli_plans_a_fresh_operation_without_building_or_contacting_host(self):
        with tempfile.TemporaryDirectory() as temporary:
            value, build, descriptor, result = local_inputs(temporary, historical=True)
            prior = json.loads(Path(value['current']['local_plan']).read_bytes())
            failed, records = failed_fixture(value, prior)
            reference = write_failed_reference(Path(temporary) / failed['operation'], records)
            reference_path = Path(temporary).resolve() / 'failed-chain.json'
            reference_path.write_text(json.dumps(reference))
            output = Path(temporary).resolve() / 'retry-plan.json'
            with patch.object(sys, 'argv', cli_argv(descriptor, result, output) +
                              ['--failed-start-chain', str(reference_path)]), \
                 patch.object(runner.subprocess, 'check_output', return_value='optimizations\n'), \
                 patch.object(runner.retry, 'validate_ssh', return_value=['approved']), \
                 patch.object(runner.subprocess, 'run') as remote, \
                 patch.object(runner, 'apply_plan') as apply, redirect_stdout(io.StringIO()):
                runner.main()
            plan = json.loads(output.read_bytes())
            self.assertEqual(plan['commit'], failed['commit'])
            self.assertNotEqual(plan['operation'], failed['operation'])
            self.assertEqual(plan['build_result_path'], str(result))
            self.assertEqual(plan['build_result_sha256'], runner.sha(result.read_bytes()))
            self.assertEqual(plan['artifacts'], failed['artifacts'])
            remote.assert_not_called(); apply.assert_not_called()

    def test_relocated_identical_prepared_binaries_are_not_a_new_source_identity(self):
        with tempfile.TemporaryDirectory() as temporary:
            build, prior, chain, _ = failed_chain_fixture(temporary)
            for row in build['artifacts']: row['path'] = '/new/retained/' + row['name']
            plan = plan_for(build, prior, failed_start=chain)
            self.assertEqual(plan['commit'], 'c' * 40)

    def test_public_evidence_byte_budgets_precede_decode_and_host_mutation(self):
        local_guest = fresh_guest()
        with patch.object(local_guest, 'MAX_FAILED_START_RECORD_BYTES', 4), \
             patch.object(local_guest, 'MAX_FAILED_START_CHAIN_BYTES', 6):
            budget = local_guest.FailedStartRecordBudget()
            budget.consume(b'1234')
            budget.consume(b'56')
            with self.assertRaisesRegex(RuntimeError, 'aggregate byte bound'):
                budget.consume(b'7')
            with self.assertRaisesRegex(RuntimeError, 'record exceeds byte bound'):
                local_guest.FailedStartRecordBudget().consume(b'12345')
        with tempfile.TemporaryDirectory() as temporary:
            build, prior, chain, _ = failed_chain_fixture(temporary)
            local_guest = fresh_guest()
            with patch.object(local_guest, 'MAX_FAILED_START_CHAIN_BYTES', 1), \
                 patch.object(runner.subprocess, 'run') as remote:
                with self.assertRaisesRegex(RuntimeError, 'aggregate byte bound'):
                    runner.make_plan(build, deployment(), prior, local_guest, OPERATION, chain)
            remote.assert_not_called()

    def test_completed_baseline_source_and_old_operational_reference_are_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            build, prior, chain, _ = failed_chain_fixture(temporary)
            build['commit'] = deployment()['current']['commit']
            with self.assertRaises(RuntimeError): plan_for(build, prior, failed_start=chain)
            build['commit'] = 'c' * 40
            old = dict(chain['attempts'][0], schema='taira.failed-start-reference.v1')
            old.pop('operation')
            with self.assertRaisesRegex(RuntimeError, 'bounded failed-start chain'):
                plan_for(build, prior, failed_start=old)

    def test_chain_rejects_missing_reordered_repeated_or_foreign_ancestry(self):
        for failure in ('empty', 'overlong', 'drop', 'reorder', 'duplicate', 'operation',
                        'current_operation', 'prefix', 'health', 'config', 'invocation',
                        'tip_regression', 'tip_conflict', 'checkpoint_regression'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                build, prior, chain, entries = failed_chain_fixture(temporary, commits=('a', 'c', 'd'))
                if failure == 'empty': chain['attempts'] = []
                elif failure == 'overlong': chain['attempts'] *= 6
                elif failure == 'drop': chain['attempts'].pop(1)
                elif failure == 'reorder': chain['attempts'].reverse()
                elif failure == 'duplicate': chain['attempts'][1] = chain['attempts'][0]
                elif failure == 'operation': chain['attempts'][1]['operation'] = 'update-' + '9' * 32
                elif failure == 'current_operation': chain['attempts'][1]['operation'] = OPERATION
                else:
                    failed, records = entries[1]
                    if failure == 'prefix':
                        failed['failed_start']['attempts'][0]['records']['failure.json']['sha256'] = 'd' * 64
                    if failure == 'health': records['before.json'][0]['public']['height'] = 198
                    if failure == 'config': records['before.json'][0]['config_stamp'] = [9, 9]
                    if failure == 'invocation': records['before.json'][0]['systemd']['InvocationID'] = 'f' * 32
                    if failure == 'tip_regression': records['checkpoint-stopped.json'][0]['kura_tip']['height'] = 199
                    if failure == 'tip_conflict': records['checkpoint-stopped.json'][0]['kura_tip']['hash'] = 'd' * 64
                    if failure == 'checkpoint_regression': records['checkpoint-stopped.json'][0]['checkpoint_height'] = 198
                    chain = self.rebind(temporary, chain, entries)
                with patch.object(runner.subprocess, 'run') as remote:
                    with self.assertRaises(RuntimeError): plan_for(build, prior, failed_start=chain)
                remote.assert_not_called()


class KagamiArtifactAdmissionTests(unittest.TestCase):
    def test_kagami_identity_is_mandatory_before_any_plan_or_host_action(self):
        for mutation in ('missing', 'duplicate', 'package', 'digest', 'size', 'boolean_size'):
            with self.subTest(mutation=mutation):
                build, prior = fixture()
                row = next(item for item in build['artifacts'] if item['name'] == 'kagami')
                if mutation == 'missing': build['artifacts'].remove(row)
                elif mutation == 'duplicate': build['artifacts'][0] = dict(row)
                elif mutation == 'package': row['package'] = 'iroha_cli'
                elif mutation == 'digest': row['sha256'] = 'invalid'
                elif mutation == 'size': row['size'] = 0
                else: row['size'] = True
                with patch.object(runner.subprocess, 'run') as remote:
                    with self.assertRaises(RuntimeError): plan_for(build, prior)
                remote.assert_not_called()

    def test_ordered_release_guest_identity_rejects_omission_reorder_and_substitution(self):
        plan = plan_for()
        value = fresh_guest()
        identity = value.artifact_identity(plan['artifacts'])
        self.assertEqual(tuple(row[0] for row in identity), runner.UPDATE_NAMES)
        for rows in (plan['artifacts'][:-1], list(reversed(plan['artifacts'])),
                     [*plan['artifacts'][:-1], dict(plan['artifacts'][1])]):
            with self.subTest(rows=rows):
                with self.assertRaises(RuntimeError): value.artifact_identity(rows)

    def test_kagami_transfer_is_exact_release_path_and_native_stream(self):
        plan = plan_for()
        tree = ast.parse(runner.transfer_code('kagami', False, plan, admission_for(plan)))
        code = ast.unparse(tree)
        self.assertIn("bins / 'kagami'", code)
        self.assertIn('os.O_EXCL | os.O_NOFOLLOW', code)
        self.assertIn("os.execv('/bin/cat', ['/bin/cat'])", code)
        self.assertNotIn('read_bytes', code)
        self.assertIn("bins / 'sorafs-node'", ast.unparse(ast.parse(
            runner.transfer_code('sorafs-node', False, plan, admission_for(plan)))))
        with self.assertRaises(RuntimeError): runner.transfer_code('../kagami', False, plan, admission_for(plan))


class DeploymentLockTests(unittest.TestCase):
    @patch.object(os, 'geteuid', return_value=0)
    def test_missing_lifecycle_lock_is_not_created_and_existing_lock_spans_apply(self, _root_uid):
        observer = fresh_guest()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            runtime = root/'runtime'; runtime.mkdir(mode=0o700)
            state = root/'deployment'; state.mkdir(mode=0o700)
            observer.DEPLOYMENT_STATE_ROOT = state
            plan = {'deployment': {'provider': 'ovh', 'runtime_root': str(runtime)}}
            real_fstat = os.fstat
            def owned(fd):
                value = real_fstat(fd)
                return SimpleNamespace(st_mode=value.st_mode, st_uid=0, st_gid=0,
                    st_nlink=value.st_nlink, st_dev=value.st_dev, st_ino=value.st_ino,
                    st_size=value.st_size)
            def stamped(path, directory=False):
                value = Path(path).lstat()
                return [value.st_dev, value.st_ino, value.st_mode, 0, 0, value.st_nlink]
            lock = state/'.deployment.lock'
            with patch.object(observer.os, 'fstat', side_effect=owned), \
                 patch.object(observer, 'stamp', side_effect=stamped), \
                 patch.object(observer, 'apply') as apply:
                with self.assertRaises(FileNotFoundError):
                    observer.apply_locked(plan, CAPACITY_SOURCE)
                self.assertFalse(lock.exists()); apply.assert_not_called()
                self.assertIsNone(observer.DEPLOYMENT_LOCK_FD)
                lock.touch(mode=0o600)
                def check_held(*args):
                    descriptor = os.open(lock, os.O_RDWR)
                    try:
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        self.assertIsNotNone(observer.DEPLOYMENT_LOCK_FD)
                    finally:
                        os.close(descriptor)
                apply.side_effect = check_held
                observer.apply_locked(plan, CAPACITY_SOURCE)
                apply.assert_called_once_with(plan, CAPACITY_SOURCE)
                self.assertIsNone(observer.DEPLOYMENT_LOCK_FD)
                descriptor = os.open(lock, os.O_RDWR)
                try:
                    fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                finally:
                    os.close(descriptor)

    def test_native_transfer_requires_existing_lock_and_refuses_any_reset_marker(self):
        plan = plan_for()
        tree = ast.parse(runner.transfer_code('iroha', False, plan, admission_for(plan)))
        begin = next(index for index, item in enumerate(tree.body)
                     if isinstance(item, ast.Assign) and ast.unparse(item.targets[0]) == 'lock_path')
        end = next(index for index, item in enumerate(tree.body)
                   if isinstance(item, ast.Assign) and ast.unparse(item.targets[0]) == 'capacity_source')
        probe = compile(ast.Module(body=tree.body[begin:end], type_ignores=[]), '<transfer-lock>', 'exec')
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory).resolve()
            scope = dict(os=os, stat=stat, fcntl=fcntl, state=state)
            lock = state/'.deployment.lock'
            with self.assertRaises(FileNotFoundError):
                exec(probe, scope)
            self.assertFalse(lock.exists())
            lock.touch(mode=0o600)
            (state/'.reset-owner.json').symlink_to(state/'missing')
            real_fstat = os.fstat
            def owned(fd):
                value = real_fstat(fd)
                return SimpleNamespace(st_mode=value.st_mode, st_uid=0, st_gid=0,
                    st_nlink=value.st_nlink, st_dev=value.st_dev, st_ino=value.st_ino)
            with patch.object(os, 'fstat', side_effect=owned):
                try:
                    with self.assertRaises(AssertionError):
                        exec(probe, scope)
                finally:
                    os.close(scope['lock'])
            self.assertTrue((state/'.reset-owner.json').is_symlink())

    @patch.object(os, 'geteuid', return_value=0)
    def test_shared_deployment_lock_and_any_reset_marker_block_before_apply(self, _root_uid):
        guest = fresh_guest()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            runtime = root/'runtime'; runtime.mkdir()
            deployment_state = root/'deployment'; deployment_state.mkdir(mode=0o700)
            guest.DEPLOYMENT_STATE_ROOT = deployment_state
            plan = {'deployment': {'provider': 'ovh', 'runtime_root': str(runtime)}}
            real_fstat = os.fstat
            def owned(fd):
                info = real_fstat(fd)
                return SimpleNamespace(st_mode=info.st_mode, st_uid=0, st_gid=0,
                    st_nlink=info.st_nlink, st_dev=info.st_dev, st_ino=info.st_ino, st_size=info.st_size)
            def stamped(path, directory=False):
                info = Path(path).lstat()
                return [info.st_dev, info.st_ino, info.st_mode, 0, 0, info.st_nlink]
            with patch.object(guest.os, 'fstat', side_effect=owned), \
                 patch.object(guest, 'stamp', side_effect=stamped), patch.object(guest, 'apply') as apply:
                fd = os.open(deployment_state/'.deployment.lock', os.O_RDWR|os.O_CREAT, 0o600)
                try:
                    fcntl.flock(fd, fcntl.LOCK_EX|fcntl.LOCK_NB)
                    with self.assertRaises(BlockingIOError): guest.apply_locked(plan, CAPACITY_SOURCE)
                finally:
                    os.close(fd)
                marker = deployment_state/'.reset-owner.json'
                marker.symlink_to(deployment_state/'missing')
                with self.assertRaisesRegex(RuntimeError, 'retained reset owner'):
                    guest.apply_locked(plan, CAPACITY_SOURCE)
                self.assertTrue(marker.is_symlink())
                apply.assert_not_called()
                self.assertIsNone(guest.DEPLOYMENT_LOCK_FD)


    def test_retired_worker_paths_reject_every_existing_kind_without_mutation(self):
        value = fresh_guest()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            state, unit = root/'retired-state', root/'retired.service'
            with patch.object(value, 'RETIRED_WORKER_STATE', state), \
                 patch.object(value, 'RETIRED_WORKER_UNIT', unit), \
                 patch.object(value.subprocess, 'run') as process:
                value.reject_retired_epoch_worker()
                for path in (state, unit):
                    for kind in ('file', 'directory', 'dangling-link'):
                        with self.subTest(path=path, kind=kind):
                            if kind == 'file': path.write_bytes(b'opaque retained evidence')
                            elif kind == 'directory': path.mkdir()
                            else: path.symlink_to(root/'missing')
                            before = path.lstat()
                            with self.assertRaisesRegex(RuntimeError, 'retired epoch worker'):
                                value.reject_retired_epoch_worker()
                            self.assertEqual(path.lstat(), before)
                            if kind == 'directory': path.rmdir()
                            else: path.unlink()
                process.assert_not_called()

    @patch.object(os, 'geteuid', return_value=0)
    def test_deployment_lock_must_exist_empty_and_retired_state_is_rejected_under_lock(self, _root_uid):
        value = fresh_guest()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            runtime, state = root/'runtime', root/'state'
            runtime.mkdir(); state.mkdir()
            lock, retired = state/'.deployment.lock', root/'retired'
            plan = {'deployment': {'provider': 'ovh', 'runtime_root': str(runtime)}}
            actual_fstat = os.fstat
            def owned(fd):
                info = actual_fstat(fd)
                return SimpleNamespace(st_mode=info.st_mode, st_uid=0, st_gid=0,
                    st_nlink=info.st_nlink, st_dev=info.st_dev, st_ino=info.st_ino, st_size=info.st_size)
            def stamped(path, directory=False):
                info = Path(path).lstat()
                return [info.st_dev, info.st_ino, info.st_mode, 0, 0, info.st_nlink]
            original_reject = value.reject_retired_epoch_worker
            def reject_while_held():
                contender = os.open(lock, os.O_RDWR)
                try:
                    with self.assertRaises(BlockingIOError):
                        fcntl.flock(contender, fcntl.LOCK_EX | fcntl.LOCK_NB)
                finally:
                    os.close(contender)
                original_reject()
            with patch.object(value, 'DEPLOYMENT_STATE_ROOT', state), \
                 patch.object(value, 'RETIRED_WORKER_STATE', retired), \
                 patch.object(value, 'RETIRED_WORKER_UNIT', root/'retired.service'), \
                 patch.object(value, 'reject_retired_epoch_worker', side_effect=reject_while_held), \
                 patch.object(value.os, 'fstat', side_effect=owned), \
                 patch.object(value, 'stamp', side_effect=stamped), patch.object(value, 'apply') as apply:
                with self.assertRaises(FileNotFoundError): value.apply_locked(plan, CAPACITY_SOURCE)
                self.assertFalse(lock.exists())
                lock.write_bytes(b'not empty'); lock.chmod(0o600)
                with self.assertRaisesRegex(RuntimeError, 'invalid guest deployment lock'):
                    value.apply_locked(plan, CAPACITY_SOURCE)
                lock.write_bytes(b'')
                retired.symlink_to(root/'missing')
                with self.assertRaisesRegex(RuntimeError, 'retired epoch worker'):
                    value.apply_locked(plan, CAPACITY_SOURCE)
                apply.assert_not_called()
                self.assertTrue(retired.is_symlink())
                self.assertIsNone(value.DEPLOYMENT_LOCK_FD)
                retired.unlink()
                value.apply_locked(plan, CAPACITY_SOURCE)
                apply.assert_called_once_with(plan, CAPACITY_SOURCE)

    def test_retired_worker_plans_and_receipts_are_rejected_without_host_actions(self):
        for field in ('epoch_supervisor', 'epoch_supervisor_installed',
                      'epoch_supervisor_renderer_sha256'):
            with self.subTest(field=field), patch.object(runner.subprocess, 'run') as remote:
                build, prior = fixture()
                prior[field] = {'opaque': 'not decoded'}
                with self.assertRaisesRegex(RuntimeError, 'retired epoch worker plan'):
                    plan_for(build, prior)
                plan = plan_for()
                plan[field] = None
                with self.assertRaisesRegex(RuntimeError, 'retired epoch worker plan'):
                    fresh_guest().configure(plan)
                remote.assert_not_called()
        plan, records = failed_fixture()
        records['epoch-supervisor-paused.json'] = {}
        with tempfile.TemporaryDirectory() as directory:
            reference = write_failed_reference(directory, records)
            with self.assertRaisesRegex(RuntimeError, 'reference fields differ'):
                plan_for(failed_start=reference)

    def test_retired_worker_runner_and_schema_cannot_reappear(self):
        self.assertFalse((SCRIPTS/'taira_epoch_supervisor_unit.py').exists())
        self.assertFalse((SCRIPTS/'tests/taira_epoch_supervisor_unit_test.py').exists())
        source = GUEST_FILE.read_text()
        functions = {node.name for node in ast.walk(ast.parse(source))
                     if isinstance(node, ast.FunctionDef)}
        self.assertFalse(any(name.startswith('supervisor_') for name in functions))
        for path in (GUEST_FILE, SCRIPTS/'taira_update.py'):
            text = path.read_text()
            for retired in ('epoch-maintenance', 'epoch-supervisor-host',
                            'taira.epoch-supervisor-update.v1'):
                self.assertNotIn(retired, text)
        plan = plan_for()
        source = runner.transfer_code('iroha', False, plan, admission_for(plan))
        self.assertIn("state=Path('/data/taira-kusd/var/lib/taira-deployment')", source)
        self.assertIn('lock=os.open(lock_path,os.O_RDWR|os.O_NOFOLLOW)', source)
        self.assertLess(source.index('fcntl.flock('), source.index("state/'.reset-owner.json'"))
        self.assertLess(source.index('retired epoch worker service'), source.index('release=base/'))
        self.assertNotIn('state.mkdir', source)
        self.assertFalse(plan['transaction_submission'])
        self.assertFalse(plan['python_transaction_submission'])


class ArtifactPreparationPhaseTests(unittest.TestCase):
    def test_source_pin_and_exact_tree_checked_before_transfer(self):
        signer, tree = 'D' * 40, 'a' * 40
        build = dict(fixture()[0], signer_fingerprint=signer, tree=tree)
        record = {'schema': 'taira.runtime-deployment.v2'}
        ok = subprocess.CompletedProcess([], 0, (tree + '\n').encode())
        with patch.object(runner.subprocess, 'run', return_value=ok) as verify:
            for value in (None, 'B' * 40):
                with self.assertRaisesRegex(RuntimeError, 'expected-signer'):
                    runner.check_release_input(build, record, value, installing=True)
            verify.assert_not_called()
            runner.check_release_input(build, record, signer, installing=True)
            command = verify.call_args.args[0]
            self.assertEqual(command[:3], [sys.executable, '-IBS', '-c'])
            self.assertEqual(command[-2:], [build['commit'], signer])
            self.assertEqual(verify.call_args.kwargs['cwd'], runner.ROOT)
            with self.assertRaisesRegex(RuntimeError, 'prepared tree'):
                runner.check_release_input(dict(build, tree='b' * 40), record, signer, installing=True)
            for status, body in ((1, ok.stdout), (0, b''), (0, ok.stdout + ok.stdout)):
                verify.return_value = subprocess.CompletedProcess([], status, body)
                with self.assertRaisesRegex(RuntimeError, 'signed preparation verification failed'):
                    runner.check_release_input(build, record, signer, installing=True)

    def test_legacy_mutation_refused_before_ssh(self):
        with tempfile.TemporaryDirectory() as folder, ExitStack() as stack:
            _, _, descriptor, result = local_inputs(folder, historical=True)
            argv = cli_argv(descriptor, result, descriptor.parent / 'attempt')[:-1]
            stack.enter_context(patch.object(runner.subprocess, 'check_output', return_value='optimizations'))
            stack.enter_context(patch.object(runner.retry, 'validate_ssh'))
            remote = stack.enter_context(patch.object(runner.subprocess, 'run'))
            for mode in ('--deploy', '--apply-prepared', '--prepare-artifacts'):
                with patch.object(sys, 'argv', argv + [mode]), self.assertRaisesRegex(RuntimeError, 'v2 deployment'):
                    runner.main()
            plan = descriptor.parent / 'historical.json'
            plan.write_text(json.dumps(plan_for()))
            args = SimpleNamespace(plan=plan, plan_sha256=runner.sha(plan.read_bytes()))
            with self.assertRaisesRegex(RuntimeError, 'only v2 update plans'):
                runner.apply_plan(args)
            remote.assert_not_called()

    def test_failed_start_chain_is_offline_only(self):
        args = cli_argv('/deployment', '/result', '/output')[:-1] + ['--failed-start-chain', '/chain']
        for mode in ('--deploy', '--apply-prepared'):
            with self.subTest(mode=mode), patch.object(sys, 'argv', args + [mode]), \
                 patch.object(runner, 'read_public') as read, patch.object(runner.subprocess, 'run') as remote:
                with self.assertRaisesRegex(RuntimeError, 'offline review with --plan-only'):
                    runner.main()
                read.assert_not_called()
                remote.assert_not_called()

    def test_deploy_stages_one_plan_and_verifies_before_apply(self):
        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            verify_tree = stack.enter_context(patch.object(runner, 'signed_preparation_tree', return_value=TREE))
            deployment_record, build, descriptor, result = local_inputs(directory)
            output = descriptor.parent / 'attempt'
            argv = cli_argv(descriptor, result, output)[:-3] + ['--deploy', '--expected-signer', SIGNER]
            stack.enter_context(patch.object(sys, 'argv', argv))
            stack.enter_context(patch.object(runner.subprocess, 'check_output', return_value='optimizations'))
            stack.enter_context(patch.object(runner.retry, 'validate_ssh'))
            stack.enter_context(patch.object(runner, 'retained_artifacts',
                side_effect=lambda rows: [(row, result) for row in rows]))
            events = []

            def admission(plan, phase, path):
                verify_tree.assert_called_once_with(build['commit'], SIGNER)
                events.append(phase)
                return admission_for(plan, phase)

            def verify(plan, route, path):
                events.append('verify')
                self.assertEqual(plan['deployment'], deployment_record)
                self.assertEqual(plan['commit'], build['commit'])
                self.assertEqual(plan['operation'], json.loads((output/'plan.json').read_bytes())['operation'])

            def dispatch(argv, **kwargs):
                if 'stdin' in kwargs:
                    events.append(Path(kwargs['stderr'].name).name.removesuffix('-transfer.stderr'))
                else:
                    events.append('apply-runtime')
                    kwargs['stdout'].write(json.dumps(dict(runtime_update_complete=True,
                        commit=build['commit'], network_id=deployment_record['network_id'],
                        canary_applied_verified=False)).encode())
                return subprocess.CompletedProcess(argv, 0)

            stack.enter_context(patch.object(runner, 'admit_storage', side_effect=admission))
            stack.enter_context(patch.object(runner, 'verify_prepared_remote', side_effect=verify))
            stack.enter_context(patch.object(runner.subprocess, 'run', side_effect=dispatch))
            printed = stack.enter_context(redirect_stdout(io.StringIO()))
            progress = stack.enter_context(redirect_stderr(io.StringIO()))
            runner.main()
            uploads = [row for row in map(json.loads, progress.getvalue().splitlines())
                       if row['phase'] == 'artifact-transfer']
            self.assertEqual([row['artifact'] for row in uploads], list(runner.UPDATE_NAMES))
            self.assertEqual([row['index'] for row in uploads], list(range(1, len(uploads) + 1)))
            self.assertTrue(all(row['total'] == len(uploads) for row in uploads))
            self.assertEqual(events, ['prepare', *runner.UPDATE_NAMES, 'verify', 'apply', 'verify', 'apply-runtime'])
            next_path = Path(json.loads(printed.getvalue())['next_deployment'])
            current = json.loads(next_path.read_bytes())['current']
            self.assertRegex(current['attempt_name'], '^update-[a-f0-9]{32}$')
            self.assertEqual(current['local_plan_sha256'], runner.sha((output/'plan.json').read_bytes()))

    def test_preview_digest_binds_the_exact_plan_before_transfer(self):
        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            stack.enter_context(patch.object(runner, 'signed_preparation_tree', return_value=TREE))
            _, _, descriptor, result = local_inputs(directory)
            preview = descriptor.parent / 'preview.json'
            output = descriptor.parent / 'attempt'
            stack.enter_context(patch.object(runner.subprocess, 'check_output', return_value='optimizations'))
            stack.enter_context(patch.object(runner.retry, 'validate_ssh'))
            remote = stack.enter_context(patch.object(runner.subprocess, 'run'))
            with patch.object(sys, 'argv', cli_argv(descriptor, result, preview)[:-3] + ['--plan-only']), \
                 redirect_stdout(io.StringIO()) as printed:
                runner.main()
            receipt = json.loads(printed.getvalue())
            self.assertEqual(receipt['plan_sha256'], runner.sha(preview.read_bytes()))
            argv = cli_argv(descriptor, result, output)[:-3] + ['--expected-signer', SIGNER, '--operation', receipt['operation'],
                '--expect-plan-sha256', receipt['plan_sha256']]
            with patch.object(sys, 'argv', argv + ['--apply-prepared']), \
                 patch.object(runner, 'apply_plan') as apply:
                runner.main()
                self.assertFalse(apply.call_args.kwargs['stage'])
                self.assertEqual(apply.call_args.args[0].plan.read_bytes(), preview.read_bytes())
            result.write_bytes(result.read_bytes() + b'\n')
            with patch.object(sys, 'argv', argv + ['--deploy']), \
                 self.assertRaisesRegex(RuntimeError, 'differs from the reviewed preview'):
                runner.main()
            remote.assert_not_called()

    def test_guest_source_drift_stops_before_dispatch(self):
        plan = plan_for()
        self.assertEqual(runner.sha(runner.reviewed_guest_source(plan)), plan['guest_sha256'])
        with patch.object(runner, 'read_public', return_value=b'changed'), \
             patch.object(runner.subprocess, 'run') as remote, \
             self.assertRaisesRegex(RuntimeError, 'reviewed guest controller changed'):
            runner.verify_prepared_remote(plan, [], Path('/unused'))
        remote.assert_not_called()

    def test_requires_one_explicit_action_before_reading_inputs(self):
        base = cli_argv('/deployment', '/result', '/output')[:-1]
        for flags in ([], ['--deploy', '--apply-prepared'], ['--deploy', '--plan-only']):
            with self.subTest(flags=flags), patch.object(sys, 'argv', base + flags), \
                 patch.object(runner, 'read_public') as read, \
                 self.assertRaisesRegex(RuntimeError, 'choose one action'):
                runner.main()
            read.assert_not_called()

    def test_failed_upload_identifies_exact_artifact_without_printing_the_remote_command(self):
        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            record, _, _, result = local_inputs(directory)
            args = SimpleNamespace(operation=OPERATION, output=result.parent / 'attempt', prepared_result=result)
            stack.enter_context(patch.object(runner, 'retained_artifacts',
                side_effect=lambda rows: [(row, result) for row in rows]))
            stack.enter_context(patch.object(runner.retry, 'validate_ssh'))
            stack.enter_context(patch.object(runner, 'admit_storage',
                side_effect=lambda plan, phase, output: admission_for(plan, phase)))
            upload = stack.enter_context(patch.object(runner.subprocess, 'run', side_effect=[
                subprocess.CompletedProcess([], 0), subprocess.TimeoutExpired('PRIVATE-SSH-ARGV', 300)]))
            verify = stack.enter_context(patch.object(runner, 'verify_prepared_remote'))
            private = stack.enter_context(redirect_stderr(io.StringIO()))
            with self.assertRaisesRegex(RuntimeError, 'iroha transfer timed out') as failure:
                runner.prepare_artifacts(args, record, result.read_bytes())
            self.assertIn('iroha-transfer.stderr', str(failure.exception))
            self.assertNotIn('PRIVATE-SSH-ARGV', str(failure.exception) + private.getvalue())
            self.assertEqual(upload.call_count, 2)
            verify.assert_not_called()

    def test_failed_stage_never_dispatches_apply(self):
        with tempfile.TemporaryDirectory() as directory:
            _, _, descriptor, result = local_inputs(directory)
            argv = cli_argv(descriptor, result, descriptor.parent/'attempt')[:-1] + ['--deploy', '--expected-signer', SIGNER]
            with patch.object(sys, 'argv', argv), \
                 patch.object(runner.subprocess, 'check_output', return_value='optimizations'), \
                 patch.object(runner.retry, 'validate_ssh'), \
                 patch.object(runner, 'signed_preparation_tree', return_value=TREE), \
                 patch.object(runner, 'prepare_artifacts', side_effect=RuntimeError('no transfer')), \
                 patch.object(runner.subprocess, 'run') as dispatch:
                with self.assertRaisesRegex(RuntimeError, 'no transfer'):
                    runner.main()
                dispatch.assert_not_called()

    def test_preparation_is_explicit_and_separate_from_apply_or_plan_only(self):
        with tempfile.TemporaryDirectory() as directory:
            _, _, descriptor, result = local_inputs(directory)
            args = cli_argv(descriptor, result, descriptor.parent/'output')
            for invalid in (args + ['--prepare-artifacts'],
                            [value for value in args if value != '--plan-only'] + ['--prepare-artifacts', '--failed-start-chain', '/unused']):
                with patch.object(sys, 'argv', invalid), patch.object(runner.subprocess, 'run') as remote, \
                     patch.object(runner.subprocess, 'check_output') as observation:
                    with self.assertRaisesRegex(RuntimeError, 'prepare-artifacts is separate'):
                        runner.main()
                    remote.assert_not_called(); observation.assert_not_called()
            clean = ['taira_update.py', '--prepare-artifacts', '--deployment', str(descriptor),
                '--prepared-result', str(result), '--expected-signer', SIGNER, '--operation', OPERATION,
                '--output', str(descriptor.parent/'prepared-output')]
            with patch.object(sys, 'argv', clean), redirect_stdout(io.StringIO()), \
                 patch.object(runner.subprocess, 'check_output', return_value='optimizations'), \
                 patch.object(runner.retry, 'validate_ssh', return_value=['approved']), \
                 patch.object(runner, 'signed_preparation_tree', return_value=TREE), \
                 patch.object(runner, 'prepare_artifacts', return_value={}) as prepare, \
                 patch.object(runner, 'make_plan') as plan, patch.object(runner, 'apply_plan') as apply:
                runner.main()
                prepare.assert_called_once(); plan.assert_not_called(); apply.assert_not_called()

    def test_verification_requires_all_exact_preprovisioned_artifacts_and_never_creates_missing_file(self):
        guest = fresh_guest()
        plan = plan_for()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            state = root/'deployment'; state.mkdir(mode=0o700)
            (state/'.deployment.lock').touch(mode=0o600)
            runtime = root/'runtime'; runtime.mkdir(mode=0o700)
            plan['deployment']['runtime_root'] = str(runtime)
            release = runtime/runner.release_name(plan); release.mkdir(mode=0o700)
            bins = release/'bin'; bins.mkdir(mode=0o700)
            for item in plan['artifacts']:
                with (bins/item['name']).open('wb') as out:
                    out.write(OVH_ELF)
                    out.truncate(item['size'])
                (bins/item['name']).chmod(0o755)
            guest.DEPLOYMENT_STATE_ROOT = state
            real_fstat = os.fstat
            def owned(fd):
                info=real_fstat(fd)
                return SimpleNamespace(st_mode=info.st_mode,st_uid=0,st_gid=0,
                    st_nlink=info.st_nlink,st_dev=info.st_dev,st_ino=info.st_ino,st_size=info.st_size)
            def stamp(path,directory=False):
                path=Path(path); info=path.lstat()
                if path.resolve()!=path or (not directory and info.st_nlink!=1):
                    raise RuntimeError('fixture public path custody differs')
                return [info.st_dev,info.st_ino,info.st_mode,0,0,info.st_nlink,
                        info.st_size,info.st_mtime_ns,info.st_ctime_ns]
            with patch.object(guest.os, 'geteuid', return_value=0), \
                 patch.object(guest.os, 'fstat', side_effect=owned), \
                 patch.object(guest, 'stamp', side_effect=stamp), \
                 patch.object(guest, 'native_digest', return_value='b'*64) as digest, \
                 redirect_stdout(io.StringIO()) as output:
                guest.verify_prepared_artifacts(plan)
                report=json.loads(output.getvalue())
                self.assertFalse(report['runtime_mutated'])
                self.assertEqual(digest.call_count, len(runner.UPDATE_NAMES))
                kagami=bins/'kagami'
                kagami.chmod(0o775)
                with self.assertRaisesRegex(RuntimeError,'custody differ'):
                    guest.verify_prepared_artifacts(plan)
                kagami.chmod(0o755)
                digest.return_value='f'*64
                with self.assertRaisesRegex(RuntimeError,'bytes or custody differ'):
                    guest.verify_prepared_artifacts(plan)
                digest.return_value='b'*64
                kagami.unlink()
                with self.assertRaises(FileNotFoundError): guest.verify_prepared_artifacts(plan)
                self.assertFalse(kagami.exists())


class RetainedKuraEvidenceTests(unittest.TestCase):
    """Only the public 2536 predecessor pins are real. Receipts and stamps stay in memory."""
    def setUp(self):
        self.plan = plan_for(value=current_deployment())
        self.d = d = self.plan['deployment']
        d['network_id'] = self.plan['network_id'] = 'hash:2536F59628AD89451C8B54A43AD37D59C7A002381D38041A682624624FFAEE5B#21F5'
        commit = 'ffabf65e9a909f73d8d4c4fc6b230695ca48f27d'
        op = 'update-ae5e0ac86c9a4013859513cd82bc457f'
        d['current'].update(commit=commit, attempt_name=op,
            local_plan_sha256='a145e2c5fc40fa7e13a48b6fe148f0c0d57d006a3aa6084bbbf3b9e69ad46699',
            daemon=f"{d['runtime_root']}/release-{commit}-{op}/bin/iroha3d_taira")
        self.guest = fresh_guest()
        self.pins = self.guest.retained_kura_pins(d)
        identity = dict(commit=commit, network_id=d['network_id'])
        self.stamps, self.records = {}, {
            'intent.json': dict(identity, operation=op, schema=d['current']['plan_schema'],
                                deployment=copy.deepcopy(d), units=[dict(role=r) for r in d['roles']]),
            'result.json': dict(identity, schema=d['current']['result_schema'], runtime_update_complete=True,
                                state_preserved=True, retained_native_state_verified=True),
            'after.json': [],
        }
        for stage in ('prepared', 'installed'):
            self.records['config-retirement-' + stage + '.json'] = dict(
                schema=f'taira.validator-config-retirement.{stage}.v1', operation=op,
                source_commit=commit, network_id=d['network_id'], rows=[])
        for i, role in enumerate(d['roles']):
            path = Path(d['config_root']) / role / 'releases' / d['config_release'] / 'config' / d['config_filename']
            old = [1, i+1, stat.S_IFREG | 0o600, 0, 0, 1, 120, 5, 6]
            staged = [1, i+9, *old[2:]]
            final = old if i == 0 else [*staged[:-1], 8]
            self.stamps[path] = final.copy()
            self.records['after.json'].append(dict(role=role, public=identity, config_stamp=final.copy()))
            common = dict(role=role, source_path=str(path),
                          staged_path=str(path.with_name(f'.{path.name}.{op}.retirement-next')),
                          original_path=str(path.with_name(f'.{path.name}.{op}.retirement-original')),
                          before_stamp=old, staged_stamp=staged, changed=i != 0,
                          source_sha256='1'*64, output_sha256=('1' if i == 0 else '2')*64)
            self.records['config-retirement-prepared.json']['rows'].append(copy.deepcopy(common))
            self.records['config-retirement-installed.json']['rows'].append(dict(common, installed_stamp=final))
        self.free = 16 * 1024**3
        capacity = self.guest.load_capacity(self.plan, CAPACITY_SOURCE)
        capacity['inspect_filesystem'] = lambda p: dict(
            device=1, anchor=str(p), fragment_bytes=4096, available_bytes=self.free,
            available_inodes=100000)
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.object(self.guest, 'load_capacity', return_value=capacity))
        stack.enter_context(patch.object(self.guest, 'stamp', side_effect=self.stamp))
        self.reader = stack.enter_context(patch.object(
            self.guest, 'retained_public_record', side_effect=self.record))

    def stamp(self, path, directory=False):
        return [] if directory else self.stamps[path]

    def record(self, directory, name, digest):
        self.assertEqual(digest, self.pins[name])
        self.assertEqual(directory, Path(self.d['runtime_root']) / self.d['current']['attempt_name'])
        return self.records[name]

    def test_zero_growth_keeps_all_paths_headroom_and_replay(self):
        for phase in ('prepare', 'apply'):
            plan = dict(self.plan)
            if phase == 'prepare':
                plan['schema'] = 'taira.update-artifact-preparation.v1'
            admission = self.guest.storage_capacity(plan, CAPACITY_SOURCE, phase)
            self.assertEqual(admission['retained_kura_sha256'], self.pins)
            growth = runner.validate_kura_growth(plan, admission)
            self.assertEqual(len(growth), 4)
            self.assertTrue(all(r['bytes'] == 0 for r in growth))
            self.assertEqual(len(set(r['path'] for r in growth)), 4)
            self.assertTrue(any(row['bytes'] >= 2*1024**3 and row['label'] == 'guest filesystem headroom'
                                for row in admission['guest_plan']['allocations']))
            del admission['retained_kura_sha256']
            with self.assertRaisesRegex(RuntimeError, 'proof differs'):
                runner.validate_kura_growth(plan, admission)
        self.assertEqual(self.reader.call_count, 10)
        replay = {Path('storage/ledger'): [1, 1, stat.S_IFREG, 0, 0, 1, 8*1024**3]}
        with self.assertRaisesRegex(RuntimeError, 'insufficient guest capacity'):
            self.guest.storage_capacity(self.plan, CAPACITY_SOURCE, 'apply', replay=replay)
        self.free = 2*1024**3
        with self.assertRaisesRegex(RuntimeError, 'insufficient guest capacity'):
            self.guest.storage_capacity(self.plan, CAPACITY_SOURCE, 'prepare')

    def test_different_predecessors_keep_full_growth(self):
        for entry, key in [(self.d, 'network_id'), (self.d['current'], 'commit'),
                           (self.d['current'], 'kind'), (self.d['current'], 'attempt_name')]:
            with patch.dict(entry, {key: 'different'}):
                self.assertIsNone(self.guest.verify_retained_kura(self.d))
                with self.assertRaisesRegex(RuntimeError, 'insufficient guest capacity'):
                    self.guest.storage_capacity(self.plan, CAPACITY_SOURCE, 'prepare')
                with self.assertRaisesRegex(RuntimeError, 'unexpected retained Kura evidence'):
                    self.guest.kura_growth_allocations(self.plan, verified=self.pins)
        self.reader.assert_not_called()

    def test_exact_predecessor_refuses_inconsistent_proofs_or_metadata(self):
        installed = self.records['config-retirement-installed.json']
        prepared = self.records['config-retirement-prepared.json']
        after = self.records['after.json']
        for target, field, bad in [
                (self.d['current'], 'local_plan_sha256', '0'*64),
                (self.d, 'state_root', '/wrong'),
                (self.records['result.json'], 'state_preserved', False),
                (installed, 'source_commit', '0'*40), (prepared, 'operation', 'wrong'),
                (installed, 'rows', installed['rows'][::-1]),
                (installed['rows'][0], 'installed_stamp', after[1]['config_stamp']),
                (prepared['rows'][1], 'source_path', '/wrong'),
                (after[2], 'role', after[1]['role']), (after[3], 'public', dict(commit='wrong')),
                (self.stamps, next(iter(self.stamps)), [1]*9)]:
            with self.subTest(field=field), patch.dict(target, {field: bad}), self.assertRaises(RuntimeError):
                self.guest.verify_retained_kura(self.d)
        real = fresh_guest()
        with patch.object(real, 'stamp', return_value=[1, 1, 1, 1, 1, 1, 2]), \
             patch.object(Path, 'read_bytes', return_value=b'{}'), self.assertRaisesRegex(RuntimeError, 'digest'):
            real.verify_retained_kura(self.d)

    def test_generated_transfer_rechecks_receipts_and_current_stamps_under_lock(self):
        admission = self.guest.storage_capacity(self.plan, CAPACITY_SOURCE, 'prepare')
        source = runner.transfer_code('iroha3d_taira', True, self.plan, admission)
        guard = runner.transfer_kura_check(self.plan)
        self.assertLess(source.index('fcntl.flock('), source.index(guard))
        self.assertLess(source.index(guard), source.index('capacity_source='))
        self.assertLess(len(runner.retry.ovh_validator_command(source).encode()), 128*1024)
        # Run just the generated verifier. Keep all filesystem and receipt inputs synthetic.
        tree = ast.parse(guard)
        namespace = {'Path': Path, 'stat': stat}
        exec(compile(ast.Module(body=tree.body[:-1], type_ignores=[]), '<helpers>', 'exec'), namespace)
        namespace.update(stamp=self.stamp, retained_public_record=self.record)
        verify = compile(ast.Module(body=tree.body[-1:], type_ignores=[]), '<recheck>', 'exec')
        exec(verify, namespace)
        self.stamps[next(iter(self.stamps))][-1] += 1
        with self.assertRaisesRegex(RuntimeError, 'installed configuration differs'):
            exec(verify, namespace)


class StorageAdmissionTests(unittest.TestCase):
    def setUp(self):
        self.plan = plan_for(value=current_deployment())

    def test_only_typed_pre_stop_decision_gets_a_distinct_unsuccessful_status(self):
        import taira_constants
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            build_path = root / 'build.json'
            build_path.write_text(json.dumps(fixture()[0]))
            record = dict(self.plan['deployment'], network_id=taira_constants.NETWORK_ID)
            plan = dict(self.plan, deployment=record, network_id=record['network_id'],
                        build_result_path=str(build_path), build_result_sha256=runner.sha(build_path.read_bytes()))
            plan_path = root / 'plan.json'
            plan_path.write_text(json.dumps(plan))
            args = SimpleNamespace(plan=plan_path, plan_sha256=runner.sha(plan_path.read_bytes()))
            report = dict(schema='taira.replay-decision.v1', decision='incompatible', reason=guest.HISTORY_CONFLICT,
                          network_id=plan['network_id'], commit=plan['commit'], operation=plan['operation'],
                          deployment_sha256=guest.deployment_digest(record),
                          tips=[dict(role=r, kura_tip=dict(height=200, hash='b'*64)) for r in record['roles']])

            def child(argv, **kwargs):
                kwargs['stdout'].write(json.dumps(report).encode())
                return subprocess.CompletedProcess(argv, 0)

            with patch.object(runner, 'retained_artifacts'), patch.object(runner.retry, 'validate_ssh'), \
                 patch.object(runner, 'admit_storage'), patch.object(runner, 'verify_prepared_remote'), \
                 patch.object(runner.subprocess, 'run', side_effect=child), redirect_stderr(io.StringIO()):
                args.output = root / 'valid'
                with self.assertRaises(SystemExit) as stopped:
                    runner.apply_plan(args)
                self.assertEqual(stopped.exception.code, runner.INCOMPATIBLE_EXIT)
                self.assertFalse((args.output / 'next-deployment.json').exists())
                self.assertEqual(json.loads((args.output / 'stdout.json').read_bytes()), report)
                args.output = root / 'invalid'
                report['reason'] = 'transport_timeout'
                with self.assertRaisesRegex(RuntimeError, 'invalid Taira incompatibility'):
                    runner.apply_plan(args)
                self.assertFalse((args.output / 'next-deployment.json').exists())

    @staticmethod
    def filesystem(path, *, device=1, free=32 * 1024**3):
        return dict(device=device, anchor=str(path), fragment_bytes=4096,
                    available_bytes=free, available_inodes=100000)

    def test_ovh_only_same_host_and_both_routes_are_pinned(self):
        for key in ('provider', 'guest_ssh', 'edge_ssh'):
            value = deployment()
            del value[key]
            with self.subTest(missing=key), patch.object(runner.retry, 'validate_ssh') as ssh:
                with self.assertRaisesRegex(RuntimeError, 'deployment fields differ'):
                    runner.validate_deployment(value)
                ssh.assert_not_called()
        for change in ({'provider': 'macstadium-dublin'}, {'backing_path': '/old'},
                       {'backing_ssh': deployment()['edge_ssh']}):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                runner.validate_deployment(dict(deployment(), **change))
        value = deployment()
        with patch.object(runner.retry, 'validate_ssh', side_effect=[['guest'], RuntimeError('edge pin changed')]) as ssh:
            with self.assertRaisesRegex(RuntimeError, 'edge pin changed'):
                runner.validate_deployment(value)
        self.assertEqual(ssh.call_args.args, (value['edge_ssh'],))
        for role, destination in [('edge_ssh','root@ovh.test'), ('edge_ssh','edge@elsewhere'),
                                  ('guest_ssh','other@ovh.test')]:
            value = deployment()
            value[role]['argv'][-2] = destination
            with patch.object(runner.retry, 'validate_ssh'), self.assertRaises(runner.retry.RetryError):
                runner.validate_deployment(value)

    def test_foreign_host_is_rejected_before_any_update_lock(self):
        for provider, system, machine, uid in [('macstadium-dublin','Linux','x86_64',0),
                ('ovh','Darwin','x86_64',0), ('ovh','Linux','aarch64',0), ('ovh','Linux','x86_64',501)]:
            worker = fresh_guest()
            worker.platform = SimpleNamespace(system=lambda: system, machine=lambda: machine)
            self.plan['deployment']['provider'] = provider
            with patch.object(worker.os, 'geteuid', return_value=uid), patch.object(worker, 'stamp') as stamp, \
                 self.assertRaisesRegex(RuntimeError, 'OVH root'):
                worker.apply_locked(self.plan, CAPACITY_SOURCE)
            stamp.assert_not_called()

    def test_local_binary_requires_x86_64_executable_even_when_digest_matches(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory).resolve() / 'iroha'
            for header in (OVH_ELF, ARM_ELF, bytes(20), OVH_ELF[:17]):
                binary.write_bytes(header)
                binary.chmod(0o500)
                row = dict(path=str(binary), sha256=runner.sha(header), size=len(header))
                if header == OVH_ELF:
                    self.assertEqual(runner.retained_artifacts([row]), [(row, binary)])
                else:
                    with self.assertRaisesRegex(RuntimeError, 'x86_64 Linux executable'):
                        runner.retained_artifacts([row])
                binary.unlink()

    def test_actual_artifacts_and_each_guest_filesystem_are_charged_once(self):
        prepared = admission_for(self.plan)
        rows = prepared['guest_plan']['allocations']
        self.assertEqual(sum(row['label'] == 'guest filesystem headroom' for row in rows), 1)
        for artifact in self.plan['artifacts']:
            row = next(row for row in rows if row['label'] == 'candidate artifact ' + artifact['name'])
            self.assertEqual(row['bytes'], artifact['size'] + 4095 + 4096)
        shared = admission_for(self.plan, 'apply')
        self.assertEqual(sum(row['label'] == 'guest filesystem headroom'
                             for row in shared['guest_plan']['allocations']), 1)
        self.assertFalse(any(row['label'].startswith('candidate artifact')
                             for row in shared['guest_plan']['allocations']))
        paths = (self.plan['deployment']['runtime_root'],
                 '/etc/systemd/system', self.plan['deployment']['state_root'], self.plan['deployment']['config_root'],
                 *(row['path'] for row in runner.kura_growth_allocations(self.plan)))
        separate = admission_for(self.plan, 'apply', inspect=lambda path:
                                 self.filesystem(path, device=paths.index(str(path)) + 1))
        self.assertEqual(len(separate['guest_capacity']['filesystems']), len(paths))
        self.assertEqual(sum(row['label'] == 'guest filesystem headroom'
                             for row in separate['guest_plan']['allocations']), len(paths))

    def test_kura_growth_once_per_seat_for_both_layouts_and_preparation_envelope(self):
        for layout in ('storage/kura', 'storage'):
            deployment = dict(self.plan['deployment'], kura_hash_journal=layout + '/blocks/canonical/blocks.hashes')
            expected = [dict(path=f'{DATA}/var/lib/taira/{role}/{layout}/blocks/canonical',
                             label='Kura growth ' + role, bytes=4 * 1024**3, inodes=0)
                        for role in deployment['roles']]
            for phase, schema in (('prepare', 'taira.update-artifact-preparation.v1'),
                                  ('prepare', self.plan['schema']), ('apply', self.plan['schema'])):
                with self.subTest(layout=layout, phase=phase, schema=schema):
                    plan = dict(self.plan, schema=schema, deployment=deployment)
                    admission = admission_for(plan, phase)
                    self.assertEqual([row for row in admission['guest_plan']['allocations']
                                      if row['label'].startswith('Kura growth ')], expected)
                    self.assertFalse(admission['guest_capacity']['reservation_created'])
                    runner.validate_kura_growth(plan, admission)

    def test_kura_growth_and_headroom_must_fit_each_real_filesystem(self):
        devices = {row['path']: index for index, row in
                   enumerate(runner.kura_growth_allocations(self.plan), start=2)}
        for phase in ('prepare', 'apply'):
            for shared, threshold in ((True, 18 * 1024**3), (False, 6 * 1024**3)):
                def inspect(path):
                    if str(path) in devices:
                        return self.filesystem(path, device=2 if shared else devices[str(path)], free=free)
                    return self.filesystem(path)

                with self.subTest(phase=phase, shared=shared):
                    free = threshold
                    admission_for(self.plan, phase, inspect=inspect)
                    free -= 1
                    with self.assertRaisesRegex(RuntimeError, 'insufficient guest capacity before ' + phase):
                        admission_for(self.plan, phase, inspect=inspect)
            with self.assertRaisesRegex(RuntimeError, 'canonical Kura directory unavailable'):
                admission_for(self.plan, phase, inspect=lambda path:
                              dict(self.filesystem(path), anchor=str(path.parent)))

    def test_kura_growth_refuses_misplaced_allowance_even_with_surplus_capacity(self):
        for fault in ('missing', 'wrong_path', 'wrong_device', 'duplicate'):
            admission = admission_for(self.plan)
            rows = admission['guest_plan']['allocations']
            row = next(row for row in rows if row['label'].startswith('Kura growth '))
            if fault == 'missing':
                rows.remove(row)
                rows[0]['bytes'] += row['bytes']
            elif fault == 'wrong_path':
                row['path'] = self.plan['deployment']['state_root']
            elif fault == 'wrong_device':
                admission['guest_filesystems'][row['path']]['device'] += 1
            else:
                rows.append(row)
            with self.subTest(fault=fault), patch.object(runner, 'storage_remote', return_value=admission):
                with self.assertRaisesRegex(RuntimeError, 'Kura growth allocation'):
                    runner.admit_storage(self.plan, 'prepare', Path('/unused'))
                with self.assertRaisesRegex(RuntimeError, 'Kura growth allocation'):
                    runner.transfer_code('iroha', False, self.plan, admission)

    def test_kura_mount_swap_preserving_device_set_is_rejected(self):
        first, second = (row['path'] for row in runner.kura_growth_allocations(self.plan)[:2])
        probes = {first: iter((2, 3, 2)), second: iter((3, 2, 3))}

        def inspect(path):
            device = next(probes[str(path)]) if str(path) in probes else 1
            return self.filesystem(path, device=device)

        with self.assertRaisesRegex(RuntimeError, 'filesystems changed'):
            admission_for(self.plan, 'apply', inspect=inspect)

    def test_full_state_filesystem_and_inode_exhaustion_refuse_despite_free_runtime(self):
        def inspect(path):
            state = str(path) == self.plan['deployment']['state_root']
            return self.filesystem(path, device=2 if state else 1, free=113 * 1024**2 if state else 32 * 1024**3)
        with self.assertRaisesRegex(RuntimeError, 'insufficient guest capacity before apply'):
            admission_for(self.plan, 'apply', inspect=inspect)
        with self.assertRaisesRegex(RuntimeError, 'inodes'):
            admission_for(self.plan, inspect=lambda path:
                          dict(self.filesystem(path), available_inodes=0))

    def test_changed_capacity_source_and_filesystem_are_rejected(self):
        observer = fresh_guest()
        with self.assertRaisesRegex(RuntimeError, 'capacity checker changed'):
            observer.storage_capacity(self.plan, CAPACITY_SOURCE + b'\n', 'prepare')
        calls = [0]
        def inspect(path):
            calls[0] += 1
            return self.filesystem(path, device=1 if calls[0] == 1 else 2)
        with self.assertRaisesRegex(RuntimeError, 'filesystems changed'):
            admission_for(self.plan, inspect=inspect)

    def test_capacity_contacts_only_the_validator_route_and_retains_full_reserve(self):
        admission = admission_for(self.plan)
        with patch.object(runner, 'storage_remote', return_value=admission) as remote:
            self.assertEqual(runner.admit_storage(self.plan, 'prepare', Path('/unused')), admission)
            self.assertEqual(remote.call_count, 1)
            self.assertIs(remote.call_args.args[0], self.plan['deployment']['guest_ssh'])
            self.assertEqual(remote.call_args.args[3], 'guest-capacity-prepare')
        for cause in ('full', 'reserve', 'errors'):
            observation = copy.deepcopy(admission)
            if cause == 'reserve':
                observation['guest_plan']['allocations'] = []
            elif cause == 'full':
                observation['guest_capacity']['passed'] = False
            else:
                observation['guest_capacity']['errors'] = ['inconsistent capacity']
            with self.subTest(cause=cause), patch.object(runner, 'storage_remote', return_value=observation):
                with self.assertRaisesRegex(RuntimeError, 'storage admission'):
                    runner.admit_storage(self.plan, 'prepare', Path('/unused'))

    def test_preparation_uses_existing_coordination_root_under_locked_probe(self):
        observer = fresh_guest()
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory).resolve() / 'deployment'
            state.mkdir(mode=0o700)
            events = []
            @__import__('contextlib').contextmanager
            def held(plan):
                self.assertEqual(plan, self.plan)
                self.assertTrue(state.is_dir())
                self.assertEqual(stat.S_IMODE(state.stat().st_mode), 0o700)
                events.append('locked')
                yield
                events.append('unlocked')
            def probe(*args):
                self.assertEqual(events, ['locked'])
                return {'fixture': True}
            with patch.object(observer, 'DEPLOYMENT_STATE_ROOT', state), \
                 patch.object(observer, 'stamp') as stamp, \
                 patch.object(observer, 'deployment_locks', held), \
                 patch.object(observer, 'storage_capacity', side_effect=probe), redirect_stdout(io.StringIO()):
                observer.storage_capacity_locked(dict(plan=self.plan, phase='prepare',
                    capacity_source=base64.b64encode(CAPACITY_SOURCE).decode()))
            self.assertEqual(events, ['locked', 'unlocked'])
            stamp.assert_not_called()
            self.assertEqual(list(state.iterdir()), [])

    def test_storage_refusal_prevents_apply_guest_dispatch(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            build, _ = fixture()
            raw_build = json.dumps(build).encode()
            build_path = root / 'build.json'
            build_path.write_bytes(raw_build)
            plan = dict(self.plan, build_result_path=str(build_path),
                        build_result_sha256=runner.sha(raw_build))
            plan_path = root / 'plan.json'
            raw_plan = json.dumps(plan).encode()
            plan_path.write_bytes(raw_plan)
            args = SimpleNamespace(plan=plan_path, plan_sha256=runner.sha(raw_plan),
                                   output=root / 'attempt')
            with patch.object(runner, 'retained_artifacts'), \
                 patch.object(runner.retry, 'validate_ssh', return_value=['pinned']), \
                 patch.object(runner, 'admit_storage', side_effect=RuntimeError('full OVH host')) as admit, \
                 patch.object(runner.subprocess, 'run') as dispatch, \
                 patch.object(runner, 'verify_prepared_remote') as verify:
                with self.assertRaisesRegex(RuntimeError, 'full OVH host'):
                    runner.apply_plan(args)
            self.assertEqual(admit.call_args.args[1], 'apply')
            dispatch.assert_not_called(); verify.assert_not_called()

    def test_guest_apply_heartbeat_keeps_one_timeout_bound_submission_and_private_output(self):
        for timeout in (False, True):
            with self.subTest(timeout=timeout), tempfile.TemporaryDirectory() as directory:
                root = Path(directory).resolve()
                build, _ = fixture()
                raw_build = json.dumps(build).encode()
                build_path = root / 'build.json'
                build_path.write_bytes(raw_build)
                plan = dict(self.plan, build_result_path=str(build_path),
                            build_result_sha256=runner.sha(raw_build))
                plan_path = root / 'plan.json'
                raw_plan = json.dumps(plan).encode()
                plan_path.write_bytes(raw_plan)
                args = SimpleNamespace(plan=plan_path, plan_sha256=runner.sha(raw_plan),
                                       output=root / 'attempt')
                heartbeat_seen = threading.Event()
                private = io.StringIO()
                original_progress = runner.guest_progress

                def progress(*values, **fields):
                    original_progress(*values, **fields)
                    if values[2] == 'running':
                        heartbeat_seen.set()

                def child(argv, **kwargs):
                    self.assertEqual(argv, self.plan['deployment']['guest_ssh']['argv'])
                    self.assertEqual(kwargs['timeout'], runner.GUEST_OPERATION_TIMEOUT_SECONDS)
                    self.assertEqual(kwargs['input'][:len(GUEST_FILE.read_bytes())],
                                     GUEST_FILE.read_bytes())
                    kwargs['stderr'].write(b'private-secret\n')
                    self.assertTrue(heartbeat_seen.wait(2), 'heartbeat did not fire while guest was running')
                    if timeout:
                        raise subprocess.TimeoutExpired(argv, kwargs['timeout'])
                    return subprocess.CompletedProcess(argv, 17)

                with patch.object(runner, 'retained_artifacts'), \
                     patch.object(runner.retry, 'validate_ssh', return_value=['pinned']), \
                     patch.object(runner, 'admit_storage'), \
                     patch.object(runner, 'verify_prepared_remote'), \
                     patch.object(runner, 'GUEST_PROGRESS_SECONDS', 0.01), \
                     patch.object(runner, 'guest_progress', side_effect=progress), \
                     patch.object(runner.subprocess, 'run', side_effect=child) as dispatch, \
                     redirect_stderr(private):
                    with self.assertRaises(subprocess.TimeoutExpired if timeout else RuntimeError):
                        runner.apply_plan(args)
                self.assertEqual(dispatch.call_count, 1)
                events = [json.loads(line) for line in private.getvalue().splitlines()]
                self.assertEqual(events[0]['status'], 'started')
                self.assertTrue(any(row['status'] == 'running' for row in events))
                self.assertEqual(events[-1]['status'], 'failed')
                self.assertEqual(events[-1]['private_log'], str(args.output))
                self.assertEqual(events[-1].get('error_type') if timeout else events[-1].get('exit_code'),
                                 'TimeoutExpired' if timeout else 17)
                self.assertNotIn('private-secret', private.getvalue())
                self.assertEqual((args.output / 'stderr.log').read_bytes(), b'private-secret\n')
                self.assertEqual(stat.S_IMODE((args.output / 'stderr.log').stat().st_mode), 0o600)
                if timeout:
                    self.assertFalse((args.output / 'exit.json').exists())
                else:
                    self.assertEqual(json.loads((args.output / 'exit.json').read_bytes()),
                                     {'exit_code': 17})

    def test_storage_refusal_prevents_artifact_transfer(self):
        with tempfile.TemporaryDirectory() as directory:
            build, _ = fixture()
            args = SimpleNamespace(operation=OPERATION, output=Path(directory) / 'attempt',
                                   prepared_result=Path(directory) / 'build.json')
            with patch.object(runner, 'retained_artifacts', return_value=[]), \
                 patch.object(runner.retry, 'validate_ssh', return_value=['pinned']), \
                 patch.object(runner, 'admit_storage', side_effect=RuntimeError('full OVH host')) as admit, \
                 patch.object(runner.subprocess, 'run') as transfer, \
                 patch.object(runner, 'verify_prepared_remote') as verify:
                with self.assertRaisesRegex(RuntimeError, 'full OVH host'):
                    runner.prepare_artifacts(args, deployment(), json.dumps(build).encode())
            self.assertEqual(admit.call_args.args[1], 'prepare')
            transfer.assert_not_called(); verify.assert_not_called()

    def test_apply_capacity_refusal_precedes_attempt_and_runtime_mutations(self):
        observer = fresh_guest()
        with patch.object(observer.os, 'geteuid', return_value=0), \
             patch.object(observer, 'storage_capacity', side_effect=RuntimeError('full guest')), \
             patch.object(observer, 'retained_attempt') as retained, \
             patch.object(observer, 'write_new') as write, \
             patch.object(observer, 'command') as native:
            with self.assertRaisesRegex(RuntimeError, 'full guest'):
                observer.apply(self.plan, CAPACITY_SOURCE)
        retained.assert_not_called(); write.assert_not_called(); native.assert_not_called()

    def test_transfer_rechecks_capacity_under_lock_before_any_artifact_write(self):
        admission = admission_for(self.plan)
        tree = ast.parse(runner.transfer_code('iroha', False, self.plan, admission))
        source = ast.unparse(tree)
        self.assertLess(source.index('fcntl.flock('), source.index("capacity['evaluate']("))
        self.assertLess(source.index("capacity['evaluate']("), source.index('release = base'))
        # Execute the real generated capacity statements with the actual checker,
        # forcing statvfs to report exhaustion before any transfer statements run.
        begin = next(index for index, item in enumerate(tree.body)
                     if isinstance(item, ast.Assign) and isinstance(item.targets[0], ast.Name)
                     and item.targets[0].id == 'capacity_source')
        end = next(index for index, item in enumerate(tree.body)
                   if isinstance(item, ast.Expr) and isinstance(item.value, ast.Call)
                   and ast.unparse(item.value.func) == 'os.set_inheritable')
        probe = ast.Module(body=tree.body[begin:end], type_ignores=[])
        with tempfile.TemporaryDirectory() as directory:
            local = Path(directory).resolve()
            local_plan = copy.deepcopy(self.plan)
            local_plan['deployment']['runtime_root'] = str(local)
            local_plan['deployment']['state_root'] = str(local / 'state')
            for row in runner.kura_growth_allocations(local_plan):
                Path(row['path']).mkdir(parents=True)
            local_admission = admission_for(local_plan, inspect=lambda path:
                dict(self.filesystem(path), device=local.stat().st_dev))
            local_tree = ast.parse(runner.transfer_code('iroha', False, local_plan, local_admission))
            probe.body = local_tree.body[begin:end]
            exhausted = SimpleNamespace(f_frsize=4096, f_bsize=4096, f_bavail=0, f_favail=100000)
            with patch.object(os, 'fstatvfs', return_value=exhausted):
                with self.assertRaisesRegex(AssertionError, 'insufficient guest capacity before artifact transfer'):
                    exec(compile(probe, '<actual-transfer-capacity>', 'exec'),
                         {'base64': base64, 'hashlib': __import__('hashlib'), 'Path': Path})
        # Only the completed daemon allocation is removed on the second transfer.
        self.assertNotIn("'candidate artifact iroha3d_taira'", source)
        self.assertIn("'candidate artifact iroha'", source)
        self.assertIn("'candidate artifact kagami'", source)
        self.assertIn("'candidate artifact sorafs-node'", source)


class EdgeRecordAuthoringTests(unittest.TestCase):
    def authoring_inputs(self, directory):
        root = Path(directory).resolve()
        value = deployment()
        route = value.pop('edge_ssh')
        source = root / 'source.json'
        # Preserve original whitespace too, not just decoded semantic identity.
        raw = (json.dumps(value, indent=2) + '\n').encode()
        source.write_bytes(raw)
        route_path = root / 'route.json'
        route_path.write_text(json.dumps(route))
        return SimpleNamespace(deployment=source, edge_route=route_path,
                               output=root / 'bound.json'), raw, value, route

    def test_local_authoring_preserves_source_and_publishes_only_validated_current_schema(self):
        with tempfile.TemporaryDirectory() as directory:
            args, raw, value, route = self.authoring_inputs(directory)
            output = io.StringIO()
            with patch.object(runner.retry, 'validate_ssh') as pins, \
                 patch.object(runner.subprocess, 'run') as remote, redirect_stdout(output):
                runner.bind_edge_route(args)
            self.assertEqual(pins.call_args_list, [unittest.mock.call(value['guest_ssh']),
                                                   unittest.mock.call(route)])
            remote.assert_not_called()
            self.assertEqual(args.deployment.read_bytes(), raw)
            self.assertEqual(json.loads(args.output.read_bytes()), dict(value, edge_ssh=route))
            self.assertEqual(stat.S_IMODE(args.output.stat().st_mode), 0o600)
            self.assertEqual(json.loads(output.getvalue()), {'deployment': str(args.output),
                'source_sha256': runner.sha(raw), 'host_contacted': False, 'runtime_mutated': False})

    def test_pin_failure_partial_binding_unknown_fields_and_overwrites_are_refused(self):
        for mutation in ('pin', 'partial', 'bound', 'unknown', 'existing', 'source', 'symlink'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                args, raw, value, route = self.authoring_inputs(directory)
                if mutation == 'partial': value['backing_path'] = '/old'
                if mutation == 'bound': value.update(edge_ssh=route)
                if mutation == 'unknown': value['surprise'] = True
                if mutation in ('partial', 'bound', 'unknown'):
                    raw = json.dumps(value).encode(); args.deployment.write_bytes(raw)
                if mutation == 'existing': args.output.write_bytes(b'retained')
                if mutation == 'source': args.output = args.deployment
                if mutation == 'symlink': args.output.symlink_to(args.deployment)
                before = args.output.read_bytes() if args.output.exists() else None
                with patch.object(runner.retry, 'validate_ssh',
                                  side_effect=RuntimeError('pin changed') if mutation == 'pin' else None), \
                     patch.object(runner.subprocess, 'run') as remote:
                    with self.assertRaises((RuntimeError, FileExistsError)):
                        runner.bind_edge_route(args)
                remote.assert_not_called()
                self.assertEqual(args.deployment.read_bytes(), raw)
                if before is not None: self.assertEqual(args.output.read_bytes(), before)
                else: self.assertFalse(args.output.exists())

    def test_cli_dispatch_is_explicit_local_and_disallows_update_options(self):
        with tempfile.TemporaryDirectory() as directory:
            args, _, _, _ = self.authoring_inputs(directory)
            argv = ['taira_update.py', '--bind-edge-route', '--deployment', str(args.deployment),
                    '--edge-route', str(args.edge_route),
                    '--output', str(args.output)]
            with patch.object(sys, 'argv', argv), \
                 patch.object(runner.subprocess, 'check_output', return_value='optimizations\n'), \
                 patch.object(runner, 'bind_edge_route') as author, \
                 patch.object(runner.subprocess, 'run') as remote:
                runner.main()
            author.assert_called_once(); remote.assert_not_called()
            for extra in (['--operation', OPERATION], ['--plan-only'], ['--prepare-artifacts'],
                          ['--prepared-result', '/unused/build.json']):
                with self.subTest(extra=extra), patch.object(sys, 'argv', argv + extra), \
                     patch.object(runner, 'bind_edge_route') as author:
                    with self.assertRaisesRegex(RuntimeError, 'edge authoring requires only|choose one action'):
                        runner.main()
                author.assert_not_called()


class NativeReplayTokenBoundaryTests(unittest.TestCase):
    @staticmethod
    def events(error='error=NativeExecutionReplayRequired', separator=' ', suffix='', height_separator=' '):
        return [
            {'time_us': 1, 'message': 'Failed to load state snapshot' + separator + error + suffix},
            {'time_us': 2, 'message': 'Kura retains the configured-primary replay floor; rebuilding state from blocks'},
            {'time_us': 3, 'message': 'Sumeragi rebuilt the state from genesis and Kura' + height_separator + 'height=146'},
        ]

    def test_full_prefix_receipt_cannot_also_claim_a_strict_snapshot(self):
        guest = fresh_guest()
        tip = {'height': 146, 'hash': 'a' * 64}
        stopped = {'role': 'seat', 'checkpoint_height': 145, 'kura_tip': tip}
        receipt = dict(role='seat', native_strict_checkpoint_verified=False,
                       native_authenticated_kura_replay_verified=True,
                       proof_kind='native_authenticated_kura_replay', retained_kura_tip=tip,
                       source_commit='b' * 40, network_id='network', restored_height=146,
                       events=self.events())
        def check(record):
            return guest.require_retained_restore_proof(record, stopped, source='b' * 40,
                                                       network='network', allow_authenticated_replay=True)
        self.assertFalse(check(receipt))
        for extra in ({'strict_snapshot_height': 145}, {'invocation_id': 'c' * 32}):
            with self.subTest(extra=extra), self.assertRaisesRegex(RuntimeError, 'cannot claim'):
                check(receipt | extra)

    def test_every_rust_unicode_whitespace_boundary_and_suffix_is_accepted(self):
        guest = fresh_guest()
        spaces = ' \t\n\r\v\f\u0085\u00a0\u1680' + ''.join(chr(n) for n in range(0x2000, 0x200b)) + '\u2028\u2029\u202f\u205f\u3000'
        for value in spaces:
            with self.subTest(codepoint=ord(value)):
                self.assertEqual(guest.authenticated_kura_replay_height(self.events(separator=value, suffix=value, height_separator=value)), 146)

    def test_prefixed_quoted_extended_or_nonfinal_error_tokens_are_rejected(self):
        guest = fresh_guest()
        for error in ['other:error=NativeExecutionReplayRequired', 'xerror=NativeExecutionReplayRequired',
                      '"error=NativeExecutionReplayRequired"', 'error=NativeExecutionReplayRequired.extra',
                      'error=NativeExecutionReplayRequired trailing=1']:
            with self.subTest(error=error), self.assertRaises(RuntimeError):
                guest.authenticated_kura_replay_height(self.events(error=error))

    def test_python_only_c0_spaces_and_bom_are_not_rust_boundaries(self):
        guest = fresh_guest()
        for value in ['\x1c', '\x1d', '\x1e', '\x1f', '\ufeff', '\u200b']:
            for selection in ['separator', 'suffix', 'height_separator']:
                with self.subTest(codepoint=ord(value), selection=selection), self.assertRaises(RuntimeError):
                    guest.authenticated_kura_replay_height(self.events(**{selection: value}))

    def test_exact_token_and_existing_order_and_positive_height_guards_remain(self):
        guest = fresh_guest()
        self.assertTrue(guest.native_replay_required_error('error=NativeExecutionReplayRequired'))
        self.assertFalse(guest.native_replay_required_error(''))
        for mutation in ['order', 'zero-height', 'duplicate-height']:
            events = self.events()
            if mutation == 'order': events[1]['time_us'] = 4
            if mutation == 'zero-height': events[2]['message'] = events[2]['message'].replace('height=146', 'height=0')
            if mutation == 'duplicate-height': events[2]['message'] += ' height=146'
            with self.subTest(mutation=mutation), self.assertRaises(RuntimeError):
                guest.authenticated_kura_replay_height(events)


if __name__ == '__main__':
    unittest.main()
