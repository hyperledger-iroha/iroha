// The `ton-testnet-kusd` route (specs/sccp.md §2.1, §2.3, §3.2, §5.3.1): Taira
// KUSD on the chain of `ton-testnet`. One minter code serves it, bound by the
// profile tag 0x46. The suite replays the route's rows of the fixtures (its
// payloads and control leaves), mints and burns on a KUSD minter, reads the
// token's metadata, and requires the two routes of the shared chain to refuse
// each other's payloads, proofs and control leaves.

import "@stdlib/exotic-cells"
import "@stdlib/strings"
import "@acton/build"
import "@acton/emulation/config"
import "@acton/emulation/network"
import "@acton/emulation/testing"
import "@acton/testing/expect"
import "@acton/types/message"
import "@contracts/sccp-addresses"
import "@contracts/sccp-cells"
import "@contracts/sccp-constants"
import "@contracts/sccp-crypto"
import "@contracts/sccp-errors"
import "@contracts/sccp-fees"
import "@contracts/sccp-messages"
import "@contracts/sccp-profile"
import "@contracts/sccp-recovery"
import "@contracts/sccp-storage"
import "@contracts/sccp-verify"
import "@wrappers/SccpTairaXorMinter.gen"
import "@wrappers/SccpTairaXorWallet.gen"
import "sccp-test-helpers"
import "sccp-test-vectors.gen"

/// Control rows of the lane in `control_v1.json`.
const PINNED_KUSD_CONTROL_LEAVES = 12

/// The exit code of `sccpParseInboundPayload`, or 0 when the payload parses.
fun kusdParseExit(profile: SccpTonProfile, payload: cell, revision: int, minter: int): int {
    try {
        sccpParseInboundPayload(profile, payload, revision, minter);
        return 0;
    } catch (e) {
        return e;
    }
}

/// Finalizes `payload` alone in the block at `height`, certified by the
/// committee of `env`, under the message id of `env.profile`.
fun finalizePayload(
    env: Env,
    payload: cell,
    revision: int,
    nonce: int,
    height: int,
): SendResultList {
    val minter = env.minter.address.accountId();
    val parsed = sccpParseInboundPayload(env.profile, payload, revision, minter);
    val leaf = sccpTransferLeaf(
        sccpInboundMessageId(env.profile, env.networkId, parsed.payloadHash),
        minter,
    );
    val x = blockX(env.networkId, env.generation, env.committee.root(), height, [leaf]);
    return sendFinalizeCells(
        env,
        env.deployer,
        certifyFor(env, env.committee, x),
        null,
        messageProofCell(0, [], payload, ownBlockRef(x)),
        finalizeValue(env, nonce),
    );
}

