#include "cryptography/ed25519_sha3_impl/internal/ed25519_impl.hpp"
#include "cryptography/ed25519_sha3_impl/verifier.hpp"
#include "model/Tx.hpp"

#include <iostream>

int main() {
  const auto keypair = iroha::create_keypair();
  iroha_lib::Tx transaction("alice@test", keypair, 1234);
  transaction.transferAsset("alice@test", "bob@test", "usd#test", "invoice", "2.50");

  iroha::protocol::Transaction decoded;
  if (!decoded.ParseFromString(transaction.signAndAddSignature().SerializeAsString())
      || decoded.signatures_size() != 1)
    return 1;
  const auto &signer = decoded.signatures(0);
  if (signer.public_key() != keypair.pubkey.to_hexstring())
    return 1;
  using shared_model::crypto::Blob;
  using namespace shared_model::interface::types;
  const auto public_key = Blob::fromHexString(signer.public_key());
  const auto signature = Blob::fromHexString(signer.signature());
  if (signature.size() != iroha::ed25519SignatureLengthBytes)
    return 1;
  auto verifies = [&](const iroha::protocol::Transaction::Payload &payload) {
    return shared_model::crypto::Verifier::verify(
        SignatureByteRangeView{signature.range()}, Blob{payload.SerializeAsString()},
        PublicKeyByteRangeView{public_key.range()});
  };
  if (!verifies(decoded.payload()))
    return 1;
  auto tampered = decoded.payload();
  tampered.mutable_reduced_payload()->set_creator_account_id("mallory@test");
  if (verifies(tampered))
    return 1;
  const auto &payload = decoded.payload().reduced_payload();
  if (payload.creator_account_id() != "alice@test" || payload.commands_size() != 1)
    return 1;
  const auto &transfer = payload.commands(0).transfer_asset();
  if (transfer.src_account_id() != "alice@test" || transfer.dest_account_id() != "bob@test"
      || transfer.asset_id() != "usd#test" || transfer.amount() != "2.50")
    return 1;
  std::cout << "Signed SDK transfer verified: " << transfer.src_account_id() << " -> "
            << transfer.dest_account_id() << " (" << transfer.amount() << ' '
            << transfer.asset_id() << ")\n";
}
