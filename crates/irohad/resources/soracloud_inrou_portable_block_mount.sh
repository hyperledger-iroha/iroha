  mount_path=@@MOUNT_PATH@@
  device_path=@@DEVICE_PATH@@
  attempt=0
  while [ ! -b "$device_path" ] && [ "$attempt" -lt 50 ]; do
    attempt=$((attempt + 1))
    sleep 0.2
  done
  if [ ! -b "$device_path" ]; then
    echo "Inrou PortableVm volume device not found: $device_path" >&2
    exit 1
  fi
  if ! command -v blkid >/dev/null 2>&1; then
    echo 'Inrou PortableVm block volumes require blkid in the guest image' >&2
    exit 1
  fi
  if ! command -v mkfs.ext4 >/dev/null 2>&1; then
    echo 'Inrou PortableVm block volumes require mkfs.ext4 in the guest image' >&2
    exit 1
  fi
  if ! blkid "$device_path" >/dev/null 2>&1; then
    mkfs.ext4 -F "$device_path"
  fi
  if ! mount -t @@FILESYSTEM_TYPE@@ -o @@MOUNT_OPTIONS@@ "$device_path" "$mount_path"; then
    echo "Inrou PortableVm volume mount failed; reformatting $device_path" >&2
    mkfs.ext4 -F "$device_path"
    mount -t @@FILESYSTEM_TYPE@@ -o @@MOUNT_OPTIONS@@ "$device_path" "$mount_path"
  fi
  if ! mkdir -p "$mount_path/.inrou-volume-check"; then
    echo "Inrou PortableVm volume filesystem check failed; reformatting $device_path" >&2
    umount "$mount_path" >/dev/null 2>&1 || true
    mkfs.ext4 -F "$device_path"
    mount -t @@FILESYSTEM_TYPE@@ -o @@MOUNT_OPTIONS@@ "$device_path" "$mount_path"
    mkdir -p "$mount_path/.inrou-volume-check"
  fi
