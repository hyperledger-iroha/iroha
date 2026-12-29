# __SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__ API Service

This deterministic IVM service owns the root-bound app API.

The starter contract exposes:

- `GET /api/healthz`

## Local dev shim

```bash
./dev.sh
```

`dev.sh` starts a local HTTP shim for `/api/healthz` so the root-bound frontend
can be exercised without a live deterministic runtime. Build and deploy still
use the IVM bytecode emitted by `./build.sh`.

## Build

```bash
./build.sh
```

The build emits `build/api-service.to` plus
`build/api-service.contract_manifest.json`.

## Offline verification

```bash
./verify-build.sh
```

`verify-build.sh` recompiles `contract/api_service.ko` with `koto build` and
checks that both the bytecode and emitted contract manifest still match the
committed build outputs.

The generated app manifest already
points at that bytecode through `bundle_file`, so:

```bash
iroha soracloud service sync-manifests --app-manifest ../../app_manifest.json
```

refreshes the container bundle hash and the service container manifest hash in
one pass before deploy.
