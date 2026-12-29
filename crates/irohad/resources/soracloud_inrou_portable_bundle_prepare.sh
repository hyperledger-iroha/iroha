if ! command -v python3 >/dev/null 2>&1; then
  echo 'Inrou PortableVm bundle materialization requires python3 in the guest image' >&2
  exit 1
fi
if ! command -v tar >/dev/null 2>&1; then
  echo 'Inrou PortableVm bundle materialization requires tar in the guest image' >&2
  exit 1
fi
bundle_device=@@BUNDLE_DEVICE@@
attempt=0
while [ ! -b "$bundle_device" ] && [ "$attempt" -lt 50 ]; do
  attempt=$((attempt + 1))
  sleep 0.2
done
if [ ! -b "$bundle_device" ]; then
  echo "Inrou PortableVm bundle block device not found: $bundle_device" >&2
  exit 1
fi
bundle_orphan=''
for candidate in /var/lib/soracloud/materialization/.bundle-backup.*; do
  if [ ! -e "$candidate" ] && [ ! -L "$candidate" ]; then continue; fi
  if [ -n "$bundle_orphan" ]; then
    echo 'multiple interrupted PortableVm bundle backups require operator recovery' >&2
    exit 1
  fi
  if [ ! -d "$candidate" ] || [ -L "$candidate" ]; then
    echo 'PortableVm bundle recovery backup is not a real directory' >&2
    exit 1
  fi
  bundle_orphan=$candidate
done
if [ -n "$bundle_orphan" ]; then
  if [ -e "$bundle_root" ] || [ -L "$bundle_root" ]; then
    echo 'PortableVm bundle has both a live root and an interrupted recovery backup' >&2
    exit 1
  fi
  mv -- "$bundle_orphan" "$bundle_root"
fi
bundle_tmp=$(mktemp /tmp/soracloud-bundle.XXXXXX.tgz)
bundle_stage=$(mktemp -d /var/lib/soracloud/materialization/.bundle-stage.XXXXXX)
bundle_backup=''
cleanup_bundle_materialization() {
  cleanup_status=$?
  trap - EXIT HUP INT TERM
  if [ -n "$bundle_backup" ] && [ ! -e "$bundle_root" ] && [ ! -L "$bundle_root" ]; then
    if mv -- "$bundle_backup" "$bundle_root"; then bundle_backup=''; else echo 'failed to restore the previous PortableVm bundle; preserving recovery backup' >&2; fi
  fi
  [ -z "$bundle_tmp" ] || rm -f -- "$bundle_tmp" 2>/dev/null || true
  [ -z "$bundle_stage" ] || rm -rf -- "$bundle_stage" 2>/dev/null || true
  exit "$cleanup_status"
}
trap cleanup_bundle_materialization EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
python3 - "$bundle_device" "$bundle_tmp" "$bundle_expected_hash" "$bundle_exact_bytes" "$bundle_max_bytes" <<'PY'
import hashlib
import sys
source, dest, expected_hash = sys.argv[1], sys.argv[2], sys.argv[3]
exact_bytes = int(sys.argv[4])
maximum_bytes = int(sys.argv[5])
if exact_bytes <= 0 or exact_bytes > maximum_bytes:
    raise RuntimeError('PortableVm bundle length binding is invalid')
hasher = hashlib.blake2b(digest_size=32)
total = 0
remaining = exact_bytes
with open(source, 'rb', buffering=0) as source_handle:
    with open(dest, 'wb') as handle:
        while remaining:
            chunk = source_handle.read(min(65536, remaining))
            if not chunk:
                raise RuntimeError('PortableVm bundle block device ended before its authenticated length')
            total += len(chunk)
            remaining -= len(chunk)
            hasher.update(chunk)
            handle.write(chunk)
if total != exact_bytes:
    raise RuntimeError('PortableVm bundle block-device length verification failed')
digest = bytearray(hasher.digest())
digest[-1] |= 1
if digest.hex() != expected_hash:
    raise RuntimeError('PortableVm bundle hash verification failed')
PY
tar -xzf "$bundle_tmp" -C "$bundle_stage"
stage_entrypoint="$bundle_stage/$bundle_entrypoint_relative"
if [ ! -x "$stage_entrypoint" ]; then
  echo 'verified PortableVm bundle does not contain an executable entrypoint' >&2
  exit 1
fi
chown -R inrou:inrou "$bundle_stage"
if [ -e "$bundle_root" ] || [ -L "$bundle_root" ]; then
  bundle_backup=$(mktemp -d /var/lib/soracloud/materialization/.bundle-backup.XXXXXX)
  rmdir "$bundle_backup"
  mv -- "$bundle_root" "$bundle_backup"
fi
if ! mv -- "$bundle_stage" "$bundle_root"; then
  [ -z "$bundle_backup" ] || mv -- "$bundle_backup" "$bundle_root"
  bundle_backup=''
  exit 1
fi
bundle_stage=''
[ -z "$bundle_backup" ] || rm -rf -- "$bundle_backup"
bundle_backup=''
rm -f -- "$bundle_tmp"
bundle_tmp=''
trap - EXIT HUP INT TERM
