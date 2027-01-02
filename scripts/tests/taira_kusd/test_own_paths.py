"""The installer and its guides must not name a folder or unit of the networks that already run on the same host."""
from collections import Counter
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[3]
OWN = "/data/taira-kusd"
FOREIGN = re.compile(r"(?<!" + OWN + r")/(?:srv|var/lib|private/runtime)/taira[\w-]*"
                     r"|iroha3d-(?:taira-validator|<role>)|/usr/local/libexec/iroha-taira-public-reset|\.iroha/taira-deploy")
# Every other place needs the prefix. Name a new exception here with its reason.
EXCEPTIONS = Counter({
    # Reads the existing networks, to prove that the installation leaves them alone.
    ("scripts/taira_kusd_incumbents.py", "/srv/taira"): 1,
    ("scripts/taira_kusd_incumbents.py", "/var/lib/taira"): 1,
    ("scripts/taira_kusd_incumbents.py", "/private/runtime/taira-public-reset"): 1,
    ("scripts/taira_kusd_original.py", "/srv/taira"): 1,
    ("scripts/taira_kusd_original.py", "/var/lib/taira"): 1,
    ("scripts/taira_kusd_original.py", "/private/runtime/taira-public-reset"): 1,
    ("scripts/taira_kusd_capacity.py", "iroha3d-taira-validator"): 1,
    # Tells the reader what belongs to the existing networks and must be left alone.
    ("docs/source/taira_release.md", "/srv/taira"): 1,
    ("docs/source/taira_release.md", "/var/lib/taira"): 1,
    ("docs/source/taira_release.md", "/private/runtime/taira-public-reset"): 1,
    ("docs/source/taira_release.md", "iroha3d-taira-validator"): 1,
    ("specs/runbooks/sumeragi_taira_reset.md", "/srv/taira"): 1,
    ("specs/runbooks/sumeragi_taira_reset.md", "/var/lib/taira"): 1,
    ("specs/runbooks/sumeragi_taira_reset.md", "/private/runtime/taira-public-reset"): 1,
    ("specs/runbooks/sumeragi_taira_reset.md", "iroha3d-taira-validator"): 1,
    # Refuses to start while the retired epoch worker, one for the whole host, is still there.
    ("crates/iroha_cli/src/taira_public_reset_dispatcher_transition_admission.rs",
     "/var/lib/taira-epoch-supervisor"): 1,
    ("crates/iroha_cli/src/taira_public_reset_host.rs", "/var/lib/taira-epoch-supervisor"): 1,
    ("scripts/taira_retry.py", "/var/lib/taira-epoch-supervisor"): 1,
    ("scripts/taira_update.py", "/var/lib/taira-epoch-supervisor"): 1,
    ("scripts/taira_update_guest.py", "/var/lib/taira-epoch-supervisor"): 1,
    ("docs/source/taira_release.md", "/var/lib/taira-epoch-supervisor"): 1,
    # Example folders of whoever calls the command, on their own computer.
    ("crates/iroha_cli/README.md", "/private/runtime/taira"): 1,
    ("docs/source/taira_release.md", "/private/runtime/taira-retry"): 2,
    ("docs/source/taira_retry.md", "/private/runtime/taira-retry"): 2,
    ("skills/sora-taira-testnet/SKILL.md", "/private/runtime/taira"): 14,
    # The local test network of a developer, which no installation reads.
    ("configs/soranexus/taira/README.md", "/private/runtime/taira-inrou-assets"): 1,
    ("configs/soranexus/taira/README.md", "/private/runtime/taira-inrou-canary"): 4,
    ("skills/sora-taira-testnet/SKILL.md", "/private/runtime/taira-inrou-canary"): 2,
    # Made-up samples inside Rust tests. Nothing there is opened.
    ("crates/iroha_cli/src/main_shared_tests.rs", "/private/runtime/taira-inrou-canary"): 3,
    ("crates/iroha_cli/src/main_shared_tests.rs", "/private/runtime/taira-validator-configs"): 4,
    ("crates/iroha_cli/src/taira_stopped_owner_maintenance.rs", "/private/runtime/taira"): 8,
})


def foreign_paths(files):
    return Counter((name, path) for name, text in files for path in FOREIGN.findall(text))


class OwnPathTests(unittest.TestCase):
    def test_only_named_places_leave_the_folder_of_this_network(self):
        files = [*(ROOT / "crates/iroha_cli/src").rglob("*.rs"), *(ROOT / "crates/iroha_cli").glob("*.md"),
                 *(ROOT / "docs/source").glob("taira_*.md"), ROOT / "configs/soranexus/taira/README.md",
                 ROOT / "specs/runbooks/sumeragi_taira_reset.md", ROOT / "skills/sora-taira-testnet/SKILL.md",
                 *(path for path in (ROOT / "scripts").iterdir() if path.suffix in (".py", ".sh"))]
        self.assertGreater(len(files), 100)
        found = foreign_paths((str(path.relative_to(ROOT)), path.read_text()) for path in files)
        self.assertEqual(dict(found - EXCEPTIONS), {}, "path outside " + OWN)
        self.assertEqual(dict(EXCEPTIONS - found), {}, "exception without a place")

    def test_every_spelling_is_seen(self):
        for text, seen in (
            ('"/srv/taira/ram-lfe-programs.toml"', "/srv/taira"),
            ("state=/var/lib/taira/x", "/var/lib/taira"),
            ("/var/lib/taira-deployment/.deployment.lock", "/var/lib/taira-deployment"),
            (OWN + "/srv/taira:/srv/taira", "/srv/taira"),
            ("/private/runtime/taira-public-reset/journal-v1", "/private/runtime/taira-public-reset"),
            ("systemctl start iroha3d-<role>.service", "iroha3d-<role>"),
            ("iroha3d-taira-validator-1.service", "iroha3d-taira-validator"),
            ("/usr/local/libexec/iroha-taira-public-reset-v1", "/usr/local/libexec/iroha-taira-public-reset"),
            ("~/.iroha/taira-deploy", ".iroha/taira-deploy"),
        ):
            self.assertEqual(list(foreign_paths([("f", text)])), [("f", seen)], text)
        for text in (OWN + "/srv/taira/current", OWN + "/var/lib/taira-deployment",
                     OWN + "/private/runtime/taira-public-reset", "/srv/other",
                     "taira-kusd-validator-1.service", "~/.iroha/taira-kusd-deploy",
                     "/usr/local/libexec/iroha-taira-kusd-public-reset-v1"):
            self.assertFalse(foreign_paths([("f", text)]), text)


if __name__ == "__main__":
    unittest.main()
