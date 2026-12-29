Selecting a Debian package variant
==================================

The daemon (``irohad``), shepherd (``iroha_shepherd``) and C++ SDK
(``iroha_lib_sdk``) each have three package identities. For example, the
daemon is ``iroha-irohad`` (normal), ``iroha-burrow-irohad`` or
``iroha-ursa-irohad``. All three own ``/usr/bin/irohad``: their packages
can share a repository but cannot be installed side by side. The same rule
applies independently to shepherd and the SDK. Each new component
``Conflicts`` with and ``Replaces`` only its two same-component alternatives.

**Before upgrading a legacy Burrow or Ursa installation**, determine its
flavour from the original build/release provenance. Older builds of *all*
flavours used the normal ``iroha-*`` identities. APT cannot infer the old
feature set and a routine upgrade could select normal binaries. Stop automated
upgrades until you have explicitly selected the intended identities.
Normal installations retain their names; see :doc:`debian-rc2` for the
separate version-ordering issue with the published RC2.

Stop the node and shepherd, record the ledger tip, and back up and test
restoring the configuration, keys, block store and WSV before replacing
binaries. Obtain verified, matching-architecture packages of the same version
and flavour. From the directory containing them, this Bash example selects
**only components already installed** and previews the replacement:

.. code-block:: bash

   set -eu
   old=iroha                        # package prefix currently installed
   target=iroha-burrow              # or iroha-ursa; use iroha for normal
   : "${version:?Set version to the verified Debian package version}"
   components=()
   files=()
   for c in irohad iroha_shepherd iroha_lib_sdk; do
     if [[ $(dpkg-query -W -f='${db:Status-Status}' "$old-$c" 2>/dev/null) = installed ]]; then
       file="$PWD/$target-$version-Linux-$c.deb"
       test "$(dpkg-deb -f "$file" Package)" = "$target-$c"
       test "$(dpkg-deb -f "$file" Version)" = "$version"
       test "$(dpkg-deb -f "$file" Architecture)" = "$(dpkg --print-architecture)"
       components+=("$c")
       files+=("$file")
     fi
   done
   test "${#files[@]}" -gt 0
   apt-get -s install "${files[@]}"

When identities change, APT **should remove the old names** and install the
corresponding new ones in the same transaction. Stop if the simulation
removes unrelated packages (including reverse dependencies) or selects
unintended binaries. Do not purge packages or force overwrites. As root,
review and confirm the same transaction, then verify the installed identities:

.. code-block:: bash

   apt-get install "${files[@]}"
   for c in "${components[@]}"; do
     test "$(dpkg-query -W -f='${db:Status-Status} ${Version}' "$target-$c")" = "installed $version"
   done

Subsequent upgrades follow the selected package names. For an intentional
switch between named variants, set ``old`` and ``target`` accordingly. Package
replacement does not convert ledger data or make a feature downgrade safe:
do not switch a node to a variant that cannot serve its existing ledger.
Follow :doc:`restarting_node` and verify the tip and queries before resuming.
