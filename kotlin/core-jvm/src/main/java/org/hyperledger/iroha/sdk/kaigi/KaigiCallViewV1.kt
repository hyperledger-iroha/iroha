package org.hyperledger.iroha.sdk.kaigi

import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils

/** One call as the ledger shows it to everyone. `HttpClientTransport.getKaigiCall` returns it. */
class KaigiCallViewV1 private constructor(networkId: NetworkId, answer: KaigiAnswerV1) {
    private val instance = answer.instance(networkId)

    /** Call that this view describes. */
    @JvmField val callId: KaigiInstructionUtils.CallId = answer.read { callId() }

    /** `active`, `expired` or `ended`. */
    @JvmField val status: String = answer.status()

    /**
     * What a member agrees to pay in a typed call, once the host has set it. Show it to the person
     * before [KaigiSessionCallsV1.fundUsage].
     */
    @JvmField val tariff: KaigiTariffV1? =
        answer.child("tariff", "asset", "price_per_minute", "claim_window_ms")?.read {
            KaigiTariffV1(text("asset"), text("price_per_minute"), unsigned("claim_window_ms", 64))
        }

    /** The run of a typed call that deposits, vouchers and claims name. */
    fun callInstance(): KaigiCallInstanceV1 = requireTyped(instance)

    internal companion object {
        /** Accept only the view of [callId]. */
        fun of(networkId: NetworkId, callId: KaigiInstructionUtils.CallId, response: String): KaigiCallViewV1 {
            val view = KaigiCallViewV1(networkId, KaigiAnswerV1("call", response))
            if (view.callId != callId) throw invalidStatement("the answer describes another call")
            return view
        }
    }
}
