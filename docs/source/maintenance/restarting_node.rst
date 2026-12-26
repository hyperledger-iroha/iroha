.. raw:: html

    <style> .red {color:#aa0060; font-weight:bold; font-size:16px} </style>

.. role:: red

Restarting Iroha node with existing WSV
=======================================

Previously, in cases when you had to update a node or it shut down for some reason, there was only one option of re-reading all of the blocks to recreate consistent `world state view (aka WSV) <../concepts_architecture/architecture.html#world-state-view>`__.
To start up a node quicker, it is now possible to reuse an existing WSV database after a quick check.
For that, ``hash`` of the top block and the ``height`` of the blockstorage are included in the WSV.

.. warning::
	It is up to Administrators of the node to make sure the WSV is not edited manually – only by Iroha or the `migration script <#changing-iroha-version-migration>`__.
	Manual editing or editing of the migration script not following a trustworthy guideline can lead to inconsistent network.
	Only do so at your own risk (we warned you).

Although it can be a great idea for some of the cases, but please consider that there are certain specifics of reusing WSV, compared to restoring it from blockstorage:

| :red:`Trust point`
| **Reusing WSV:** we need to rely on both blockstorage and WSV.
| **Restore WSV from block storage:** we trust only the genesis block.


| :red:`Integrity`
| **Reusing WSV:** Iroha checks that the WSV tip height and hash match a stored block. This does not verify every individual row.
| **Restore WSV from block storage:** Iroha will check every block, while restoring WSV.
	Any error in blockstorage will be found (except genesis block, of course).
	WSV is guaranteed to match the blockstorage.

| :red:`Time`
| **Reusing WSV:** Iroha is almost immediately ready to operate in the network.
| **Restore WSV from block storage:** the larger blockstorage - the longer it takes to restore it and begin operation.

.. note:: If the local ledger that shut down has more blocks than it should and the correct WSV is among them - it is ok, Iroha will take the WSV of the correct block.
	If blocks are less than should be – the option of reusing WSV will not work for you.
	Please, restore it from blocks.


Recovering an interrupted PostgreSQL prepared commit
^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

When PostgreSQL enables prepared transactions, Iroha prepares the balances,
transaction index and block tip together. It saves the consensus block
before sending ``COMMIT PREPARED``. If the reply is lost or the subsequent
peer lookup fails, the running node refuses further commits and proposal
validation until recovery.

1. Stop all writers to this working database. Back up the database, block
   storage and configuration, then resolve any database or storage errors.
2. Restart a single node with its existing configuration and storage. Omit
   ``--drop_state``, ``--overwrite_ledger`` and ``--genesis_block``. Startup
   rolls back any outstanding preparation belonging to this database.
   It compares the durable WSV tip with the stored block at that height.
   If PostgreSQL committed, the tip already includes the block. Otherwise
   recovery validates and applies the missing suffix from the block store.
3. Check ``SELECT height, hash FROM top_block_info`` against the canonical
   block at that height and verify the affected balances before resuming
   traffic. Reindexing does not repeat live commit notifications. Consumers
   should reconcile any missed notifications from the ledger.

If the tip check or rollback fails, keep writers stopped. Do not edit the
tip or issue a manual commit. For an uncertain commit made by an older
binary that wrote its block tip separately, the tip alone cannot establish
whether balances changed. Rebuild from a verified copy of the canonical
blocks in an isolated database, following the precautions below.

Dropping WSV
^^^^^^^^^^^^^^^^^^

By default Iroha reuses WSV state on startup, so there is no need in `--reuse_state` flag anymore. However, it is left for backward compatibility.
If you want to drop WSV state, start Iroha with '--drop_state' flag. Given this flag, Iroha will reset and overwrite the state database.

.. warning::
   When PostgreSQL also holds the blocks (``block_store_path`` is omitted),
   dropping the working database removes its ``blocks`` table too. Do not
   use ``--drop_state`` on the only copy of that ledger. Back up the entire
   database and verify restoration in isolation first.

The Linux acceptance harness in ``test/system/upgrade/`` starts the candidate
on a stopped 1.6.0 WSV without dropping or replaying it on PostgreSQL (both
flat-file and native blocks) and RocksDB. It separately exercises rebuild,
catch-up and restart. A historical Burrow daemon supplies PostgreSQL WSVs for
the singleton reuse and multi-topic refusal/replay tests below. These are
stopped-node tests, not qualification for a rolling, mixed-version upgrade.

.. _legacy-burrow-topic-recovery:

Recovering legacy PostgreSQL Burrow topics
^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

If startup reports ``Ambiguous legacy Burrow topic order``, it has not
assigned positions or enabled the node. Stop all writers and retain verified
backups of the blocks, WSV, original genesis and configuration. Do not edit
the rows or infer positions from a dump or heap order.

Replay the canonical ledger in isolation with a Burrow-enabled candidate:

* With flat-file blocks, use a **copy** of the block directory and a separate
  working database. Rebuild its WSV with ``--drop_state``.
* With native PostgreSQL blocks, create a **new** working database by running
  the candidate with the original genesis and ``--exit_after_init``. In a
  single transaction on the new database only, truncate ``public.blocks``
  and restore a data-only dump of that table from the stopped source. Start
  the candidate on the new database without genesis or drop flags to replay
  the suffix. Never drop the source database, which also holds the blocks.

Check the rebuilt height, top hash, affected receipts and state against
the canonical ledger before replacing a stopped node's store. If replay or
verification fails, keep the network stopped and the original backup intact.

State Database Schema version
^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

When reusing existing WSV, Iroha performs a schema version compatibility check.
It will not start or somehow alter the database, if its schema is not compatible with the Iroha in use.

If your schema was created by Iroha of version v1.1.1 or lower, most likely it does not include the version information.
In this case you need to add it manually.
You are encouraged to use our script for this purpose, it is located `here <https://github.com/hyperledger/iroha-state-migration-tool/blob/master/state_migration.py>`__.
To forcefully (i.e. without any `migration process <#changing-iroha-version-migration>`__) set your schema version, launch the script with `--force_schema_version` flag and pass the version of Iroha binary that was used to create your schema.

.. warning::
  Before forcefully writing the schema version numbers, double check the version of irohad that created the schema.
  No checks are performed when you force schema numbers, hence it is easy to break the state database in the future (during the next migration).

Changing Iroha version. Migration.
^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
In case you want to change Iroha version while keeping the WSV, you are encouraged to perform a migration.
Although it might be unnecessary (Iroha will refuse to start if the schema is incompatible), as a general rule, we improve the schema with each version and migration might be a good idea for a better performance.
You are encouraged to perform a database backup before migration using standard `PostgreSQL guidelines <https://www.postgresql.org/docs/current/backup.html>`__ for that.

To perform migration, please use our `script <https://github.com/hyperledger/iroha-state-migration-tool/blob/master/state_migration.py>`__.

It will load the schema information from the database and match it with migration steps (by default, migration scenarios are defined in ``migration_data`` directory in the same folder as the script).
Then it will find all migration paths that will transition your database to the desired version and ask you to choose one.

.. seealso::
	`Here <https://github.com/hyperledger/iroha-state-migration-tool/blob/master/README.md>`_ are some details about different migration cases and examples you can check out to perform migration

Synchronize WSV mode.
^^^^^^^^^^^^^^^^^^^^^

Specify '--wait_for_new_blocks' options for WSV synchronization mode. Iroha restores WSV from blockstore and waits for new blocks to be added externally. In this mode Iroha will not perform network operations.
