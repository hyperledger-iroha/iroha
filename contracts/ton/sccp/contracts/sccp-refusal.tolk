// Refusal of a message that cannot bounce (specs/sccp.md §5.3.5 "Bounce
// flags"), shared by the minter and the wallet. A refused message that can
// bounce goes back with its value, but one that cannot would leave its value
// with the contract, whatever the sender's wallet did with the bounce flag.
// Such a refusal restores the data the step found, drops the step's actions,
// returns the value of the message to its sender as excesses and commits
// that, then ends the step with the refusal's exit code. The bucket acts only
// on the minter's bounceable messages and does not import this file.

/// Whether the message being processed may bounce (`INMSG_BOUNCE`).
fun sccpInMessageCanBounce(): bool
    asm "INMSG_BOUNCE"

/// Whether a refused message with `body` is returned to its sender: it cannot
/// bounce and is not itself a return (TEP-74 `excesses`). A refused return is
/// kept: returning it could make two contracts that refuse each other's
/// returns pass value back and forth.
fun sccpReturnsRefusal(body: slice): bool {
    if (sccpInMessageCanBounce()) {
        return false;
    }
    if (body.remainingBitsCount() < 32) {
        return true;
    }
    // `excesses` (ReturnExcessesBack)
    return body.preloadUint(32) != 0xd53276db;
}

/// Drops every action registered so far (an empty `c5`).
fun sccpDropActions(): void
    asm "NEWC" "ENDC" "c5 POPCTR"

/// `query_id` of a body that starts `op:uint32 query_id:uint64`, else 0.
fun sccpQueryIdOf(body: slice): int {
    if (body.remainingBitsCount() < 96) {
        return 0;
    }
    var s = body;
    s.skipBits(32);
    return s.loadUint(64);
}
