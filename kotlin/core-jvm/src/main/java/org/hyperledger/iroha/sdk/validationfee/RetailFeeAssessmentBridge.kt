package org.hyperledger.iroha.sdk.validationfee

/** Canonical consensus payment-intent and signed-assessment codecs; requires the ABI-23 bridge. */
class RetailFeeAssessmentBridge private constructor() {
    companion object {
        private val nativeLoad: Result<Unit> by lazy {
            runCatching {
                System.loadLibrary("connect_norito_bridge")
                check(nativeBridgeAbiVersion() == 23) { "Retail fee codec requires ABI 23" }
            }
        }
        @JvmStatic fun intentHashV1(requestJson: ByteArray): ByteArray = invoke(requestJson, 32, 32, ::nativeIntentHashV1)
        @JvmStatic fun assessmentMarkerV1(assessmentJson: ByteArray): ByteArray = invoke(assessmentJson, 1, 16_384, ::nativeAssessmentMarkerV1)
        @JvmStatic fun decodeAssessmentV1(markerUtf8: ByteArray): ByteArray = invoke(markerUtf8, 1, 16_384, ::nativeDecodeAssessmentV1)
        private fun invoke(input: ByteArray, min: Int, max: Int, call: (ByteArray) -> ByteArray): ByteArray {
            require(input.isNotEmpty() && input.size <= 16_384) { "Retail fee input exceeds codec bounds" }
            nativeLoad.getOrElse { throw IllegalStateException("Native retail fee codec unavailable", it) }
            val output = try { call(input.copyOf()) } catch (failure: UnsatisfiedLinkError) {
                throw IllegalStateException("Release bridge is missing the retail fee codec", failure)
            }
            check(output.size in min..max) { "Invalid native retail fee result" }
            return output.copyOf()
        }
        @JvmStatic private external fun nativeBridgeAbiVersion(): Int
        @JvmStatic private external fun nativeIntentHashV1(requestJson: ByteArray): ByteArray
        @JvmStatic private external fun nativeAssessmentMarkerV1(assessmentJson: ByteArray): ByteArray
        @JvmStatic private external fun nativeDecodeAssessmentV1(markerUtf8: ByteArray): ByteArray
    }
}
