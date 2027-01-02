from pathlib import Path
from unittest import TestCase
import taira_kusd_mounts as mounts


def row(device, path, target, fs="ext4"):
    return device, Path(path), Path(target), fs


def sample():
    return [row("8:1", "/", "/"), row("259:7", "/", "/data"),
            *(row("259:7", f"/other/{n}", f"/opt/data-{n}") for n in range(8)),
            *(row("253:5", f"/src/{n}", f"/data/sibling-{n}") for n in range(9))]


def verify(rows):
    return mounts.check(rows, proc_device="8:1", parent_device="259:7", parent_inode=2)


class Filesystems(TestCase):
    def test_separate_disk(self):
        result = verify(sample())
        self.assertEqual(result["unrelated_subtrees"], 8)
        self.assertEqual(result["nested"], 9)
        self.assertEqual(result, verify(list(reversed(sample()))))

    def test_aliases(self):
        for bad in [row("259:7", "/", "/somewhere"), row("259:7", "/taira-kusd", "/other"),
                    row("259:7", "/taira-kusd/private", "/elsewhere"),
                    row("259:7", "/other", "/data/taira-kusd"),
                    row("259:7", "/other", "/data/taira-kusd/var"),
                    row("259:7", "/other", "/data/other"),
                    row("259:7", "/other", "/outside", "xfs"),
                    row("8:1", "/data/taira-kusd", "/a"),
                    row("8:1", "/other", "/data/taira-kusd/var"),
                    row("8:1", "/somewhere", "/data"),
                    row("259:7", "/a/../b", "/var/storage")]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                rows = sample()
                rows[2] = bad
                verify(rows)

    def test_parent(self):
        rows = sample()
        for bad in [rows[1:], rows[:1] + rows[2:], rows + [rows[-1]], rows + [rows[1]],
                    [rows[0], row("259:7", "/snap", "/data"), *rows[2:]],
                    [rows[0], row("259:7", "/", "/data", "xfs"), *rows[2:]]]:
            with self.assertRaises(ValueError):
                verify(bad)
        for system, data, number in [("259:7", "259:7", 2), ("8:1", "259:7", 3), ("8:1", "259:8", 2)]:
            with self.assertRaises(ValueError):
                mounts.check(rows, proc_device=system, parent_device=data, parent_inode=number)
