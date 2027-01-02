// Wallet value safety (specs/sccp.md §5.3.4 "Burn", §5.3.5): the TON that a
// refused burn or a refused transfer brings back to the wallet goes on to the
// owner, who paid it. The wallet keeps its prior balance and its storage
// minimum, a bounce never pays out more than it carried, and the restored
// tokens never depend on the return.

import "@stdlib/gas-payments"
import "@acton/io"
import "@acton/emulation/config"
import "@acton/emulation/network"
import "@acton/emulation/testing"
import "@acton/testing/expect"
import "@acton/types/big_array"
import "@acton/types/message"
import "@acton/types/transaction"
import "@contracts/sccp-addresses"
import "@contracts/sccp-constants"
import "@contracts/sccp-errors"
import "@contracts/sccp-fees"
import "@contracts/sccp-messages"
import "@contracts/sccp-recovery"
import "@contracts/sccp-storage"
import "@wrappers/SccpTairaXorMinter.gen"
import "@wrappers/SccpTairaXorWallet.gen"
import "sccp-test-helpers"

const HUNDRED_TON = 100000000000

/// TON of the `ReturnExcessesBack` that `from` sent to `to` in `res`.
fun excessFrom(res: SendResultList, from: address, to: address): coins {
    val tx = res.findTransaction<ReturnExcessesBack>({ from, to })!;
    val info = tx.loadInMsg<ReturnExcessesBack>().info;
    if (info is TlbInternalMessage) {
        return info.value.grams;
    }
    return 0;
}

/// Whether the `ReturnExcessesBack` that `from` sent to `to` in `res` can bounce.
fun excessCanBounce(res: SendResultList, from: address, to: address): bool {
    val tx = res.findTransaction<ReturnExcessesBack>({ from, to })!;
    val info = tx.loadInMsg<ReturnExcessesBack>().info;
    if (info is TlbInternalMessage) {
        return info.bounce;
    }
    return true;
}

/// TON carried by the message of the transaction of `res` that `params` selects.
fun valueInto<Msg = unknown>(res: SendResultList, params: SearchParams): coins {
    val info = res.findTransaction<Msg>(params)!.loadInMsg<RemainingBitsAndRefs>().info;
    if (info is TlbInternalMessage) {
        return info.value.grams;
    }
    return 0;
}

/// Whether `from` sent a `ReturnExcessesBack` to `to` in `res`.
fun hasExcessFrom(res: SendResultList, from: address, to: address): bool {
    return res.findTransaction<ReturnExcessesBack>({ from, to }) != null;
}

/// The stored data of the wallet at `addr` (white box).
fun walletStorageAt(addr: address): WalletStorage {
    val shard = testing.getShardAccount(addr)!;
    val account = shard.account.load();
    if (account is TlbAccountInfo) {
        val state = account.storage.state;
        if (state is TlbAccountStateActive) {
            return WalletStorage.fromCell(state.stateInit.data!);
        }
    }
    throw SccpErrors.InvalidMessage;
}

/// Overwrites the stored data of the wallet at `addr` (white box).
fun setWalletStorageAt(addr: address, storage: WalletStorage) {
    var shard = testing.getShardAccount(addr)!;
    val account = shard.account.load();
    if (account is TlbAccountInfo) {
        var info = account;
        val state = info.storage.state;
        if (state is TlbAccountStateActive) {
            var active = state;
            active.stateInit.data = storage.toCell();
            info.storage.state = active;
            shard.account = (info.toCell() as cell) as Cell<TlbAccount>;
            testing.setShardAccount(addr, shard);
            return;
        }
    }
    throw SccpErrors.InvalidMessage;
}

/// A minter whose source nonces are exhausted (storage injection): it answers
/// every burn notification with `BadNonce`, its last check before any state
/// change.
fun exhaustOutboundNonces(env: Env) {
    var st = minterStorage(env);
    st.outboundNonce = SCCP_MAX_U64;
    setMinterStorage(env, st);
}

/// Expects the refused burn `res` of `value` to have restored `tokens` and
/// returned its TON: `wallet` holds `walletBefore` again and `owner` received
/// more than `value − lost`.
fun expectBurnValueReturned(
    env: Env,
    res: SendResultList,
    owner: address,
    tokens: int,
    value: coins,
    lost: coins,
    walletBefore: coins,
) {
    val wallet = walletOf(env, owner).address;
    expect(res).toHaveTx<BurnNotificationForMinter>({ to: env.minter.address, success: false });
    expect(res).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(
        res.findExternalOutMessage<SccpTransferToTairaEvent>({ from: env.minter.address }) == null,
    ).toBeTrue();
    expect(jettonBalanceOf(env, owner)).toEqual(tokens);
    expect(testing.getAccountBalance(wallet)).toEqual(walletBefore);
    val returned = excessFrom(res, wallet, owner);
    expect(returned > value - lost).toBeTrue();
    expect(returned < value).toBeTrue();
}