get fun `test the ton-testnet-kusd payload vectors parse and build under their profile only`() {
    // Taira→ton-testnet-kusd: domain 7, asset `kusd`, route `taira_ton_testnet_kusd`
    val inbound = snakeFromPieces(vecKusdInboundPayloadPieces());
    val parsed = sccpParseInboundPayload(
        kusdProfile(),
        inbound,
        VEC_KUSD_INBOUND_REVISION,
        VEC_MINTER_ACCOUNT_ID,
    );
    expect(parsed.nonce).toEqual(VEC_KUSD_INBOUND_NONCE);
    expect(parsed.deadlineMs).toEqual(VEC_KUSD_INBOUND_DEADLINE_MS);
    expect(parsed.amount).toEqual(VEC_KUSD_INBOUND_AMOUNT);
    expect(parsed.recipientHash).toEqual(VEC_KUSD_INBOUND_RECIPIENT);
    expect(parsed.payloadHash).toEqual(VEC_KUSD_INBOUND_PAYLOAD_HASH);
    val messageId = sccpInboundMessageId(kusdProfile(), VEC_NETWORK_ID, parsed.payloadHash);
    expect(messageId).toEqual(VEC_KUSD_INBOUND_MESSAGE_ID);
    // message_id = keccak256("SCCP/MESSAGE/V1" ‖ 0x40 ‖ NetworkId ‖ 0x46 ‖ int256(−3) ‖ payload_hash)
    expect(messageId).toEqual(
        keccak256Builder(
            beginCell()
                .storeSlice("SCCP/MESSAGE/V1".literalSlice())
                .storeUint(0x40, 8)
                .storeUint(VEC_NETWORK_ID, 256)
                .storeUint(0x46, 8)
                .storeUint(VEC_TON_KUSD_IDENTITY_WORD, 256)
                .storeUint(parsed.payloadHash, 256),
        ),
    );
    // the other route of the chain: another id, and each refuses the other's payload
    expect(
        sccpInboundMessageId(testnetProfile(), VEC_NETWORK_ID, parsed.payloadHash) == messageId,
    ).toBeFalse();
    val others = [testnetProfile(), mainnetProfile()];
    var i = 0;
    repeat (others.size()) {
        expect(
            kusdParseExit(
                others.get(i),
                inbound,
                VEC_KUSD_INBOUND_REVISION,
                VEC_MINTER_ACCOUNT_ID,
            ),
        ).toEqual(SccpErrors.BadPayload as int);
        i += 1;
    }
    expect(
        kusdParseExit(
            kusdProfile(),
            snakeFromPieces(vecTestnetInboundPayloadPieces()),
            VEC_TESTNET_INBOUND_REVISION,
            VEC_MINTER_ACCOUNT_ID,
        ),
    ).toEqual(SccpErrors.BadPayload as int);

    // ton-testnet-kusd→Taira: what the minter builds for a burn
    val (chunks, len) = sccpParseSnakeBytes(
        snakeFromPieces(vecKusdOutboundRecipientPieces()),
        SCCP_MAX_TAIRA_ACCOUNT_BYTES,
        SccpErrors.BadRecipient,
    );
    val built = sccpBuildOutboundPayload(
        kusdProfile(),
        VEC_KUSD_OUTBOUND_NONCE,
        VEC_KUSD_OUTBOUND_REVISION,
        VEC_KUSD_OUTBOUND_AMOUNT,
        VEC_KUSD_OUTBOUND_SENDER,
        chunks,
        len,
    );
    expect(built.payloadHash).toEqual(VEC_KUSD_OUTBOUND_PAYLOAD_HASH);
    expect(built.cell.hash()).toEqual(snakeFromPieces(vecKusdOutboundPayloadPieces()).hash());
    expect(
        sccpOutboundMessageId(kusdProfile(), VEC_NETWORK_ID, built.payloadHash),
    ).toEqual(VEC_KUSD_OUTBOUND_MESSAGE_ID);
    // the largest payload: a 1024-byte recipient gives 1148 bytes in 10 chunks
    val (largest, largestLen) = sccpParseSnakeBytes(
        snakeOfLength(SCCP_MAX_TAIRA_ACCOUNT_BYTES),
        SCCP_MAX_TAIRA_ACCOUNT_BYTES,
        SccpErrors.BadRecipient,
    );
    val (payloadChunks, payloadLen) = sccpParseSnakeBytes(
        sccpBuildOutboundPayload(
            kusdProfile(),
            SCCP_MAX_U64 - 1,
            0xFFFFFFFF,
            SCCP_TON_AMOUNT_LIMIT - 1,
            VEC_KUSD_OUTBOUND_SENDER,
            largest,
            largestLen,
        ).cell,
        SCCP_MAX_PAYLOAD_BYTES,
        SccpErrors.BadPayload,
    );
    expect(payloadLen).toEqual(1148);
    expect(payloadChunks.size()).toEqual(10);
}

