# Historical ballot source captures

The [archive index](parliament_ballot_archived_sources.sha256) identifies 71
source snapshots that included private deployment examples. They are absent
from the public checkout. Each entry retains its original path and SHA-256
digest from the [B6 checkpoint](parliament_ballot_b6/B6_ARTIFACTS_SHA256SUMS).
The seven affected source bundles list their remaining files in
`SHA256SUMS`. The checkpoint and historical receipts retain the original
identities, including the full manifests and the earlier status document.

Run `python3 scripts/tests/parliament_ballot_public_captures_test.py` from the
repository root. This offline check verifies the retained files and reconstructs
the seven original manifest hashes using the index. It does not require Git
history, execute captured code or extend the results to a new candidate.

For a historical audit, the following command checks the archived bytes in
a temporary directory using a clone containing the referenced commit. Ordinary
builds and tests do not need these files.

```sh
(
  set -eu
  revision=06e24ea9ddcb023b2bc77770489c49530f3c5daa
  index="$PWD/docs/validation/parliament_ballot_archived_sources.sha256"
  scratch=$(mktemp -d)
  trap 'rm -rf "$scratch"' EXIT
  set --
  while read -r digest file; do set -- "$@" "$file"; done < "$index"
  git archive --format=tar --output="$scratch/sources.tar" "$revision" -- "$@"
  cd "$scratch"
  tar -xf sources.tar
  shasum -a 256 -c "$index"
)
```