get fun `test a burn the minter refuses returns its TON to the owner`() {
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 100, alice);
    exhaustOutboundNonces(env);
    val wallet = walletOf(env, alice).address;
    val walletBefore = testing.getAccountBalance(wallet);
    val minterBefore = testing.getAccountBalance(env.minter.address);
    val value = burnValue(env, alice) + HUNDRED_TON;

    val res = sendBurn(env, alice, 40, snakeOfLength(8), value);
    expect(res).toHaveFailedTx<BurnNotificationForMinter>({
        to: env.minter.address,
        exitCode: SccpErrors.BadNonce as int,
    });
    expect(res).toHaveBouncedTx({ to: wallet });
    // the bounce restored the tokens
    expect(jettonBalanceOf(env, alice)).toEqual(100);
    // neither contract kept any of the value
    expect(testing.getAccountBalance(env.minter.address)).toEqual(minterBefore);
    expect(testing.getAccountBalance(wallet)).toEqual(walletBefore);
    // the owner got back everything but the fees of the three steps
    expect(res).toHaveSuccessfulTx<ReturnExcessesBack>({ from: wallet, to: alice });
    val returned = excessFrom(res, wallet, alice);
    expect(returned > HUNDRED_TON).toBeTrue();
    expect(returned < value).toBeTrue();
    // the return names the refused request and cannot come back
    val excess = res.findTransaction<ReturnExcessesBack>({ from: wallet, to: alice })!;
    expect(excess.loadBody<ReturnExcessesBack>().queryId).toEqual(11);
    expect(excessCanBounce(res, wallet, alice)).toBeFalse();
}

get fun `test every refusal of the minter returns the burn's TON`() {
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 1000, alice);
    val wallet = walletOf(env, alice).address;
    val walletBefore = testing.getAccountBalance(wallet);
    val quote = burnValue(env, alice);
    val value = quote + HUNDRED_TON;
    val initial = minterStorage(env);

    // not initialised
    var st = initial;
    st.initialized = false;
    setMinterStorage(env, st);
    val uninitialised = sendBurn(env, alice, 10, snakeOfLength(8), value);
    expect(uninitialised).toHaveFailedTx<BurnNotificationForMinter>({
        to: env.minter.address,
        exitCode: SccpErrors.NotInitialized as int,
    });
    expectBurnValueReturned(
        env,
        uninitialised,
        alice,
        1000,
        value,
        quote,
        walletBefore,
    );
    setMinterStorage(env, initial);

    // another chain
    setChainGlobalId(SCCP_TON_TESTNET_GLOBAL_ID);
    val wrongChain = sendBurn(env, alice, 10, snakeOfLength(8), value);
    expect(wrongChain).toHaveFailedTx<BurnNotificationForMinter>({
        to: env.minter.address,
        exitCode: SccpErrors.WrongChain as int,
    });
    expectBurnValueReturned(
        env,
        wrongChain,
        alice,
        1000,
        value,
        quote,
        walletBefore,
    );
    setChainGlobalId(SCCP_TON_MAINNET_GLOBAL_ID);

    // exhausted source nonces
    exhaustOutboundNonces(env);
    val exhausted = sendBurn(env, alice, 10, snakeOfLength(1024), value);
    expect(exhausted).toHaveFailedTx<BurnNotificationForMinter>({
        to: env.minter.address,
        exitCode: SccpErrors.BadNonce as int,
    });
    expectBurnValueReturned(
        env,
        exhausted,
        alice,
        1000,
        value,
        quote,
        walletBefore,
    );
    setMinterStorage(env, initial);

    // an event that could not be sent: forwarding per bit rises after the
    // wallet's step, at the minimal value, so the value no longer pays the
    // minter's step at the new prices and the minter refuses it on entry
    val payload: SccpBurnToTaira = { recipient: snakeOfLength(1024) };
    val cursor = testing.createTraceIterationCursor(
        alice,
        createMessage({
            bounce: BounceMode.Only256BitsOfBody,
            value: quote,
            dest: wallet,
            body: AskToBurn {
                queryId: 3,
                jettonAmount: 250,
                sendExcessesTo: alice,
                customPayload: payload.toCell(),
            },
        }),
    );
    cursor.executeN(1);
    expect(jettonBalanceOf(env, alice)).toEqual(750);
    val previous = raiseBitForwardPrice(100);
    val rest = cursor.executeAllRemaining();
    cursor.close();
    expect(testing.setConfig(previous)).toBeTrue();
    expect(outcomeOf(rest)).toEqual(SccpErrors.NotEnoughValue as int);
    // what is left of the minimal value restores the tokens and reaches the
    // owner
    expect(rest).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(jettonBalanceOf(env, alice)).toEqual(1000);
    expect(testing.getAccountBalance(wallet)).toEqual(walletBefore);
    expect(excessFrom(rest, wallet, alice) > 0).toBeTrue();
    val state = env.minter.getSccpState();
    expect(state.totalSupply).toEqual(1000);
    expect(state.outboundNonce).toEqual(0);
}

