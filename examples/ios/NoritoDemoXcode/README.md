# NoritoDemoXcode

The SwiftUI demo opens Connect sessions, exposes Norito bridge helpers and
reads account transfer history from Torii. The Xcode project and SwiftUI
sources are checked in.

## Project layout

```
NoritoDemoXcode/
├── Configs/
│   ├── SampleAccounts.json        # local test-network accounts
│   └── demo.env.example          # scheme environment template
├── NoritoDemoXcode/              # SwiftUI sources
│   ├── AccelerationConfig.swift
│   ├── App.swift
│   ├── ContentView.swift
│   ├── Info.plist
│   └── NoritoBridgeKit.swift
├── NoritoDemoXcode.xcodeproj/    # pre-generated Xcode project
├── README.md
└── Scripts/
    └── generate-keys.sh          # disposable Ed25519 approval keys
```

- `Configs/SampleAccounts.json` — public test accounts for the four-peer demo. Use these credentials only on disposable test networks.
- `Configs/demo.env.example` — template for the scheme environment variables (Torii URL,
  Connect tokens, network ID and role).
- `NoritoDemoXcode/` — SwiftUI demo sources that showcase Connect WebSocket flows, Norito
  encryption helpers, and Metal/NEON acceleration hooks.

## Disposable wallet approval keys

From this directory, run `Scripts/generate-keys.sh alice`. The helper runs
[`kagami keys`](../../../crates/iroha_kagami/src/crypto.rs) with Cargo and
requests a random Ed25519 pair. Kagami publishes `public.key` and `private.key`
together in a fresh, owner-only directory. The helper checks the two multihash
formats. The name `alice` labels the directory only. Generating keys does not
register an account or bind an alias.

The default directory is
`~/Library/Application Support/NoritoDemoXcode/Keys/alice`. Set `OUTPUT_DIR`
to choose a different parent outside the checkout. An existing destination
is refused. If generation fails, inspect the destination before retrying.

The demo reads process variables at launch. To prepare them for a local
launcher, set `IROHA_NETWORK_PREFIX` to the demo network's numeric I105
discriminant and put the repository's `iroha` executable on `PATH`. The
[approval signer](NoritoDemoXcode/ContentView.swift) expects the complete
binary private-key multihash encoded as Base64, including its algorithm and
length. This converts Kagami's hex record without displaying the secret.

```bash
set +x
set -o pipefail
key_dir="${OUTPUT_DIR:-$HOME/Library/Application Support/NoritoDemoXcode/Keys}/alice"
CONNECT_APPROVE_ACCOUNT_ID="$(iroha tools address convert "$(cat "$key_dir/public.key")" \
  --network-prefix "${IROHA_NETWORK_PREFIX:?Set the network prefix}")" &&
CONNECT_APPROVE_PRIVATE_KEY_B64="$(xxd -r -p < "$key_dir/private.key" | base64)" &&
export CONNECT_APPROVE_ACCOUNT_ID CONNECT_APPROVE_PRIVATE_KEY_B64
```

Use only disposable keys. The launcher must pass these values to the app
process. An already running Xcode session does not inherit a terminal's
environment. Keep keys out of shared schemes, logs and version control.
Unset both variables after use.

## Local build instructions

1. Open the repository on a macOS host.
2. Generate the authenticated XCFramework following
   [`docs/norito_bridge_release.md`](../../../docs/norito_bridge_release.md).
   Set `MOBILE_SDK_APPLE_ARTIFACT_DIR` to its absolute canonical artifact directory
   before invoking Xcode.
3. Use `Configs/demo.env.example` as a reference for the scheme's Run environment.
   [`ConnectViewModel`](NoritoDemoXcode/ContentView.swift) reads process variables
   with `getenv`. Copying an env file into the project does not load it.
   - `TORII_NODE_URL` — Torii base URL for Connect and transfer history.
   - `CONNECT_TOKEN_APP` / `CONNECT_TOKEN_WALLET` / `CONNECT_TOKEN_RELAY` — role and relay tokens returned by `/v1/connect/session`.
   - `CONNECT_NETWORK_ID` — exact canonical checksummed `NetworkId` bound into the SID and `Open` constraints.
   - The app generates a fresh app key and non-zero 16-byte nonce, derives the SID from those inputs, and rejects substituted session responses; an arbitrary SID cannot be configured.
   - `CONNECT_ROLE` — default role selected in the UI (`app` or `wallet`).
   - Optional approval inputs include
     `CONNECT_APPROVE_ACCOUNT_ID`, `CONNECT_APPROVE_PRIVATE_KEY_B64`, `CONNECT_APPROVE_SIGNATURE_B64`.
4. From this directory open `NoritoDemoXcode.xcodeproj` in Xcode 15 or newer. The
   app and XCTest target already declare the repository-local `IrohaSwift` package.
5. Package admission validates the selected NoritoBridge artifact before building.
6. Select the `NoritoDemoXcode` scheme, assign an iOS simulator/device target, and load
   the environment variables via the scheme editor (`Edit Scheme → Run → Arguments`).
7. Build and run the project. The home screen confirms the Norito bridge status and
   exposes Connect session helpers once the framework is linked.

### Hardware acceleration

