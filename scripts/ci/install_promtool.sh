#!/usr/bin/env bash
# Install the checksum-pinned promtool on a Linux x86_64 GitHub runner.
set -euo pipefail
readonly version="3.13.2"
readonly runner_temp="${RUNNER_TEMP:?RUNNER_TEMP is required}"
readonly install_root="$runner_temp/promtool-$version"
readonly promtool_bin="$install_root/promtool"
if [[ ! -x "$promtool_bin" ]]; then
  download_dir="$(mktemp -d "$runner_temp/promtool-download.XXXXXX")"
  readonly download_dir
  trap 'rm -rf -- "$download_dir"' EXIT
  readonly archive="$download_dir/prometheus-$version.linux-amd64.tar.gz"
  curl --fail --location --proto '=https' --tlsv1.2 \
    --output "$archive" \
    "https://github.com/prometheus/prometheus/releases/download/v$version/prometheus-$version.linux-amd64.tar.gz"
  printf '%s  %s\n' \
    "0e8c4d46101bd025ea8265e377d2caabc57f488fc1be1c367f37db69ea41be6f" \
    "$archive" | sha256sum --check --strict -
  tar --extract --gzip --file "$archive" --directory "$download_dir"
  install -d -m 755 -- "$install_root"
  install -m 755 -- \
    "$download_dir/prometheus-$version.linux-amd64/promtool" \
    "$promtool_bin"
fi
"$promtool_bin" --version
printf '%s\n' "$install_root" >> "$GITHUB_PATH"