/// A refused burn of a maximal recipient at exactly the minimal value: the
/// tokens return, the wallet keeps nothing and the owner gets a return.
fun refusedMinimalBurn(env: Env, owner: address) {
    val wallet = walletOf(env, owner).address;
    val walletBefore = testing.getAccountBalance(wallet);
    val tokens = jettonBalanceOf(env, owner);
    val value = burnValue(env, owner);
    val res = sendBurn(env, owner, 1, snakeOfLength(1024), value);
    expect(res).toHaveFailedTx<BurnNotificationForMinter>({
        to: env.minter.address,
        exitCode: SccpErrors.BadNonce as int,
    });
    expect(res).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(jettonBalanceOf(env, owner)).toEqual(tokens);
    expect(testing.getAccountBalance(wallet)).toEqual(walletBefore);
    expect(excessFrom(res, wallet, owner) > 0).toBeTrue();
}

get fun `test the minimal burn value funds the refused path under any price relation`() {
    // `burn_required_value` has a line for the wallet's bounce step. A refusal
    // costs the minter no more than the minter step of the quote, and the
    // bounce and the return cost no more than the event and the excess that
    // the refusal did not send (sccp-fees.tolk, `sccpBurnRequiredValue`).
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 100, alice);
    exhaustOutboundNonces(env);
    val wallet = walletOf(env, alice).address;

    val res = sendBurn(env, alice, 1, snakeOfLength(1024), burnValue(env, alice));
    expect(
        res.getUsedGas<BurnNotificationForMinter>({ to: env.minter.address }) <=
            SCCP_GAS_MINTER_BURN,
    ).toBeTrue();
    reportGas(
        "step wallet bounce burn",
        res.getUsedGas({ to: wallet, bounced: true }),
        SCCP_GAS_WALLET_BOUNCE,
    );
    // the bounce and the return each cost one lump price of forwarding: no
    // more than the unsent event and excess, whatever the prices are
    val lump = testing.getConfig().getMsgForwardPrices(BASECHAIN).lumpPrice;
    val notified = valueInto<BurnNotificationForMinter>(res, { to: env.minter.address });
    val bounced = valueInto(res, { to: wallet, bounced: true });
    val refusalFee = sccpGasFee(
        res.getUsedGas<BurnNotificationForMinter>({ to: env.minter.address }),
    );
    expect(notified - refusalFee - bounced).toEqual(lump);
    val bounceFee = sccpGasFee(res.getUsedGas({ to: wallet, bounced: true }));
    expect(bounced - bounceFee - excessFrom(res, wallet, alice)).toEqual(lump);
    refusedMinimalBurn(env, alice);

    // gas a hundred times dearer, with forwarding per bit and per cell all
    // but free: the unsent event and excess then leave nothing beyond their
    // two lump prices, which the bounce and the return use up
    val previous = testing.getConfig();
    var config = previous;
    var gas = config.getGasPrices(BASECHAIN);
    gas.other.gasPrice = gas.other.gasPrice * 100;
    gas.flatGasPrice = gas.flatGasPrice * 100;
    config.setGasPrices(gas, BASECHAIN);
    var forward = config.getMsgForwardPrices(BASECHAIN);
    forward.bitPrice = 1;
    forward.cellPrice = 1;
    config.setMsgForwardPrices(forward, BASECHAIN);
    expect(testing.setConfig(config)).toBeTrue();
    refusedMinimalBurn(env, alice);

    // forwarding a hundred times dearer at the original gas price
    config = previous;
    forward = config.getMsgForwardPrices(BASECHAIN);
    forward.lumpPrice = forward.lumpPrice * 100;
    forward.bitPrice = forward.bitPrice * 100;
    forward.cellPrice = forward.cellPrice * 100;
    config.setMsgForwardPrices(forward, BASECHAIN);
    expect(testing.setConfig(config)).toBeTrue();
    refusedMinimalBurn(env, alice);

    // the flat part of the gas price covers the first 40000 gas: the wallet's
    // step, the refusal and the bounce step each cost the whole flat price
    config = previous;
    gas = config.getGasPrices(BASECHAIN);
    val unit = gas.flatGasPrice / gas.flatGasLimit;
    gas.flatGasLimit = 40000;
    gas.flatGasPrice = 40000 * unit;
    config.setGasPrices(gas, BASECHAIN);
    expect(testing.setConfig(config)).toBeTrue();
    refusedMinimalBurn(env, alice);

    // the flat price alone rises to 0.004 TON a step
    config = previous;
    gas = config.getGasPrices(BASECHAIN);
    gas.flatGasPrice = 4000000;
    config.setGasPrices(gas, BASECHAIN);
    expect(testing.setConfig(config)).toBeTrue();
    refusedMinimalBurn(env, alice);
    expect(testing.setConfig(previous)).toBeTrue();
}

get fun `test a refused burn returns its TON on the ton-testnet profile`() {
    val env = setupTestnetEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 100, alice);
    exhaustOutboundNonces(env);
    val wallet = walletOf(env, alice).address;
    val res = sendBurn(env, alice, 1, snakeOfLength(1024), burnValue(env, alice));
    expect(res).toHaveFailedTx<BurnNotificationForMinter>({
        to: env.minter.address,
        exitCode: SccpErrors.BadNonce as int,
    });
    expect(jettonBalanceOf(env, alice)).toEqual(100);
    expect(excessFrom(res, wallet, alice) > 0).toBeTrue();
}

