Python Library
--------------

Where to Get
^^^^^^^^^^^^

For this documentation (the ``iroha1-cpp`` fork), use the `iroha1-python <https://github.com/baziorek/iroha1-python>`__ fork — it contains the **original ``iroha-python`` sources unchanged**, rebuilt against modern dependencies so it installs and works on current Python versions.

The upstream project is also available at its `own Hyperledger iroha-python repo <https://github.com/hyperledger/iroha-python/>`__, but it is no longer maintained and does not build against current toolchains.
Python 3+ is supported.

You can also install Python library via pip:

  .. code:: sh

      pip install iroha

Example Code
^^^^^^^^^^^^

.. code:: python

    from iroha import Iroha, IrohaCrypto, IrohaGrpc

    iroha = Iroha('alice@test')
    net = IrohaGrpc('127.0.0.1:50051')

    alice_key = IrohaCrypto.private_key()
    alice_tx = iroha.transaction(
     [iroha.command(
         'TransferAsset',
         src_account_id='alice@test',
         dest_account_id='bob@test',
         asset_id='bitcoin#test',
         description='test',
         amount='1'
     )]
    )

    IrohaCrypto.sign_transaction(alice_tx, alice_key)
    net.send_tx(alice_tx)

    for status in net.tx_status_stream(alice_tx):
        print(status)

Diagnosing a rejected atomic batch
^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

The ``tx_status_stream()`` convenience tuple in SDK 1.6.0.2 omits the
command name and index. To see them, subscribe to each batch member's hash
using the SDK's generated Torii stub **before** submitting the batch.
For a fresh batch, wait for each initial ``NOT_RECEIVED`` before submission.
Given a list ``txs`` with batch metadata set and signatures already added:

.. code:: python

    import grpc
    from iroha import IrohaCrypto, IrohaGrpc, endpoint_pb2, endpoint_pb2_grpc

    address = "127.0.0.1:50051"
    with grpc.insecure_channel(address) as channel:
        service = endpoint_pb2_grpc.CommandService_v1Stub(channel)
        streams = [
            service.StatusStream(
                endpoint_pb2.TxStatusRequest(tx_hash=IrohaCrypto.hash(tx).hex()),
                timeout=30)
            for tx in txs
        ]
        for stream in streams:
            if next(stream).tx_status != endpoint_pb2.NOT_RECEIVED:
                raise RuntimeError("batch member already submitted")
        IrohaGrpc(address, timeout=30).send_txs(txs)
        for stream in streams:
            for status in stream:
                if (status.tx_status == endpoint_pb2.STATEFUL_VALIDATION_FAILED
                        and status.err_or_cmd_name):
                    print(status.tx_hash, status.err_or_cmd_name,
                          status.error_code, status.failed_cmd_index)

The command index is zero-based *within the identified transaction*. A valid
member can also be rejected because another member failed. Do not wait until
the final ``REJECTED`` to look for the command: that status can contain only
the hash.
