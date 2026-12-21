"""The execution queue translator resolves a unique, typed scheduler constructor."""

import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "formal"))
import sumeragi_exec_queue_mir as queue


def constructor(line: int) -> queue.Fn:
    return queue.Fn(
        f"exec::<impl at crates/iroha_core/src/sumeragi/driver/exec.rs:{line}:1: {line}:15>::new",
        [(1, "u64"), (2, "Backoff"), (3, "ExecutionRegistrations")],
        "ExecSched",
        {},
        {},
    )


class SchedulerConstructorTest(unittest.TestCase):
    def test_accepts_location_drift_and_skips_unrelated_constructors(self):
        other = constructor(33)
        other.params = [(1, "ReleaseRegistration")]
        other.ret = "RetryGate"
        for line in (577, 581, 604):
            expected = constructor(line)
            self.assertIs(queue.scheduler_constructor([other, expected]), expected)

    def test_rejects_missing_ambiguous_and_changed_signatures(self):
        bad_param, bad_ret, extra = constructor(1), constructor(2), constructor(3)
        bad_param.params[1] = (2, "u64")
        bad_ret.ret = "RetryGate"
        extra.params.append((4, "u64"))
        for items in ([], [constructor(1), constructor(2)], [bad_param], [bad_ret], [extra]):
            with self.subTest(items=items), self.assertRaises(queue.Unsupported):
                queue.scheduler_constructor(items)


if __name__ == "__main__":
    unittest.main()
