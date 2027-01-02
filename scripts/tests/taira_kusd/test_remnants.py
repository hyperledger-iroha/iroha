"""A prior stopped operation is retained. No binaries, keys, SSH, or services are used."""
from contextlib import nullcontext
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch

import taira_deploy_genesis as genesis
import taira_deploy_reset as reset
import taira_kusd_commission as dual
import taira_release_transfer as transfer
from taira_constants import RESET_VALIDATOR_ORIGINS


class ReachedHistory(Exception):
    """Stop our fake CLI at the boundary that would first create the new history."""


class TestRemnants(TestCase):
    def put(self, path, mode=0o600):
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.write_bytes(b'fixture')
        path.chmod(mode)
        return path

    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        base = Path(temp.name).resolve()
        self.runtime = base / 'taira-public-reset'
        self.old = self.runtime / ('cutover-' + '1' * 32)
        self.new = self.runtime / ('cutover-' + '2' * 32)
        self.history = self.put(self.old / 'sccp-reset-history/retained')
        self.put(self.old / 'deployment.log')
        self.put(self.old / 'network/genesis.expected_hash')
        self.put(self.old / 'assembly/inventory.json')
        self.workspace = base / 'taira-inrou-canary'
        self.workspace.mkdir(mode=0o700)
        (self.workspace / 'inrou').mkdir(mode=0o700)
        for name in ['container_manifest.json', 'service_manifest.json', 'bundle.tgz',
                     'inrou/x86_64/vmlinux', 'inrou/x86_64/initrd.img', 'inrou/x86_64/rootfs.ext4']:
            self.put(self.workspace / name)
        self.request = dict(commit='3' * 40, result_sha256='4' * 64, runtime_root=str(self.runtime),
                            rows=[dict(size=7, sha256=sha256(b'fixture').hexdigest())])
        self.imported = self.runtime / transfer.import_name(self.request)
        self.imported.mkdir(mode=0o700)
        self.source = self.put(self.imported / 'source/source/retained')
        self.bins = self.imported / 'artifacts/bin'
        for name in ['iroha', 'iroha3d_taira', 'kagami']:
            self.put(self.bins / name, 0o755)

    def test_repeat_transfer_requires_identical_bytes(self):
        # Replace the outer host custody and signed receipt inspections, not stream comparison.
        with patch.object(transfer, 'validate_request'), patch.object(transfer, 'private_directory'), \
             patch.object(transfer, 'import_lock', return_value=nullcontext(self.runtime)), \
             patch.object(transfer, 'verify_completed', return_value='retained') as verified, \
             patch.object(transfer, 'fresh_directory', side_effect=AssertionError):
            self.assertEqual(transfer.receive(self.request, BytesIO(b'fixture'), None, None), 'retained')
            self.assertEqual(verified.call_count, 2)
            verified.assert_called_with(self.request, self.imported, None)
            for body in [b'', b'fixture!', b'changed']:
                with self.assertRaises(transfer.TransferError):
                    transfer.receive(self.request, BytesIO(body), None, None)
        self.assertEqual(self.source.read_bytes(), b'fixture')

    def prepare(self):
        def fake(output, step, *command, **kwargs):
            self.assertEqual(output, self.new)
            if step == 'network':
                (output / 'network').mkdir(mode=0o700)
                for index in range(4):
                    self.put(output / f'network/peer{index}.toml').write_text(
                        '[torii]\n[torii.da_ingest]\n[sumeragi]\n[queue]\ncapacity = 1\ncapacity_per_user = 1\n[nexus.governance.modules.parliament]\nmodule_type = "parliament_sortition_jit"\n')
            elif step == 'sign-genesis':
                self.assertEqual(command[command.index('--sccp-reset-history') + 1], self.new / 'sccp-reset-history')
                self.assertIn('--fresh-sccp-reset-nonce', command)
                raise ReachedHistory
            else:
                self.assertEqual(step, 'parliament')
        manifest = self.put(self.new / 'source-manifest.json')
        with patch.object(genesis, 'RUNTIME_ROOT', self.runtime), patch.object(genesis, 'INROU_CANARY', self.workspace), \
             patch.object(genesis, '_run', side_effect=fake), patch.object(genesis, '_network_id', return_value='first'), \
             patch.multiple(genesis, BRIDGE_FOUNDATION=('recipe', ()), BRIDGE_SELECTION='5' * 64, CLOCK_KEY='ed0120' + '7B' * 32, OUTBOUND_KEYS=('sccp-{index}', 'field')), \
             patch.multiple(genesis, **{name: lambda *_: None for name in (  # `test_founding.py` tests these.
                 '_give_first_permissions', '_require_first_permissions', '_place_outbound_keys', '_voting_keys',
                 '_require_bridges', '_require_voters', '_enroll', '_race_steps', '_plan_races', '_check_race_fees', '_require_races', '_require_cadence', 'clock_account',
                 '_require_money')}):
            genesis.prepare_genesis(self.new, self.bins, self.request['commit'], self.workspace, manifest,
                                    base_port=25880, public_origins=RESET_VALIDATOR_ORIGINS, sccp_operator='operator')

    def test_second_directory(self):
        self.assertEqual(dual._negative(self.runtime, dict(operation=self.old.name), 200),
                         'stopped-before-authorization')
        service, state = self.runtime.parent / 'srv', self.runtime.parent / 'state'
        for slug in reset.ROLES:
            (service / slug / 'releases').mkdir(mode=0o700, parents=True)
            (state / slug).mkdir(mode=0o700, parents=True)
        with patch.object(reset, 'SERVICE', service), patch.object(reset, 'STATE', state), \
             patch.object(reset, '_custody', return_value='reviewed'):
            self.assertEqual(reset.check_vacant(self.runtime / 'authority', list(range(25880, 25884))), 'reviewed')
            self.new.mkdir(mode=0o700)
            with self.assertRaises(ReachedHistory):
                self.prepare()
            self.put(state / reset.ROLES[2] / 'occupied')
            with self.assertRaises(RuntimeError):
                reset.check_vacant(self.runtime / 'authority', list(range(25880, 25884)))
        for path in (self.history, self.old / 'assembly/inventory.json', self.source, self.workspace / 'bundle.tgz'):
            self.assertEqual(path.read_bytes(), b'fixture')

    def test_partial_workspace_must_hold(self):
        (self.workspace / 'bundle.tgz').unlink()
        self.new.mkdir(mode=0o700)
        with self.assertRaisesRegex(ValueError, 'incomplete Inrou workspace'):
            self.prepare()

    def test_fresh_folder_cannot_inherit_history(self):
        self.new.mkdir(mode=0o700)
        self.put(self.new / 'sccp-reset-history/retained')
        with self.assertRaisesRegex(ValueError, 'new runtime directory'):
            self.prepare()


class TestLimits(TestCase):
    def test_the_whole_run_fits_the_native_lease(self):
        """The ledger of execution_lifetime_ms and validate_timeouts in taira_public_reset.rs, for one server."""
        limits, artifacts = reset.TIMEOUTS, len(reset.native.BINARY_ROLES) + 4  # config, genesis, its hash, unit
        self.assertEqual(artifacts, 13)
        times = dict(install_secs=4 * (artifacts + 3) + 2, stop_secs=4, reset_secs=4, preseed_secs=2, start_secs=4, edge_secs=10,
                     convergence_secs=6, canary_secs=37, restart_secs=4, cleanup_secs=5, rollback_secs=5)
        self.assertEqual(set(limits), set(times))
        self.assertLessEqual(sum(limits[name] * count for name, count in times.items()) + 15 * 60 + 5 * 60, 12 * 60 * 60)
        self.assertTrue(all(1 <= value <= (3600 if name == 'preseed_secs' else 600) for name, value in limits.items()))
        # Out of time in these two waits undoes the founding. Everywhere before them nothing has been signed yet.
        self.assertGreaterEqual(min(limits['canary_secs'], limits['convergence_secs']), 500)
