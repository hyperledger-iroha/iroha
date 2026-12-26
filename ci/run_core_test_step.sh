#!/usr/bin/env bash
# GitHub Actions custom shell. Read its generated step script on the host and
# execute it in the same qualified container for the lifetime of the job.
set -euo pipefail
exec docker exec --interactive iroha-core-tests bash -eo pipefail < "$1"
