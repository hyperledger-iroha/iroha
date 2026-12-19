// The TON profiles of SCCP v1 (specs/sccp.md §2.1, §2.3).
//
// One minter code serves both TON networks. A deployment binds the `GLOBALID`
// of its chain as `MinterConfig.globalId` (§5.3.1); Taira recomputes the
// minter address from the canonical initial data, so the bound network is
// part of the address. Every entry point requires the chain's `GLOBALID` to
// equal the bound id (`WrongChain`).
//
// Everything profile-dependent in the contract-visible encodings follows
// from that id through the closed two-row table below:
//
// | profile       | GLOBALID | tag    | domain | route id                |
// |---------------|----------|--------|--------|-------------------------|
// | `ton-mainnet` | −239     | `0x44` | 4      | `taira_ton_xor`         |
// | `ton-testnet` | −3       | `0x45` | 6      | `taira_ton_testnet_xor` |
//
// `identity_word(profile)` is the two's-complement `int256` of the id, which
// `storeInt(globalId, 256)` writes. There is no third row: `sccp_init`
// refuses any other bound id (`BadConfig`), so an initialized minter always
// holds one of the two, and the accessors below only tell them apart.

import "sccp-constants"

/// A TON profile, named by the `GLOBALID` of its chain.
struct SccpTonProfile {
    globalId: int32
}

/// Whether `globalId` names a row of the profile table.
@pure
fun sccpIsTonProfileId(globalId: int): bool {
    return (globalId == SCCP_TON_MAINNET_GLOBAL_ID) | (globalId == SCCP_TON_TESTNET_GLOBAL_ID);
}

/// Whether this is `ton-mainnet`; the other row is `ton-testnet`.
@pure
fun SccpTonProfile.isMainnet(self): bool {
    return self.globalId == SCCP_TON_MAINNET_GLOBAL_ID;
}

/// Profile tag of `network_bytes` (§2.1).
@pure
fun SccpTonProfile.tag(self): int {
    return self.isMainnet() ? SCCP_TAG_TON_MAINNET : SCCP_TAG_TON_TESTNET;
}

/// SCCP domain of the transfer payload (§3.2).
@pure
fun SccpTonProfile.domain(self): int {
    return self.isMainnet() ? SCCP_DOMAIN_TON_MAINNET : SCCP_DOMAIN_TON_TESTNET;
}

/// Byte length of the route id text (§2.3).
@pure
fun SccpTonProfile.routeIdLen(self): int {
    return self.isMainnet() ? SCCP_ROUTE_ID_TON_MAINNET_LEN : SCCP_ROUTE_ID_TON_TESTNET_LEN;
}

/// The route id text as a big-endian integer of `routeIdLen()` bytes (§2.3).
@pure
fun SccpTonProfile.routeId(self): int {
    return self.isMainnet() ? SCCP_ROUTE_ID_TON_MAINNET : SCCP_ROUTE_ID_TON_TESTNET;
}
