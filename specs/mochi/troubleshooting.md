# Mochi failure boundaries

The desktop reports shared managed-runtime failures without guessing liveness
from a stored PID. Missing matching runtime binaries must be resolved by installing
a complete bundle. Unsafe credential custody, an unreachable owner, generation
replacement and uncertain transaction finality fail closed.

Use the selected context's Kagami status/log commands to inspect the same network.
For deployment recovery, use **Resume a deployment** with the original deployment
journal. For an unconfirmed call, inspect the saved instance under **Contracts** and
use **Resume original call**. If the alias has moved, open **Recover a call by
journal** with the original call journal in the same environment. Check the
retained address, arguments and signed hashes before resuming. A stopped-network Reset deliberately
removes local keys and ledger and cannot restore the previous identity.

See [source ownership and regression checks](../../mochi/README.md) and
[release qualification](../kagami_mochi_devex_goals.md). Native Windows qualification
requires Windows execution; cross compilation alone does not establish it.
