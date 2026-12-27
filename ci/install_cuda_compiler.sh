#!/usr/bin/env bash
# Compile the actual IVM kernels for the all-feature jobs on hosted Linux x86-64.
# Pin the three required archives from NVIDIA's redistrib_12.6.3.json. The
# driver stub is for link-time discovery only. Hardware tests run separately.
set -euo pipefail
root=$(mktemp -d "${RUNNER_TEMP:?}/cuda.XXXXXXXX")
base=https://developer.download.nvidia.com/compute/cuda/redist
while read -r component version digest; do
    archive="$component-linux-x86_64-$version-archive.tar.xz"
    curl --fail --silent --show-error --location --retry 3 \
        "$base/$component/linux-x86_64/$archive" -o "$root/$archive"
    printf '%s  %s\n' "$digest" "$root/$archive" | sha256sum --check -
    tar -xJf "$root/$archive" --strip-components=1 -C "$root"
    rm "$root/$archive"
done <<'ARCHIVES'
cuda_nvcc 12.6.85 840deff234d9bef20d6856439c49881cb4f29423b214f9ecd2fa59b7ac323817
cuda_cudart 12.6.77 f74689258a60fd9c5bdfa7679458527a55e22442691ba678dcfaeffbf4391ef9
cuda_cccl 12.6.77 9c3145ef01f73e50c0f5fcf923f0899c847f487c529817daa8f8b1a3ecf20925
ARCHIVES
"$root/bin/nvcc" --version
test -f "$root/include/cuda_runtime.h"
test -f "$root/lib/stubs/libcuda.so"
# find_cuda_helper takes a toolkit root and looks in lib64/stubs.
ln -s lib "$root/lib64"
echo "$root/bin" >> "${GITHUB_PATH:?}"
{
    echo "CUDA_HOME=$root"
    echo "CUDA_PATH=$root"
    echo "CUDA_LIBRARY_PATH=$root"
} >> "${GITHUB_ENV:?}"