get fun `test each field that names the KUSD route is required on its own`() {
    val minter = 0x77;
    val recipient = 0x33;
    // (asset id, its length, domain, route id, its length): the good row, then
    // one field of `ton-testnet` at a time, then a wrong byte of each text
    val rows = [
        [SCCP_ASSET_ID_KUSD, 4, SCCP_DOMAIN_TON_TESTNET_KUSD, SCCP_ROUTE_ID_TON_TESTNET_KUSD, 22],
        [SCCP_ASSET_ID_XOR, 3, SCCP_DOMAIN_TON_TESTNET_KUSD, SCCP_ROUTE_ID_TON_TESTNET_KUSD, 22],
        [SCCP_ASSET_ID_KUSD, 4, SCCP_DOMAIN_TON_TESTNET, SCCP_ROUTE_ID_TON_TESTNET_KUSD, 22],
        [SCCP_ASSET_ID_KUSD, 4, SCCP_DOMAIN_TON_TESTNET_KUSD, SCCP_ROUTE_ID_TON_TESTNET, 21],
        [
            SCCP_ASSET_ID_KUSD ^ 1,
            4,
            SCCP_DOMAIN_TON_TESTNET_KUSD,
            SCCP_ROUTE_ID_TON_TESTNET_KUSD,
            22,
        ],
        [
            SCCP_ASSET_ID_KUSD,
            4,
            SCCP_DOMAIN_TON_TESTNET_KUSD,
            SCCP_ROUTE_ID_TON_TESTNET_KUSD ^ 1,
            22,
        ],
    ];
    var i = 0;
    repeat (rows.size()) {
        val row = rows.get(i);
        val payload = inboundPayloadOfAsset(
            row.get(0),
            row.get(1),
            row.get(2),
            row.get(3),
            row.get(4),
            1,
            1,
            5,
            10,
            recipient,
            TEST_SENDER_LEN,
        );
        expect(
            kusdParseExit(kusdProfile(), payload, 1, minter),
        ).toEqual(i == 0 ? 0 : SccpErrors.BadPayload as int);
        i += 1;
    }
    expect(i).toEqual(6);
}

get fun `test the KUSD payload suffix is read across every chunk boundary`() {
    // the prefix is 60 bytes and the suffix after the sender 64; sender lengths
    // 1..=257 move its start over every offset of a 127-byte chunk twice
    var senderLen = 1;
    var splits = 0;
    while (senderLen <= 257) {
        val recipient = 0x1000 + senderLen;
        val parsed = sccpParseInboundPayload(
            kusdProfile(),
            inboundPayloadFor(
                kusdProfile(),
                senderLen,
                1,
                5,
                10,
                recipient,
                senderLen,
            ),
            1,
            0x77,
        );
        expect(parsed.nonce).toEqual(senderLen);
        expect(parsed.recipientHash).toEqual(recipient);
        expect(parsed.amount).toEqual(10);
        val start = (60 + senderLen) % 127;
        if (start + 64 > 127) {
            splits += 1;
        }
        senderLen += 1;
    }
    // 63 of the 127 start offsets split the suffix, each met twice
    expect(splits).toEqual(126);
}

get fun `test every ton-testnet-kusd control leaf of the fixture is the leaf the contract computes`() {
    expect(VEC_KUSD_CONTROL_LEAF_COUNT).toEqual(PINNED_KUSD_CONTROL_LEAVES);
    var row = 0;
    repeat (VEC_KUSD_CONTROL_LEAF_COUNT) {
        val leaf = vecKusdControlLeaf(row);
        expect(keccak256Slices2(leaf.b1, leaf.b2)).toEqual(leaf.leaf);
        // the lane is (sora-taira, ton-testnet-kusd): tag 0x46, identity word int256(−3)
        expect(
            controlLeafFor(
                VEC_NETWORK_ID,
                SCCP_TAG_TON_TESTNET_KUSD,
                VEC_TON_KUSD_IDENTITY_WORD,
                VEC_MINTER_ACCOUNT_ID,
                leaf.routeRevision,
                leaf.controlNonce,
                leaf.track,
                leaf.parliamentPaused,
                leaf.fastPauseUntilMs,
                leaf.certificateId,
                leaf.effectHash,
            ),
        ).toEqual(leaf.leaf);
        val profiles = [kusdProfile(), testnetProfile()];
        var i = 0;
        repeat (profiles.size()) {
            // the same fields on the XOR route of the chain are another leaf
            expect(
                sccpControlLeaf(
                    profiles.get(i),
                    VEC_NETWORK_ID,
                    VEC_MINTER_ACCOUNT_ID,
                    leaf.routeRevision,
                    leaf.controlNonce,
                    leaf.track,
                    leaf.parliamentPaused,
                    leaf.fastPauseUntilMs,
                    leaf.certificateId,
                    leaf.effectHash,
                ) ==
                    leaf.leaf,
            ).toEqual(i == 0);
            i += 1;
        }
        row += 1;
    }
    expect(row).toEqual(PINNED_KUSD_CONTROL_LEAVES);
}

