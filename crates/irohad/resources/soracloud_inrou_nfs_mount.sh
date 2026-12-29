  if ! command -v mount.nfs >/dev/null 2>&1; then
    echo 'Inrou shared service storage requires mount.nfs in the guest image' >&2
    exit 1
  fi
  mount -t nfs -o @@MOUNT_OPTIONS@@ @@MOUNT_SOURCE@@ @@MOUNT_PATH@@