get fun `test a wallet below its storage minimum keeps the minimum from the returned value`() {
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 100, alice);
    exhaustOutboundNonces(env);
    val wallet = walletOf(env, alice).address;
    // storage drift left the wallet with half of its storage minimum
    val low = sccpWalletMinStorage() / 2;
    setAccountBalance(wallet, low);
    val value = burnValue(env, alice) + grams("1");
    val res = sendBurn(env, alice, 40, snakeOfLength(8), value);
    expect(res).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(jettonBalanceOf(env, alice)).toEqual(100);
    expect(testing.getAccountBalance(wallet)).toEqual(sccpWalletMinStorage());
    val returned = excessFrom(res, wallet, alice);
    expect(returned > grams("1") - sccpWalletMinStorage()).toBeTrue();
    expect(returned < value - (sccpWalletMinStorage() - low)).toBeTrue();

    // a return smaller than the deficit stays in the wallet entirely
    setAccountBalance(wallet, 0);
    val poor = sendBurn(env, alice, 40, snakeOfLength(8), burnValue(env, alice));
    expect(poor).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(jettonBalanceOf(env, alice)).toEqual(100);
    expect(hasExcessFrom(poor, wallet, alice)).toBeFalse();
    expect(testing.getAccountBalance(wallet) > 0).toBeTrue();
    expect(testing.getAccountBalance(wallet) < sccpWalletMinStorage()).toBeTrue();
}

get fun `test a bounce pays out no more than it carried`() {
    // The emulator can deliver a message with the bounced flag from any
    // sender; a chain cannot (validators clear the flag on every outgoing
    // message). Even so, such a message moves none of the wallet's own TON.
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    val mallory = testing.treasury("mallory").address;
    finalizeOk(env, 0, 100, alice);
    val wallet = walletOf(env, alice).address;
    val burn: BurnNotificationForMinter = {
        queryId: 9,
        jettonAmount: 1,
        burnInitiator: alice,
        sendExcessesTo: mallory,
        sccp: SccpBurnToTaira { recipient: snakeOfLength(8) }.toCell(),
    };
    val transfer: InternalTransferStep = {
        queryId: 9,
        jettonAmount: 1,
        transferInitiator: alice,
        sendExcessesTo: mallory,
        forwardTonAmount: 0,
        forwardPayload: beginCell().storeUint(0, 1).toSlice(),
    };
    val values: array<coins> = [
        1,
        1000,
        grams("0.001"),
        grams("0.01"),
        grams("1"),
        grams("50"),
    ];
    var i = 0;
    repeat (values.size()) {
        val value = values.get(i);
        i += 1;
        // the same bounce twice, then the other kind
        var round = 0;
        repeat (3) {
            val before = testing.getAccountBalance(wallet);
            val aliceBefore = testing.getAccountBalance(alice);
            val malloryBefore = testing.getAccountBalance(mallory);
            val forged = round < 2
                ? bouncedMessage(burn, wallet, value)
                : bouncedMessage(transfer, wallet, value);
            net.send(mallory, forged);
            round += 1;
            expect(testing.getAccountBalance(wallet) >= before).toBeTrue();
            expect(testing.getAccountBalance(alice) - aliceBefore <= value).toBeTrue();
            // the return goes to the owner alone
            expect(testing.getAccountBalance(mallory) <= malloryBefore).toBeTrue();
        }
    }

    // an unknown bounced message and a bounced recovery ACK keep their value
    // and touch nothing
    val tokens = jettonBalanceOf(env, alice);
    val before = testing.getAccountBalance(wallet);
    val unknown = net.send(
        mallory,
        bouncedMessage(TopUpTons { queryId: 1 }, wallet, grams("1")),
    );
    expect(hasExcessFrom(unknown, wallet, alice)).toBeFalse();
    val ack: SccpRecoveryAck = {
        operationId: 1,
        stage: SCCP_RECOVERY_MINT,
        attempt: 1,
        result: SCCP_RECEIPT_APPLIED,
        queryId: 0,
        response: mallory,
    };
    val bouncedAck = net.send(env.minter.address, bouncedMessage(ack, wallet, grams("1")));
    expect(hasExcessFrom(bouncedAck, wallet, alice)).toBeFalse();
    expect(jettonBalanceOf(env, alice)).toEqual(tokens);
    expect(testing.getAccountBalance(wallet) > before + grams("1")).toBeTrue();
}

