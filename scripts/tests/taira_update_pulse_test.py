"""Exercise the real worker context without connecting to any host."""
import contextlib
import sys
import threading
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import taira_update_guest as guest


class TransportTests(unittest.TestCase):
    def test_periodic_writes_only_to_diagnostics_under_lock(self):
        lock = threading.Event()
        fired = threading.Event()
        frames = []
        plan, capacity = object(), object()

        @contextlib.contextmanager
        def locks(actual):
            self.assertIs(actual, plan)
            lock.set()
            try:
                yield
            finally:
                self.assertFalse(any(t.name == 'taira-update-pulse'
                                     for t in threading.enumerate()))
                lock.clear()

        def write(fd, message):
            frames.append((lock.is_set(), fd, message))
            if len(frames) >= 2:
                fired.set()
            return len(message)

        def work(actual, policy):
            self.assertIs(actual, plan)
            self.assertIs(policy, capacity)
            self.assertTrue(fired.wait(5))

        with patch.object(guest, 'deployment_locks', locks), \
             patch.object(guest, 'apply', side_effect=work) as run, \
             patch.object(guest, 'TRANSPORT_PULSE_SECONDS', 0.01), \
             patch.object(guest.os, 'write', side_effect=write):
            guest.apply_locked(plan, capacity)
        run.assert_called_once_with(plan, capacity)
        self.assertGreaterEqual(len(frames), 2)
        self.assertEqual(set(frames), {(True, 2, b'taira-update worker running\n')})
        self.assertFalse(lock.is_set())

    def test_broken_stream_preserves_original_failure_and_never_resubmits(self):
        broken = threading.Event()

        def write(*_):
            broken.set()
            raise BrokenPipeError()

        def work(*_):
            self.assertTrue(broken.wait(5))
            raise RuntimeError('original replay refusal')

        with patch.object(guest, 'deployment_locks', return_value=contextlib.nullcontext()), \
             patch.object(guest, 'apply', side_effect=work) as run, \
             patch.object(guest, 'TRANSPORT_PULSE_SECONDS', 0.01), \
             patch.object(guest.os, 'write', side_effect=write) as diagnostic:
            with self.assertRaisesRegex(RuntimeError, 'original replay refusal'):
                guest.apply_locked({}, b'policy')
        diagnostic.assert_called_once()
        run.assert_called_once()
        self.assertFalse(any(t.name == 'taira-update-pulse' for t in threading.enumerate()))

    def test_blocked_lock_never_starts_a_pulse_or_update(self):
        with patch.object(guest, 'deployment_locks', side_effect=BlockingIOError()), \
             patch.object(guest, 'apply') as run, \
             patch.object(guest, 'update_transport_pulse') as pulse:
            with self.assertRaises(BlockingIOError):
                guest.apply_locked({}, b'capacity')
        run.assert_not_called()
        pulse.assert_not_called()


if __name__ == '__main__':
    unittest.main()
