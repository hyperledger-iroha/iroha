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

.. note:: ``iroha-swarm`` is a community tool, unmaintained since ~2019 —
  review it carefully before use; it may reference image tags that no
  longer exist (e.g. ``:latest``). The peer count is passed as a named
  option, e.g. ``./iroha-swarm.sh --peers_count=2 --localhost`` — a bare
  positional argument is rejected (hyperledger-iroha/iroha#3348).
  To run the community fork's image instead of the upstream one, set
  ``IROHA_IMAGE=ghcr.io/baziorek/iroha1-cpp/iroha:release-1.6.1-correctionsAfterReview`` — see
  :ref:`fork-docker-image`.

Here is also `a guide <https://github.com/hyperledger/iroha-deploy/blob/master/ansible/roles/iroha-docker/README.md>`__ (archived repository) that might be outdated but could provide some helpful information.