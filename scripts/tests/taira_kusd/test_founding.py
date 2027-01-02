"""The founding command and the check of the signed genesis, offline. The native programs are simulated."""
from ast import literal_eval
from base64 import b64decode, b64encode
from contextlib import redirect_stderr
from hashlib import sha256
from inspect import signature
from io import StringIO
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
import tomllib
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest import TestCase, main, skipUnless
from unittest.mock import patch

import taira_deploy_genesis as g

OPERATOR = 'ed0120' + 'A' * 64
CLOCK = 'ed0120' + '7B' * 32
# Any recipe will do here: the release chooses the real one in `BRIDGE_FOUNDATION`.
RECIPE = 'runtime_sccp_fixture_foundation_v1'
OPTIONS = ('--sccp-fixture', '--more')
# The one recipe that this release may choose. A smaller one leaves out private payments for good.
FINAL = ('runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1', ('--sccp-testnets', '--private-payments', '--application-polls=ml-dsa-65', '--sccp-token-registration'))
# The same with polls for every account. Only the pin may have to change for it.
OPEN_POLLS = ('runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1', ('--sccp-testnets', '--private-payments', '--application-polls', '--sccp-token-registration'))
# The voting keys in the order of the seats, which is not the order of the keys.
VOTERS = ['ee01a00f' + digit * 3904 for digit in '3142']
START = subprocess.Popen


ALL = list(g.SIGNING_ALGORITHMS)


def grant(name, account='operator', payload=None):
    return {'Grant': {'Permission': {'destination': account, 'object': {'name': name, 'payload': payload}}}}


def frame(name, header=b'NRT0' + bytes(36), length=None):
    """A native instruction as genesis stores it."""
    length = len(name) if length is None else length
    return b64encode(header + bytes([length + 1, length]) + name.encode() + b'payload').decode()


FHE = dict(schema_version=1, service_name='taira_fhe_check', policy_name='taira_bfv_exact_lift')
PRODUCER = dict(on=dict(worker_threads=1), still=dict(worker_threads=1, max_source_entries=1, max_source_statements=1))


# Kagami writes the module and no default.
MODULES = '[nexus.governance.modules.parliament]\nmodule_type = "parliament_sortition_jit"\n'
DEFAULT = '\n[nexus.governance]\ndefault_module = "parliament"\n'


# Kagami gives the queue numbers of its own.
QUEUE = '[queue]\ncapacity = 20000\ncapacity_per_user = 20000\ntransaction_time_to_live_ms = 600000\n'


def config(faucet='faucet', onboarding='onboarding', more=''):
    return f'[sumeragi]\nrole = "validator"\n{QUEUE}[torii]\naddress = "local"\n[torii.da_ingest]\nmanifest_store_dir = "local"\n[torii.faucet]\nauthority = "{faucet}"\n[torii.account_onboarding]\nauthority = "{onboarding}"\n{MODULES}{more}'


PROGRAM = dict(name='default', sponsor='genesis')
LIMITS = dict(per_transaction='20', per_block='100', per_beneficiary_epoch='50', per_program_epoch='1000', reserve_floor='1')
# What the generator allows instead.
GENEROUS = dict(per_transaction='1000000', per_block='10000000', per_beneficiary_epoch='50000000', per_program_epoch='100000000',
                reserve_floor='10000000')
FEES = dict(base_fee='0', per_byte_fee='0.000182465', per_instruction_fee='0', per_gas_unit_fee='0.000000051')
RACE_FEES = dict(base_fee='0', per_byte_fee='0', per_instruction_fee='0.0001', per_gas_unit_fee='0.000000005')
NOTICE = dict(activation=dict(approval_cushion_ms=0, blocks=1, ms=1800000), disable=dict(approval_cushion_ms=0, blocks=1, ms=1800000),
              support_window_blocks=10800)
GENESIS_KEY = 'ee01a00f' + '5' * 3904
HEIGHTS = dict(kernel=26, cutover=50, lifecycle=74, start=98, race_cutover=122, retire=146)
# A step that another release may need. It is not in the script.
NEXT = ('parliament', 170, ('--next-height', '--next-qualification', 'next.height', 'next.qualification', 'next.selection'))


def race_plan(args):
    """What `iroha taira race-plan` writes: the draw and the steps. `RetirementRecipe` in the program is an object."""
    def after(flag, count=1): return args[args.index(flag) + 1:][:count]
    def steps(*names, heights, sums):
        return {key: value for name, height, digest in zip(names, heights, sums) for key, value in (
            (f'{name}_height', int(height)), (f'{name}_qualification', digest), (f'{name}_selection', digest[::-1]))}
    def last(option):
        height, digest = after(f'--{option}-height') + after(f'--{option}-qualification')
        return dict(height=int(height), qualification=digest, selection=digest[::-1])
    stock = steps('lifecycle', 'start', 'cutover', heights=after('--stock-heights', 3), sums=after('--stock-qualifications', 3))
    stock['retire'] = last('stock-retire')
    payload = dict(baseline=g.BRIDGE_SELECTION, schema='f' * 64, stock=stock, **steps(
        'kernel', 'cutover', heights=after('--kernel-height') + after('--cutover-height'),
        sums=after('--kernel-qualification') + after('--cutover-qualification')))
    payload['keyed_selection'] = payload.pop('cutover_selection')
    if '--next-height' in args:
        payload['next'] = last('next')
    return dict(runtime_upgrade_to_keyed_v1=dict(id='runtime_upgrade_to_keyed_v1', payload=payload),
                sumeragi_pq_beacon=dict(id='sumeragi_pq_beacon', payload='v1'))


def sponsor():
    """The sponsor program as the generator writes it."""
    return [dict(CreateFeeSponsorProgram=dict(program=dict(id=dict(PROGRAM), lifecycle=dict(state='staged', value=None), payout_account='genesis'))),
            dict(StageFeeSponsorProgramRevision=dict(revision=dict(
                asset_budgets=[dict(GENEROUS, asset_definition_id='xor', epoch_length_blocks=3600)], program_id=dict(PROGRAM), revision=1,
                eligibility=dict(mode='enrolled_only', value=None), rules=['onboarding']))),
            *(dict(EnrollFeeSponsorBeneficiary=dict(beneficiary=name, program_id=dict(PROGRAM))) for name in ('onboarding', 'faucet')),
            dict(FundFeeSponsorProgram=dict(amount='100000000', asset_definition_id='xor', program_id=dict(PROGRAM))),
            dict(ActivateFeeSponsorProgramRevision=dict(activate_at_height=1, program_id=dict(PROGRAM), revision=1))]


def coins():
    """The test coins as the two native programs give them out."""
    return [dict(Mint=dict(Asset=dict(destination=f'{asset}#{amount}-{number}', object=amount)))
            for asset, rows in (('xor', g.STARTING_XOR), ('kusd', g.STARTING_KUSD)) for amount, count, _ in rows for number in range(count)]


def manifest(*recipes, algorithms=ALL):
    """Transactions as the native signer writes them, with other parameters beside the recipe."""
    custom = {'sccp_test_network_operator': dict(id='sccp_test_network_operator', payload='operator'), 'parliament_ballot_v1': dict(
        id='parliament_ballot_v1', payload=dict(max_verification_reservations_per_block=3,
                                               max_verifier_input_bytes_per_block=1277952))}
    custom["application_poll_stamp_v1"] = dict(id="application_poll_stamp_v1", payload=22)
    custom["sccp_outbound_seats_v1"] = dict(id="sccp_outbound_seats_v1", payload=[
        dict(key=key[-1] * 96, proof_of_possession=key[-1] * 192, validator=key) for key in sorted(VOTERS)])
    custom['root_fees_v1'] = dict(id='root_fees_v1', payload=dict(FEES, fee_asset_id='xor', fee_sink_account_id='sink'))
    custom['sumeragi_npos_parameters'] = dict(id='sumeragi_npos_parameters', payload=dict(max_validators=4, min_self_bond='5000000'))
    clock = dict(block_cadence_ms=4000, payload_retry_interval_ms=5000)
    custom['sumeragi_lane_policy'] = dict(id='sumeragi_lane_policy', payload=dict(lane_params=dict(clock)))
    custom['runtime_upgrade_policy_v1'] = dict(id='runtime_upgrade_policy_v1', payload=NOTICE)
    custom.update({name: {'id': name, 'payload': g.BRIDGE_SELECTION} for name in recipes})
    return dict(chain='fixture', crypto_admission_policy=dict(allowed_algorithms=algorithms),
                transactions=[dict(parameters=dict(sumeragi=clock, custom=custom), instructions=[grant('CanGovernSoracloudFhe', payload=FHE)]),
                              dict(instructions=[grant('CanEnrollFeeSponsorProgram', 'onboarding'), {'Register': dict(Account=dict(id='operator'))}, {'Register': {}}],
                                   topology=[dict(peer=key) for key in VOTERS]),
                              dict(instructions=sponsor()), dict(instructions=coins()[:16]), dict(instructions=coins()[16:])])


# `kagami xmss enroll --issuer-dir DIR --validator-public-key KEY --tree-depth 24`. A test may replace each part.
MAKE = 'mkdir "$4" && echo private > "$4/issuer.seed"'
PLACE = 'place=$(expr "$4" : ".*/taira-validator-\\([1-4]\\)/")\n'   # `seat` is a digit of the key, and not the order of the validators.
ROW = r'''printf '{"validator":"%s","xmss_key_hex":"%080d"}\n' "$6" "$seat"'''


