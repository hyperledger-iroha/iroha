package org.hyperledger.iroha.samples.wallet

import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.common.BitMatrix
import com.google.zxing.qrcode.QRCodeWriter
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel

/** Preserve I105 kana in one UTF-8 byte segment with ECI 26, as in the explorer. */
internal fun accountQrMatrix(i105: String, size: Int): BitMatrix =
    QRCodeWriter().encode(
        i105, BarcodeFormat.QR_CODE, size, size,
        mapOf(
            EncodeHintType.CHARACTER_SET to Charsets.UTF_8.name(),
            EncodeHintType.ERROR_CORRECTION to ErrorCorrectionLevel.M,
            EncodeHintType.MARGIN to 4
        )
    )