get fun `test a bounce too poor for its return still restores the tokens`() {
    // The bounce step raises its gas limit to its own line of the quote and
    // pays what the bounce does not carry from the wallet's balance; tokens
    // are committed before the return is built. Bounces that carry between 500
    // and 8000 gas show the three outcomes in order: too poor to reach the
    // gas limit, tokens restored without a return, tokens restored with a
    // return.
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 100, alice);
    val wallet = walletOf(env, alice).address;
    val burn: BurnNotificationForMinter = {
        queryId: 9,
        jettonAmount: 1,
        burnInitiator: alice,
        sendExcessesTo: alice,
        sccp: SccpBurnToTaira { recipient: snakeOfLength(8) }.toCell(),
    };
    var restoredOnly = 0;
    var returnedToo = 0;
    var gas = 500;
    repeat (76) {
        val tokens = jettonBalanceOf(env, alice);
        val before = testing.getAccountBalance(wallet);
        val value = sccpGasFee(gas);
        gas += 100;
        val res = net.send(env.minter.address, bouncedMessage(burn, wallet, value));
        val restored = jettonBalanceOf(env, alice) == tokens + 1;
        val returned = hasExcessFrom(res, wallet, alice);
        // a return never comes without the tokens, nor after a cheaper bounce failed to return
        expect(!returned | restored).toBeTrue();
        expect(restored | (restoredOnly + returnedToo == 0)).toBeTrue();
        expect(returned | (returnedToo == 0)).toBeTrue();
        // the wallet pays at most the rest of the bounce step's line
        expect(
            testing.getAccountBalance(wallet) +
                max(0, sccpGasFee(SCCP_GAS_WALLET_BOUNCE) - value) >=
                before,
        ).toBeTrue();
        if (restored & !returned) {
            restoredOnly += 1;
        }
        if (returned) {
            returnedToo += 1;
        }
    }
    expect(restoredOnly > 0).toBeTrue();
    expect(returnedToo > 0).toBeTrue();

    // a bounce of 3000 gas completes on the wallet's balance: the tokens are
    // restored and nothing is left to return
    val tokens = jettonBalanceOf(env, alice);
    val res = net.send(env.minter.address, bouncedMessage(burn, wallet, sccpGasFee(3000)));
    expect(computeExitOf(res.findTransaction({ to: wallet, bounced: true })!)).toEqual(0);
    expect(jettonBalanceOf(env, alice)).toEqual(tokens + 1);
    expect(hasExcessFrom(res, wallet, alice)).toBeFalse();

    // below its prologue's gas a bounce cannot reach the gas limit and the
    // tokens are lost: the bound of §5.3.5
    val poor = net.send(env.minter.address, bouncedMessage(burn, wallet, sccpGasFee(500)));
    expect(computeExitOf(poor.findTransaction({ to: wallet, bounced: true })!)).toEqual(-14);
    expect(jettonBalanceOf(env, alice)).toEqual(tokens + 1);
}

get fun `test a bounce step pays the wallet's storage from the wallet's balance`() {
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 100, alice);
    val wallet = walletOf(env, alice).address;
    val burn: BurnNotificationForMinter = {
        queryId: 9,
        jettonAmount: 1,
        burnInitiator: alice,
        sendExcessesTo: alice,
        sccp: SccpBurnToTaira { recipient: snakeOfLength(8) }.toCell(),
    };
    val lump = testing.getConfig().getMsgForwardPrices(BASECHAIN).lumpPrice;

    // a year idle with a balance that covers it: the wallet pays its storage
    // and the owner gets the bounce's value less the step and the return
    setAccountBalance(wallet, grams("1"));
    testing.setNow(T0 + 31536000);
    val value = grams("0.5");
    val res = net.send(env.minter.address, bouncedMessage(burn, wallet, value));
    expect(res).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(jettonBalanceOf(env, alice)).toEqual(101);
    val storagePaid = grams("1") - testing.getAccountBalance(wallet);
    expect(storagePaid > 0).toBeTrue();
    expect(storagePaid < grams("0.01")).toBeTrue();
    val stepFee = sccpGasFee(res.getUsedGas({ to: wallet, bounced: true }));
    expect(excessFrom(res, wallet, alice)).toEqual(value - stepFee - lump);

    // another year idle with a balance below the storage owed: the bounce pays
    // the storage, the wallet keeps its storage minimum and the rest returns
    setAccountBalance(wallet, 1000);
    testing.setNow(T0 + 2 * 31536000);
    val poor = net.send(env.minter.address, bouncedMessage(burn, wallet, grams("1")));
    expect(poor).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(jettonBalanceOf(env, alice)).toEqual(102);
    expect(testing.getAccountBalance(wallet)).toEqual(sccpWalletMinStorage());
    val returned = excessFrom(poor, wallet, alice);
    expect(returned > grams("1") - sccpWalletMinStorage() - grams("0.01")).toBeTrue();
    expect(returned < grams("1") - sccpWalletMinStorage()).toBeTrue();
}

/// Makes `owner`'s existing wallet refuse every transfer: its stored minter
/// becomes another address (storage injection), so the sender is no longer the
/// peer wallet it computes (`NotValidWallet`). On a chain the same bounce comes
/// from a recipient wallet frozen for unpaid storage.
fun breakWalletOf(env: Env, owner: address) {
    val wallet = walletOf(env, owner).address;
    var storage = walletStorageAt(wallet);
    storage.minterAddress = testing.treasury("another-minter").address;
    setWalletStorageAt(wallet, storage);
}

