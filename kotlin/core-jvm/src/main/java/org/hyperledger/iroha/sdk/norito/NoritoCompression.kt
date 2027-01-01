// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.norito

import com.github.luben.zstd.Zstd

internal object NoritoCompression {

    @JvmStatic
    fun compressZstd(payload: ByteArray, level: Int): ByteArray =
        Zstd.compress(payload, level)

    /** Largest decompressed payload, the default archive limit of the Rust decoder. */
    const val MAX_DECOMPRESSED_BYTES: Int = 64 * 1024 * 1024

    /**
     * Expands `payload` to exactly the `targetSize` its frame header declares. The whole output is
     * allocated first, so the declared size is checked before a small frame can ask for 2 GiB.
     */
    @JvmStatic
    fun decompressZstd(payload: ByteArray, targetSize: Int): ByteArray {
        require(targetSize <= MAX_DECOMPRESSED_BYTES) {
            "Norito frame declares $targetSize decompressed bytes; the limit is $MAX_DECOMPRESSED_BYTES"
        }
        return Zstd.decompress(payload, targetSize)
    }
}
