# __SORACLOUD_TEMPLATE_APP_NAME_DISPLAY__ Split App Existing-Repo Template

This template is for app repos that already own their frontend and service
source trees.

It provides:

- `app_manifest.json` wiring the static site, live service, and vault service
- `services/live/*.json` and `services/vault/*.json` control-plane manifests
- `build-and-sync.sh`, `doctor.sh`, `release.sh`, `deploy.sh`, and `upgrade.sh`
- `.gitignore` entries for the expected service build outputs

It intentionally does not generate starter source under `frontend/`,
`services/live/app/`, or `services/vault/contract/`.

## What you need to replace

- point `app_manifest.json` at your real static-site dist directory if it is not
  already correct
- replace `build-and-sync.sh` with the commands that build your frontend, live
  bundle, and vault bytecode before calling `iroha soracloud service sync-manifests`
- add your own dev scripts if you want a one-command development entrypoint

## Release flow

```bash
./doctor.sh
TORII_URL=http://127.0.0.1:8080 ./release.sh
TORII_URL=http://127.0.0.1:8080 ./deploy.sh
TORII_URL=http://127.0.0.1:8080 ./upgrade.sh
```

The root scripts resolve `IROHA_BIN`, then `iroha` from `PATH`, then explicit source checkout settings (`IROHA_SOURCE_DIR` or `IROHA_MANIFEST_PATH`), so the workspace can target
a local `iroha_cli` checkout without requiring a globally installed source wrapper.