get fun `test a transfer the recipient wallet refuses returns its TON to the sender`() {
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    val bob = testing.treasury("bob").address;
    finalizeOk(env, 0, 100, alice);
    finalizeOk(env, 1, 5, bob);
    breakWalletOf(env, bob);
    val wallet = walletOf(env, alice).address;
    val bobWallet = walletOf(env, bob).address;
    val walletBefore = testing.getAccountBalance(wallet);
    val bobWalletBefore = testing.getAccountBalance(bobWallet);
    val bobBefore = testing.getAccountBalance(bob);
    // 1 TON is meant for the recipient with the notification
    val value = grams("2");
    val res = walletOf(env, alice).sendAskToTransfer(
        alice,
        21,
        40,
        bob,
        bob,
        null,
        grams("1"),
        PayloadInline { value: beginCell().storeUint(0, 1).toSlice() },
        { value, bounce: true },
    );
    expect(res).toHaveFailedTx<InternalTransferStep>({
        to: bobWallet,
        exitCode: SccpErrors.NotValidWallet as int,
    });
    expect(res).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(jettonBalanceOf(env, alice)).toEqual(100);
    // nobody but the sender got any of it
    expect(testing.getAccountBalance(wallet)).toEqual(walletBefore);
    expect(testing.getAccountBalance(bobWallet)).toEqual(bobWalletBefore);
    expect(testing.getAccountBalance(bob)).toEqual(bobBefore);
    val returned = excessFrom(res, wallet, alice);
    expect(returned > value - grams("0.01")).toBeTrue();
    expect(returned < value).toBeTrue();
    val excess = res.findTransaction<ReturnExcessesBack>({ from: wallet, to: alice })!;
    expect(excess.loadBody<ReturnExcessesBack>().queryId).toEqual(21);
    reportGas(
        "step wallet bounce transfer",
        res.getUsedGas({ to: wallet, bounced: true }),
        SCCP_GAS_WALLET_BOUNCE,
    );

    // at the minimal transfer value the unspent wallet storage allowance pays
    // for the return
    val minimal = sccpTransferRequiredValue(0, calculateForwardFee(BASECHAIN, 2000, 2)) + 1;
    val poor = walletOf(env, alice).sendAskToTransfer(
        alice,
        22,
        40,
        bob,
        alice,
        null,
        0,
        PayloadInline { value: beginCell().storeUint(0, 1).toSlice() },
        { value: minimal, bounce: true },
    );
    expect(poor).toHaveFailedTx<InternalTransferStep>({
        to: bobWallet,
        exitCode: SccpErrors.NotValidWallet as int,
    });
    expect(poor).toHaveSuccessfulTx({ to: wallet, bounced: true });
    expect(jettonBalanceOf(env, alice)).toEqual(100);
    expect(testing.getAccountBalance(wallet)).toEqual(walletBefore);
    expect(excessFrom(poor, wallet, alice) > 0).toBeTrue();
}

// ---------------------------------------------------------------------------
// Prices that change between the steps of a burn (§5.3.5 "Prices in flight")

/// `previous` with the basechain gas prices times `gasFactor` and the
/// basechain forwarding prices times `forwardFactor`.
fun scaledPrices(
    previous: BlockchainConfigMap,
    gasFactor: int,
    forwardFactor: int,
): BlockchainConfigMap {
    var config = previous;
    var gas = config.getGasPrices(BASECHAIN);
    gas.other.gasPrice = gas.other.gasPrice * gasFactor;
    gas.flatGasPrice = gas.flatGasPrice * gasFactor;
    config.setGasPrices(gas, BASECHAIN);
    var forward = config.getMsgForwardPrices(BASECHAIN);
    forward.lumpPrice = forward.lumpPrice * forwardFactor;
    forward.bitPrice = forward.bitPrice * forwardFactor;
    forward.cellPrice = forward.cellPrice * forwardFactor;
    config.setMsgForwardPrices(forward, BASECHAIN);
    return config;
}

/// A burn of 250 tokens to a 1024-byte recipient with `value`: the first
/// `steps` steps run at the current prices, the rest at the prices times the
/// factors. Returns the steps after the change.
fun burnAcrossPriceChange(
    env: Env,
    owner: address,
    value: coins,
    steps: int,
    gasFactor: int,
    forwardFactor: int,
): SendResultList {
    val payload: SccpBurnToTaira = { recipient: snakeOfLength(1024) };
    val cursor = testing.createTraceIterationCursor(
        owner,
        createMessage({
            bounce: BounceMode.Only256BitsOfBody,
            value,
            dest: walletOf(env, owner).address,
            body: AskToBurn {
                queryId: 5,
                jettonAmount: 250,
                sendExcessesTo: owner,
                customPayload: payload.toCell(),
            },
        }),
    );
    cursor.executeN(steps);
    val previous = testing.getConfig();
    expect(testing.setConfig(scaledPrices(previous, gasFactor, forwardFactor))).toBeTrue();
    val rest = cursor.executeAllRemaining();
    cursor.close();
    expect(testing.setConfig(previous)).toBeTrue();
    return rest;
}

/// Checks that a burn left no trace but its returned TON: the tokens are back
/// with `owner`, the minter sent no event and its supply and nonce are as
/// they were.
fun expectBurnRestored(
    env: Env,
    rest: SendResultList,
    owner: address,
    tokens: int,
    supply: int,
    nonce: int,
) {
    expect(
        rest.findExternalOutMessage<SccpTransferToTairaEvent>({ from: env.minter.address }) == null,
    ).toBeTrue();
    expect(jettonBalanceOf(env, owner)).toEqual(tokens);
    val state = env.minter.getSccpState();
    expect(state.totalSupply).toEqual(supply);
    expect(state.outboundNonce).toEqual(nonce);
}