get fun `test a KUSD minter mints the inbound payload vector of its lane`() {
    val env = setupEnvOn(
        kusdProfile(),
        VEC_KUSD_INBOUND_REVISION,
        4,
        SCCP_TON_AMOUNT_LIMIT - 1,
        grams("10"),
    );
    expect(env.minter.address.accountId()).toEqual(VEC_MINTER_ACCOUNT_ID);
    val payload = snakeFromPieces(vecKusdInboundPayloadPieces());
    val res = finalizePayload(
        env,
        payload,
        VEC_KUSD_INBOUND_REVISION,
        VEC_KUSD_INBOUND_NONCE,
        TEST_START_HEIGHT + 10,
    );
    expect(res).toHaveSuccessfulTx<SccpRecoveryAck>({ to: env.minter.address });
    val recipient = address.fromWorkchainAndHash(BASECHAIN, VEC_KUSD_INBOUND_RECIPIENT);
    expect(jettonBalanceOf(env, recipient)).toEqual(VEC_KUSD_INBOUND_AMOUNT);
    expect(isConsumedAt(env, VEC_KUSD_INBOUND_NONCE)).toBeTrue();
    expect(env.minter.getSccpState().totalSupply).toEqual(VEC_KUSD_INBOUND_AMOUNT);
}

get fun `test a KUSD minter burns into the outbound payload vector of its lane`() {
    // the owner first holds the amount: a mint of the same lane and revision
    val burning = setupEnvOn(
        kusdProfile(),
        VEC_KUSD_OUTBOUND_REVISION,
        4,
        SCCP_TON_AMOUNT_LIMIT - 1,
        grams("10"),
    );
    val owner = address.fromWorkchainAndHash(BASECHAIN, VEC_KUSD_OUTBOUND_SENDER);
    val funding = inboundPayloadFor(
        kusdProfile(),
        0,
        VEC_KUSD_OUTBOUND_REVISION,
        T0 * 1000 + DAY_MS,
        VEC_KUSD_OUTBOUND_AMOUNT,
        VEC_KUSD_OUTBOUND_SENDER,
        TEST_SENDER_LEN,
    );
    expect(
        finalizePayload(burning, funding, VEC_KUSD_OUTBOUND_REVISION, 0, TEST_START_HEIGHT + 10),
    ).toHaveSuccessfulTx<SccpRecoveryAck>({ to: burning.minter.address });
    var st = minterStorage(burning);
    st.outboundNonce = VEC_KUSD_OUTBOUND_NONCE;
    setMinterStorage(burning, st);
    val burn = sendBurn(
        burning,
        owner,
        VEC_KUSD_OUTBOUND_AMOUNT,
        snakeFromPieces(vecKusdOutboundRecipientPieces()),
        burnValue(burning, owner),
    );
    expect(burn).toHaveSuccessfulTx<BurnNotificationForMinter>({ to: burning.minter.address });
    val event = burn
        .findExternalOutMessage<SccpTransferToTairaEvent>({ from: burning.minter.address })!
        .loadBody();
    expect(event.messageId).toEqual(VEC_KUSD_OUTBOUND_MESSAGE_ID);
    expect(event.nonce).toEqual(VEC_KUSD_OUTBOUND_NONCE);
    expect(event.sender).toEqual(owner);
    expect(event.amount).toEqual(VEC_KUSD_OUTBOUND_AMOUNT);
    expect(event.payload.hash()).toEqual(snakeFromPieces(vecKusdOutboundPayloadPieces()).hash());
    expect(jettonBalanceOf(burning, owner)).toEqual(0);
    val state = burning.minter.getSccpState();
    expect(state.outboundNonce).toEqual(VEC_KUSD_OUTBOUND_NONCE + 1);
    expect(state.totalSupply).toEqual(0);
}

