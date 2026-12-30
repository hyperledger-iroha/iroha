---
title: Android Maven Staging Plan (AND5)
summary: Staging environment, checks and evidence for Kotlin SDK publication.
---

# Android Maven staging

[`scripts/publish_android_sdk.sh`](../../../scripts/publish_android_sdk.sh)
publishes `core-jvm`, `client-android` and `kagemusha-wallet-android` at one
version. The publisher uses the Kotlin Gradle wrapper, JDK 21, the Android
SDK, Python 3.12, pinned native inputs and cosign. It requires a clean checkout and an
existing, canonical, external `MOBILE_SDK_ANDROID_ARTIFACT_DIR`.

## Prepare a generation

Use `--dry-run` to validate paths and inspect the selected tasks without
creating outputs. With remote settings unset, the following commands prepare
a local publication.

```bash
scripts/publish_android_sdk.sh --version 0.9.0-beta1 --dry-run
scripts/publish_android_sdk.sh --version 0.9.0-beta1
```

The publisher creates new, non-overlapping directories outside the repository.
The following paths are relative to `MOBILE_SDK_ANDROID_ARTIFACT_DIR` by default.

| Output | Directory | Override |
|---|---|---|
| Validated Maven modules and metadata | `maven/` | `--repo-dir` |
| Signed CycloneDX inventories | `sbom-<version>/` | `--sbom-dir` |
| `publish_summary.json` and `checksums.txt` | `publication-<version>/` | `--report-dir` |

Use new absolute paths with existing parents for overrides. Preserve failed
generations for diagnosis and choose fresh output paths for retries.

## Remote staging and evidence

For authorized staging, select the approved HTTPS endpoint with `--repo-url`
or `ANDROID_PUBLISH_REPO_URL` on a fresh generation. Supply
`ANDROID_PUBLISH_REPO_USERNAME` and `ANDROID_PUBLISH_REPO_PASSWORD` together
through the runtime environment when credentials are needed. Keep credentials
out of URLs, command arguments and release evidence.

The [publisher](../../../scripts/android_publish_snapshot.sh) runs SDK checks,
generates signed inventories, publishes and verifies the local repository and
only then runs the remote tasks. The [receipt](../../../scripts/mobile_sdk_android_publication.py)
records hashes of Maven artifacts, SBOMs, signatures and native inputs, including
the exact three packaged ABIs. It records structural validation. Release
qualification requires independent verification of the evidence.

`scripts/run_release_pipeline.py --publish-android-sdk` collects the same
outputs as `android/{maven,sbom,publication}` and writes `android/README.txt`.
Keep the staging generation and release evidence for at least 180 days. If a
remote publication fails, retain the local repository, verify the remote
repository state with its operator and follow the repository's withdrawal
procedure before retrying.
