// The TON profiles of SCCP v1 (specs/sccp.md §2.1, §2.3).
//
// One minter code serves every TON route. A deployment binds its profile tag
// as `MinterConfig.profileTag` (§5.3.1); Taira recomputes the minter address
// from the canonical initial data, so the bound route is part of the
// address. The tag fixes the chain: every entry point requires the chain's
// `GLOBALID` to equal the profile's (`WrongChain`).
//
// Everything profile-dependent in the contract-visible encodings and in the
// token's metadata follows from that tag through the closed table below:
//
// | profile            | tag    | GLOBALID | domain | route id                 | asset  | symbol  |
// |--------------------|--------|----------|--------|--------------------------|--------|---------|
// | `ton-mainnet`      | `0x44` | −239     | 4      | `taira_ton_xor`          | `xor`  | `tXOR`  |
// | `ton-testnet`      | `0x45` | −3       | 6      | `taira_ton_testnet_xor`  | `xor`  | `tXOR`  |
// | `ton-testnet-kusd` | `0x46` | −3       | 7      | `taira_ton_testnet_kusd` | `kusd` | `tKUSD` |
//
// `identity_word(profile)` is the two's-complement `int256` of the id, which
// `storeInt(profile.globalId(), 256)` writes. The two testnet routes share it;
// their tags keep their lanes, message ids and control leaves apart. There is
// no fourth row: `sccp_init` refuses any other tag (`BadConfig`), so an
// initialized minter always holds one of the three, and the accessors below
// only tell them apart.

import "sccp-constants"

/// A TON profile, named by its tag (§2.1).
struct SccpTonProfile {
    tag: uint8
}

/// Whether `tag` names a row of the profile table.
@pure
fun sccpIsTonProfileTag(tag: int): bool {
    return (tag == SCCP_TAG_TON_MAINNET) | (tag == SCCP_TAG_TON_TESTNET) |
        (tag == SCCP_TAG_TON_TESTNET_KUSD);
}

/// Whether this is the KUSD route; the other rows carry XOR.
@pure
fun SccpTonProfile.isKusd(self): bool {
    return self.tag == SCCP_TAG_TON_TESTNET_KUSD;
}

/// Whether this is `ton-mainnet`; the other rows are on testnet.
@pure
fun SccpTonProfile.isMainnet(self): bool {
    return self.tag == SCCP_TAG_TON_MAINNET;
}

/// `GLOBALID` of the profile's chain (§2.1).
@pure
fun SccpTonProfile.globalId(self): int {
    return self.isMainnet() ? SCCP_TON_MAINNET_GLOBAL_ID : SCCP_TON_TESTNET_GLOBAL_ID;
}

/// SCCP domain of the transfer payload (§3.2).
@pure
fun SccpTonProfile.domain(self): int {
    return self.isMainnet()
        ? SCCP_DOMAIN_TON_MAINNET
        : (self.isKusd() ? SCCP_DOMAIN_TON_TESTNET_KUSD : SCCP_DOMAIN_TON_TESTNET);
}

/// Byte length of the asset id text (§3.2).
@pure
fun SccpTonProfile.assetIdLen(self): int {
    return self.isKusd() ? SCCP_ASSET_ID_KUSD_LEN : SCCP_ASSET_ID_XOR_LEN;
}

/// The asset id text as a big-endian integer of `assetIdLen()` bytes (§3.2).
@pure
fun SccpTonProfile.assetId(self): int {
    return self.isKusd() ? SCCP_ASSET_ID_KUSD : SCCP_ASSET_ID_XOR;
}

/// Byte length of the route id text (§2.3).
@pure
fun SccpTonProfile.routeIdLen(self): int {
    return self.isMainnet()
        ? SCCP_ROUTE_ID_TON_MAINNET_LEN
        : (self.isKusd() ? SCCP_ROUTE_ID_TON_TESTNET_KUSD_LEN : SCCP_ROUTE_ID_TON_TESTNET_LEN);
}

/// The route id text as a big-endian integer of `routeIdLen()` bytes (§2.3).
@pure
fun SccpTonProfile.routeId(self): int {
    return self.isMainnet()
        ? SCCP_ROUTE_ID_TON_MAINNET
        : (self.isKusd() ? SCCP_ROUTE_ID_TON_TESTNET_KUSD : SCCP_ROUTE_ID_TON_TESTNET);
}
