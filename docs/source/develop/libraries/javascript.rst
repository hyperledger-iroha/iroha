Javascript library (unmaintained)
---------------------------------

.. note::
   This page describes the upstream ``iroha-helpers`` npm package, which
   is **unmaintained since February 2024** (last commit on the
   ``iroha1-main`` branch) — it still works with Iroha 1 nodes but
   receives no updates. For new projects prefer the actively maintained
   :doc:`cpp` or :doc:`python` libraries of this fork.

.. image:: https://img.shields.io/npm/v/iroha-helpers.svg

This library provides functions which will help you to interact with Hyperledger Iroha from your JS program.

Installation
^^^^^^^^^^^^
Via npm

.. code:: sh

    $ npm i iroha-helpers

Via yarn

.. code:: sh

    $ yarn add iroha-helpers

The source lives in the `iroha-javascript repository
<https://github.com/hyperledger-iroha/iroha-javascript/tree/iroha1-main>`__
(Iroha 1 code on the ``iroha1-main`` branch; ``main`` is Iroha 2).

Commands
^^^^^^^^
For usage of any command you need to provide ``commandOptions`` as a first argument.

.. code-block:: javascript

  const commandOptions = {
    privateKeys: ['b9a3c2fc876a523854b6e2d810e95577ad6879daed7e13a9e77139bfb9ccad0e'], // Array of private keys in hex format
    creatorAccountId: '', // Account id, ex. admin@test
    quorum: 1,
    commandService: null
  }

As second argument you need to provide object that contains properties for required command.

.. code-block:: javascript
  
  // Example usage of setAccountDetail

  const commandService = new CommandService_v1Client(
    '127.0.0.1:50051',
    grpc.credentials.createInsecure()
  )

  const adminPriv = 'b9a3c2fc876a523854b6e2d810e95577ad6879daed7e13a9e77139bfb9ccad0e'

  commands.setAccountDetail({
    privateKeys: [adminPriv],
    creatorAccountId: 'admin@test',
    quorum: 1,
    commandService
  }, {
    accountId: 'admin@test',
    key: 'jason',
    value: 'statham'
  })

Queries
^^^^^^^
For usage of any query you need to provide ``queryOptions`` as a first argument.

.. code-block:: javascript

  const queryOptions = {
    privateKey: 'b9a3c2fc876a523854b6e2d810e95577ad6879daed7e13a9e77139bfb9ccad0e', // Private key in hex format
    creatorAccountId: '', // Account id, ex. admin@test
    queryService: null
  }

As second argument you need to provide object that contains properties for required query.

.. code-block:: javascript
  
  // Example usage of getAccountDetail
  
  const queryService = new QueryService_v1Client(
    '127.0.0.1:50051',
    grpc.credentials.createInsecure()
  )

  const adminPriv = 'b9a3c2fc876a523854b6e2d810e95577ad6879daed7e13a9e77139bfb9ccad0e'

  queries.getAccountDetail({
    privateKey: adminPriv,
    creatorAccountId: 'admin@test',
    queryService
  }, {
    accountId: 'admin@test'
  })

Example code
^^^^^^^^^^^^

.. code-block:: javascript

  import grpc from 'grpc'
  import {
    QueryService_v1Client,
    CommandService_v1Client
  } from '../iroha-helpers/lib/proto/endpoint_grpc_pb'
  import { commands, queries } from 'iroha-helpers'

  const IROHA_ADDRESS = 'localhost:50051'
  const adminPriv =
    'b9a3c2fc876a523854b6e2d810e95577ad6879daed7e13a9e77139bfb9ccad0e'

  const commandService = new CommandService_v1Client(
    IROHA_ADDRESS,
    grpc.credentials.createInsecure()
  )

  const queryService = new QueryService_v1Client(
    IROHA_ADDRESS,
    grpc.credentials.createInsecure()
  )

  Promise.all([
    commands.setAccountDetail({
      privateKeys: [adminPriv],
      creatorAccountId: 'admin@test',
      quorum: 1,
      commandService
    }, {
      accountId: 'admin@test',
      key: 'jason',
      value: 'statham'
    }),
    queries.getAccountDetail({
      privateKey: adminPriv,
      creatorAccountId: 'admin@test',
      queryService
    }, {
      accountId: 'admin@test'
    })
  ])
    .then(a => console.log(a))
    .catch(e => console.error(e))