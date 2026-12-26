Replacing the published 1.6.1 RC2 Debian packages
=================================================

The published normal RC2 packages have Debian version ``1.6.1.rc2``,
which sorts **after** both ``1.6.1`` and the tested candidate
``1.6.1.26.gffc73fbb91``. An ordinary APT upgrade will not select either
as an update to RC2. This is a package-version ordering error, not a
ledger downgrade. RCs packaged with ``~rc`` do not need this workaround.

Before changing binaries
------------------------

* Plan a coordinated maintenance stop; do not assume mixed-version peers
  are supported. Stop the node and disable automatic restarts (including
  shepherd). Record the tip height and hash. Back up the block store, WSV,
  configuration and keys, and test restoration separately. Include the
  complete PostgreSQL database or stopped RocksDB directory, and any
  separately configured block files.
* Obtain the **normal**, matching-architecture packages from the intended
  release or reviewed candidate build. Verify provenance and checksums from
  a trusted source. Do not mix normal packages with Burrow or Ursa. If a
  configured repository still offers the misversioned RC2, have that version
  withdrawn or excluded for these packages so the next update cannot select
  it again.

One-time APT transaction
------------------------

The following example was verified with the unmodified
`RC2 release assets <https://github.com/baziorek/iroha1-cpp/releases/tag/1.6.1-rc2>`__
and the normal Release artifact from
`candidate build 49063975458 <https://github.com/baziorek/iroha1-cpp/actions/runs/49063975458>`__.
As root, from the directory containing the verified candidate files, inspect
the replacement plan. This example replaces both installed RC2 components;
if only the daemon is installed, omit the shepherd checks and argument.

.. code-block:: bash

   set -eu
   version=1.6.1.26.gffc73fbb91
   daemon="$PWD/iroha-$version-Linux-irohad.deb"
   shepherd="$PWD/iroha-$version-Linux-iroha_shepherd.deb"
   check_rc2() {
     test "$(dpkg-query -W -f='${db:Status-Status} ${Version}' "$1")" = 'installed 1.6.1.rc2'
     test "$(dpkg-deb -f "$2" Package)" = "$1"
     test "$(dpkg-deb -f "$2" Version)" = "$version"
     test "$(dpkg-deb -f "$2" Architecture)" = "$(dpkg --print-architecture)"
   }
   check_rc2 iroha-irohad "$daemon"
   check_rc2 iroha-iroha_shepherd "$shepherd"
   apt-get -s --no-remove install "$daemon" "$shepherd"

Proceed only if the plan shows **only those installed Iroha packages**
being downgraded to the intended version, with no removals or other
changes. Review the real transaction before confirming. Scope the APT
exception to this command; do not enable downgrades globally.

.. code-block:: bash

   apt-get --no-remove --allow-downgrades install "$daemon" "$shepherd"
   dpkg-query -W iroha-irohad iroha-iroha_shepherd
   /usr/bin/irohad --version
   apt-cache policy iroha-irohad iroha-iroha_shepherd

In the offline Ubuntu 24.04 check, both packages changed from ``1.6.1.rc2``
to ``1.6.1.26.gffc73fbb91`` with no removals, and ``irohad --version``
changed from ``1.6.1-rc2`` to ``1.6.1-26-gffc73fbb91``. Verify the
installed version and binary revision, and that APT no longer prefers RC2.
The package replacement does **not** migrate or validate a
ledger. Do not purge packages, delete data, initialize a new genesis, or
pass ``--drop_state``. Follow the supported node upgrade procedure using
the existing configuration and stores (see :doc:`restarting_node`). Verify
the tip, catch-up and query results before resuming service. If recovery is
necessary, restore the matching pre-upgrade backup and binaries together;
do not run an old binary against stores modified by the candidate.
