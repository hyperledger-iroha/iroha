=========================================
Running multiple instances (peer network)
=========================================

In order to set up a peer network, one should follow routines, described in this section.
In this version, we support manual deployment and automated by Ansible Playbook.
Choose an option, that meets your security criteria and other needs.

Manually
--------

By manual deployment, we mean that Iroha peer network is set up without automated assistance.
It is similar to the process of running a single local instance, although the difference is the genesis block includes more than a single peer.
In order to form a block, which includes more than a single peer, or requires customization for your needs, please take a look at `:ref:`deploy_troubles` section.

Automated
---------

`iroha-swarm <https://github.com/kuvaldini/iroha-swarm>`_ produces configuration files for docker-compose to spawn a number of Iroha nodes in a one command-line. You can select database type -- RocksDB or Postgres, -- provide peer keys or use pregenerated ones. Very convenient for basic/first config file generation and for regularly changed environment (different sets of nodes).

The `generator at revision 3c46a40 <https://github.com/kuvaldini/iroha-swarm/blob/3c46a40ebe5a5af74ae934d21d88fe04bc00cd87/iroha-swarm.sh>`_
accepts ``--peers_count=2``, not a positional ``2``. Use an empty output
directory; the generator writes keys and configuration into the current
directory. Choose the mode for how the nodes will actually run:

- ``/path/to/iroha-swarm.sh --peers_count=2 --localhost`` generates files for
  two local daemon processes on distinct ports. It does **not** generate a
  Compose file.
- ``/path/to/iroha-swarm.sh --peers_count=2 --docker`` generates
  ``docker-compose.yaml``. Set ``IROHA_IMAGE`` to the Iroha 1 runtime you
  intend to use (see :ref:`fork-docker-image`), then run
  ``docker compose -f docker-compose.yaml config --services``. Check that
  ``iroha1`` and ``iroha2`` are listed; with PostgreSQL there is also
  ``irpsql``. This checks the configuration, not network consensus.

.. warning:: This external tool includes public example keypairs. Use the
  two-node quickstart only on an isolated test network, not for production.

Here is also `a guide <https://github.com/hyperledger/iroha-deploy/blob/master/ansible/roles/iroha-docker/README.md>`__ (archived repository) that might be outdated but could provide some helpful information.