get fun `test the two routes of the testnet chain refuse each other's certified transfers`() {
    // one committee and one network id certify both routes, so only the
    // payload, the message id and the profile keep them apart
    val alice = testing.treasury("alice").address;
    val pairs = [[0x46, 0x45], [0x45, 0x46]];
    var i = 0;
    repeat (pairs.size()) {
        val own: SccpTonProfile = { tag: pairs.get(i).get(0) };
        val other: SccpTonProfile = { tag: pairs.get(i).get(1) };
        val env = setupEnvOn(own, TEST_REVISION, 4, TEST_MAX_SUPPLY, grams("10"));
        val foreign = inboundPayloadFor(
            other,
            0,
            TEST_REVISION,
            T0 * 1000 + DAY_MS,
            1000,
            alice.accountId(),
            TEST_SENDER_LEN,
        );
        val minter = env.minter.address.accountId();
        val parsed = sccpParseInboundPayload(other, foreign, TEST_REVISION, minter);
        // the leaf Taira would commit for the other route, at this very account id
        val leaf = sccpTransferLeaf(
            sccpInboundMessageId(other, env.networkId, parsed.payloadHash),
            minter,
        );
        val x = blockX(
            env.networkId,
            env.generation,
            env.committee.root(),
            TEST_START_HEIGHT + 10,
            [leaf],
        );
        val res = sendFinalizeCells(
            env,
            env.deployer,
            certifyFor(env, env.committee, x),
            null,
            messageProofCell(0, [], foreign, ownBlockRef(x)),
            finalizeValue(env, 0),
        );
        expectOutcome(res, SccpErrors.BadPayload as int);
        expect(env.minter.getSccpState().totalSupply).toEqual(0);
        expect(jettonBalanceOf(env, alice)).toEqual(0);
        i += 1;
    }
    expect(i).toEqual(2);
}

get fun `test the jetton content of a KUSD minter names KUSD`() {
    val env = setupKusdEnv();
    val data = env.minter.getJettonData();
    expect(data.jettonWalletCode.hash()).toEqual(build("SccpTairaXorWallet").hash());
    val content = data.jettonContent.load();
    expect(
        content.contentDict.mustGet("name".sha256()).equalTo("Taira KUSD".prefixWith00()),
    ).toBeTrue();
    expect(
        content.contentDict.mustGet("symbol".sha256()).equalTo("tKUSD".prefixWith00()),
    ).toBeTrue();
    expect(content.contentDict.mustGet("decimals".sha256()).equalTo("9".prefixWith00())).toBeTrue();
    expect(content.contentDict.exists("uri".sha256())).toBeFalse();
    expect(
        content
            .contentDict
            .mustGet("description".sha256())
            .equalTo(
                expectedDescription("Taira test KUSD", env.networkId).prefixWith00(),
            ),
    ).toBeTrue();
    // the XOR route of the same chain keeps its own name
    val xor = setupTestnetEnv().minter.getJettonData().jettonContent.load();
    expect(
        xor.contentDict.mustGet("symbol".sha256()).equalTo("tXOR".prefixWith00()),
    ).toBeTrue();
}