class TestFounding(TestCase):
    def setUp(self):
        self.evidence = Path(self.enterContext(TemporaryDirectory())).resolve()
        self.real_steps = g.RACE_STEPS
        table = tuple((name, height, self.proof(name)) for name, height, _ in g.RACE_STEPS)
        self.enterContext(patch.multiple(g, RACE_STEPS=table, CLOCK_KEY=CLOCK))
        self.enterContext(patch.multiple(g, BRIDGE_FOUNDATION=(RECIPE, OPTIONS), BRIDGE_SELECTION='5' * 64, XMSS_AT_ONCE=4,
                                         OUTBOUND_KEYS=('runtime/peer{index}/sccp-fixture', 'sccp_fixture_dir',
                                                        'runtime/peer{index}/sccp-fixture.json')))
        self.progress = self.enterContext(redirect_stderr(StringIO()))

    def proof(self, name):
        """A file that stands for the evidence of a race step, and its SHA-256."""
        (self.evidence / name).write_text(f'evidence of {name}')
        return str(self.evidence / name), sha256(f'evidence of {name}'.encode()).hexdigest()

    def found(self, document, operator=OPERATOR, mode=0o644, sign=lambda document: document, configs=[config()] * 4,
              voters=VOTERS, outbound=lambda folder: None, make=MAKE, row=ROW, after=lambda output: None,
              plan=lambda folder: None, fail=None, take=lambda folder, role: None, pins=lambda folder, role: None,
              clock='{"i105": {"value": "clock", "network_prefix": 369}}'):
        self.commands, self.children, self.folders = [], [], {}
        with TemporaryDirectory() as folder:
            output = Path(folder).resolve()
            network = output / 'network'
            network.mkdir(mode=0o700)
            (network / 'genesis.public_key').write_text(GENESIS_KEY + '\n')
            (network / 'genesis.public_key').chmod(0o600)
            (output / 'bin').mkdir()
            (output / 'bin/kagami').write_text(f'#!/bin/sh\nset -e\nseat=$(echo "$6" | cut -c9)\n{make}\n{row}\n')
            (output / 'bin/kagami').chmod(0o755)
            self.generated = []
            for index, text in enumerate(configs):
                seat = network / f'runtime/peer{index}/sccp-fixture'
                seat.mkdir(parents=True, mode=0o700)
                (seat / 'private').write_text(f'private {index}')
                (seat / 'private').chmod(0o600)
                public = seat.with_name('sccp-fixture.json')
                public.write_text(json.dumps(dict(key=voters[index][-1:] * 96, validator=voters[index])))
                public.chmod(0o644)
                outbound(seat)
                self.generated.append(f'public_key = "{voters[index]}"\n' + text)
                (network / f'peer{index}.toml').write_text(self.generated[-1])
                (network / f'peer{index}.toml').chmod(0o600)

            def enroll(args, **options):
                self.commands.append(args)
                self.before_enrollment = (network / 'genesis.json').read_bytes()
                self.children.append(START(args, **options))
                return self.children[-1]

            def ask(args, **_options):   # Only for the account of the supports.
                self.clock = args
                if clock is None:
                    raise g.subprocess.CalledProcessError(1, args)
                return g.subprocess.CompletedProcess(args, 0, clock.encode())

            def run(_output, name, *args, cwd=None, **_options):
                self.commands.append([str(arg) for arg in args])
                self.folders[name] = cwd
                if name == fail:
                    raise RuntimeError(f'Taira {name} failed')
                path = network / 'genesis.json'
                if name != 'network':
                    self.configs = [path.read_text() for path in sorted(network.glob('peer*.toml'))]
                    self.modes = {path.stat().st_mode & 0o777 for path in network.glob('peer*')}
                if name == 'parliament':
                    path.write_text(json.dumps(document))
                    path.chmod(mode)
                if name == 'race-plan':
                    folder = output / 'race-plan'
                    folder.mkdir(mode=0o700)
                    for file, text in (('genesis-custom.json', json.dumps(race_plan(self.commands[-1]), separators=(',', ':')) + '\n'),
                                       ('parameter.norito', 'binary'), ('schema.hex', 'f' * 64 + '\n')):
                        (folder / file).write_text(text)
                        (folder / file).chmod(0o600)
                    plan(folder)
                if name == 'sign-genesis':
                    self.assertEqual(path.read_bytes(), self.before_enrollment)
                    self.files = {str(file.relative_to(output)): file.lstat().st_mode & 0o777
                                  for file in output.rglob('*') if str(file.relative_to(output)).startswith(('xmss', 'outbound'))}
                    self.seated = [(output / 'outbound' / role / 'private').read_text() for role in g.SLUGS]
                    self.output = output
                    signed = json.loads(path.read_bytes())
                    # As the native signer does it, in the order of the committee.
                    rows = sorted(json.loads(args[args.index('--xmss-roster') + 1]), key=lambda row: row['validator'])
                    signed['transactions'][0]['parameters']['custom']['sumeragi_xmss_v1'] = dict(
                        id='sumeragi_xmss_v1', payload=''.join(row['xmss_key_hex'] for row in rows))
                    self.signed = sign(signed)
                    path.write_text(json.dumps(self.signed))
                    self.mode = path.stat().st_mode & 0o777
                    (network / 'genesis.signed.nrt').write_bytes(b'signed by the operator')
                    (network / 'genesis.signed.nrt').chmod(0o600)
                folder = cwd and cwd / 'pq-finality'
                if name.startswith('seat-'):
                    for part in ('', 'custody', 'custody/intent', 'replicas', 'replicas/0', 'export', 'export/archive'):
                        (folder / part).mkdir(mode=0o700)
                    # Some of the records are empty at first.
                    for file, text in (('custody/execution.seed', f'private {name}'), ('custody/intent/lock', ''),
                                       ('export/enrollment.norito', f'public {name} ' + args[args.index('--network-id') + 1])):
                        (folder / file).write_text(text)
                        (folder / file).chmod(0o600)
                    take(folder, cwd.name)
                if name.startswith('pins-'):
                    files = [Path(args[index + 1]) for index, arg in enumerate(args) if arg == '--enrollment']
                    (folder / 'pins.norito').write_bytes(b''.join(file.read_bytes() for file in files))
                    (folder / 'pins.norito').chmod(0o600)
                    pins(folder, cwd.name)
            with patch.object(g, '_run', side_effect=run), patch.object(g, '_network_id', side_effect=['old', 'new']), \
                 patch.object(g.subprocess, 'Popen', side_effect=enroll), \
                 patch.object(g.subprocess, 'run', side_effect=ask):
                try:
                    return g._generate(output, output / 'bin', 25880, 25337, operator)
                finally:
                    after(output)

    def test_seating_asks_for_every_bridge(self):
        for mode in (0o600, 0o644):
            self.assertEqual(self.found(manifest(RECIPE), mode=mode), 'new')
        seat, = (args for args in self.commands if 'seat-parliament' in args)
        self.assertEqual(seat[seat.index('--sccp-operator-public-key') + 1], OPERATOR)
        self.assertEqual(seat[seat.index('--fhe-governor-public-key') + 1], OPERATOR)
        self.assertEqual(seat[-3:], [OPERATOR, *OPTIONS])

    def test_the_program_knows_every_setting_that_the_founding_writes(self):
        """A validator refuses a config with an unknown name, and nothing would notice that before its first start."""
        crates = Path(g.__file__).resolve().parents[1] / 'crates'
        source = (crates / 'iroha_config/src/parameters/user.rs').read_text()

        def fields(struct, *path):
            body = re.search(rf'pub struct {struct} \{{(.*?)\n\}}', source, re.S)[1]
            return fields(re.search(rf'\n    (?:pub )?{path[0]}: (\w+),', body)[1], *path[1:]) if path else body

        line, = re.findall(r'^OUTBOUND_KEYS = (.*)$', Path(g.__file__).read_text(), re.M)
        outbound = literal_eval(line)
        for form in PRODUCER:
            with patch.multiple(g, OUTBOUND_KEYS=outbound, FASTPQ_FORM=form):
                written = g._settings(Path('/run'), g.SLUGS[0])
            for table, settings in written.items():
                body = fields('Root', *table.split('.'))
                for name in settings:
                    with self.subTest(table, name=name):
                        self.assertRegex(body, rf'\n    pub {name}: ')
        # The generator and the seating command must mean the same folder and file.
        made = (crates / 'iroha_deploy/src/sora_network.rs').read_text().split('fn sccp_outbound_dir(', 1)[1].split('\n}\n', 1)[0]
        for name in ('"peer{peer_index}"', '"sccp-outbound"'):
            self.assertIn(name, made)
        self.assertIn('with_extension("public.json")', (crates / 'iroha_deploy/src/genesis/outbound.rs').read_text())
        self.assertEqual(outbound[0::2], ('runtime/peer{index}/sccp-outbound', 'runtime/peer{index}/sccp-outbound.public.json'))

    def test_every_validator_gets_the_read_pool_and_its_one_time_keys_and_nothing_else(self):
        own = [config(more=f'[network]\naddress = "peer {index}"\n') for index in range(4)]
        self.found(manifest(RECIPE), configs=own)
        self.assertEqual(self.modes, {0o600})
        for role, before, after in zip(g.SLUGS, self.generated, self.configs, strict=True):
            issuer = f'{self.output}/xmss/{role}/xmss-issuer-v1'
            self.assertEqual({name: value for name, value in tomllib.loads(after)['torii'].items() if name.endswith('_max_bytes') or name.endswith('_retained_bytes')}, dict(
                query_fanout_max_retained_bytes=2_560_000_000, attachments_global_max_bytes=2**28, zk_prover_reports_max_bytes=2**26))
            self.assertEqual(tomllib.loads(after)['torii']['da_ingest'], dict(
                source_storage_budget_bytes=3 * 2**30, stream_storage_budget_bytes=3 * 2**29, manifest_store_dir='local'))
            outbound = f'{self.output}/outbound/{role}'
            self.assertEqual(tomllib.loads(after)['sumeragi'], dict(role='validator', xmss_issuer_dir=issuer, sccp_fixture_dir=outbound))
            self.assertEqual(tomllib.loads(after)['zk'], dict(fastpq=dict(producer=PRODUCER['on'])))
            self.assertEqual(tomllib.loads(after)['queue'], dict(capacity=1024, capacity_per_user=256, transaction_time_to_live_ms=600000))
            self.assertEqual(after.replace('[queue]\ncapacity = 1024\ncapacity_per_user = 256\n', '[queue]\ncapacity = 20000\ncapacity_per_user = 20000\n').removesuffix('\n[zk.fastpq.producer]\nworker_threads = 1\n' + DEFAULT).replace('[torii]\nquery_fanout_max_retained_bytes = 2560000000\nattachments_global_max_bytes = 268435456\nzk_prover_reports_max_bytes = 67108864\n', '[torii]\n')
                             .replace('[torii.da_ingest]\nsource_storage_budget_bytes = 3221225472\nstream_storage_budget_bytes = 1610612736\n', '[torii.da_ingest]\n')
                             .replace(f'[sumeragi]\nxmss_issuer_dir = "{issuer}"\nsccp_fixture_dir = "{outbound}"\n', '[sumeragi]\n'), before)

    def test_all_four_configs_name_the_governance_module_that_lets_validators_support_a_step(self):
        crates = Path(g.__file__).resolve().parents[1] / 'crates'
        # Why this line is needed: our lanes have no module, and the generator leaves the default out for Taira.
        made = (crates / 'iroha_deploy/src/sora_network.rs').read_text()
        self.assertRegex(made, r'if !taira \{\s*governance\.insert\(\s*"default_module"')
        rule = (crates / 'iroha_core/src/tx.rs').read_text().split('fn resolve_runtime_upgrade_module_kind(', 1)[1].split('\n}\n', 1)[0]
        self.assertIn('module_name.or(catalog.default_module.as_deref())?', rule)
        self.assertIn('normalized.contains("parliament")', rule)

        line = DEFAULT.lstrip('\n')
        bare = '[nexus.governance]\n'
        for more in ('', bare):   # Kagami may write the header line later.
            self.found(manifest(RECIPE), configs=[config(more=more)] * 4)
            self.assertEqual([tomllib.loads(text)['nexus']['governance'] for text in self.configs], [
                dict(default_module='parliament', modules=dict(parliament=dict(module_type='parliament_sortition_jit')))] * 4)
        # What the generator could write one day, in one config or in all four.
        for more, modules, message in ((line, MODULES, 'must have one table nexus.governance without default_module'),
                                       (line.replace('parliament', 'council'), MODULES, 'must have one table nexus.governance without default_module'),
                                       ('', '', 'must define the governance module of Parliament and no other'),
                                       ('', MODULES.replace('_jit', ''), 'must define the governance module of Parliament and no other'),
                                       ('', MODULES + MODULES.replace('.parliament]', '.council]'), 'must define the governance module of Parliament and no other')):
            broken = config(more=more).replace(MODULES, modules)
            for place in (slice(2, 3), slice(0, 4)):
                configs = [config()] * 4
                configs[place] = [broken] * len(configs[place])
                with self.subTest(broken[-120:], place=place), self.assertRaisesRegex(ValueError, rf'peer{place.start}\.toml ' + re.escape(message)):
                    self.found(manifest(RECIPE), configs=configs)
                self.assertFalse(any('seat-parliament' in args for args in self.commands))
        with self.assertRaisesRegex(ValueError, r'peer3\.toml must have the same \[nexus\] as peer0\.toml'):
            self.found(manifest(RECIPE), configs=[*[config()] * 3, config(more='[nexus]\nlane_count = 9\n')])
        self.assertEqual(self.children, [])
        # And what could happen to it until after the signature: gone, another value, and only three of four.
        for change, message in ((lambda text: text.replace(line, bare), 'must have nexus.governance.default_module = "parliament"'),
                                (lambda text: text.replace(DEFAULT, ''), 'must have nexus.governance.default_module = "parliament"'),
                                (lambda text: text.replace('default_module = "parliament"', 'default_module = "council"'), 'must have nexus.governance.default_module = "parliament"'),
                                (lambda text: text.replace(MODULES, MODULES + 'more = 1\n'), 'must have the same [nexus] as ')):
            for place in range(4):
                def signed(document):
                    path = self.output / f'network/peer{place}.toml'
                    path.write_text(change(path.read_text()))
                    return document
                named = 1 if 'same' in message and place == 0 else place
                with self.subTest(message, place=place), self.assertRaisesRegex(ValueError, rf'peer{named}\.toml ' + re.escape(message)):
                    self.found(manifest(RECIPE), sign=signed)

    def test_one_constant_says_whether_the_validators_make_fastpq_proofs(self):
        self.assertEqual(g.FASTPQ_FORM, 'on')
        table = '[zk.fastpq.producer]\n'
        for form, lines in PRODUCER.items():
            with self.subTest(form), patch.object(g, 'FASTPQ_FORM', form), patch.dict(os.environ, FASTPQ_FORM='other'):
                # Kagami writes no such table today. One that it writes later keeps what it says.
                self.found(manifest(RECIPE), configs=[
                    config(), config(more='[zk.fastpq]\nproof_sidecar_queue_cap = 9\n'), config(more=table), config(more=table + 'poll_interval_ms = 9\n')])
                self.assertEqual([tomllib.loads(text)['zk']['fastpq'] for text in self.configs], [
                    dict(producer=lines), dict(proof_sidecar_queue_cap=9, producer=lines), dict(producer=lines), dict(producer=dict(lines, poll_interval_ms=9))])
                for name in lines:
                    with self.assertRaisesRegex(ValueError, r'peer1\.toml must have one table zk\.fastpq\.producer '):
                        self.found(manifest(RECIPE), configs=[config(), config(more=f'{table}{name} = 1\n'), config(), config()])

    def test_a_config_that_cannot_take_the_read_pool_stops_the_founding(self):
        table = '[torii]\naddress = "local"\n'
        for broken in (config().replace(table, ''), config(more='note = """\n[torii]\n"""\n'),
                       config().replace(table, table + 'query_fanout_max_retained_bytes = 2560000000\n'),
                       config().replace(table, table + '"query_fanout_max_retained_bytes" = 1\n')):
            with self.subTest(broken), self.assertRaisesRegex(ValueError, 'peer2.toml must have one table torii '):
                self.found(manifest(RECIPE), configs=[config(), config(), broken, config()])
            self.assertFalse(any('seat-parliament' in args for args in self.commands))

    def test_a_queue_that_kagami_writes_in_another_way_stops_the_founding(self):
        # Another order and other numbers are no reason to stop.
        self.found(manifest(RECIPE), configs=[config().replace(QUEUE, '[queue]\ntransaction_time_to_live_ms = 1\ncapacity_per_user = 7\ncapacity = 9\n')] * 4)
        self.assertEqual([tomllib.loads(text)['queue'] for text in self.configs],
                         [dict(capacity=1024, capacity_per_user=256, transaction_time_to_live_ms=1)] * 4)
        for other in ('', '[queue]\ncapacity = 20000\n', '[queue]\ncapacity_per_user = 20000\n', '[queue]\n[more]\ncapacity = 1\ncapacity_per_user = 1\n',
                      '[queue]\n"capacity" = 20000\ncapacity_per_user = 20000\n', '[queue]\ncapacity = [\n20000]\ncapacity_per_user = 20000\n',
                      '[ queue ]\ncapacity = 20000\ncapacity_per_user = 20000\n', 'queue = {capacity = 1, capacity_per_user = 1}\n'):
            # The last one must stand in front of every table.
            text = other + config().replace(QUEUE, '') if other.startswith('queue') else config().replace(QUEUE, other)
            with self.subTest(other), self.assertRaises(ValueError):
                self.found(manifest(RECIPE), configs=[config(), config(), text, config()])
            self.assertFalse(any('seat-parliament' in args for args in self.commands))

    def test_genesis_without_every_bridge_is_refused(self):
        for recipes in ((), ('runtime_sccp_foundation_v1',), ('runtime_sccp_citizen_referenda_foundation_v1',),
                        (RECIPE, 'runtime_sccp_foundation_v1'), (RECIPE + 'x',)):
            with self.subTest(recipes), self.assertRaisesRegex(ValueError, 'must select exactly ' + RECIPE):
                self.found(manifest(*recipes))
        def lost(document):
            del document['transactions'][0]['parameters']['custom'][RECIPE]
            return document
        with self.assertRaisesRegex(ValueError, 'found no recipe'):
            self.found(manifest(RECIPE), sign=lost)
        with self.assertRaisesRegex(ValueError, 'must name and register one SCCP operator'):
            self.found(manifest(RECIPE), sign=lambda _: dict(transactions=[dict(parameters=None, instructions=[])]))
        with self.assertRaisesRegex(ValueError, 'invalid Taira input'):
            self.found(manifest(RECIPE), mode=0o666)

    def test_nothing_starts_without_a_chosen_recipe_or_an_operator(self):
        with patch.object(g, 'BRIDGE_FOUNDATION', None), self.assertRaisesRegex(ValueError, 'recipe of this release is not chosen yet'):
            self.found(manifest(RECIPE))
        self.assertEqual(self.commands, [])
        with self.assertRaisesRegex(ValueError, 'needs the public key of the SCCP operator'):
            self.found(manifest(RECIPE), None)
        self.assertEqual(self.commands, [])
        for wrong in (None, '', '5' * 63, 'F' * 64):
            with self.subTest(wrong), patch.object(g, 'BRIDGE_SELECTION', wrong), self.assertRaisesRegex(
                    ValueError, 'selection id of this release is not filled in yet'):
                self.found(manifest(RECIPE))
            self.assertEqual(self.commands, [])

    def test_only_the_final_recipe_can_be_chosen(self):
        source = Path(g.__file__).read_text()
        line, = re.findall(r'^BRIDGE_FOUNDATION = (.*)$', source, re.M)
        self.assertEqual(literal_eval(line), FINAL)
        # It stands in the founding script alone: either not filled in yet, or in the right form.
        selection = literal_eval(*re.findall(r'^BRIDGE_SELECTION = (.*)$', source, re.M))
        if selection is not None:
            self.assertRegex(selection, '^[0-9a-f]{64}$')
        with patch.object(g, 'BRIDGE_FOUNDATION', FINAL):
            self.assertEqual(self.found(manifest(FINAL[0])), 'new')
            seat, = (args for args in self.commands if 'seat-parliament' in args)
            self.assertEqual(seat[-5:], [OPERATOR, *FINAL[1]])
            for older in (OPEN_POLLS[0], 'runtime_sccp_testnets_private_payments_polls_foundation_v1',
                          'runtime_sccp_testnets_private_payments_foundation_v1',
                          'runtime_sccp_testnets_foundation_v1', 'runtime_sccp_testnets_signed_deposits_foundation_v1'):
                for recipes in ((older,), (FINAL[0], older)):
                    with self.subTest(recipes), self.assertRaisesRegex(ValueError, f'must select exactly {FINAL[0]}, found .*{older}'):
                        self.found(manifest(*recipes))
        with patch.object(g, 'BRIDGE_FOUNDATION', OPEN_POLLS):
            self.assertEqual(self.found(manifest(OPEN_POLLS[0])), 'new')
            seat, = (args for args in self.commands if 'seat-parliament' in args)
            self.assertEqual(seat[-5:], [OPERATOR, *OPEN_POLLS[1]])

    def test_every_validator_votes_with_an_ml_dsa_key_of_its_own(self):
        self.found(manifest(RECIPE))
        self.assertIn('--mldsa-validators', self.commands[0])
        for wrong in ('ea0130' + 'A' * 96, VOTERS[0], VOTERS[2][:-2], VOTERS[2] + 'AA', 'ee01a00f' + 'a' * 3904, ''):
            with self.subTest(wrong[:20]), self.assertRaisesRegex(ValueError, 'must vote with an ML-DSA-65 key of its own'):
                self.found(manifest(RECIPE), voters=[*VOTERS[:2], wrong, VOTERS[3]])
            self.assertFalse(any('seat-parliament' in args for args in self.commands))

    def test_each_validator_makes_its_one_time_keys_right_before_the_signature(self):
        self.addCleanup(os.umask, os.umask(0))
        self.assertEqual(self.found(manifest(RECIPE)), 'new')
        self.assertIn('seat-parliament', self.commands[1])
        self.assertEqual([args[1:3] for args in self.commands[2:]], [['taira', 'race-plan'], ['taira', 'check-race-fees']]
                         + [['xmss', 'enroll']] * 4 + [['genesis', 'sign']] + [['enroll', '--network-id']] * 4 + [['pins', '--genesis']] * 4)
        for role, key, args in zip(g.SLUGS, VOTERS, self.commands[4:8], strict=True):
            self.assertEqual(args[3:], ['--issuer-dir', f'{self.output}/xmss/{role}/xmss-issuer-v1',
                                        '--validator-public-key', key, '--tree-depth', '24'])
        rows = [dict(validator=key, xmss_key_hex=f'{int(key[-1]):080d}') for key in VOTERS]
        self.assertEqual(self.commands[8][self.commands[8].index('--xmss-roster') + 1], json.dumps(rows, separators=(',', ':')))
        wanted = {'xmss': 0o700, 'outbound': 0o700}
        for role in g.SLUGS:
            wanted.update({f'xmss/{role}': 0o700, f'xmss/{role}/xmss-issuer-v1': 0o700, f'xmss/{role}/xmss-issuer-v1/issuer.seed': 0o600,
                           f'xmss-{role}.json': 0o600, f'xmss-{role}.log': 0o600,
                           f'outbound/{role}': 0o700, f'outbound/{role}/private': 0o600, f'outbound/{role}.json': 0o644})
        self.assertEqual(self.files, wanted)

    def test_no_founding_makes_one_time_keys_for_a_shorter_life(self):
        """Only the local rehearsal may, and it says so in a process of its own."""
        import deploy_taira
        import taira_local_rehearsal
        with patch.dict(os.environ, XMSS_DEPTH='16', TAIRA_XMSS_DEPTH='16'):
            self.found(manifest(RECIPE))
        self.assertEqual([args[args.index('--tree-depth') + 1] for args in self.commands if 'xmss' in args], ['24'] * 4)
        scripts = Path(g.__file__).resolve().parent
        self.assertEqual({path.name for path in scripts.rglob('*.py') if 'XMSS_DEPTH' in path.read_text('utf-8')},
                         {'taira_deploy_genesis.py', 'taira_local_rehearsal.py', Path(__file__).name})
        self.assertEqual(re.findall(r'.*XMSS_DEPTH = .*', Path(g.__file__).read_text()), ['XMSS_DEPTH = 24'])
        for name in ('deploy_taira', 'taira_deploy_host', 'taira_deploy_genesis'):
            self.assertNotIn('environ', (scripts / f'{name}.py').read_text())
        for function in (g.prepare_genesis, g._generate, g._enroll):
            self.assertNotIn('depth', ' '.join(signature(function).parameters))
        self.assertNotRegex(deploy_taira.parser().format_help(), '(?i)depth|xmss')
        self.assertLess(taira_local_rehearsal.XMSS_DEPTH, g.XMSS_DEPTH)

    def test_the_validators_of_one_round_make_their_one_time_keys_at_the_same_time(self):
        for at_once, wanted in ((4, '++++----'), (2, '++--++--')):
            # Each waits until all of its round have begun.
            events = []
            with self.subTest(at_once), patch.object(g, 'XMSS_AT_ONCE', at_once):
                self.assertEqual(self.found(manifest(RECIPE), make=MAKE + '\n' + PLACE + f"""
                    events="$4/../../events" tries=0 begun=$(((place + {at_once} - 1) / {at_once} * {at_once}))
                    echo + >> "$events"
                    until [ $(grep -c + "$events") -ge $begun ]; do tries=$((tries + 1)); [ $tries -lt 500 ]; sleep 0.01; done
                    sleep 0.3
                    echo - >> "$events\"""", after=lambda output: events.append((output / 'xmss/events').read_text())), 'new')
            self.assertEqual(events, ['\n'.join(wanted) + '\n'])
            # The order of the seats stays.
            self.assertEqual([args[args.index('--validator-public-key') + 1] for args in self.commands if 'xmss' in args], VOTERS)

    def test_a_fault_in_either_round_ends_everything(self):
        with patch.object(g, 'XMSS_AT_ONCE', 2):
            self.stopped(RuntimeError, 'xmss-taira-validator-2 failed', PLACE + '[ $place != 2 ] || exit 3', begun=2)
            self.stopped(RuntimeError, 'xmss-taira-validator-3 failed', PLACE + '[ $place -gt 2 ] || exit 0; [ $place != 3 ] || exit 3')
            self.stopped(SystemExit, 'stopped by signal 15', PLACE + '[ $place != 1 ] || kill -15 $PPID', begun=2)
            # It counts also between the rounds.
            with self.assertRaisesRegex(SystemExit, 'stopped by signal 15'):
                self.found(manifest(RECIPE), make=MAKE + '\n' + PLACE + '[ $place != 2 ] || kill -15 $PPID')
            self.assertEqual(len(self.children), 2)

    def test_the_second_round_has_its_own_time(self):
        later = iter((600, 1200))   # The limit of one round and of two, in seconds.
        clock = SimpleNamespace(monotonic=lambda: 0 if len(self.children) < 4 else next(later))
        with patch.multiple(g, XMSS_AT_ONCE=2, XMSS_TIMEOUT=600, time=clock):
            self.stopped(RuntimeError, 'xmss-taira-validator-3 took too long', PLACE + '[ $place -gt 2 ] || exit 0')
        self.assertEqual(list(later), [])
        self.assertIn(': 2 of 4 ready after 10 minutes', self.progress.getvalue())
        # The first round may not use the time of the second.
        first = iter((0, 600))
        with patch.multiple(g, XMSS_AT_ONCE=2, XMSS_TIMEOUT=600, time=SimpleNamespace(monotonic=lambda: next(first))):
            self.stopped(RuntimeError, 'xmss-taira-validator-1 took too long', '', begun=2)

    def test_the_operator_sees_how_the_one_time_keys_come_on(self):
        with TemporaryDirectory() as folder:
            go, minutes = Path(folder) / 'go', iter(range(100))

            def clock():   # No validator is ready before the third minute, however slow this machine is.
                if (minute := next(minutes)) == 3:
                    go.touch()
                return minute * 60
            with patch.object(g.time, 'monotonic', side_effect=clock):
                self.found(manifest(RECIPE), make=MAKE + f'\nuntil [ -e "{go}" ]; do sleep 0.1; done')
        lines = self.progress.getvalue().splitlines()
        self.assertEqual(lines[0], '[Taira] One-time keys of the validators: 0 of 4 ready after 1 minutes (estimate: under one hour)')
        self.assertIn(': 0 of 4 ready after 2 minutes', lines[1])
        self.assertIn(': 4 of 4 ready after ', lines[-1])

    def stopped(self, error, message, make, begun=4, **options):
        """The founding must end at once, with no child left and nothing signed."""
        started = time.monotonic()
        with self.assertRaisesRegex(error, message) as caught:
            self.found(manifest(RECIPE), make=MAKE + '\n' + make + '\nexec sleep 120', **options)
        self.assertLess(time.monotonic() - started, 60)
        self.assertEqual(len(self.children), begun)
        for child in self.children:
            self.assertIsNotNone(child.returncode)
            with self.assertRaises(ProcessLookupError):
                os.kill(child.pid, 0)
        self.assertFalse(any('sign' in args for args in self.commands))
        return str(caught.exception)

    def test_the_older_networks_come_before_the_one_time_keys(self):
        levels = []
        self.found(manifest(RECIPE), make=MAKE + '\nps -o nice= -p $$ > "$4/../level"',
                   after=lambda output: levels.extend(int(path.read_text()) for path in output.glob('xmss/*/level')))
        self.assertEqual(levels, [min(os.nice(0) + 10, 19)] * 4)   # No process can give way more than that.

    def test_linux_is_asked_to_end_each_child_with_its_parent(self):
        with TemporaryDirectory() as folder:
            calls = Path(folder) / 'calls'

            def asked(answer):
                def prctl(*args):   # In the child, which shares nothing but files with this test.
                    with calls.open('a') as out:
                        print(*map(int, args), file=out)
                    return answer
                return patch.multiple(g, sys=SimpleNamespace(platform='linux', stderr=sys.stderr),
                                      ctypes=SimpleNamespace(CDLL=lambda _: SimpleNamespace(prctl=prctl), c_int=None, c_ulong=None))
            with asked(0):
                self.assertEqual(self.found(manifest(RECIPE)), 'new')
                self.assertEqual(calls.read_text().splitlines(), ['1 9'] * 4)
                # A parent that ends right after the fork. Nothing would end this child later.
                with patch.object(g.os, 'getppid', return_value=1), self.assertRaisesRegex(RuntimeError, 'validator-1 failed'):
                    self.found(manifest(RECIPE))
            with asked(-1), self.assertRaisesRegex(RuntimeError, 'validator-1 failed'):
                self.found(manifest(RECIPE))

    @skipUnless(sys.platform == 'linux', 'only Linux ends a child with its parent')
    def test_a_killed_worker_leaves_no_child(self):
        def alive(pid):
            try:
                return ' Z ' not in Path(f'/proc/{pid}/stat').read_text()
            except OSError:
                return False
        with TemporaryDirectory() as folder:
            output = Path(folder).resolve()
            (output / 'kagami').write_text('#!/bin/sh\necho $$ > "$4.new" && mv "$4.new" "$4.pid"\nexec sleep 120\n')
            (output / 'kagami').chmod(0o755)
            code = ('import sys; sys.path.insert(0, sys.argv[1]); import json, pathlib, taira_deploy_genesis as g; '
                    'output = pathlib.Path(sys.argv[2]); g._enroll(output, output / "kagami", json.loads(sys.argv[3]))')
            worker = START([sys.executable, '-I', '-B', '-c', code, Path(g.__file__).parent, output, json.dumps(VOTERS)],
                           stderr=subprocess.DEVNULL)
            try:
                deadline = time.monotonic() + 60
                while len(children := [int(path.read_text()) for path in output.glob('xmss/*/*.pid')]) < g.XMSS_AT_ONCE:
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(0.05)
                self.assertTrue(all(map(alive, children)))
            finally:
                worker.kill()
                worker.wait()
            while any(map(alive, children)):
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.05)

    def test_one_failure_ends_the_others(self):
        logs = []
        error = self.stopped(RuntimeError, 'xmss-taira-validator-3 failed. Inspect the private log at .*/xmss-taira-validator-3.log$',
                             '[ $seat != 4 ] || { echo "private detail" >&2; exit 3; }',
                             after=lambda output: logs.append((output / 'xmss-taira-validator-3.log').read_text()))
        self.assertEqual(logs, ['private detail\n'])
        self.assertNotIn('private detail', error + self.progress.getvalue())

    def test_the_time_limit_ends_all(self):
        with patch.object(g, 'XMSS_TIMEOUT', 0):
            self.stopped(RuntimeError, 'xmss-taira-validator-1 took too long', '')

    def test_an_interruption_ends_all(self):
        for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            before = signal.getsignal(number)
            with self.subTest(number):
                self.stopped(SystemExit, f'stopped by signal {number} before the signature', f'[ $seat != 2 ] || kill -{number} $PPID')
                self.assertEqual(signal.getsignal(number), before)
        # It counts also when the last validator is ready at the same moment.
        with self.assertRaisesRegex(SystemExit, 'stopped by signal 15'):
            self.found(manifest(RECIPE), make=MAKE + '\n[ $seat != 2 ] || kill -15 $PPID')
        self.assertFalse(any('sign' in args for args in self.commands))

    def test_a_lost_connection_ends_all(self):
        class Gone(StringIO):
            def write(self, _text):
                raise BrokenPipeError('gone')
        with patch.object(sys, 'stderr', Gone()):
            self.stopped(BrokenPipeError, 'gone', '')

    def test_a_wrong_public_row_stops_the_founding_before_the_signature(self):
        one = 'expected one public XMSS key of taira-validator-[1-4] in '
        for row, message in (
                (ROW.replace('"$6"', 'ee01a00f' + '9' * 3904), one), (ROW.replace('"$6"', VOTERS[0]), one),
                (ROW.replace('%080d', '%079dA'), one), (ROW.replace('%080d', '%079d'), one), (ROW.replace('%080d', '%081d'), one),
                (ROW.replace('"}', '","more":1}'), one), ("""printf '{"validator":"%s"}' "$6\"""", one),
                ("""printf '{"validator":"%s","xmss_key_hex":1}' "$6\"""", one), (ROW.replace('{', '[{').replace('}', '}]'), one),
                (ROW + '\n' + ROW, one), ('echo ready', one), ('true', 'invalid Taira input or output'),
                (ROW.replace('"$seat"', '7'), 'two validators must never share one XMSS key')):
            with self.subTest(row.replace('9' * 3904, '').replace(VOTERS[0], 'first')), self.assertRaisesRegex(ValueError, message):
                self.found(manifest(RECIPE), row=row)
            self.assertEqual(len(self.children), 4)
            self.assertFalse(any('sign' in args for args in self.commands))

    def test_one_time_keys_that_others_could_read_stop_the_founding(self):
        for make in ('mkdir "$4"', MAKE + ' && chmod 640 "$4/issuer.seed"', MAKE + ' && chmod 750 "$4"',
                     MAKE + ' && ln -s issuer.seed "$4/link"', MAKE + ' && ln "$4/issuer.seed" "$4/../copy"', MAKE + ' && mkdir "$4/more"',
                     'true'):
            with self.subTest(make), self.assertRaises((ValueError, FileNotFoundError)):
                self.found(manifest(RECIPE), make=make)
            self.assertFalse(any('sign' in args for args in self.commands))

    def test_genesis_seats_our_validators(self):
        """Defects of the prepared genesis must not cost the hours of the one-time keys. The signed one is read again."""
        def custom(document): return document['transactions'][0]['parameters']['custom']
        def table(document): return custom(document)['sccp_outbound_seats_v1']
        def seats(document): return document['transactions'][1]['topology']
        other, seated, table_ = 'ee01a00f' + '9' * 3904, 'seat exactly the ML-DSA-65 keys', 'one SCCP key of its own'
        one = 'exactly one sccp_outbound_seats_v1'
        for number, (change, message) in enumerate((
                (lambda d: seats(d)[1].update(peer=other), seated), (lambda d: seats(d)[1].update(peer='ea0130' + 'A' * 96), seated),
                (lambda d: seats(d).pop(), seated), (lambda d: seats(d).append(dict(peer=other)), seated),
                (lambda d: d['transactions'][0].update(topology=seats(d)), seated),
                (lambda d: custom(d).pop('sccp_outbound_seats_v1'), one), (lambda d: table(d).update(id='other'), one),
                (lambda d: table(d).update(more=1), one),
                (lambda d: d['transactions'][1].update(parameters=dict(custom=dict(sccp_outbound_seats_v1=table(d)))), one),
                (lambda d: table(d)['payload'].pop(), table_), (lambda d: table(d)['payload'].append(table(d)['payload'][0]), table_),
                (lambda d: table(d).update(payload={}), table_), (lambda d: table(d).update(payload=['a'] * 4), table_),
                (lambda d: table(d)['payload'][3].update(validator=other), table_),
                (lambda d: table(d)['payload'][3].update(key='1' * 96), table_), (lambda d: table(d)['payload'][3].update(key='a' * 96), table_),
                (lambda d: table(d)['payload'][3].update(key=int('1' * 96)), table_),
                (lambda d: table(d)['payload'][3].update(proof_of_possession='1' * 96), table_),
                (lambda d: table(d)['payload'][3].update(more=1), table_))):
            def changed(document):
                change(document)
                return document
            with self.subTest(number), self.assertRaisesRegex(ValueError, message):
                self.found(changed(manifest(RECIPE)))
            self.assertEqual(self.children, [])
            with self.subTest(number, signed=True), self.assertRaisesRegex(ValueError, message):
                self.found(manifest(RECIPE), sign=changed)
            self.assertEqual(len(self.children), 4)

    def test_block_one_has_the_post_quantum_draw_and_plans_the_race_steps(self):
        # The only allowed heights. The trials and the founding use the same.
        self.assertEqual([(name, height) for name, height, _ in self.real_steps], list(HEIGHTS.items()))
        for mode in (0o600, 0o644):
            self.assertEqual(self.found(manifest(RECIPE), mode=mode), 'new')
            self.assertEqual(self.mode, mode)
        sums = [digest for _, _, (_, digest) in g.RACE_STEPS]
        self.assertEqual(self.commands[2], [
            str(self.output / 'bin/iroha'), 'taira', 'race-plan', '--taira-foundation', '--pq-beacon', '--kernel-height', '26',
            '--kernel-qualification', sums[0], '--cutover-height', '50', '--cutover-qualification', sums[1],
            '--stock-heights', '74', '98', '122', '--stock-qualifications', *sums[2:5],
            '--stock-retire-height', '146', '--stock-retire-qualification', sums[5], '--output', str(self.output / 'race-plan')])
        planned = race_plan(self.commands[2])
        # The payload stands there exactly as the program writes it, and the parameters are in the order of the program.
        text = self.before_enrollment.decode()
        for name, row in planned.items():
            self.assertIn(f'"payload": {json.dumps(row["payload"], separators=(",", ":"))}\n', text)
        custom = json.loads(text)['transactions'][0]['parameters']['custom']
        self.assertEqual(list(custom), sorted(custom))
        self.assertEqual({name: custom[name] for name in planned}, planned)
        self.assertEqual(set(custom) - set(planned) - {'trigger_registration_policy_v1'}, set(manifest(RECIPE)['transactions'][0]['parameters']['custom']))
        # What the later steps and the apps read from it.
        rows = g.planned_steps(custom[g.RACE_PARAMETER]['payload'])
        self.assertEqual([(row['name'], row['height'], row['qualification']) for row in rows], list(zip(HEIGHTS, HEIGHTS.values(), sums)))
        self.assertEqual([row['successor'] for row in rows], [digest[::-1] for digest in sums])
        self.assertEqual([row['predecessor'] for row in rows], [g.BRIDGE_SELECTION, *(digest[::-1] for digest in sums[:-1])])
        for name in planned:
            self.assertEqual(self.signed['transactions'][0]['parameters']['custom'][name], planned[name])

    def test_another_race_step_needs_only_its_two_rows(self):
        name, height, place = NEXT
        with patch.multiple(g, RACE_STEPS=(*g.RACE_STEPS, (name, height, self.proof(name))), RACE_PLACES={**g.RACE_PLACES, name: place}):
            self.assertEqual(self.found(manifest(RECIPE)), 'new')
            self.assertEqual(self.commands[2][-6:-2], [place[0], str(height), place[1], self.proof(name)[1]])
            self.assertIn('retire 146, parliament 170. Block 170 comes 11 minutes after block 1', '\n'.join(g.choices()))
            self.assertIn(place[0], [word for command in g.native_commands(Path('bin'), 'network') for word in command])

    def test_the_program_and_the_script_mean_the_same_names_and_the_same_notice(self):
        root = Path(g.__file__).resolve().parents[1]
        self.assertEqual(g.DRAW, ('sumeragi_pq_beacon', 'v1'))
        self.assertIn(f'PQ_BEACON_PARAMETER_ID: &str = "{g.DRAW[0]}";', (root / 'crates/iroha_data_model/src/sumeragi_finality/genesis.rs').read_text())
        self.assertIn(f'const PARAMETER: &str = "{g.RACE_PARAMETER}";', (root / 'crates/iroha_core/src/runtime/keyed_state/genesis.rs').read_text())
        self.assertEqual(g.NOTICE, ('runtime_upgrade_policy_v1', NOTICE))
        self.assertEqual(json.loads((root / 'configs/soranexus/taira/runtime_upgrade_policy_v1.json').read_bytes()), NOTICE)
        template = json.loads((root / 'configs/soranexus/taira/genesis.template.json').read_bytes())
        self.assertEqual(g._parameter(template, g.NOTICE[0]), NOTICE)
        # Nine programs stay nine: the commands belong to programs that the release has anyway.
        names = (root / 'crates/iroha_cli/src/taira.rs').read_text().split('RELEASE_BINARIES', 1)[1].split('];', 1)[0]
        for program, *_ in g.COMMANDS.values():
            self.assertIn(f'"{program}"', names)

    def test_nothing_is_founded_without_the_evidence_of_every_race_step(self):
        self.assertEqual(list(g.RACE_PLACES), list(HEIGHTS))
        for _, _, row in self.real_steps:
            if row is not None:   # Filled in: it lies in this tree and goes up with it.
                self.assertRegex(row[0], r'^configs/soranexus/taira/races/[a-z0-9_-]+\.[a-z]+$')
                self.assertEqual(sha256((Path(g.__file__).resolve().parents[1] / row[0]).read_bytes()).hexdigest(), row[1])
        table = {name: evidence for name, _, evidence in g.RACE_STEPS}
        def steps(start): return [(name, height, start if name == 'start' else evidence) for name, height, evidence in g.RACE_STEPS]
        path, digest = table['start']
        (self.evidence / 'link').symlink_to(path)
        for wrong, message in ((None, 'not filled in yet: start$'), ((path, '0' * 64), 'evidence of its own'), ((path, digest.upper()), 'evidence of its own'),
                               ((path, digest[:-1]), 'evidence of its own'), (table['kernel'], 'evidence of its own'),
                               ((path, '1' * 64), 'step start is not the file'), ((table['kernel'][0], digest), 'step start is not the file'),
                               ((str(self.evidence / 'link'), digest), 'step start is not the file'), ((str(self.evidence), digest), 'step start is not the file')):
            with self.subTest(wrong), patch.object(g, 'RACE_STEPS', steps(wrong)):
                # The controller asks as well, before it uses up an attempt.
                for ask in (g.require_selection, lambda: self.found(manifest(RECIPE))):
                    self.commands = []
                    with self.assertRaisesRegex(ValueError, message):
                        ask()
                    self.assertEqual(self.commands, [])
        with patch.object(g, 'RACE_STEPS', steps((str(self.evidence / 'none'), digest))), self.assertRaises(FileNotFoundError):
            g.require_selection()

    def test_a_race_plan_of_another_form_is_refused(self):
        def rewrite(change):
            def plan(folder):
                path = folder / 'genesis-custom.json'
                added = json.loads(path.read_text())
                added = change(added) or added
                path.write_text(json.dumps(added, separators=(',', ':')) + '\n')
            return plan
        def steps(added): return added['runtime_upgrade_to_keyed_v1']['payload']
        def file(folder): return folder / 'genesis-custom.json'
        form, ours = 'must hold the steps and the draw, in the compact form', 'must start from our foundation and have the form|must have the heights and the evidence'
        def last(**values): return rewrite(lambda added: steps(added)['stock']['retire'].update(values))
        def old_form(added):
            stock = steps(added)['stock']
            stock.update({f'retire_{name}': value for name, value in stock.pop('retire').items()})
        for number, (plan, message) in enumerate((
                (lambda folder: file(folder).write_text(json.dumps(json.loads(file(folder).read_text()), indent=2) + '\n'), form),
                (lambda folder: file(folder).write_text(file(folder).read_text().strip()), form),
                (lambda folder: file(folder).chmod(0o644), 'invalid Taira input or output'),
                (lambda folder: folder.chmod(0o755), 'owner-only directory'), (lambda folder: (folder / 'more').touch(), 'unexpected race plan'),
                (lambda folder: (folder / 'schema.hex').unlink(), 'unexpected race plan'),
                (rewrite(lambda added: dict(list(added.items())[:1])), form), (rewrite(lambda added: dict(list(added.items())[1:])), form),
                (rewrite(lambda added: dict(added, more=dict(id='more', payload=1))), form),
                (rewrite(lambda added: added['sumeragi_pq_beacon'].update(more=1)), form), (rewrite(lambda added: added['sumeragi_pq_beacon'].update(id='other')), form),
                (rewrite(lambda added: added['sumeragi_pq_beacon'].update(payload='v2')), 'must select the draw with ML-DSA-65 keys exactly once'),
                (rewrite(lambda added: steps(added).update(baseline='6' * 64)), ours), (rewrite(lambda added: steps(added).update(cutover_height=51)), ours),
                (rewrite(lambda added: steps(added)['stock'].update(cutover_height=2880)), ours),
                (rewrite(lambda added: steps(added)['stock'].update(start_qualification='1' * 64)), ours),
                (rewrite(lambda added: steps(added).pop('stock') and None), ours),
                (rewrite(lambda added: steps(added).update(stock=None)), ours),
                # The last step is an object with exactly three fields.
                (rewrite(lambda added: steps(added)['stock'].pop('retire') and None), ours), (rewrite(lambda added: steps(added)['stock'].update(retire=None)), ours),
                (rewrite(lambda added: steps(added)['stock'].update(retire={})), ours), (rewrite(lambda added: steps(added)['stock']['retire'].pop('selection') and None), ours),
                (rewrite(lambda added: steps(added)['stock']['retire'].pop('height') and None), ours), (rewrite(old_form), ours),
                (last(more=1), ours), (last(height=147), ours), (last(height='146'), ours), (last(qualification='1' * 64), ours),
                (rewrite(lambda added: steps(added).update(more={})), ours), (rewrite(lambda added: steps(added).update(next_height=170)), ours),
                (rewrite(lambda added: steps(added)['stock'].update(more=dict(height=170))), ours),
                (last(selection='x'), 'must lead to a selection of its own'), (last(selection=None), 'must lead to a selection of its own'),
                (rewrite(lambda added: steps(added)['stock']['retire'].update(selection=steps(added)['stock']['cutover_selection'])), 'must lead to a selection of its own'),
                (rewrite(lambda added: steps(added).update(kernel_selection=g.BRIDGE_SELECTION)), 'must lead to a selection of its own'))):
            with self.subTest(number), self.assertRaisesRegex(ValueError, message):
                self.found(manifest(RECIPE), plan=plan)
            self.assertEqual(self.children, [])

    def test_block_one_fixes_the_chosen_time_between_two_blocks(self):
        self.assertEqual(self.found(manifest(RECIPE)), 'new')
        generate = self.commands[0]
        self.assertEqual(generate[generate.index('--block-cadence-ms') + 1], str(g.BLOCK_CADENCE_MS))

        def parameters(document, place=0): return document['transactions'][place]['parameters']
        def lanes(document): return parameters(document)['custom']['sumeragi_lane_policy']['payload']['lane_params']
        for number, change in enumerate((
                lambda d: lanes(d).update(block_cadence_ms=1000), lambda d: lanes(d).clear(),
                lambda d: parameters(d)['sumeragi'].update(block_cadence_ms=1000), lambda d: parameters(d)['sumeragi'].update(block_cadence_ms=4000.0),
                lambda d: parameters(d)['sumeragi'].update(block_cadence_ms='4000'), lambda d: parameters(d)['sumeragi'].pop('block_cadence_ms'),
                lambda d: parameters(d).pop('sumeragi'), lambda d: d['transactions'][1].update(parameters=dict(sumeragi=dict(block_cadence_ms=4000))))):
            def changed(document):
                document = json.loads(json.dumps(document))
                change(document)
                return document
            with self.subTest(number), self.assertRaisesRegex(ValueError, 'must fix 4000 ms between two blocks'):
                self.found(changed(manifest(RECIPE)))
            self.assertEqual(self.children, [])
            with self.subTest(number, signed=True), self.assertRaisesRegex(ValueError, 'must fix 4000 ms between two blocks'):
                self.found(manifest(RECIPE), sign=changed)

        # A longer time than the one after which a validator sends a block again is refused.
        for defect, place in ((3999, lanes), *((value, lambda d: parameters(d)['sumeragi']) for value in (3999, None, '5000', 5000.0))):
            def changed(document):
                document = json.loads(json.dumps(document))
                place(document).update(payload_retry_interval_ms=defect)
                return document
            for values in (dict(document=changed(manifest(RECIPE))), dict(document=manifest(RECIPE), sign=changed)):
                with self.subTest(defect), self.assertRaisesRegex(ValueError, 'must not send a block again before the next one is due'):
                    self.found(**values)
        self.assertEqual(self.found(json.loads(json.dumps(manifest(RECIPE)).replace(': 5000', ': 4000'))), 'new')

    def test_the_owner_reads_what_block_one_decides(self):
        text = '\n'.join(g.choices())
        self.assertIn('Shortest gap between two blocks while work is waiting: 4 seconds. Without work no block is made. This is the value of the Taira template. It can be changed until the signature, and never after it.\n', text)
        self.assertIn('In 3,600 blocks, which last at least 4.0 hours, it pays at most 50 for one account and 1000 in all.', text)
        self.assertIn('0.0001 per instruction', text)
        self.assertIn('With CanManageFeeSponsorProgram the SCCP operator may change the sponsor program', text)
        self.assertIn('The key of the SCCP operator administers the network. It sets the fees and the other parameters', text)
        line, = [line for line in text.splitlines() if line.startswith('All rights of the SCCP operator by name: ')]
        # These are the rights that genesis really gives to this key.
        self.assertEqual(self.found(manifest(RECIPE)), 'new')
        given = {row['Grant']['Permission']['object']['name'] for transaction in self.signed['transactions'] for row in transaction['instructions']
                 if isinstance(row, dict) and 'Permission' in row.get('Grant', {}) and row['Grant']['Permission']['destination'] == 'operator'}
        self.assertEqual(line.split(': ', 1)[1], ', '.join(sorted(given)) + '.')
        self.assertLessEqual({'CanSetParameters', 'CanManageFeeSponsorProgram', 'CanGovernSoracloudFhe', 'DpnAdmin'}, given)
        self.assertIn('Only a contract that Parliament has accepted may bring its own.', text)
        self.assertIn('The SCCP operator gets 10,000 XOR, so that the operator key can pay for its own transactions, for example a change of the prices.', text)
        self.assertIn('An account without any right gets 100 XOR. It sends the supports', text)
        self.assertIn(f'Public key: {CLOCK}', text)
        self.assertIn('Test coins in block 1: 1,000,000,000 XOR for the faucet and the account that opens new accounts, each; 100,000,000 XOR for', text)
        self.assertIn('10 XOR for each of the three service accounts, for fees; 1,000,000,000 KUSD for the faucet.', text)
        self.assertIn('exactly 4 places for validators', text)
        self.assertIn('kernel 26, cutover 50, lifecycle 74, start 98, race_cutover 122, retire 146. Block 146 comes 10 minutes after block 1 at the earliest, '
                      'and only if enough transactions ask for blocks. No step comes earlier than 30 minutes after the time that stands in block 1.', text)
        with patch.multiple(g, BLOCK_CADENCE_MS=1000, OPERATOR_MANAGES_SPONSOR=False):
            text = '\n'.join(g.choices())
        self.assertIn('while work is waiting: 1 seconds. Without work no block is made. This is the value of the Taira template. It can be changed until the signature, and never after it.', text)
        self.assertIn('at least 60 minutes, it pays', text)
        self.assertNotIn('CanManageFeeSponsorProgram', text)

    def test_block_one_gives_out_the_announced_coins_and_four_places(self):
        def rows(document): return document['transactions'][-1]['instructions']
        def bonds(document): return document['transactions'][0]['parameters']['custom']['sumeragi_npos_parameters']['payload']
        more = dict(Mint=dict(Asset=dict(destination='xor#stranger', object='7')))
        other, places = 'other test coins than announced', 'exactly four places for validators'
        for number, (change, message) in enumerate((
                (lambda d: rows(d).append(more), other), (lambda d: rows(d).pop(), other),
                (lambda d: rows(d)[-1]['Mint']['Asset'].update(object='2000000000'), other),
                (lambda d: rows(d)[-1]['Mint']['Asset'].update(destination='xor#faucet'), other),
                (lambda d: bonds(d).update(max_validators=5), places), (lambda d: bonds(d).update(max_validators=True), places),
                (lambda d: bonds(d).update(min_self_bond='1'), places), (lambda d: bonds(d).pop('min_self_bond'), places))):
            def changed(document):
                document = json.loads(json.dumps(document))
                change(document)
                return document
            for values in (dict(document=changed(manifest(RECIPE))), dict(document=manifest(RECIPE), sign=changed)):
                with self.subTest(number, signed='sign' in values), self.assertRaisesRegex(ValueError, message):
                    self.found(**values)

    def test_no_transaction_of_block_one_moves_money_too_often_for_the_proofs_of_execution(self):
        """With 18 movements in one transaction all validators of a trial gave up these proofs at block 1 (2 January 2027)."""
        source = (Path(g.__file__).resolve().parents[1] / 'crates/iroha_data_model/src/parameter/fastpq_source.rs').read_text()
        limit, = re.findall(r'fn bootstrap\(\).*?intrinsic: .*?max_deltas: (\d+),', source, re.S)
        self.assertEqual((g.MOVEMENTS_PER_TRANSACTION, int(limit)), (16, 16))

        def bonds(count, *others): return dict(instructions=[*(dict(RegisterCitizen=dict(owner=str(number), amount='1000000')) for number in range(count)), *others])
        self.found(manifest(RECIPE))
        self.assertEqual([g._movements(row) for row in self.signed['transactions']], [2, 0, 1, 16, 15])
        quiet = ({'Register': dict(Account=dict(id='other'))}, grant('CanRegisterAccount', 'genesis'), frame(g.NATIVE_INSTRUCTIONS[0]))
        for count, others, good in ((16, quiet, True), (17, (), False), (15, (dict(RegisterPublicLaneValidator={}), dict(RegisterPublicLaneValidator={})), False)):
            def longer(document):
                document = json.loads(json.dumps(document))
                document['transactions'].append(bonds(count, *others))
                return document
            for values in (dict(document=longer(manifest(RECIPE))), dict(document=manifest(RECIPE), sign=longer)):
                with self.subTest(count, signed='sign' in values):
                    if good:
                        self.assertEqual(self.found(**values), 'new')
                    else:
                        with self.assertRaisesRegex(ValueError, 'transaction 6 of 6 of genesis moves money 17 times. With more than 16 '):
                            self.found(**values)
        # Every way to move money that genesis may name, once each, and nothing else.
        moving = [{kind: dict(Asset={})} for kind in ('Mint', 'Burn', 'Transfer')] + [{name: {}} for name in (
            'RegisterCitizen', 'RegisterPublicLaneValidator', 'FundFeeSponsorProgram')]
        for row in moving:
            self.assertEqual(g._movements(dict(instructions=[row])), 1, row)
        self.assertEqual(g._movements(dict(instructions=[*moving, *quiet, dict(Transfer=dict(Domain={})), *(
            {name: {}} for name in sorted(g.PLAIN_INSTRUCTIONS - {'Mint'} - {next(iter(row)) for row in moving}))])), 6)
        self.assertEqual(g._movements({}), 0)
        # There must be a transaction before the one of the operator.
        document = manifest(RECIPE)
        document['transactions'][0].pop('instructions')
        with self.assertRaisesRegex(ValueError, 'must not register the SCCP operator in its first transaction'):
            self.found(document)

    def test_the_gap_between_two_blocks_is_one_plain_line(self):
        """The signature is tied to one tree, so there is no second line that has to follow a decision."""
        source = Path(g.__file__).read_text()
        self.assertEqual(re.findall(r'^BLOCK_CADENCE\w* = .*$', source, re.M), ['BLOCK_CADENCE_MS = 4000'])

    def test_genesis_keeps_the_draw_the_steps_and_the_notice(self):
        def custom(document): return document['transactions'][0]['parameters']['custom']
        draw, steps, keyed = 'must select the draw with ML-DSA-65 keys exactly once', 'other race steps than the program has planned', 'runtime_upgrade_to_keyed_v1'
        notice, once = '30 minutes of notice and 10,800 heights', 'exactly one runtime_upgrade_policy_v1'
        # A main network gives days of notice.
        late = dict(NOTICE, activation=dict(approval_cushion_ms=0, blocks=1, ms=604800000))
        # The flag says whether the prepared genesis can have the same defect.
        for number, (change, message, before) in enumerate((
                (lambda d: custom(d).pop('sumeragi_pq_beacon'), draw, False), (lambda d: custom(d)['sumeragi_pq_beacon'].update(payload='v2'), draw, False),
                (lambda d: custom(d)['sumeragi_pq_beacon'].update(payload=dict(v1=None)), draw, False),
                (lambda d: d['transactions'][1].update(parameters=dict(custom=dict(sumeragi_pq_beacon=custom(d)['sumeragi_pq_beacon']))), draw, False),
                (lambda d: d['transactions'][0]['parameters']['sumeragi'].update(beacon='sumeragi_pq_beacon'), draw, False),
                (lambda d: custom(d).pop(keyed), f'exactly one {keyed}', False), (lambda d: custom(d)[keyed]['payload'].update(kernel_height=2400), steps, False),
                (lambda d: custom(d)[keyed]['payload'].update(schema='0' * 64), steps, False),
                (lambda d: d['transactions'][1].update(parameters=dict(custom={keyed: custom(d)[keyed]})), f'exactly one {keyed}', False),
                (lambda d: custom(d).pop('runtime_upgrade_policy_v1'), once, False),
                *((lambda d, wrong=wrong: custom(d)['runtime_upgrade_policy_v1'].update(payload=wrong), notice, True) for wrong in (
                    late, dict(NOTICE, disable=late['activation']), dict(NOTICE, support_window_blocks=1), dict(NOTICE, support_window_blocks=604800),
                    dict(NOTICE, support_window_blocks=10800.0), dict(NOTICE, more=1), dict(NOTICE, activation=dict(approval_cushion_ms=1, blocks=1, ms=1800000)),
                    dict(NOTICE, activation=dict(approval_cushion_ms=0, blocks=True, ms=1800000)), dict(NOTICE, activation=dict(blocks=1, ms=1800000)), {}, None)))):
            def changed(document):
                document = json.loads(json.dumps(document))   # The fixtures share their parts.
                change(document)
                return document
            with self.subTest(number), self.assertRaisesRegex(ValueError, message):
                self.found(manifest(RECIPE), sign=changed)
            self.assertEqual(len(self.children), 4)
            if before:
                with self.subTest(number, before=True), self.assertRaisesRegex(ValueError, message):
                    self.found(changed(manifest(RECIPE)))
                self.assertEqual(self.children, [])
        # Another order of the same notice says the same.
        def turned(document):
            custom(document)['runtime_upgrade_policy_v1']['payload'] = dict(reversed(NOTICE.items()))
            return document
        self.assertEqual(self.found(manifest(RECIPE), sign=turned), 'new')
        # And what the generator must not have written already, or must have written in front of the steps.
        for number, change in enumerate((
                lambda d: custom(d).update(sumeragi_pq_beacon=dict(id='sumeragi_pq_beacon', payload='v1')), lambda d: custom(d).update({keyed: dict(id=keyed, payload={})}),
                lambda d: custom(d).update(runtime_provenance_policy_v1=dict(id='runtime_provenance_policy_v1', payload={})),
                lambda d: custom(d).pop('runtime_upgrade_policy_v1'),
                lambda d: d['transactions'][1].update(parameters=dict(custom={RECIPE: custom(d).pop(RECIPE)})))):
            document = manifest(RECIPE)
            change(document)
            with self.subTest(number), self.assertRaisesRegex(ValueError, 'genesis is not ready for the race plan'):
                self.found(document)
            self.assertEqual(self.children, [])

    def test_block_one_opens_nothing_that_could_cost_the_races_a_step(self):
        cost, later = 'genesis does something that the race steps are not planned for: ', 'which would stop a race step'
        role = {'Register': dict(Role=dict(id='any', permissions=[dict(name='CanReadStateScope', payload=None)], grant_to='genesis'))}
        for row, message in ((dict(OpenAssetEscrow=dict(escrow_id='any')), cost), (dict(OpenAssetLock=dict(id='any')), cost), (dict(BeginAmxV1={}), cost),
                             (dict(RegisterRuntimeObligation={}), cost), (dict(PreparePrivateSettlementBundle={}), cost), (dict(Mint={}, OpenAssetEscrow={}), cost),
                             ({'Register': dict(Trigger=dict(id='any'))}, cost), ({'Mint': dict(TriggerRepetitions={})}, cost), ({'Transfer': dict(Asset={})}, cost),
                             (grant('CanReadStateRow', 'genesis', dict(table='world.assets', key_hex='ff')), 'must not name CanReadStateRow, ' + later),
                             (grant('CanPublishContentBundle', 'genesis'), 'must not name CanPublishContentBundle, ' + later), (role, 'must not name CanReadStateScope, ' + later)):
            for place in (0, 2):
                def changed(document):
                    document['transactions'][place]['instructions'].append(row)
                    return document
                with self.subTest(row, place=place), self.assertRaisesRegex(ValueError, message):
                    self.found(changed(manifest(RECIPE)))
                self.assertEqual(self.children, [])
                with self.subTest(row, place=place, signed=True), self.assertRaisesRegex(ValueError, message):
                    self.found(manifest(RECIPE), sign=changed)
        # The real names, so that the list cannot allow one of them by mistake.
        root = Path(g.__file__).resolve().parents[1]
        opened = set(re.findall(r'pub struct (\w+) ', (root / 'crates/iroha_data_model/src/isi/escrow.rs').read_text()))
        self.assertIn('OpenAssetEscrow', opened)
        self.assertEqual(opened & g.PLAIN_INSTRUCTIONS, set())
        self.assertIn(f'const NAME: &str = "{g.LATER_PERMISSIONS[0]}";', (root / 'crates/iroha_core/src/runtime/state_row_permission.rs').read_text())

    def test_every_validator_takes_its_seat_right_after_the_signature(self):
        rows, kept = [], {}

        def keep(output):
            rows.extend(g.seat_rows(output))
            kept.update({str(path.relative_to(output)): path.read_bytes() for path in output.glob('pq/*/pq-finality/**/*') if path.is_file()})
        self.assertEqual(self.found(manifest(RECIPE), after=keep), 'new')
        daemon, sha = str(self.output / 'bin/iroha3d_taira'), sha256(b'signed by the operator').hexdigest()
        seats = [self.output / 'pq' / role / 'pq-finality' for role in g.SLUGS]
        enrollments = [item for seat in seats for item in ('--enrollment', str(seat / 'export/enrollment.norito'))]
        # First all four make their keys, and only then each writes down all four. Each works in a folder of its own.
        self.assertEqual(self.commands[-8:], [
            *([daemon, 'enroll', '--network-id', 'new', '--genesis-authority', GENESIS_KEY, '--validator', key,
               '--replicas', '3', '--retain-public-stock', *(['--omit-decision-export'] if place else [])]
              for place, key in enumerate(VOTERS)),
            *[[daemon, 'pins', '--genesis', str(self.output / 'network/genesis.signed.nrt'), '--genesis-sha256', sha,
               '--network-id', 'new', '--chain', g.CHAIN_ID, *enrollments]] * 4])
        for role, seat in zip(g.SLUGS, seats, strict=True):
            self.assertEqual([self.folders[f'seat-{role}'], self.folders[f'pins-{role}']], [seat.parent] * 2)
        # The rows are what the installer puts into its signed inventory.
        self.assertEqual(rows, [dict(
            validator=role, source_path=str(seat), pins_sha256=sha256(kept[f'pq/{role}/pq-finality/pins.norito']).hexdigest(),
            enrollment_sha256=sha256(kept[f'pq/{role}/pq-finality/export/enrollment.norito']).hexdigest())
            for role, seat in zip(g.SLUGS, seats)])
        # A second attempt has a folder and a network of its own, and so it has other keys.
        first, second = rows[:], []
        self.assertEqual(self.found(manifest(RECIPE), after=lambda output: second.extend(g.seat_rows(output))), 'new')
        self.assertFalse({row['source_path'] for row in first} & {row['source_path'] for row in second})

    def test_a_seat_that_is_not_private_or_not_its_own_stops_the_founding(self):
        private, last = 'expected only owner-only folders and files', g.SLUGS[3]

        def at(role, change):
            return lambda folder, name: change(folder) if name == role else None
        enrolled = 'export/enrollment.norito'
        for number, (change, message) in enumerate((
                (lambda f: (f / 'custody/execution.seed').chmod(0o640), private), (lambda f: (f / 'custody').chmod(0o750), private),
                (lambda f: os.link(f / 'custody/execution.seed', f / 'custody/copy'), private),
                (lambda f: (f / 'custody/link').symlink_to(f / 'custody/execution.seed'), private),
                (lambda f: f.chmod(0o755), 'owner-only directory'),
                (lambda f: f.rename(f.with_name('elsewhere')), 'No such file'))):
            for step in ('take', 'pins'):
                with self.subTest(number, step=step), self.assertRaisesRegex((ValueError, OSError), message):
                    self.found(manifest(RECIPE), **{step: at(last, change)})
        for change, message in ((lambda f: (f / enrolled).unlink(), 'No such file'), (lambda f: (f / enrolled).write_bytes(b''), 'invalid Taira input'),
                                (lambda f: (f / 'pins.norito').unlink(), 'No such file'), (lambda f: (f / 'pins.norito').write_bytes(b''), 'invalid Taira input'),
                                (lambda f: (f / 'pins.norito').write_bytes(b'other'), 'the same list of keys'),
                                (lambda f: (f / enrolled).write_bytes((f.parent.with_name(g.SLUGS[0]) / 'pq-finality' / enrolled).read_bytes()), 'a key of its own')):
            with self.subTest(message), self.assertRaisesRegex((ValueError, OSError), message):
                self.found(manifest(RECIPE), pins=at(last, change))
        # A program that refuses one seat stops everything, and no other seat is made after it.
        for name, done in ((f'seat-{g.SLUGS[1]}', 2), (f'pins-{g.SLUGS[1]}', 6)):
            with self.subTest(name), self.assertRaisesRegex(RuntimeError, f'Taira {name} failed'):
                self.found(manifest(RECIPE), fail=name)
            signed, = (index for index, args in enumerate(self.commands) if args[1:3] == ['genesis', 'sign'])
            self.assertEqual(len(self.commands) - signed - 1, done)

    def test_no_step_of_the_founding_can_reach_the_old_ceremony(self):
        """It works only with BLS keys, and our validators vote with ML-DSA-65 keys, so it can never found this network."""
        scripts = Path(g.__file__).parent
        old = re.compile('|'.join(('taira_beacon_bootstrap', 'beacon-bootstrap', 'prepare-beacon-inputs', 'beacon-inputs', 'beacon-validator-unit',
                                   'prepare_beacon', 'beacon_bootstrap"\\]\\[', 'beacon_activate', 'BeaconActivate', 'final_units', 'global.beacon', 'units-beacon')))
        ours = [*sorted(scripts.glob('taira_deploy_*.py')), *sorted(scripts.glob('taira_kusd_*.py')), scripts / 'deploy_taira.py',
                scripts / 'taira_local_rehearsal.py']
        self.assertLess({'taira_deploy_genesis.py', 'taira_deploy_host.py', 'taira_deploy_reset.py', 'taira_kusd_commission.py'}, {path.name for path in ours})
        allowed = {  # Files of other networks on the same host, which nobody may touch. The names only prove what lies there.
            'taira_deploy_host.py': ['global-beacon'], 'taira_kusd_original.py': ['global-beacon']}
        for path in ours:
            with self.subTest(path.name):
                self.assertEqual(old.findall(path.read_text()), allowed.get(path.name, []))
        # The older helper has its own way to the ceremony. We use only other parts of it.
        for path in ours:
            used = set(re.findall(r'\b(?:native|retry|deploy\.retry)\.(\w+)', path.read_text()))
            self.assertFalse(used & {'prepare_beacon_arguments', 'native_beacon_ceremony', 'beacon_completed_rows'}, path.name)
        # It is not one of the nine programs of the release.
        names = (scripts.parent / 'crates/iroha_cli/src/taira.rs').read_text().split('RELEASE_BINARIES', 1)[1].split('];', 1)[0]
        self.assertEqual(len(re.findall(r'\(\s*"', names)), 9)
        self.assertNotIn('beacon', names)

    def test_signed_genesis_must_carry_exactly_our_one_time_keys(self):
        name = 'sumeragi_xmss_v1'
        def custom(document): return document['transactions'][0]['parameters']['custom']
        def roster(document): return custom(document)[name]['payload']
        for number, change in enumerate((
                lambda d: custom(d).pop(name), lambda d: custom(d)[name].update(id='other'),
                lambda d: d['transactions'][1].update(parameters=dict(custom={name: custom(d)[name]})),
                lambda d: custom(d)[name].update(payload=roster(d)[:-1] + '9'), lambda d: custom(d)[name].update(payload=roster(d)[:-80]),
                lambda d: custom(d)[name].update(payload=roster(d)[:80] * 4), lambda d: custom(d)[name].update(payload=roster(d) + roster(d)[:80]),
                lambda d: custom(d)[name].update(payload=[roster(d)[:80]] * 4))):
            def changed(document):
                change(document)
                return document
            with self.subTest(number), self.assertRaisesRegex(ValueError, f'exactly one {name}|exactly the XMSS keys of our validators'):
                self.found(manifest(RECIPE), sign=changed)

    def test_every_validator_gets_the_private_sccp_key_that_the_generator_made_for_it(self):
        self.found(manifest(RECIPE))
        self.assertEqual(self.seated, [f'private {index}' for index in range(4)])
        for number, outbound in enumerate((
                lambda seat: seat.chmod(0o750), lambda seat: (seat / 'private').chmod(0o640), lambda seat: (seat / 'private').unlink(),
                lambda seat: (seat / 'more').mkdir(), lambda seat: seat.rename(seat.with_name('other')))):
            with self.subTest(number), self.assertRaises((ValueError, FileNotFoundError)):
                self.found(manifest(RECIPE), outbound=outbound)
            self.assertFalse(any('seat-parliament' in args for args in self.commands))
        with self.assertRaisesRegex(ValueError, 'must have one table sumeragi without xmss_issuer_dir and sccp_fixture_dir'):
            self.found(manifest(RECIPE), configs=[config().replace('role =', 'sccp_fixture_dir = "elsewhere"\nrole =')] * 4)

    def test_genesis_names_for_each_validator_the_sccp_key_in_its_own_folder(self):
        def exchanged(document):
            rows = document['transactions'][0]['parameters']['custom']['sccp_outbound_seats_v1']['payload']
            first, second = ([row for row in rows if row['validator'] == VOTERS[seat]][0] for seat in (1, 2))
            for name in ('key', 'proof_of_possession'):
                first[name], second[name] = second[name], first[name]
            return document
        other = 'SCCP key of taira-validator-2 in genesis is not the one that lies in its folder'
        with self.assertRaisesRegex(ValueError, other):
            self.found(exchanged(manifest(RECIPE)))
        self.assertEqual(self.children, [])
        with self.assertRaisesRegex(ValueError, other):
            self.found(manifest(RECIPE), sign=exchanged)

        def says(change):
            def outbound(seat):
                if seat.parent.name == 'peer1':
                    change(seat.with_name('sccp-fixture.json'))
            return outbound
        right = dict(key='1' * 96, validator=VOTERS[1])
        for number, (change, message) in enumerate((
                *((lambda path, wrong=wrong: path.write_text(json.dumps(wrong)), other) for wrong in (
                    dict(right, key='4' * 96), dict(right, validator=VOTERS[2]), dict(right, more=1), dict(key=right['key']), [right])),
                (lambda path: path.write_text('{'), 'Expecting'), (lambda path: path.chmod(0o666), 'invalid Taira input'),
                (lambda path: (path.rename(path.with_name('other')), path.symlink_to('other')), 'invalid Taira input'))):
            with self.subTest(number), self.assertRaisesRegex(ValueError, message):
                self.found(manifest(RECIPE), outbound=says(change))
            self.assertEqual(self.children, [])
        with self.assertRaises(FileNotFoundError):
            self.found(manifest(RECIPE), outbound=says(Path.unlink))

    def test_bound_selection_and_ballot_capacity_are_required(self):
        for field, value in (("id", "other"), ("payload", "0" * 64), ("payload", None)):
            def tamper(document):
                document["transactions"][0]["parameters"]["custom"][RECIPE][field] = value
                return document
            with self.subTest(field, value=value), self.assertRaisesRegex(ValueError, "runtime selection"):
                self.found(manifest(RECIPE), sign=tamper)
        for value in (None, {}, dict(id="parliament_ballot_v1", payload={}),
                      dict(id="parliament_ballot_v1", payload=dict(max_verification_reservations_per_block=True,
                                                                   max_verifier_input_bytes_per_block=0))):
            doc = manifest(RECIPE)
            doc["transactions"][0]["parameters"]["custom"]["parliament_ballot_v1"] = value
            with self.subTest(value), self.assertRaisesRegex(ValueError, "anonymous ballot"):
                self.found(doc)
        doc = manifest(RECIPE)
        doc["transactions"].append(dict(parameters=dict(custom=dict(parliament_ballot_v1={}))))
        with self.assertRaisesRegex(ValueError, "exactly one anonymous ballot"):
            self.found(doc)

    def test_nobody_may_register_a_trigger_after_block_one(self):
        name = 'trigger_registration_policy_v1'
        signed = []
        self.assertEqual(self.found(manifest(RECIPE), sign=lambda document: signed.append(document) or document), 'new')
        self.assertEqual(signed[0]['transactions'][0]['parameters']['custom'][name], {'id': name, 'payload': []})
        self.assertEqual(self.found(manifest(RECIPE), sign=lambda document: document), 'new')

        def changed(document, defect):
            document = json.loads(json.dumps(document))
            custom = document['transactions'][0]['parameters']['custom']
            row = custom.setdefault(name, dict(id=name, payload=[]))
            if defect == 'missing':
                del custom[name]
            elif defect == 'twice':
                document['transactions'].append(dict(parameters=dict(custom={name: row})))
            elif defect == 'id':
                row['id'] = 'other'
            else:
                row['payload'] = defect
            return document
        for defect in ('missing', 'twice', 'id', None, {}, '', False, [''], ['operator']):
            refusal = self.assertRaisesRegex(ValueError, f'must carry exactly one {name}|nobody register a trigger after block 1')
            if defect != 'missing':     # The founding itself writes a missing one.
                with self.subTest(defect), refusal:
                    self.found(changed(manifest(RECIPE), defect))
                self.assertEqual(self.children, [])
            with self.subTest(defect, signed=True), refusal:
                self.found(manifest(RECIPE), sign=lambda document: changed(document, defect))

    def test_genesis_requires_one_signed_poll_stamp_of_22_bits(self):
        name = "application_poll_stamp_v1"
        for defect in ("missing", "twice", "id", 0, True, 20, 21, 23, 22.0, "22"):
            doc = manifest(RECIPE)
            custom = doc["transactions"][0]["parameters"]["custom"]
            if defect == "missing":
                del custom[name]
            elif defect == "twice":
                doc["transactions"].append(dict(parameters=dict(custom={name: custom[name]})))
            elif defect == "id":
                custom[name]["id"] = "other"
            else:
                custom[name]["payload"] = defect
            with self.subTest(defect), self.assertRaisesRegex(ValueError, "application poll stamp"):
                self.found(doc)

    def test_genesis_must_admit_every_signing_algorithm(self):
        four = ['ed25519', 'secp256k1', 'bls_normal', 'ml-dsa']
        for wrong, message in ((four, 'missing bls_small, gost3410.*, sm2, ml-dsa-87, aigis-sig2-sm3$'), ([], 'missing ed25519'),
                               (None, 'missing ed25519'), (ALL[:-1], 'missing aigis-sig2-sm3$'), (ALL[::-1], 'the list differs'),
                               (ALL + ALL[-1:], 'the list differs'), (ALL + ['new'], 'the list differs')):
            with self.subTest(wrong), self.assertRaisesRegex(ValueError, message):
                self.found(manifest(RECIPE, algorithms=wrong))
        for broken in ({}, dict(crypto_admission_policy=None), dict(crypto_admission_policy=ALL),
                       dict(crypto_admission_policy=dict(allowed_algorithms=ALL, more=1))):
            with self.subTest(broken), self.assertRaisesRegex(ValueError, 'must admit exactly'):
                self.found(manifest(RECIPE), sign=lambda document: dict(document, **broken) if broken else {
                    key: value for key, value in document.items() if key != 'crypto_admission_policy'})

    def test_the_algorithm_list_is_the_one_of_this_release(self):
        root = Path(g.__file__).resolve().parents[1]
        source = (root / 'crates/iroha_crypto/src/algorithm.rs').read_text()
        names = dict(re.findall(r'pub const (\w+): &str = "([^"]+)";', source))
        shown = dict(re.findall(r'Self::(\w+) => (\w+),', source.split('fn as_static_str', 1)[1].split('\n    }\n', 1)[0]))
        order = re.findall(r'Self::(\w+),', source.split('pub const ALL', 1)[1].split('];', 1)[0])
        self.assertEqual([names[shown[name]] for name in order], ALL)
        template = json.loads((root / 'configs/soranexus/taira/genesis.template.json').read_bytes())
        self.assertEqual(template['crypto_admission_policy'], dict(allowed_algorithms=ALL))

    def test_the_operator_gets_every_permission_that_only_genesis_can_give(self):
        for mode in (0o600, 0o644):
            self.found(manifest(RECIPE), mode=mode)
            self.assertEqual(self.mode, mode)
        first, second, third, *coins_given = self.signed['transactions']
        for name in ('sumeragi_xmss_v1', 'trigger_registration_policy_v1', g.DRAW[0], g.RACE_PARAMETER):
            first['parameters']['custom'].pop(name)     # Each has a test of its own, and so have the fees.
        first['parameters']['custom']['root_fees_v1']['payload'].update(FEES)
        # The operator and the money stand in the transaction before. See the test of its own.
        del first['instructions'][-4:]
        self.assertEqual(first, manifest(RECIPE)['transactions'][0])
        third['instructions'][1]['StageFeeSponsorProgramRevision']['revision']['asset_budgets'][0].update(GENEROUS)
        self.assertEqual([third, *coins_given], manifest(RECIPE)['transactions'][2:])
        # The right of `OPERATOR_MANAGES_SPONSOR` comes first. See the test of its own.
        self.assertEqual(second['instructions'].pop(1), grant('CanManageFeeSponsorProgram', payload=dict(sponsor='genesis')))
        added = [row['Grant']['Permission'] for row in second['instructions'][1:-7]]
        self.assertEqual(second['instructions'][:1] + second['instructions'][-1:], manifest(RECIPE)['transactions'][1]['instructions'][::2])
        self.assertEqual({row['destination'] for row in added}, {'operator'})
        self.assertEqual([row['object'] for row in added], g._first_permissions())
        self.assertEqual(len({json.dumps(row) for row in added}), 29 + 8 + 6 + 2 + 6 * (3 + 16))
        # With the one for the FHE policy, which the seating command has written.
        self.assertEqual(sum(row['Grant']['Permission']['destination'] == 'operator' for transaction in self.signed['transactions']
                             for row in transaction['instructions'] if 'Permission' in (row.get('Grant', {}) if isinstance(row, dict) else {})), 160)
        # The native signer accepts exactly these forms.
        self.assertIn(dict(name='CanOperateSorafsRepair', payload=dict(
            provider_id=['E4F695DB2D8415A3EC875D8EAAFCF6EAF4A2F05679C73DBAD74E7C5AB5308FA6'])), [row['object'] for row in added])
        self.assertIn(dict(name='CanVoteOracleChangeStage', payload=dict(
            stage=dict(oracle_change_stage='PolicyJury', value=None))), [row['object'] for row in added])
        # The six publisher permissions come in one role, in the order in which the native signer writes them back.
        role = second['instructions'][-7]['Register']['Role']
        self.assertEqual((role['id'], role['grant_to']), ('space_directory_publisher', 'operator'))
        self.assertEqual(role['permissions'], [dict(name='CanPublishSpaceDirectoryManifest', payload=dict(dataspace=space))
                                               for space in sorted(g.DATASPACES.values())])
        self.assertEqual(set(g.DATASPACES), {'dpn', 'is2', 'public', 'cbsi', 'is', 'bpng'})

    def test_the_operator_and_the_account_for_the_supports_get_their_money(self):
        self.assertEqual(self.found(manifest(RECIPE)), 'new')
        self.assertTrue(self.clock[0].endswith('/bin/iroha'))
        self.assertEqual(self.clock[1:], ['--machine', 'tools', 'address', 'convert', CLOCK, '--network-prefix', '369', '--format', 'json'])

        def mint(account, amount): return {'Mint': {'Asset': {'destination': f'xor#{account}', 'object': amount}}}
        register = {'Register': {'Account': dict(controller=None, id='clock', label=None, metadata={}, opaque_ids=[], uaid=None)}}
        rows = self.signed['transactions'][0]['instructions']
        # Each account first, and then its money.
        self.assertEqual(rows, [*manifest(RECIPE)['transactions'][0]['instructions'], {'Register': dict(Account=dict(id='operator'))},
                                mint('operator', '10000'), register, mint('clock', '100')])
        self.assertEqual(json.dumps(self.signed).count('clock"'), 2)

        def without(row): return lambda rows: rows.remove(row)
        changes = dict(twice=lambda rows: rows.append(mint('operator', '10000')), more=lambda rows: rows.append(mint('clock', '100')),
                       poor=without(mint('operator', '10000')), absent=without(register), empty=without(mint('clock', '100')),
                       right=lambda rows: rows.append(grant('CanSetParameters', 'clock')),
                       role=lambda rows: rows.append({'Grant': dict(Role=dict(object='any', destination='clock'))}))
        for name, change in changes.items():
            def sign(document):
                document = json.loads(json.dumps(document))
                change(document['transactions'][0]['instructions'])
                return document
            with self.subTest(name), self.assertRaisesRegex(ValueError, 'must do exactly once|must only register the account that sends'):
                self.found(manifest(RECIPE), sign=sign)
        # The same account as the operator, or one of a validator.
        for name, configs in (('operator', [config()] * 4), ('faucet', [config()] * 4)):
            with self.subTest(name), self.assertRaisesRegex(ValueError, 'must do exactly once|must only register|must not be|one SCCP operator'):
                self.found(manifest(RECIPE), configs=configs, clock=json.dumps(dict(i105=dict(value=name, network_prefix=369))))
            self.assertEqual(self.children, [])

    def test_the_account_for_the_supports_comes_from_a_key_of_this_network(self):
        for answer in (None, '', 'no JSON', '{}', 'null', '{"i105": null}', '{"i105": {"value": "clock"}}', '{"i105": {"value": "", "network_prefix": 369}}',
                       '{"i105": {"value": "clock", "network_prefix": 753}}', '{"i105": {"value": 1, "network_prefix": 369}}'):
            with self.subTest(answer), self.assertRaisesRegex(ValueError, 'does not accept the public key|does not belong to this network'):
                self.found(manifest(RECIPE), clock=answer)
            self.assertEqual(self.commands, [])
        # The controller finds these before it uses up an attempt.
        for wrong in (None, '', 1, 'clock', CLOCK.lower(), CLOCK[:-1], CLOCK + '00', CLOCK + '\n', 'ee01a00f' + CLOCK[6:], g.OPERATOR):
            for ask in (g.require_selection, lambda: self.found(manifest(RECIPE))):
                self.commands = []
                with patch.object(g, 'CLOCK_KEY', wrong), self.subTest(wrong), self.assertRaisesRegex(ValueError, 'is not filled in yet|needs an Ed25519 public key of its own'):
                    ask()
                self.assertEqual(self.commands, [])

    def test_genesis_that_loses_or_misplaces_a_permission_is_refused(self):
        def without(document):
            document['transactions'][1]['instructions'].remove(grant('CanSetSorafsPricing'))
            return document

        def moved(document):
            document['transactions'][1]['instructions'].remove(grant('CanSetSorafsPricing'))
            document['transactions'][1]['instructions'].append(grant('CanSetSorafsPricing', 'other'))
            return document

        def twice(document):
            document['transactions'][0]['instructions'].append(grant('CanSetSorafsPricing'))
            return document
        for change in (without, moved, twice):
            with self.subTest(change.__name__), self.assertRaisesRegex(ValueError, 'must do exactly once: .*CanSetSorafsPricing'):
                self.found(manifest(RECIPE), sign=change)

        def role(document):
            found, = [row for row in document['transactions'][1]['instructions'] if 'space_directory_publisher' in json.dumps(row)]
            return found

        def no_role(document):
            document['transactions'][1]['instructions'].remove(role(document))
            return document

        def one_space_less(document):
            role(document)['Register']['Role']['permissions'].pop()
            return document

        def other_holder(document):
            role(document)['Register']['Role']['grant_to'] = 'other'
            return document
        for change in (no_role, one_space_less, other_holder):
            with self.subTest(change.__name__), self.assertRaisesRegex(ValueError, 'must do exactly once: .*space_directory_publisher'):
                self.found(manifest(RECIPE), sign=change)

    def test_storage_is_founded_with_the_public_data_of_this_release(self):
        self.found(manifest(RECIPE))
        *_, first, second, third, role, admission, _ = self.signed['transactions'][1]['instructions']
        data = json.loads(g.SORAFS.read_bytes())
        self.assertEqual([first, second, third], data['register_owner_accounts'])
        self.assertEqual([row['Register']['Account']['id'] for row in (first, second, third)], [row['owner'] for row in data['providers']])
        self.assertEqual(role, dict(Register=dict(Role=dict(id='sorafs_gateway_compliance_operator', permissions=[], grant_to='operator'))))
        self.assertEqual(admission, data['initialize_provider_admission'])
        # The readable part says what the native instruction contains.
        frame = b64decode(admission, validate=True)
        self.assertIn(b'iroha.sorafs.v1.provider_admission.initialize', frame)
        for value in (data['council']['policy_id_hex'], *(row['provider_id_hex'] for row in data['providers'])):
            self.assertIn(bytes.fromhex(value), frame)
        keys = b''.join(b'\x40' + b''.join(b'\x01' + bytes([byte]) for byte in bytes.fromhex(key)) for key in data['council']['trusted_signers_hex'])
        self.assertIn(b'\x03' + bytes(7) + keys + b'\x01' + bytes([data['council']['signature_threshold']]), frame)
        for row in data['providers']:
            self.assertIn(row['https_origin'].removeprefix('https://').encode(), frame)

        for place in range(-6, -1):
            def missing(document):
                document['transactions'][1]['instructions'].pop(place)
                return document

            def repeated(document):
                rows = document['transactions'][1]['instructions']
                rows.append(rows[place])
                return document
            for change in (missing, repeated):
                with self.subTest(place, change=change.__name__), self.assertRaisesRegex(ValueError, 'must do exactly once: '):
                    self.found(manifest(RECIPE), sign=change)

    def test_storage_data_that_does_not_fit_together_is_refused(self):
        data = json.loads(g.SORAFS.read_bytes())
        reserved = dict(data['providers'][0], provider_id_hex=g.RESERVED_PROVIDERS[0].hex())
        for broken in (dict(schema='other'), dict(initialize_provider_admission=data['initialize_provider_admission'][:-4]),
                       dict(register_owner_accounts=data['register_owner_accounts'][:2]), dict(providers=data['providers'][::-1]),
                       dict(providers=[data['providers'][0]] * 3), dict(providers=sorted([reserved, *data['providers'][1:]], key=lambda row: bytes.fromhex(row['provider_id_hex']))),
                       dict(register_compliance_role=dict(Register=dict(Role=dict(grant_to='somebody'))))):
            with TemporaryDirectory() as folder, patch.object(g, 'SORAFS', Path(folder) / 'data.json'):
                g.SORAFS.write_text(json.dumps(dict(data, **broken)))
                with self.subTest(list(broken)), self.assertRaisesRegex(ValueError, 'invalid SoraFS founding data'):
                    self.found(manifest(RECIPE))

    def test_the_operator_must_be_named_and_registered_once(self):
        def nameless(document): document['transactions'][0]['parameters']['custom'].pop('sccp_test_network_operator')
        def named_twice(document): document['transactions'][1]['parameters'] = document['transactions'][0]['parameters']
        def unregistered(document): document['transactions'][1]['instructions'].pop(1)
        def registered_twice(document): document['transactions'][0]['instructions'].append({'Register': dict(Account=dict(id='operator'))})
        for change, message in ((nameless, 'found 0 and 0'), (named_twice, 'found 2 and 1'), (unregistered, 'found 1 and 0'), (registered_twice, 'found 1 and 2')):
            document = manifest(RECIPE)
            change(document)
            with self.subTest(change.__name__), self.assertRaisesRegex(ValueError, 'name and register one SCCP operator, ' + message):
                self.found(document)

    def test_no_validator_may_use_the_account_with_these_permissions(self):
        for place in range(4):
            configs = [config()] * 4
            configs[place] = config(more='[network.soranet_vpn]\noperator_account_id = "operator"')
            with self.subTest(place), self.assertRaisesRegex(ValueError, 'must not be an account of a validator'):
                self.found(manifest(RECIPE), configs=configs)

    def test_a_storage_provider_is_nobody_else_on_this_network(self):
        owners = [row['owner'] for row in json.loads(g.SORAFS.read_bytes())['providers']]
        self.assertEqual(len(set(owners)), 3)
        for owner in owners:
            for row in ({'ActivatePublicLaneValidator': dict(lane_id=0, validator=owner)}, grant('CanRegisterAccount', owner), {'Mint': {'Asset': {'destination': f'xor#{owner}', 'object': '1'}}}):
                def changed(document):
                    document['transactions'][2]['instructions'].append(row)
                    return document
                for values in (dict(document=changed(manifest(RECIPE))), dict(document=manifest(RECIPE), sign=changed)):
                    with self.subTest(owner, row=next(iter(row))), self.assertRaisesRegex(ValueError, 'must only register the account of a storage provider'):
                        self.found(**values)

    def test_service_accounts_keep_only_what_the_service_does(self):
        """Every validator loads their keys, and the founding tool makes the faucet account an administrator."""
        services = [grant('CanEnrollFeeSponsorProgram', 'onboarding'), grant('CanRegisterAccount', 'onboarding', dict(domain='taira.universal')),
                    grant('CanManageAccountAlias', 'onboarding'), grant('CanPublishSpaceDirectoryManifestForAccountDomain', 'onboarding')]
        others = [grant('CanSetParameters', 'genesis'), *map(frame, g.NATIVE_INSTRUCTIONS), {'Register': dict(Domain=dict(id='faucet'))}]
        source = (Path(g.__file__).resolve().parents[1] / 'crates/iroha_deploy/src/sora_network.rs').read_text()
        source = source.split('fn append_localnet_contract_permissions_for_client(', 1)[1].split('\n}\n', 1)[0]
        strong = [grant(name, 'faucet') for name in sorted(set(re.findall(r'\bCan\w+', source)))]
        self.assertGreater(len(strong), 6)
        strong += [grant('CanEnrollFeeSponsorProgram', 'faucet'), grant('CanSetParameters', 'onboarding'), {'Grant': dict(Role=dict(object='any', destination='faucet'))},
                   {'Register': dict(Role=dict(id='any', permissions=[], grant_to='onboarding'))}]
        document = manifest(RECIPE)
        document['transactions'].append(dict(instructions=[*services[:2], *strong, *others, *services[2:]]))
        self.found(document)
        self.assertEqual(self.signed['transactions'][-1]['instructions'], [*services[:2], *others, *services[2:]])
        self.assertIn(services[0], self.signed['transactions'][1]['instructions'])

        for row in strong:
            def back(document):
                document['transactions'][0]['instructions'].append(row)
                return document
            with self.subTest(row), self.assertRaisesRegex(ValueError, 'gives a service account too much: '):
                self.found(manifest(RECIPE), sign=back)

    def test_the_sponsor_program_cannot_be_emptied_by_one_account(self):
        self.found(manifest(RECIPE))
        revision = self.signed['transactions'][2]['instructions'][1]['StageFeeSponsorProgramRevision']['revision']
        self.assertEqual(revision['asset_budgets'], [dict(LIMITS, asset_definition_id='xor', epoch_length_blocks=3600)])
        wanted = sponsor()
        wanted[1]['StageFeeSponsorProgramRevision']['revision']['asset_budgets'][0].update(LIMITS)
        self.assertEqual(self.signed['transactions'][2]['instructions'], wanted)

        def rows(document): return document['transactions'][2]['instructions']
        def staged(document): return rows(document)[1]['StageFeeSponsorProgramRevision']['revision']
        def budget(document): return staged(document)['asset_budgets'][0]
        one, limit = 'found exactly one sponsor program, default, with one budget in XOR', 'the sponsor program default must have '
        served = 'pay for exactly the faucet account and the onboarding account'
        # The flag says whether the prepared genesis can have the same defect. The script writes the limits itself.
        for number, (change, message, before) in enumerate((
                *((lambda d, name=name, value=value: budget(d).update({name: value}), f'{limit}{name} {wanted}, found {value}', False)
                  for name, wanted in LIMITS.items() for value in (GENEROUS[name], int(wanted), wanted + '0')),
                *((lambda d, value=value: budget(d).update(epoch_length_blocks=value), limit + 'epoch_length_blocks 3600', True) for value in (1, 36000, '3600', True)),
                *((lambda d, name=name: budget(d).pop(name), one, True) for name in (*LIMITS, 'epoch_length_blocks', 'asset_definition_id')),
                (lambda d: budget(d).update(more=1), one, True), (lambda d: budget(d).update(asset_definition_id='kusd'), one, True),
                (lambda d: staged(d)['asset_budgets'].append(dict(budget(d), asset_definition_id='kusd')), one, True),
                (lambda d: staged(d).update(asset_budgets=[]), one, True), (lambda d: staged(d).update(revision=2), one, True),
                (lambda d: staged(d)['program_id'].update(name='other'), one, True), (lambda d: staged(d)['program_id'].update(sponsor='other'), one, True),
                *((lambda d, place=place: rows(d).append(rows(d)[place]), one, True) for place in (0, 1, 4, 5)),
                *((lambda d, place=place: rows(d).pop(place), one, True) for place in (0, 1, 4, 5)),
                (lambda d: rows(d)[5]['ActivateFeeSponsorProgramRevision'].update(activate_at_height=2), one, True),
                (lambda d: rows(d).append(dict(RetireFeeSponsorProgram=dict(program_id=dict(PROGRAM)))), one, True),
                (lambda d: d['transactions'][1]['instructions'].append(rows(d)[1]), one, True),
                (lambda d: rows(d).append(dict(EnrollFeeSponsorBeneficiary=dict(beneficiary='third', program_id=dict(PROGRAM)))), served, True),
                (lambda d: rows(d).pop(2), served, True), (lambda d: rows(d).append(rows(d)[3]), served, True))):
            def changed(document):
                change(document)
                return document
            with self.subTest(number), self.assertRaisesRegex(ValueError, message):
                self.found(manifest(RECIPE), sign=changed)
            if before:
                with self.subTest(number, before=True), self.assertRaisesRegex(ValueError, message):
                    self.found(changed(manifest(RECIPE)))
                self.assertEqual(self.children, [])

    def test_genesis_gets_the_fees_for_the_races_and_the_program_checks_them(self):
        def fees(document): return document['transactions'][0]['parameters']['custom']['root_fees_v1']['payload']
        self.assertEqual(g.FEE_CHOICE, 'races')
        held = []
        self.found(manifest(RECIPE), after=lambda output: held.append((output / 'race-fees.json').read_text()))
        self.assertEqual(fees(self.signed), dict(fees(manifest(RECIPE)), **RACE_FEES))
        self.assertEqual(self.commands[3], [str(self.output / 'bin/iroha'), 'taira', 'check-race-fees', '--custom', str(self.output / 'race-fees.json')])
        # It gets the real unsigned parameters, all of them.
        self.assertEqual(json.loads(held[0]), json.loads(self.before_enrollment)['transactions'][0]['parameters']['custom'])
        # The program refuses the fees: no one-time keys are made, and nothing is signed.
        with self.assertRaisesRegex(RuntimeError, 'Taira race-fees failed'):
            self.found(manifest(RECIPE), fail='race-fees')
        self.assertEqual(self.children, [])
        self.assertEqual(self.commands[-1][1:3], ['taira', 'check-race-fees'])
        # Signed with the fees of the generator, or with a mixture.
        for other in (FEES, dict(RACE_FEES, per_byte_fee='0.000182465'), dict(RACE_FEES, per_gas_unit_fee='0.000000051')):
            def changed(document):
                fees(document).update(other)
                return document
            with self.subTest(other), self.assertRaisesRegex(ValueError, 'must have the fees "races" of this script, found '):
                self.found(manifest(RECIPE), sign=changed)

    def test_genesis_has_the_fees_of_the_script(self):
        self.assertEqual(g.FEES, dict(bytes=FEES, races=RACE_FEES))
        template = json.loads((Path(g.__file__).resolve().parents[1] / 'configs/soranexus/taira/genesis.template.json').read_bytes())
        for document in (template,):
            self.assertEqual({name: value for name, value in g._parameter(document, 'root_fees_v1').items() if name in FEES}, FEES)
        def custom(document): return document['transactions'][0]['parameters']['custom']
        for number, (change, message) in enumerate((
                *((lambda d, name=name, value=value: custom(d)['root_fees_v1']['payload'].update({name: value}), 'must have the fees "(bytes|races)" of this script, found ')
                  for name in FEES for value in ('0.1', 0, None)),
                (lambda d: custom(d)['root_fees_v1']['payload'].pop('base_fee'), 'must have the fees "(bytes|races)" of this script, found '),
                (lambda d: custom(d).pop('root_fees_v1'), 'exactly one root_fees_v1|found exactly one sponsor program'),
                (lambda d: d['transactions'][1].update(parameters=dict(custom=dict(root_fees_v1=custom(d)['root_fees_v1']))),
                 'exactly one root_fees_v1|found exactly one sponsor program'))):
            def changed(document):
                change(document)
                return document
            with self.subTest(number), self.assertRaisesRegex(ValueError, message):
                self.found(changed(manifest(RECIPE)))
            self.assertEqual(self.children, [])
            with self.subTest(number, signed=True), self.assertRaisesRegex(ValueError, message):
                self.found(manifest(RECIPE), sign=changed)

    def test_one_line_decides_whether_the_operator_manages_the_sponsor(self):
        name = 'CanManageFeeSponsorProgram'
        right = grant(name, payload=dict(sponsor='genesis'))
        self.assertIs(g.OPERATOR_MANAGES_SPONSOR, True)
        self.assertEqual(re.findall(r'^OPERATOR_MANAGES_SPONSOR = (.*)$', Path(g.__file__).read_text(), re.M), ['True'])
        self.found(manifest(RECIPE))
        self.assertEqual([row for transaction in self.signed['transactions'] for row in transaction['instructions'] if name in json.dumps(row)], [right])
        types = (Path(g.__file__).resolve().parents[1] / 'crates/iroha_executor_data_model/src/permission.rs').read_text()
        self.assertRegex(types, rf'pub struct {name} \{{\n(?:\s*///.*\n)*\s*pub sponsor: AccountId,\n\s*\}}')

        def added(row):
            def sign(document):
                document['transactions'][0]['instructions'].append(row)
                return document
            return sign
        for row in (right, grant(name, 'other', dict(sponsor='genesis')), grant(name, payload=dict(sponsor='other'))):
            with self.subTest(row), self.assertRaisesRegex(ValueError, f'must do exactly once: .*{name}|name {name} only once'):
                self.found(manifest(RECIPE), sign=added(row))

        def without(document):
            document['transactions'][1]['instructions'].remove(right)
            return document
        with self.assertRaisesRegex(ValueError, f'must do exactly once: .*{name}'):
            self.found(manifest(RECIPE), sign=without)
        with patch.object(g, 'OPERATOR_MANAGES_SPONSOR', False):
            self.found(manifest(RECIPE))
            self.assertNotIn(name, json.dumps(self.signed))
            with self.assertRaisesRegex(ValueError, f'must give {name} to nobody'):
                self.found(manifest(RECIPE), sign=added(right))

    def test_only_the_operator_may_enact_governance(self):
        name = 'CanEnactGovernance'
        role = {'Register': dict(Role=dict(id='any', permissions=[dict(name=name, payload=None)], grant_to='genesis'))}
        for row in (grant(name, 'genesis'), grant(name, 'third'), grant(name), role,
                    {'Grant': dict(RolePermission=dict(object=dict(name=name, payload=None), destination='any'))},
                    {'Revoke': dict(Permission=dict(object=dict(name=name, payload=None), destination='operator'))}):
            document = manifest(RECIPE)
            document['transactions'].append(dict(instructions=[row]))
            with self.subTest(row), self.assertRaisesRegex(ValueError, 'must do exactly once: |only once, for the SCCP operator'):
                self.found(document)

    def test_only_the_operator_governs_the_one_fhe_policy(self):
        name = 'CanGovernSoracloudFhe'
        self.found(manifest(RECIPE))
        self.assertEqual([row for transaction in self.signed['transactions'] for row in transaction['instructions'] if name in json.dumps(row)],
                         [{'Grant': dict(Permission=dict(destination='operator', object=dict(name=name, payload=FHE)))}])
        source = (Path(g.__file__).resolve().parents[1] / 'crates/iroha_cli/src/taira_parliament_seating.rs').read_text()
        self.assertEqual(re.findall(r'pub const FHE_CHECK_(?:SERVICE|POLICY): &str = "(\w+)";', source), [FHE['service_name'], FHE['policy_name']])
        good = grant(name, payload=FHE)
        other = [grant(name, payload=dict(FHE, **change)) for change in (
            dict(service_name='other'), dict(policy_name='other'), dict(schema_version=2), dict(more=1))] + [grant(name)]
        role = {'Register': dict(Role=dict(id='any', permissions=[dict(name=name, payload=FHE)], grant_to='operator'))}
        foreign = grant(name, 'other', FHE)
        for rows in ([], [foreign], *([row] for row in other), [role], [good, good], [good, foreign], [good, other[0]], [good, role]):
            document = manifest(RECIPE)
            document['transactions'][0]['instructions'] = [*rows, {'Register': {}}]
            for before in (True, False):
                with self.subTest(rows, before=before), self.assertRaisesRegex(ValueError, f'must do exactly once: .*{name}|name {name} only once'):
                    if before:
                        self.found(document)
                    else:
                        self.found(manifest(RECIPE), sign=lambda signed: dict(signed, transactions=[
                            dict(signed['transactions'][0], instructions=[*rows, *signed['transactions'][0]['instructions'][1:]]), *signed['transactions'][1:]]))
                # A wrong right that the seating wrote already costs no hours.
                self.assertEqual(len(self.children), 0 if before else 4)

    def test_a_hidden_instruction_is_refused(self):
        good = frame(g.NATIVE_INSTRUCTIONS[0])
        document = manifest(RECIPE)
        document['transactions'].append(dict(instructions=[good]))
        self.found(document)
        for row in (frame('iroha.grant'), frame('iroha.register'), frame(g.NATIVE_INSTRUCTIONS[0] + 'x'),
                    frame(g.NATIVE_INSTRUCTIONS[0], b'NRT1' + bytes(36)), frame(g.NATIVE_INSTRUCTIONS[0], b'NRT0' + bytes(35)),
                    b64encode(b'NRT0' + bytes(36) + g.NATIVE_INSTRUCTIONS[0].encode()).decode()):
            document = manifest(RECIPE)
            document['transactions'].append(dict(instructions=[good, row]))
            with self.subTest(row), self.assertRaisesRegex(ValueError, 'hides an instruction that nobody has checked: '):
                self.found(document)
        for row in ('native instruction', good + '!'):
            document['transactions'][-1] = dict(instructions=[row])
            with self.subTest(row), self.assertRaises(ValueError):
                self.found(document)

    def test_a_genesis_with_a_program_is_refused(self):
        self.found(dict(manifest(RECIPE), executor=None))
        with self.assertRaisesRegex(ValueError, 'carries a program that nobody has checked'):
            self.found(dict(manifest(RECIPE), executor='executor.to'))
        for place in range(2):
            document = manifest(RECIPE)
            for transaction in document['transactions']:
                transaction['ivm_triggers'] = []
            self.found(document)
            document['transactions'][place]['ivm_triggers'].append(dict(id='any'))
            with self.subTest(place), self.assertRaisesRegex(ValueError, 'carries a program that nobody has checked'):
                self.found(document)

    def test_service_accounts_must_be_clear(self):
        plain = [config()] * 4
        for configs in (plain[:3] + [config(faucet='other')], plain[:3] + [config(onboarding='other')], [config(onboarding='faucet')] * 4):
            with self.subTest(configs[3]), self.assertRaisesRegex(ValueError, 'must share one faucet account and another onboarding account'):
                self.found(manifest(RECIPE), configs=configs)
        with self.assertRaises(FileNotFoundError):
            self.found(manifest(RECIPE), configs=plain[:3])

    def test_no_permission_of_this_release_is_forgotten(self):
        """A new permission must be given in genesis, have another source, or be named here with a reason."""
        root = Path(g.__file__).resolve().parents[1] / 'crates/iroha_core/src'
        source = (root / 'executor_initial_permission_authority.rs').read_text()
        known = set(re.findall(r'"(\w+)"', source.split('INITIAL_EXECUTOR_PERMISSION_NAMES: &[&str]', 1)[1].split('];', 1)[0]))
        # Some permissions are missing in that list and are given out all the same.
        types = (root.parents[1] / 'iroha_executor_data_model/src/permission.rs').read_text()
        known |= set(re.findall(r'pub struct ((?:Can|Dpn)\w+)', types))
        rule = source.split('fn initial_permission_capability_root_authority(', 1)[1].split('\nfn ', 1)[0]
        # Owners and holders of a wider permission can give these out later. An arm that only answers `false` is no root,
        # and neither is the DPN administrator, whom only another one can appoint.
        rooted = set(re.findall(r'"(\w+)"\s*(?:=>|\|)', rule)) - {'DpnAdmin'}
        rooted -= set(re.findall(r'"(\w+)" => (?:false,|\{\s*let _ = decode!\([^)]*\);\s*false\s*\})', rule))
        withheld = {
            'CanUpgradeExecutor': 'would lift every other rule; the runtime changes with a signed release',
            'CanManageParliament': 'the seating tool refuses a genesis that gives it',
            'CanManageConsensusKeys': 'the founding tool takes it back in the same genesis',
            'CanManagePeers': 'one key must not choose the validators that the bridges trust',
            'CanRegisterDomain': 'a domain is leased',
            'CanProposeSccpRouteGovernance': 'the SCCP operator acts here, and a bonded citizen may propose',
            'CanReadRestrictedDataspace': 'belongs to the owner of the data space, and CanReadAllLedgerData includes it',
            'CanProposeContractDeployment': 'names a contract', 'CanSubmitGovernanceBallot': 'names a referendum',
            'CanSlashGovernanceLock': 'names a referendum', 'CanRestituteGovernanceLock': 'names a referendum',
            'CanManageSorafsFinalPromotionCustody': 'names a deployment', 'CanOperateSorafsFinalPromotion': 'names a deployment',
            'CanCheckSorafsFinalPromotion': 'names a deployment', 'CanManageSorafsFinalPromotionAccountCustody': 'names a deployment',
            'CanCheckSorafsFinalPromotionAccountCustody': 'names a deployment',
            'CanManageSorafsTopologyCustody': 'names a deployment', 'CanOperateSorafsTopologyApproval': 'names a deployment',
            'CanCheckSorafsTopologyApproval': 'names a deployment', 'CanManageSorafsReleaseManifestCustody': 'names a deployment',
            'CanOperateSorafsReleaseManifest': 'names a deployment', 'CanCheckSorafsReleaseManifest': 'names a deployment',
            'CanRegisterGlobalDataTrigger': 'names one trigger authority, and Parliament gives it',
            'CanPublishContentBundle': 'needs a later feature, which then gives it',
            'CanReadStateRow': 'needs a later feature, then a holder of CanReadAllLedgerData gives it',
            'CanReadStateScope': 'needs a later feature, then a holder of CanReadAllLedgerData gives it',
        }
        given = {permission['name'] for permission in (*g._first_permissions(), g.FHE_GOVERNANCE)} | {'CanPublishSpaceDirectoryManifest'}
        self.assertEqual(known - rooted - set(withheld), given - rooted)
        self.assertFalse(given & set(withheld))
        self.assertLessEqual(given | set(withheld), known)
        # The faucet account holds these too. The operator needs them, or only a key on every validator could pass them on.
        source = (root.parents[1] / 'iroha_deploy/src/sora_network.rs').read_text().split('fn append_localnet_contract_permissions_for_client(', 1)[1].split('\n}\n', 1)[0]
        faucet = set(re.findall(r'\bCan\w+', source)) - {'CanEnrollFeeSponsorProgram'}
        self.assertGreater(len(faucet), 6)
        self.assertLessEqual(faucet, given)
        stages = (root.parents[1] / 'iroha_data_model/src/oracle/mod.rs').read_text().split('pub enum OracleChangeStage {', 1)[1].split('}', 1)[0]
        self.assertEqual(tuple(re.findall(r'^    (\w+),$', stages, re.M)), g.ORACLE_STAGES)


if __name__ == '__main__':
    main()
