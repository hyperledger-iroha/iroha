# Historical output index

The experiment reports cite files from two local output trees. Both are
excluded by the [repository ignore rules](../../.gitignore) or the
[experiment ignore rules](.gitignore). Each entry gives the original
location relative to the repository root and points back to the report
that describes the run. These files were unavailable for independent
verification. A new measurement cannot replace a historical capture.

For material in this checkout, see the [recorded results](RESULTS.md),
[device notes](PIXEL.md) and [current experiment instructions](README.md#reproduce).
The local November 6 and November 8 `RESULTS.md` files are distinct from
the results document in this directory.

## November 6 prototype

Directory `output/kagemusha-nova-folding-20261106/`

| Local file | Cited in |
| --- | --- |
| <a id="run-kagemusha-nova-folding-20261106-results-md"></a>`RESULTS.md` | [research/REPORT-b04a57-critical-path.md](research/REPORT-b04a57-critical-path.md), [research/REPORT.md](research/REPORT.md), [research/REPORT2.md](research/REPORT2.md), [research/REPORT3.md](research/REPORT3.md), [research/REPORT4.md](research/REPORT4.md) |

## November 8 prototype and device measurements

Directory `output/kagemusha-100x-20261108/`

| Local file | Cited in |
| --- | --- |
| <a id="run-kagemusha-100x-20261108-pixel-pasta-results-md"></a>`pixel-pasta/RESULTS.md` | [research/REPORT-b04a57-critical-path.md](research/REPORT-b04a57-critical-path.md), [research/REPORT-b04a57-receive3s.md](research/REPORT-b04a57-receive3s.md), [research/REPORT-b04a57-soundness.md](research/REPORT-b04a57-soundness.md) |
| <a id="run-kagemusha-100x-20261108-pixel-pasta-src-main-rs"></a>`pixel-pasta/src/main.rs` | [research/REPORT-b04a57-critical-path.md](research/REPORT-b04a57-critical-path.md) |
| <a id="run-kagemusha-100x-20261108-spike-plonky3-security-src-assumption-rs"></a>`spike/Plonky3/security/src/assumption.rs` | [research/REPORT4.md](research/REPORT4.md) |
| <a id="run-kagemusha-100x-20261108-spike-runs-agg-b3p20-log"></a>`spike/runs/agg-b3p20.log` | [research/REPORT3.md](research/REPORT3.md) |
| <a id="run-kagemusha-100x-20261108-spike-runs-agg-nozk-b3p20-log"></a>`spike/runs/agg-nozk-b3p20.log` | [research/REPORT3.md](research/REPORT3.md), [research/REPORT4.md](research/REPORT4.md) |

## November 18 runs

Directory `experiments/kagemusha-spartan/output/takeover-20261118/`

| Local file | Cited in |
| --- | --- |
| <a id="run-takeover-20261118-chain-log"></a>`chain.log` | [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-takeover-20261118-control-mac-two-wallet-result-json"></a>`control-mac-two-wallet/result.json` | [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-takeover-20261118-control-native-v3-android-roster-1350-log"></a>`control-native-v3/android-roster-1350.log` | [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-takeover-20261118-control-native-v3-apple-app-1351-json"></a>`control-native-v3/apple-app-1351.json` | [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-takeover-20261118-control-native-v3-charged-charged-unload-review-bin"></a>`control-native-v3/charged/charged-unload-review.bin` | [TODO.md](TODO.md#missing-functionality) |
| <a id="run-takeover-20261118-control-native-v3-charged-test-log"></a>`control-native-v3/charged/test.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#scope-and-validation), [TODO.md](TODO.md#missing-functionality) |
| <a id="run-takeover-20261118-control-native-v3-joined-invocation-json"></a>`control-native-v3/joined/invocation.json` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#scope-and-validation) |
| <a id="run-takeover-20261118-control-native-v3-mac-two-wallet-result-json"></a>`control-native-v3/mac-two-wallet/result.json` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#scope-and-validation), [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-takeover-20261118-control-native-v3-phone-android-package-json"></a>`control-native-v3/phone/android-package.json` | [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-takeover-20261118-control-native-v3-phone-ios-package-json"></a>`control-native-v3/phone/ios-package.json` | [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-takeover-20261118-control-native-v3-result-json"></a>`control-native-v3/result.json` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#scope-and-validation), [TODO.md](TODO.md#missing-functionality) |
| <a id="run-takeover-20261118-control3-census-controlrelationcensus-log"></a>`control3-census-control_relation_census.log` | [TODO.md](TODO.md#missing-functionality) |
| <a id="run-takeover-20261118-mac-chain-result-json"></a>`mac-chain-result.json` | [TODO.md](TODO.md#gate-security-before-any-wallet-uses-path-2) |
| <a id="run-takeover-20261118-mac-two-wallet-result-json"></a>`mac-two-wallet/result.json` | [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-takeover-20261118-native-claim-result-json"></a>`native-claim-result.json` | [TODO.md](TODO.md#missing-functionality) |
| <a id="run-takeover-20261118-native-signed-floor-result-json"></a>`native-signed-floor-result.json` | [TODO.md](TODO.md#missing-functionality) |
| <a id="run-takeover-20261118-recursive-control-result-json"></a>`recursive-control-result.json` | [README.md](README.md#validation), [TODO.md](TODO.md#missing-functionality), [research/CONTROL-SOUNDNESS.md](research/CONTROL-SOUNDNESS.md#conditional-algebraic-bounds) |

## November 19 run directory

Directory `experiments/kagemusha-spartan/output/production-20261119/`

| Local file | Cited in |
| --- | --- |
| <a id="run-production-20261119-android-distribution-apple-production-evidence-json"></a>`android-distribution-apple-production-evidence.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-bpng-eligibility-funded-reencode-result-json"></a>`bpng-eligibility-funded-reencode-result.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-bpng-governed-charged-relay-log"></a>`bpng-governed-charged-relay.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-bpng-hundred-http-cache-release-first-linked-summary-json"></a>`bpng-hundred-http-cache-release-first-linked-summary.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-bpng-hundred-http-cache-release-resumed-summary-json"></a>`bpng-hundred-http-cache-release-resumed-summary.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-bpng-hundred-http-cache-release-warmed-repeat-log"></a>`bpng-hundred-http-cache-release-warmed-repeat.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-chain-v4-final-log"></a>`chain-v4-final.log` | [README.md](README.md#validation), [research/CONTROL-SOUNDNESS.md](research/CONTROL-SOUNDNESS.md#reconciliation-with-the-signed-v4-programs) |
| <a id="run-production-20261119-cold-account-signed-producer-manifest-genesis-fixture-log"></a>`cold-account-signed-producer-manifest-genesis-fixture.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-compact-program-bundle-log"></a>`compact-program-bundle.log` | [README.md](README.md#validation) |
| <a id="run-production-20261119-current-policy-operations-fable-json"></a>`current-policy-operations-fable.json` | [TODO.md](TODO.md#missing-functionality) |
| <a id="run-production-20261119-device-host-current-v4-attempt2-device-measurements-launch-1-json"></a>`device-host-current-v4-attempt2/device-measurements-launch-1.json` | [README.md](README.md#validation) |
| <a id="run-production-20261119-device-host-current-v4-attempt2-device-measurements-launch-2-json"></a>`device-host-current-v4-attempt2/device-measurements-launch-2.json` | [README.md](README.md#validation) |
| <a id="run-production-20261119-device-host-current-v4-attempt2-summary-launch-retained-credit-txt"></a>`device-host-current-v4-attempt2/summary-launch-retained-credit.txt` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-final-head-and-capsule-fable-json"></a>`final-head-and-capsule-fable.json` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-final-head-bootstrap-and-load-log"></a>`final-head-bootstrap-and-load.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-final-head-verified-build-json"></a>`final-head-verified-build.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-finish-release-soundness-fable-json"></a>`finish-release-soundness-fable.json` | [research/CONTROL-SOUNDNESS.md](research/CONTROL-SOUNDNESS.md#scope-of-the-v4-query-bound) |
| <a id="run-production-20261119-funded-network-public-input-comparison-json"></a>`funded-network-public-input-comparison.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-historical-payment-v4-encoding-log"></a>`historical-payment-v4-encoding.log` | [README.md](README.md#validation) |
| <a id="run-production-20261119-host-custody-gk4tld-device-measurements-launch-2-json"></a>`host-custody.gK4TLd/device-measurements-launch-2.json` | [README.md](README.md#validation) |
| <a id="run-production-20261119-independent-query-accounting-opus-json"></a>`independent-query-accounting-opus.json` | [research/CONTROL-SOUNDNESS.md](research/CONTROL-SOUNDNESS.md#scope-of-the-v4-query-bound) |
| <a id="run-production-20261119-independent-v4-correctness-recheck-json"></a>`independent-v4-correctness-recheck.json` | [TODO.md](TODO.md#gate-security-before-any-wallet-uses-path-2) |
| <a id="run-production-20261119-linked-limb-both-halves-structure-log"></a>`linked-limb-both-halves-structure.log` | [TODO.md](TODO.md#gate-security-before-any-wallet-uses-path-2) |
| <a id="run-production-20261119-linked-limb-range-and-canonicality-log"></a>`linked-limb-range-and-canonicality.log` | [TODO.md](TODO.md#gate-security-before-any-wallet-uses-path-2) |
| <a id="run-production-20261119-linked-v4-log"></a>`linked-v4.log` | [TODO.md](TODO.md#gate-security-before-any-wallet-uses-path-2) |
| <a id="run-production-20261119-manifest-bound-joined-receive-and-send-log"></a>`manifest-bound-joined-receive-and-send.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-manifest-bound-recovery-and-activation-log"></a>`manifest-bound-recovery-and-activation.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-manifest-bound-three-launch-result-json"></a>`manifest-bound-three-launch-result.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-manifest-bound-two-way-credit-log"></a>`manifest-bound-two-way-credit.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-owner-release-inputs-fable-json"></a>`owner-release-inputs-fable.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-phase-v4-log"></a>`phase-v4.log` | [TODO.md](TODO.md#gate-security-before-any-wallet-uses-path-2) |
| <a id="run-production-20261119-pixel6-v4-protected-result-json"></a>`pixel6-v4-protected-result.json` | [README.md](README.md#validation), [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-production-20261119-qualified-current-full-library-log"></a>`qualified-current-full-library.log` | [TODO.md](TODO.md#gate-security-before-any-wallet-uses-path-2) |
| <a id="run-production-20261119-qualified-current-source-compatibility-log"></a>`qualified-current-source-compatibility.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-qualified-glv-all-transcript-halves-log"></a>`qualified-glv-all-transcript-halves.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-qualified-max-credit-profile-log"></a>`qualified-max-credit-profile.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-qualified-v4-programs-census-log"></a>`qualified-v4-programs-census.log` | [research/CONTROL-SOUNDNESS.md](research/CONTROL-SOUNDNESS.md#reconciliation-with-the-signed-v4-programs) |
| <a id="run-production-20261119-saved-programs-binary-log"></a>`saved-programs-binary.log` | [research/CONTROL-SOUNDNESS.md](research/CONTROL-SOUNDNESS.md#conditional-algebraic-bounds) |
| <a id="run-production-20261119-signed-v4-cold-control-and-restart-json"></a>`signed-v4-cold-control-and-restart.json` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-signed-v4-completion-only-payout-log"></a>`signed-v4-completion-only-payout.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-signed-v4-custody-verification-result-json"></a>`signed-v4-custody-verification-result.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-signed-v4-fixed-prefix-comparison-json"></a>`signed-v4-fixed-prefix-comparison.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-signed-v4-joined-receive-full-scalars-summary-json"></a>`signed-v4-joined-receive-full-scalars-summary.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-signed-v4-matched-receive-and-restart-json"></a>`signed-v4-matched-receive-and-restart.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-signed-v4-pixel-custody-json"></a>`signed-v4-pixel-custody.json` | [TODO.md](TODO.md#engineering-to-a-complete-operation-on-a-phone) |
| <a id="run-production-20261119-signed-v4-private-generator-fold-json"></a>`signed-v4-private-generator-fold.json` | [TODO.md](TODO.md#gate-security-before-any-wallet-uses-path-2) |
| <a id="run-production-20261119-spartan-compatible-operator-review-json"></a>`spartan-compatible-operator-review.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-spartan-receive-preparation-review-json"></a>`spartan-receive-preparation-review.json` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-successor-canonical-two-sigma-consumer-log"></a>`successor-canonical-two-sigma-consumer.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-successor-lean-incoming-q-fresh-owner-log"></a>`successor-lean-incoming-q-fresh-owner.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-successor-ordinary-core30-five-selectors-log"></a>`successor-ordinary-core30-five-selectors.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-successor-ordinary-core30-receive-proof-log"></a>`successor-ordinary-core30-receive-proof.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-successor-ordinary-step-footprint-log"></a>`successor-ordinary-step-footprint.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-successor-ordinary-step-receive-log"></a>`successor-ordinary-step-receive.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-successor-spartan-standalone-cost-log"></a>`successor-spartan-standalone-cost.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries) |
| <a id="run-production-20261119-successor-witnessed-a1-baseline-regressions-log"></a>`successor-witnessed-a1-baseline-regressions.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-successor-witnessed-inline-a1-and-sigma-log"></a>`successor-witnessed-inline-a1-and-sigma.log` | [NATIVE_BACKEND.md](NATIVE_BACKEND.md#proof-and-custody-boundaries), [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-two-wallet-retry-log"></a>`two-wallet-retry.log` | [README.md](README.md#validation) |
| <a id="run-production-20261119-wallet-owned-current-full-library-log"></a>`wallet-owned-current-full-library.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-wallet-owned-public-refresh-result-json"></a>`wallet-owned-public-refresh-result.json` | [TODO.md](TODO.md#current-v4-evidence), [device/runtime/README.md](device/runtime/README.md#signed-time-anchor-recovery-on-the-host) |
| <a id="run-production-20261119-world-native-activation-and-unload-recovery-log"></a>`world-native-activation-and-unload-recovery.log` | [TODO.md](TODO.md#missing-functionality) |
| <a id="run-production-20261119-world-real-bootstrap-and-fund-exact-invocation-log"></a>`world-real-bootstrap-and-fund-exact-invocation.log` | [TODO.md](TODO.md#current-v4-evidence) |
| <a id="run-production-20261119-world-real-charged-and-replay-log"></a>`world-real-charged-and-replay.log` | [TODO.md](TODO.md#current-v4-evidence) |

## Other historical output

Directory `experiments/kagemusha-spartan/output/`

| Local file | Cited in |
| --- | --- |
| <a id="run-output-post-burn-row44-report-md"></a>`post-burn-row44-REPORT.md` | [TODO.md](TODO.md) |