get fun `test a burn survives a price rise between the wallet's step and the minter's`() {
    // The minter refuses a burn notification whose value no longer pays its
    // step at the prices of the moment, before it spends anything else, so the
    // refusal costs little and the bounce restores the tokens. Before, a gas
    // price of twice the quote's ran the minter out of gas: no bounce, and the
    // debited tokens were never burned.
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 1000, alice);
    val quote = burnValue(env, alice);

    // at the prices of the quote the minimal value completes the burn
    val done = burnAcrossPriceChange(
        env,
        alice,
        quote,
        1,
        1,
        1,
    );
    expect(
        done.findExternalOutMessage<SccpTransferToTairaEvent>({ from: env.minter.address }) != null,
    ).toBeTrue();
    expect(jettonBalanceOf(env, alice)).toEqual(750);
    expect(env.minter.getSccpState().outboundNonce).toEqual(1);

    // gas x2, gas x20, forwarding x20, both x20: refused on entry, restored
    val gasFactors = [2, 20, 1, 20];
    val forwardFactors = [1, 1, 20, 20];
    var i = 0;
    repeat (gasFactors.size()) {
        val rest = burnAcrossPriceChange(
            env,
            alice,
            quote,
            1,
            gasFactors.get(i),
            forwardFactors.get(i),
        );
        expect(outcomeOf(rest)).toEqual(SccpErrors.NotEnoughValue as int);
        expectBurnRestored(
            env,
            rest,
            alice,
            750,
            750,
            1,
        );
        i += 1;
    }

    // the value the web app sends, the quote plus 0.05 TON, at both x100
    val web = burnAcrossPriceChange(
        env,
        alice,
        quote + grams("0.05"),
        1,
        100,
        100,
    );
    expect(outcomeOf(web)).toEqual(SccpErrors.NotEnoughValue as int);
    expectBurnRestored(
        env,
        web,
        alice,
        750,
        750,
        1,
    );
}

get fun `test a burn survives a gas price rise between the minter's refusal and the wallet's bounce`() {
    // The bounce step raises its gas limit to its line of the quote and pays
    // what the bounce no longer buys from the wallet's balance.
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 1000, alice);
    exhaustOutboundNonces(env);
    val state = env.minter.getSccpState();
    val rest = burnAcrossPriceChange(
        env,
        alice,
        burnValue(env, alice),
        2,
        40,
        1,
    );
    expect(
        computeExitOf(rest.findTransaction({ to: walletOf(env, alice).address, bounced: true })!),
    ).toEqual(0);
    expectBurnRestored(
        env,
        rest,
        alice,
        1000,
        state.totalSupply,
        state.outboundNonce,
    );
}

get fun `test the minter takes a burn notification from exactly its step's value`() {
    // `burn_required_value` less the wallet's lines: below it the minter
    // refuses on entry, at it the burn completes with a 1024-byte recipient.
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 1000, alice);
    val wallet = walletOf(env, alice).address;
    expect(sccpBurnMinterValue() < burnValue(env, alice)).toBeTrue();
    var value = sccpBurnMinterValue() - 1;
    var i = 0;
    repeat (2) {
        val res = net.send(
            wallet,
            createMessage({
                bounce: BounceMode.NoBounce,
                dest: env.minter.address,
                value,
                body: BurnNotificationForMinter {
                    queryId: 0,
                    jettonAmount: 30,
                    burnInitiator: alice,
                    sendExcessesTo: alice,
                    sccp: SccpBurnToTaira { recipient: snakeOfLength(1024) }.toCell(),
                },
            }),
        );
        val event = res.findExternalOutMessage<SccpTransferToTairaEvent>({
            from: env.minter.address,
        });
        if (i == 0) {
            expect(res).toHaveFailedTx<BurnNotificationForMinter>({
                to: env.minter.address,
                exitCode: SccpErrors.NotEnoughValue as int,
            });
            expect(event == null).toBeTrue();
            // This check precedes dispatch. No excesses are sent.
            expect(res.size()).toEqual(1);
        } else {
            expect(res).toHaveSuccessfulTx<BurnNotificationForMinter>({ to: env.minter.address });
            expect(event != null).toBeTrue();
            expect(env.minter.getSccpState().totalSupply).toEqual(970);
        }
        value += 1;
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// Messages that cannot bounce (§5.3.5 "Bounce flags"): a sender's wallet may
// send a request without the bounce flag whatever the dApp asked for

/// The stored data of the account at `addr`.
fun dataOf(addr: address): cell {
    val account = testing.getShardAccount(addr)!.account.load();
    if (account is TlbAccountInfo) {
        val state = account.storage.state;
        if (state is TlbAccountStateActive) {
            return state.stateInit.data!;
        }
    }
    throw SccpErrors.InvalidMessage;
}

/// `query_id` of the `ReturnExcessesBack` that `from` sent to `to` in `res`.
fun excessQueryId(res: SendResultList, from: address, to: address): int {
    return res
        .findTransaction<ReturnExcessesBack>({ from, to })!
        .loadBody<ReturnExcessesBack>()
        .queryId;
}

get fun `test a wallet returns the value of a refused request that cannot bounce`() {
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 1000, alice);
    val wallet = walletOf(env, alice).address;
    val walletBefore = testing.getAccountBalance(wallet);
    val data = dataOf(wallet);
    // more tokens than the balance, and too little TON for the burn
    val amounts = [2000, 10];
    val values: array<coins> = [HUNDRED_TON, burnValue(env, alice) - 2];
    val codes = [SccpErrors.BalanceError as int, SccpErrors.NotEnoughValue as int];
    var i = 0;
    repeat (2) {
        val res = net.send(
            alice,
            createMessage({
                bounce: BounceMode.NoBounce,
                dest: wallet,
                value: values.get(i),
                body: AskToBurn {
                    queryId: 41 + i,
                    jettonAmount: amounts.get(i),
                    sendExcessesTo: alice,
                    customPayload: SccpBurnToTaira { recipient: snakeOfLength(8) }.toCell(),
                },
            }),
        );
        expectRefusedWithoutBounce<AskToBurn>(res, wallet, codes.get(i));
        expect(
            res.findTransaction<BurnNotificationForMinter>({ to: env.minter.address }) == null,
        ).toBeTrue();
        expect(dataOf(wallet).hash()).toEqual(data.hash());
        expect(jettonBalanceOf(env, alice)).toEqual(1000);
        expect(testing.getAccountBalance(wallet)).toEqual(walletBefore);
        expect(excessQueryId(res, wallet, alice)).toEqual(41 + i);
        expect(excessCanBounce(res, wallet, alice)).toBeFalse();
        i += 1;
    }
}