`NoritoDemoXcode/App.swift` loads a bundled `acceleration.{json,toml}` or
`client.{json,toml}` file at launch. The SDK also accepts an explicit file URL.
Use the canonical `[accel]` and `[accel.resource_limits]` tables; malformed present
configuration stops startup. When no file exists, SIMD, Metal and CUDA are enabled
with finite process resource ceilings. Unsupported or unqualified devices use CPU
execution. Explicit zero limits remain zero; omitted optional counts inherit the
native defaults. Runtime environment variables do not select acceleration policy.

### Transfer history

Enter an account ID or use the verified account, then select **Load**.
[`TransferHistoryViewModel.load`](NoritoDemoXcode/ContentView.swift) asks
`IrohaSDK.getTransactionHistory` for up to 25 transfer summaries.
[`ToriiClient`](../../../IrohaSwift/Sources/IrohaSwift/ToriiClient.swift)
derives them from Explorer instructions. This view only reads history.

## CI verification

- `scripts/ci/verify_norito_demo.sh` builds and tests the Xcode project on macOS. Override
  the simulator destination via `NORITO_DEMO_DESTINATION="platform=iOS Simulator,name=<sim>"`
  when the default `iPhone 15` device is unavailable. Set `NORITO_DEMO_SCHEME` if you need to
  target a non-default scheme and `NORITO_DEMO_DERIVED_DATA` to control where DerivedData is
  written (default: `artifacts/norito_demo_xcodebuild`). If no iOS simulators are installed,
  the script automatically falls back to the first available destination (for example
  `platform=macOS,arch=arm64,variant=Designed for [iPad,iPhone],name=My Mac`) before running
  the build; otherwise it skips gracefully when tooling or destinations are missing.
- The ordinary demo helper excludes `NativePrivacyPhysicalDeviceTests` and
  `KagemushaStoragePhysicalDeviceTests`. Run the native privacy
  class explicitly with `xcodebuild test` and a physical iOS device destination.
  All three native controls must execute with zero failures and zero skips; a
  simulator, unsigned build, or demo-helper success provides no physical evidence.
- The storage class exercises the current Swift adapter's actual Security/Secure Enclave
  and protected-file calls in a disposable app. It refuses simulator execution and app
  bundle identifiers outside `org.hyperledger.iroha.kagemusha.storage-probe.*`.
  Build the Debug test host with an authenticated current-source iOS XCFramework,
  `ENABLE_TESTABILITY=YES`, the actual signing team, and the literal build setting
  `PRODUCT_BUNDLE_IDENTIFIER=org.hyperledger.iroha.kagemusha.storage-probe.$(PRODUCT_NAME:rfc1034identifier)`
  so app and test bundle remain distinct. Select only
  `NoritoDemoXcodeTests/KagemushaStoragePhysicalDeviceTests` on the operator-selected
  physical device; never replace the selected device with an available simulator or another phone.
  Supply `KAGEMUSHA_STORAGE_PROBE_APP_ID_PREFIX` from the signed app's actual entitlement
  in the Test action environment (or the target's `EnvironmentVariables` dictionary in
  the generated `.xctestrun`). Its default `cycle` phase creates a random run, exercises
  pre-sign/final anchor acknowledgements and exact retained signature bytes through an
  adapter recreation, and removes only its own test key, anchor and directory.
  For process observations, supply one explicit UUID as `KAGEMUSHA_STORAGE_PROBE_RUN_ID`
  and run `KAGEMUSHA_STORAGE_PROBE_PHASE=prepare-selected`, `complete-release`, then
  `verify-release` in separate test-host processes. The later phases check prior process
  identifiers; `verify-release` cleans up. `cleanup` is an explicit recovery phase for
  an interrupted run. `observe-lock` after `prepare-selected` gives the operator 60 seconds
  to lock and 60 seconds to unlock; no observed lock means failure, never a skipped success.
  These probes use labelled opaque test anchor values and a disposable signature. They do
  not run Rust Advance or generate a Payment, prove App Attest enrollment, turn a process
  termination into power loss, or treat a developer file copy as supported stock restore.
  Preserve the `.xcresult`, exact source/artifact digests and actual device/OS identity
  with any result; complete native wallet and power/restore qualification remain separate.
- `ci/check_swift_samples.sh` wraps this helper and also builds/tests the XcodeGen template
  in `examples/ios/NoritoDemo` so CI can gate both demos in one step.

## Native enrollment probe

The separately selected `KagemushaEnrollmentPhysicalDeviceTests` consumes pinned
complete catalog/genesis inputs and the real Apple adapter in a disposable app.
Its live mailbox retains E1/E5/E6 originals and accepts external account signatures;
it contains no account signer, issuer or proof fallback. See the source-coupled
[probe interface](KagemushaEnrollmentProbe.md) for staging and recovery boundaries.
It is excluded from ordinary demo CI. The [monetary stage contract](KagemushaMonetaryProbe.md)
uses actual native operations and requires real externally supplied issuer/ledger
originals; no carrier or release qualification is implied.

## Local Torii network

The [demo launcher](../../../scripts/ios_demo/start.sh) runs the
[`ios_demo` example](../../../crates/iroha_test_network/examples/ios_demo.rs)
with four peers and the accounts in `Configs/SampleAccounts.json`. Use the
`torii_url` from the generated `ios_demo_state.json` as `TORII_NODE_URL`.

The default output directory is `artifacts/` at the repository root. It
contains the state file and `ios_demo_runner.log`. The launcher copies
`torii.log` when peer stdout is available and attempts to capture
`metrics.prom` when curl and a metrics URL are available. View Swift
client messages in the Xcode console.
