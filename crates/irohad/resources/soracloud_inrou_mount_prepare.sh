mount_path=@@MOUNT_PATH@@
if ! mkdir -p "$mount_path"; then
  umount "$mount_path" >/dev/null 2>&1 || true
  mkdir -p "$mount_path"
fi
if mountpoint -q "$mount_path" && ! mkdir -p "$mount_path/.inrou-volume-check"; then
  echo "Inrou PortableVm volume mount path is unhealthy; unmounting $mount_path" >&2
  umount "$mount_path" >/dev/null 2>&1 || true
fi
if ! mountpoint -q "$mount_path"; then
