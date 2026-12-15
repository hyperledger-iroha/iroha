# Native payment boundary controls

`nativePayment.native.test.js` and `nativePayment.positive.native.test.js` require
the current authenticated native addon. Missing artifacts or fixture inputs fail the tests.
Both suites use the verified native loader.

After producing the local addon as described in the package README, generate
public evidence with the current Rust test owner, then run both boundary suites
from the same unchanged checkout.

```sh
iroha_root="$(pwd -P)"
mkdir -p "$iroha_root/dist/local-sdk/js-native"
iroha_payment_run="$(mktemp -d "$iroha_root/dist/local-sdk/js-native/payment-XXXXXXXX")"
export IROHA_PAYMENT_SDK_FIXTURE_OUTPUT="$iroha_payment_run/public-boundary.json"
scripts/cargo_fast.sh --stable-local-metadata --incremental --zero-debug -- \
  test --locked -p iroha_js_host --lib \
  native_payment_workflow::tests::boundary_fixtures::current_native_boundary_fixture_authenticates_success_rejection_and_linked_return \
  -- --exact --test-threads=1
export IROHA_PAYMENT_SDK_FIXTURE_SHA256="$(shasum -a 256 "$IROHA_PAYMENT_SDK_FIXTURE_OUTPUT" | cut -d ' ' -f 1)"
# IROHA_JS_NATIVE_DIR names the original retained addon from the package README.
(cd javascript/iroha_js && npm run test:payment-native)
```

The fixture contains public genesis pins, finality proofs and transaction
evidence, with no private signing keys. Its native generator checks successful
execution, included rejection and separate linked return verification before
exporting it. A fresh output file is required on every invocation.

These are SDK boundary tests using genuine quorum certificates over synthetic
execution. They cover opaque receipt creation, exact terms, rejected evidence,
durable inbox uniqueness and linked return verification through the real addon.
They do not qualify node execution, network settlement, performance or devices.