get fun `test the minter returns the value of a refused message that cannot bounce`() {
    val env = setupEnv();
    val stranger = testing.treasury("stranger").address;
    val minterBefore = testing.getAccountBalance(env.minter.address);
    val data = dataOf(env.minter.address);
    val res = net.send(
        stranger,
        createMessage({
            bounce: BounceMode.NoBounce,
            dest: env.minter.address,
            value: HUNDRED_TON,
            body: beginCell().storeUint(0x0BADC0DE, 32).storeUint(77, 64).endCell(),
        }),
    );
    expectRefusedWithoutBounce(res, env.minter.address, SccpErrors.InvalidMessage as int);
    expect(dataOf(env.minter.address).hash()).toEqual(data.hash());
    expect(testing.getAccountBalance(env.minter.address) <= minterBefore).toBeTrue();
    expect(excessFrom(res, env.minter.address, stranger) > HUNDRED_TON - grams("0.01")).toBeTrue();
    expect(excessQueryId(res, env.minter.address, stranger)).toEqual(77);
}

get fun `test the minter and wallet refund a short non-bounceable body`() {
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 1000, alice);
    val targets = [env.minter.address, walletOf(env, alice).address];
    var i = 0;
    repeat (2) {
        val dest = targets.get(i);
        val before = testing.getAccountBalance(dest);
        val data = dataOf(dest);
        val res = net.send(
            alice,
            createMessage({
                bounce: BounceMode.NoBounce,
                dest,
                value: grams("1"),
                // An incomplete excesses prefix cannot identify a return.
                body: beginCell().storeUint(0xd53276db >> 1, 31).endCell(),
            }),
        );
        expectRefusedWithoutBounce(res, dest, SccpErrors.InvalidMessage as int);
        expect(dataOf(dest).hash()).toEqual(data.hash());
        expect(testing.getAccountBalance(dest) <= before).toBeTrue();
        expect(excessFrom(res, dest, alice) > grams("0.99")).toBeTrue();
        expect(excessQueryId(res, dest, alice)).toEqual(0);
        expect(excessCanBounce(res, dest, alice)).toBeFalse();
        i += 1;
    }
}

get fun `test a refused return is kept rather than returned again`() {
    // The minter returns a refused message that cannot bounce to its sender,
    // here a wallet that refuses the return: the wallet keeps it, so two
    // contracts that refuse each other's returns do not pass value back and
    // forth.
    val env = setupEnv();
    val alice = testing.treasury("alice").address;
    finalizeOk(env, 0, 1000, alice);
    val wallet = walletOf(env, alice).address;
    val walletBefore = testing.getAccountBalance(wallet);
    val res = net.send(
        wallet,
        createMessage({
            bounce: BounceMode.NoBounce,
            dest: env.minter.address,
            value: grams("1"),
            body: beginCell().storeUint(0x0BADC0DE, 32).storeUint(78, 64).endCell(),
        }),
    );
    expectRefusedWithoutBounce(res, env.minter.address, SccpErrors.InvalidMessage as int);
    expect(res).toHaveFailedTx<ReturnExcessesBack>({
        to: wallet,
        exitCode: SccpErrors.InvalidMessage as int,
    });
    expect(res.size()).toEqual(2);
    expect(testing.getAccountBalance(wallet) > walletBefore + grams("0.9")).toBeTrue();
}
