"""Synthetic evidence for late workers, expired reviews and interrupted transport."""
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch
from copy import deepcopy
import fcntl
import os
import time

from . import test_commission as base

dual = base.a


class TestReconciliation(TestCase):
    def setUp(self):
        self.fixture = base.TestCommission()
        self.fixture.setUp()
        self.sel = self.fixture.runcheck()
        self.commit = self.fixture.commit
        self.operation = 'cutover-' + '2' * 32
        self.saved = dual.marker(self.sel, self.commit, self.operation)
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.folder = self.root / self.operation

    def stopped(self):
        self.folder.mkdir(mode=0o700)
        log = self.folder / 'deployment.log'
        log.touch(mode=0o600)
        return log

    def renewed(self, purpose):
        sample = self.sel['observation']['sample']
        ids = {key: row['invocation_id'] for key, row in sample['incumbents']['validators'].items()}
        storage = deepcopy(self.fixture.p.lines[0]['storage_before'])
        storage.update(nested=10, related_mounts_sha256='2' * 64)
        ids[self.fixture.p.name] = 'f' * 32
        review = dict(purpose=purpose, marker_sha256=dual.c.canonical_sha256(self.saved),
                      reviewed_at=1000, valid_until=1200, storage=storage, invocations=ids)
        packet = dict(self.sel, renewal=review)
        return self.fixture.runcheck(now=1100, item=base.request(packet))

    def test_drop_before_start(self):
        with self.assertRaises(ValueError):
            dual._negative(self.root, self.saved, self.saved['expires_at'])
        self.assertEqual(dual._negative(self.root, self.saved, 106), 'expired-before-start')
        with patch.object(dual.time, 'time', return_value=106), self.assertRaises(ValueError):
            dual.start_only(self.sel)

    def test_genesis_failed(self):
        self.stopped()
        (self.folder / 'network').mkdir()
        self.assertEqual(dual._negative(self.root, self.saved, 104), 'stopped-before-authorization')

    def test_uncertain_authorization(self):
        self.stopped()
        (self.folder / 'assembly').mkdir()
        (self.folder / 'native').mkdir()
        (self.root / 'journal-v1').mkdir()
        for target in ('apply-started.json', 'native/apply', 'completed.json', 'result.json', 'owner-decision.json',
                       '../journal-v1/pending'):
            with self.subTest(target=target):
                p = self.folder / target
                p.touch()
                with self.assertRaises(ValueError):
                    dual._negative(self.root, self.saved, 200)
                p.unlink()

    def test_authorized_but_never_applied(self):
        """The signer or the native preflight refused. Both only read, and native apply never started."""
        self.stopped()
        for parent in (self.folder / 'assembly', self.folder / 'native', self.root / 'journal-v1'):
            parent.mkdir()
        life = self.root / 'life'
        life.mkdir()
        with patch.object(dual, 'LIFECYCLE', life):
            for target in ('authorization-started.json', 'native/authorize', 'assembly/authorization.json', 'native/preflight'):
                (self.folder / target).touch()
                with self.assertRaisesRegex(ValueError, 'may still be valid'):
                    dual._negative(self.root, self.saved, time.time())
                os.utime(self.folder / target, (100, 100))
                with self.assertRaisesRegex(ValueError, 'may still be valid'):
                    dual._negative(self.root, self.saved, 1299)
                self.assertEqual(dual._negative(self.root, self.saved, 1300), 'stopped-before-apply', target)
            for path in (self.folder / 'apply-started.json', self.folder / 'native/apply', life / '.reset-owner.json',
                         self.root / 'journal-v1/x.journal.json'):
                path.touch()
                with self.subTest(path=path.name), self.assertRaises(ValueError):
                    dual._negative(self.root, self.saved, 1300)
                path.unlink()
            with patch.object(dual, 'AUTHORITY', self.root / 'authority'), patch.object(dual, 'SIGNATURE_SPENT', 1000):
                outcome = dual.negative(self.renewed('nonapplication'), self.saved, self.root)
        self.assertEqual((outcome['reason'], outcome['applied']), ('stopped-before-apply', False))
        new = dict(self.sel, prior_terminal_sha256=dual.c.canonical_sha256(outcome))
        dual.next_marker(self.saved, outcome, new)
        other = dict(outcome, reason='apply-started')
        with self.assertRaises(ValueError):
            dual.next_marker(self.saved, other, dict(new, prior_terminal_sha256=dual.c.canonical_sha256(other)))

    def test_live_or_unknown_worker(self):
        with self.stopped().open('r') as active:
            fcntl.flock(active, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with self.assertRaises(BlockingIOError):
                dual._negative(self.root, self.saved, 200)
        (self.folder / 'deployment.log').unlink()
        with self.assertRaises(OSError):
            dual._negative(self.root, self.saved, 200)

    def test_renewal_after_completion(self):
        renewed = self.renewed('verify')
        dual.renewable(renewed, self.saved, 'verify')
        with self.assertRaises(ValueError):
            dual.renewable(renewed, self.saved, 'nonapplication')
        sample, storage = dual.effective(renewed)
        self.assertEqual(storage['nested'], 10)
        self.assertEqual(sample['incumbents']['validators'][self.fixture.p.name]['invocation_id'], 'f' * 32)
        with self.assertRaises(ValueError):
            dual.start_only(renewed)
        renewed['observation']['sample']['heights'][self.fixture.p.name] += 10
        with self.assertRaises(ValueError):
            dual.renewable(renewed, self.saved, 'verify')

    def test_reconciliation_has_no_spend_or_install_authority(self):
        renewed = self.renewed('nonapplication')
        with patch.object(dual, 'AUTHORITY', self.root / 'authority'):
            outcome = dual.negative(renewed, self.saved, self.root)
        self.assertFalse(outcome['applied'])
        self.assertFalse(outcome['deployment_authorized'])
        with self.assertRaises(ValueError):
            dual.next_marker(self.saved, outcome, self.sel)
        new = dict(self.sel, prior_terminal_sha256=dual.c.canonical_sha256(outcome))
        dual.next_marker(self.saved, outcome, new)
        with self.assertRaises(ValueError):
            dual.next_marker(self.saved, dict(outcome, applied=True), new)

    def test_wrong_renewal_and_excess_lifetime(self):
        renewed = self.renewed('verify')
        renewed['renewal']['valid_until'] += 86401
        with self.assertRaises(ValueError):
            self.fixture.runcheck(now=1100, item=base.request(renewed))
        with self.assertRaises(ValueError):
            self.fixture.runcheck(item=base.request(dict(self.sel, expires_at=100000)))
