"use strict";

// Taira XOR to Ethereum Sepolia and back, with the released commands on both sides.
//
// `integration_tests/tests/sccp_sepolia/main.rs` founds the Taira network and runs this file with
// the directory that describes it. Each step is what an operator, a relayer or a user does; nothing
// here signs for Taira's committee or writes state directly. Every key is made up.
//
// The contract runs on the locked EVM under Sepolia's chain id and Osaka rules. The deterministic
// deployer is installed as it is on Sepolia, blocks come every 12 seconds at Sepolia's slot times.
// `network.confirmed` says what Taira's light client follows: a beacon chain that finalizes these
// blocks (Taira proves every transaction, and both ways run), or the real Sepolia, which knows
// nothing of them. Then the mint is driven by the unsigned exports, the way back is left out, and a
// command that waits for Taira's proof of its transaction gives up after a while.
//
// The trial begins and ends in two validator generations. The second mint is refused until
// `committee-sync` has passed the change on.
//
// `SCCP_OUTAGE_DIR` names a directory when the driver of another route takes its own chain away from
// the validators for some minutes. This trial then writes `ready`, waits for `down`, moves value both
// ways and writes `done`. `SCCP_DRILL_DIR` does the same at the end, when the operator has stopped
// another route.

const assert = require("node:assert/strict");
const { execFile } = require("node:child_process");
const { chmodSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } = require("node:fs");
const { createServer } = require("node:http");
const { join, resolve } = require("node:path");
const { setTimeout: sleep } = require("node:timers/promises");
const { promisify } = require("node:util");
const m = require("./sccp_v1_model.js");
const h = require("./sccp_edr_harness.js");

const { ethers } = m;
const run = promisify(execFile);
const directory = resolve(process.argv[2]);
const file = (name) => join(directory, name);
const network = JSON.parse(readFileSync(file("network.json"), "utf8"));
const iroha = process.env.IROHA_BIN ?? join(m.REPO, "target/debug/iroha");
const NETWORK = "ethereum-sepolia";
const PROFILE = m.PROFILES.sepolia;
const SLOT_SECONDS = 12n;
const GENESIS_SECONDS = 1_655_733_600n;
const UNIT = 1_000_000_000n;
const SUPPLY = 100_000;

const started = Date.now();
const record = { confirmed: network.confirmed, steps: [] };
const say = (text) => console.log(`${String(Math.round((Date.now() - started) / 1000)).padStart(5)} s  ${text}`);

/** `TRIAL_PATIENCE` multiplies every time limit, as in the drivers of the other routes, for a computer that does much else. No limit is part of what the trial proves. */
const PATIENCE = Number(process.env.TRIAL_PATIENCE ?? 1);
assert(PATIENCE >= 1, "TRIAL_PATIENCE is a factor of at least 1");

/** Repeat `test` until it gives a value. An error that only says that the time is over is `late`. Every new reason to wait is told at once. */
async function until(what, limit, test) {
  const seconds = limit * PATIENCE, told = new Set();
  for (const end = Date.now() + 1000 * seconds; ;) {
    let last;
    try {
      const value = await test();
      if (value !== false && value != null) return value;
    } catch (error) {
      last = error;
      const reason = String(error.stderr ?? error.message).match(/"message": "(.*)"/)?.[1] ?? error.message;
      if (!told.has(reason)) say(`waiting for ${what}: ${reason.slice(0, 300)}`);
      told.add(reason);
    }
    if (Date.now() > end) throw Object.assign(Error(`${what} did not happen in ${seconds} s${last ? `: ${last.stderr ?? last.message}` : ""}`), { late: true });
    await sleep(1000);
  }
}

// --- Taira ----------------------------------------------------------------------------------------

/**
 * A validator gives up the proof of an old block with a 500 if a new block was appended while it read (interval.rs, "source changed"). The
 * same read is good a moment later. The command does not repeat it, so its user starts it again. Here that is done for journaled commands
 * only, at most five times, and only if this run left the journal of its own person as it was: a command writes there before it sends.
 */
const MOVED = /sumeragi\.finality_proof\.read; status: 500 Internal Server Error; response body: internal_server_error/;
const JOURNALED = ["send", "burn", "claim", "finalize", "committee-sync", "deploy"];
/** Every file of the journal of `who` with its size and time. Blocks that were only checked, and locks, sign nothing. */
const journal = (who, root = file(`journal-${who}`)) => !existsSync(root) ? "" : readdirSync(root, { recursive: true })
  .filter((name) => !/(^|\/)(checked-blocks-[^/]*|lock)(\/|$)/.test(name)).sort()
  .map((name) => { const { size, mtimeMs } = statSync(join(root, name)); return `${name} ${size} ${mtimeMs}`; }).join("\n");
/** Run `iroha` as `who`. As for any script, its data goes to `stdout` and its remarks to `stderr`. */
async function command(who, ...args) {
  for (let attempt = 1; ; attempt += 1) {
    const before = journal(who);
    try {
      return await run(iroha, ["--config", file(`${who}.toml`), "--fee-payer", "authority", ...args.map(String)],
        { maxBuffer: 64 << 20, cwd: directory });
    } catch (error) {
      const reason = (error.stderr || error.stdout || error.message).trim();
      // A validator refuses a read while others fill its memory for reads. Nothing was sent, so the same read may be asked again.
      if (args[0] === "ledger" && args[2] === "get" && /Reached the limit of parallel queries/.test(reason) && attempt < 30) {
        say(`a validator refused a read (429), asked again: ${args.slice(0, 3).join(" ")}, attempt ${attempt}`);
        await sleep(1000);
        continue;
      }
      if (args[0] === "sccp" && JOURNALED.includes(args[1]) && MOVED.test(reason) && attempt <= 5 && journal(who) === before) {
        say(`a validator gave up a proof (500, a block came in between), nothing was sent, asked again: ${args.slice(0, 2).join(" ")}, attempt ${attempt}`);
        await sleep(1000);
        continue;
      }
      throw Object.assign(Error(`iroha ${args.slice(0, 4).join(" ")}: ${reason}`), { stderr: error.stderr });
    }
  }
}
/** The first JSON value in the output of a command. */
const json = (text) => JSON.parse(text.slice(text.search(/^[[{]/m)));
/** Every JSON value in the output of a command, each printed over several lines. A journaled command prints its outcome first. */
const documents = (text) => [...text.matchAll(/^[[{]$[\s\S]*?^[\]}]$/gm)].map(([value]) => JSON.parse(value));
const sccp = async (who, ...args) => json((await command(who, "sccp", ...args)).stdout);

/**
 * A cut of Taira's state, which every command authenticates from the signed genesis. A user saves
 * it with `iroha sccp export-cut`, which accepts HTTPS only, so the test harness reads it here.
 */
let cuts = 0;
async function origin() {
  // Torii can answer 503 for a moment, for example while it publishes a block.
  const response = await until("a certified cut", 60, async () => {
    const answer = await fetch(network.cuts);
    if (!answer.ok) throw Error(await answer.text());
    return answer;
  });
  const snapshot = file(`cut-${cuts++}.nrt`);
  writeFileSync(snapshot, Buffer.from(await response.arrayBuffer()));
  return ["--signed-genesis", file("genesis.signed.nrt"), "--genesis-manifest", file("genesis.json"),
    "--genesis-public-key", network.genesis_public_key, "--genesis-hash", network.genesis_hash,
    "--world-schema-hash", network.world_schema_hash, "--at-height", response.headers.get("x-height"),
    "--world-snapshot", snapshot];
}

/**
 * Repeat a journaled command with newer cuts until `done` accepts its output or the state it left.
 * The command submits once; each repetition reconciles the same signed bytes.
 */
const journaled = (what, seconds, who, args, done) => until(what, seconds, async () => {
  const { stdout, stderr } = await command(who, "sccp", args[0], ...await origin(), ...args.slice(1));
  return done(`${stdout}\n${stderr}`);
});
const isConfirmed = (output) => /"state": "confirmed"/.test(output);

/**
 * What Taira keeps when the recipient of a transfer claims it alone (`specs/sccp.md` §4.12.4): it charges no fee for the
 * transaction and takes the fixed `inbound_self_claim_fee` from the amount. The network has to name the fee that the
 * specification gives. The fee goes to the fee sink of the genesis; a recipient who is that account gets the whole amount.
 */
const SELF_CLAIM_FEE = ethers.parseUnits("0.01", 9);
async function keptFrom(recipient) {
  const fee = await until("the parameters of SCCP", 60, async () => {
    const answer = await fetch(new URL("/v1/sccp/capabilities", network.torii[0]));
    if (!answer.ok) throw Error(await answer.text());
    return BigInt((await answer.json()).parameters.inbound_self_claim_fee);
  });
  assert.equal(fee, SELF_CLAIM_FEE, "the self-claim fee of the specification");
  const sinks = JSON.parse(readFileSync(file("genesis.json"), "utf8")).transactions
    .map((transaction) => transaction.parameters?.custom?.root_fees_v1?.payload.fee_sink_account_id).filter(Boolean);
  assert.equal(sinks.length, 1, "the genesis names one fee sink");
  return sinks[0] === recipient ? 0n : fee;
}

/** Whether the genesis asks a fee for transactions. A sender pays it in XOR, so a transfer takes the fee too. */
const charged = JSON.parse(readFileSync(file("genesis.json"), "utf8")).transactions.some((transaction) => {
  const fees = transaction.parameters?.custom?.root_fees_v1?.payload;
  return fees && ["base_fee", "per_byte_fee", "per_instruction_fee", "per_gas_unit_fee"].some((name) => Number(fees[name]) > 0);
});
/** What a transfer cost beyond its `amount`: nothing, or on a network with fees more than nothing and less than 5 XOR. */
function feeOf(before, after, amount) {
  const fee = before - BigInt(amount) * UNIT - after;
  assert(charged ? fee > 0n && fee < 5n * UNIT : fee === 0n, `a transfer of ${amount} XOR cost ${fee} units of 10^-9 XOR beside it`);
  return fee;
}
/** If the network says by which keys its validators certify (`committee`), a certificate has to name exactly those. */
function checkCommittee(keys) {
  if (network.committee) assert.deepEqual(keys.map((key) => bytes(key).slice(2).toLowerCase()).sort(), [...network.committee].sort(), "the committee of the certificate");
}

/** Enact SCCP actions as the operator of this test network. */
async function enact(name, actions) {
  writeFileSync(file(`${name}.json`), JSON.stringify(actions));
  await command("operator", "sccp", "governance", "propose", "--actions", file(`${name}.json`));
  say(`enacted ${name}`);
}

const generationOf = async () => BigInt((await sccp("user", "committee")).generation);
const xor = async () => ethers.parseUnits((await command("user", "ledger", "asset", "get",
  "--definition", network.xor, "--account", network.user)).stdout.match(/"?(?:value|quantity)"?:\s*"?([0-9.]+)/)[1], 9);
/** What a route keeps, from the public page of balances: a signed query shows an account only to who may read its data. */
const escrowed = (account) => until("the balance of the escrow", 60, async () => {
  const answer = await fetch(new URL(`/v1/accounts/${encodeURIComponent(account)}/assets?limit=100`, network.torii[0]));
  if (!answer.ok) throw Error(await answer.text());
  const { items } = await answer.json();
  return ethers.parseUnits(items.find(({ asset }) => asset === network.xor).quantity, 9);
});

// --- The EVM --------------------------------------------------------------------------------------

/** Every signed transaction by its hash, in the order of arrival. */
const sent = new Map();
async function submit(chain, transaction) {
  const hash = await chain.rpc("eth_sendRawTransaction", [transaction]);
  sent.set(hash, transaction);
  return hash;
}

/** Serve `chain` as an execution endpoint and mine a block in every slot. */
async function serve(chain) {
  // The locked EVM lacks two calls that Sepolia's nodes serve.
  const extra = {
    eth_sendRawTransaction: ([transaction]) => submit(chain, transaction),
    async eth_getRawTransactionByHash([hash]) {
      return sent.get(hash) ?? null;
    },
    async eth_getBlockReceipts([block]) {
      const byHash = typeof block === "string" && block.length === 66;
      const found = await chain.rpc(byHash ? "eth_getBlockByHash" : "eth_getBlockByNumber", [block, false]);
      return found && Promise.all(found.transactions.map((hash) => chain.rpc("eth_getTransactionReceipt", [hash])));
    },
  };
  const answer = async (call) => {
    try {
      const params = call.params ?? [];
      return { jsonrpc: "2.0", id: call.id, result: await (extra[call.method]?.(params) ?? chain.rpc(call.method, params)) };
    } catch (error) {
      return { jsonrpc: "2.0", id: call.id, error: { code: error.code ?? -32000, message: error.message, data: h.revertData(error) ?? undefined } };
    }
  };
  const server = createServer(async (request, response) => {
    try {
      const body = [];
      for await (const part of request) body.push(part);
      const calls = JSON.parse(Buffer.concat(body));
      const answers = Array.isArray(calls) ? await Promise.all(calls.map(answer)) : await answer(calls);
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(answers));
    } catch (error) {
      response.writeHead(400).end(String(error));
    }
  });
  await new Promise((done) => server.listen(Number(new URL(network.evm).port), "127.0.0.1", done));
  await chain.rpc("evm_setAutomine", [false]);
  let mining = Promise.resolve();
  const mine = () => {
    const now = BigInt(Math.floor(Date.now() / 1000));
    const slot = now - (now - GENESIS_SECONDS) % SLOT_SECONDS;
    mining = mining.then(() => (slot > chain.time ? chain.mine(slot) : undefined));
    return mining;
  };
  await mine();
  const timer = setInterval(() => mine().catch((error) => { say(`mining: ${error.message}`); process.exitCode = 1; }), 1000);
  return async () => {
    clearInterval(timer);
    server.close();
    server.closeAllConnections();
    await mining;
    await chain.close();
  };
}

/** Sign an unsigned export of `iroha` as an external wallet does, send it, and return its receipt. */
async function signAndSend(chain, wallet, request) {
  const transaction = ethers.Transaction.from(request.unsigned_hex);
  assert.equal(transaction.chainId, 11_155_111n, "the export is for Sepolia only");
  assert.equal(request.payer.toLowerCase(), wallet.address.toLowerCase());
  assert.equal(transaction.unsignedHash, `0x${request.signing_hash}`, "the wallet signs the exported hash");
  return included(chain, await submit(chain, await wallet.signTransaction(transaction)));
}
async function included(chain, hash) {
  const receipt = await until(`transaction ${hash}`, 60, () => chain.rpc("eth_getTransactionReceipt", [hash]));
  assert.equal(receipt.status, "0x1", `transaction ${hash} succeeds`);
  return receipt;
}

// --- The proof of a message, as the contract takes it ----------------------------------------------

/** Bytes that Torii's JSON writes as hexadecimal text or as a list. */
const bytes = (value) => (typeof value === "string" ? `0x${value.replace(/^0x/, "")}` : ethers.hexlify(Uint8Array.from(value)));

/** `finalizeFromTaira` of a proof bundle, without looking at the state of the contract. */
function mintCall(bundle) {
  const { qc, header, aggregate_signature: signature, committee } = bundle.certificate;
  const keys = committee.map(bytes);
  const signers = m.signerIndices(m.parseQcFixed(bytes(qc)).signers);
  const point = m.bls.G2.Point.fromBytes(ethers.getBytes(bytes(signature)));
  const certificate = [bytes(qc), bytes(header), m.g2Evm192(point), ethers.concat(keys), m.signerYs(keys, signers)];
  const { block } = bundle;
  const proof = [ethers.hexlify(Buffer.from(bundle.payload, "base64")), bundle.leaf_index, bundle.path.map(bytes),
    [block.height, bytes(block.sccp_root), block.message_count, block.history_index, block.history_path.map(bytes)]];
  return m.iface.encodeFunctionData("finalizeFromTaira", [certificate, proof]);
}

async function main(chain) {
  rmSync(file("keys"), { recursive: true, force: true });
  for (const who of ["user", "operator", "relayer"]) rmSync(file(`journal-${who}`), { recursive: true, force: true });
  mkdirSync(file("keys"), { recursive: true, mode: 0o700 });
  // The holder also burns, so it pays gas itself.
  const [relayer, holder] = [ethers.Wallet.createRandom(), ethers.Wallet.createRandom()];
  const keyFile = (name, wallet) => {
    const path = join(file("keys"), name);
    writeFileSync(path, `${wallet.privateKey}\n`, { mode: 0o600 });
    chmodSync(path, 0o600);
    return path;
  };
  const relayerKey = keyFile("relayer", relayer);
  const holderKey = keyFile("holder", holder);
  for (const { address } of [relayer, holder]) await chain.rpc("hardhat_setBalance", [address, ethers.toQuantity(ethers.parseEther("0.05"))]);
  await chain.installDeployer();
  // Where Taira cannot prove the transactions of this EVM, waiting for the proof is pointless.
  const patience = network.confirmed ? 900_000 : 30_000;
  // A busy computer also needs longer for a new connection. The nodes of the light client keep their own limit.
  // Each person has a journal of their own: what one of them writes says nothing about the command of another.
  const configure = (who, account, more = "") => writeFileSync(file(`${who}.toml`), `${account}\n[sccp]\njournal_dir = "journal-${who}"\nrequest_timeout_ms = ${Math.round(10_000 * PATIENCE)}\n${more}`);
  const [user, operator] = ["user", "operator"].map((who) => readFileSync(file(`${who}.toml`), "utf8"));
  configure("user", user);
  configure("operator", operator);
  configure("relayer", user, `confirmation_timeout_ms = ${patience}\n`);

  // An idle network makes no blocks, and a certified cut needs one after genesis.
  await command("user", "tx", "ping", "--msg", "first block");

  // 1. Taira's light client.
  const bootstrap = await until("the bootstrap", 300, () => sccp("operator", "light-client", "bootstrap", "build", "--network", NETWORK));
  await enact("initialize-light-client", bootstrap);
  const head = async () => (await sccp("user", "light-client", "status", "--network", NETWORK)).light_client.head;
  const first = await head();
  say(`light client of ${network.confirmed ? "the local" : "the real"} Sepolia at block ${first.latest_finalized.source_height}`);

  // 2. The contract, pinned to Taira's committee. Its unsigned export neither signs nor sends.
  const artifact = file("SccpTairaXor.hex");
  writeFileSync(artifact, h.loadArtifacts().creation);
  const deployment = ["deploy", "--network", NETWORK, "--revision", "1", "--max-supply", SUPPLY, "--creation-bytecode", artifact, "--rpc-url", network.evm];
  const plan = await until("the unsigned deployment", 60, async () => command("operator", "sccp", "deploy", ...await origin(), ...deployment.slice(1), "--emit", "--payer", relayer.address));
  say(plan.stderr.trim().split("\n").filter((line) => /contract|gas limit/.test(line)).join("; "));
  const address = ethers.getAddress(`${plan.stdout}\n${plan.stderr}`.match(/contract (0x[0-9a-f]{40}) \(not deployed yet\)/)[1]);
  assert.equal(await chain.rpc("eth_getCode", [address, "latest"]), "0x");
  assert.equal(BigInt(await chain.rpc("eth_getTransactionCount", [relayer.address, "pending"])), 0n, "nothing was sent");
  let registration;
  if (network.confirmed) {
    registration = await journaled("the proven deployment", 1200, "relayer", [...deployment, "--key-file", relayerKey], (output) => documents(output).find((value) => value[0]?.action === "register_route"));
  } else {
    const receipt = await signAndSend(chain, relayer, json(plan.stdout));
    record.steps.push({ step: "deploy", gas: BigInt(receipt.gasUsed).toString() });
    registration = json((await command("operator", "sccp", "deploy", ...await origin(), ...deployment.slice(1), "--emit")).stdout);
  }
  const contract = new h.Destination(chain, address);
  const state = async () => { const s = await contract.view("committeeState"); return { root: s[0], generation: s[4] }; };
  assert.deepEqual([await contract.view("name"), await contract.view("symbol")], ["Taira XOR", "XOR"], "what a wallet shows");
  assert.equal((await state()).generation, await generationOf(), "the contract starts from the current generation");
  say(`contract ${address} at generation ${(await state()).generation}`);
  await enact("register-route", registration);
  await enact("activate-route", [{ action: "activate_revision", payload: { network: { network: "ethereum_sepolia", profile: null }, revision: 1 } }]);

  // Taira to Ethereum.
  const held = () => contract.view("balanceOf", [holder.address]);
  const lock = async (amount) => {
    const before = await xor();
    await journaled("the transfer", 240, "user", ["send", "--network", NETWORK, "--amount", amount, "--recipient", holder.address, "--rpc-url", network.evm], isConfirmed);
    const fee = feeOf(before, await xor(), amount);
    const id = (await sccp("user", "recent", "--direction", "outbound", "--network", NETWORK)).messages[0].detail.message_id;
    const bundle = await until("the proof", 60, () => sccp("user", "proof", "--message-id", id));
    const { generation } = m.parseHeader(bytes(bundle.certificate.header));
    say(`Taira locked ${amount} XOR in message ${id}, certified by generation ${generation}${fee ? `, for a fee of ${fee} units of 10^-9 XOR` : ""}`);
    checkCommittee(bundle.certificate.committee);
    return { id, bundle, generation };
  };
  const emitted = async (id) => json((await command("user", "sccp", "finalize", ...await origin(), "--message-id", id, "--rpc-url", network.evm, "--emit", "--payer", relayer.address)).stdout);
  const mint = async ({ id, bundle, generation }, amount) => {
    const before = await held();
    const request = await until("the unsigned mint", 60, () => emitted(id));
    assert.equal(request.action, "finalize", "nothing is missing before the mint");
    const call = { from: relayer.address, to: address, data: mintCall(bundle) };
    await chain.rpc("eth_call", [call, "latest"]);
    if (network.confirmed) {
      await journaled("the proven mint", 1200, "relayer", ["finalize", "--message-id", id, "--rpc-url", network.evm, "--key-file", relayerKey], isConfirmed);
    } else {
      const receipt = await signAndSend(chain, relayer, request);
      record.steps.push({ step: `mint, generation ${generation}`, gas: BigInt(receipt.gasUsed).toString() });
    }
    assert.equal(await held(), before + BigInt(amount) * UNIT);
    await h.expectRevert(chain.rpc("eth_call", [call, "latest"]), "AlreadyConsumed");
    say(`the contract minted at generation ${(await state()).generation}, and refuses the same message again`);
  };
  /** Pass Taira's `generation` on to the contract. */
  const passOn = (generation) => until("the new generation on the contract", 1200, async () => {
    const sync = ["--network", NETWORK, "--rpc-url", network.evm, "--key-file", relayerKey];
    await command("relayer", "sccp", "committee-sync", ...await origin(), ...sync).catch((error) => { if (network.confirmed) throw error; });
    return (await state()).generation >= generation;
  });
  // Ethereum to Taira.
  const burn = async (amount) => {
    const [before, tokens] = [await xor(), await held()];
    const args = ["burn", "--network", NETWORK, "--revision", "1", "--amount", amount, "--rpc-url", network.evm, "--key-file", holderKey];
    await until("the burn", 1200, async () => { await command("relayer", "sccp", "burn", ...await origin(), ...args.slice(1)); return await held() < tokens; });
    assert.equal(await held(), tokens - BigInt(amount) * UNIT);
    const [log] = await chain.rpc("eth_getLogs", [{ address, fromBlock: "0x0", toBlock: "latest", topics: [m.iface.getEvent("SccpTransferToTaira").topicHash] }]).then((logs) => logs.slice(-1));
    say(`the contract burned ${amount} XOR in ${log.transactionHash}`);
    // Taira makes no block without a transaction. Its keepers must end that silence themselves.
    await until("Taira to follow the EVM without help", 600, async () => (await head()).latest_finalized.source_height >= Number(log.blockNumber));
    await journaled("the claim", 600, "user", ["claim", "--network", NETWORK, "--tx-hash", log.transactionHash, "--self-claim"], isConfirmed);
    const kept = await keptFrom(network.user), arrives = before + BigInt(amount) * UNIT - kept;
    await until("the credit", 60, async () => { assert.equal(await xor(), arrives); return true; });
    say(`Taira released ${amount} XOR${kept ? " and kept 0.01 XOR of it as the fee of a self-claim" : ", all of it: the user is the fee sink"}`);
  };

  /** Steps that only took too long. What does not need their result goes on, and the trial fails at its end. */
  const late = [];
  const independent = async (what, work) => {
    try { await work(); } catch (error) {
      if (!error.late) throw error;
      late.push(what);
      console.error(error);
      say(`NOT DONE IN TIME: ${what}. The next step goes on`);
    }
  };

  // 3. In the first generation. One transfer carries at most 1,000 XOR, and exactly that passes.
  await independent("the refusal above the limit", async () => {
    const untouched = await xor();
    let above;
    await until("the refusal above the limit", 120, async () => {
      above = await command("user", "sccp", "send", ...await origin(), "--network", NETWORK, "--amount", "1000.000000001", "--recipient", holder.address)
        .then(() => true, (error) => { if (/carries at most 1000 /.test(error.message)) return false; throw error; });
      return true;
    });
    assert.equal(above, false, "a transfer above the limit is not sent");
    assert.equal(await xor(), untouched);
    say("1000.000000001 XOR are refused");
  });
  await independent("the transfer of the first generation", async () => {
    await mint(await lock(1000), 1000);
    if (network.confirmed) await burn(10);
  });
  /** Move value both ways while another route stands still. */
  const meanwhile = async (directory, seconds, what) => {
    if (!directory) return;
    const mark = (name) => join(directory, name);
    writeFileSync(mark("ready"), "");
    await until(what, seconds, async () => existsSync(mark("down")));
    const during = await lock(1);
    // The hour of a generation may have ended by now.
    if ((await state()).generation < during.generation) await passOn(during.generation);
    await mint(during, 1);
    await burn(1);
    writeFileSync(mark("done"), "");
    say(`moved value both ways during ${what}`);
  };
  await independent("the outage of the other route", () => meanwhile(process.env.SCCP_OUTAGE_DIR, 7200, "the outage of the other route"));

  // 4. The next generation. Validators renew their committee after `committee_heartbeat_ms`.
  const generations = [];
  await independent("the change of the validators", async () => {
    const [old, known] = [await generationOf(), await state()];
    say(`waiting for the end of generation ${old}`);
    await until("the next validator generation", 5400, async () => await generationOf() > old);
    assert.deepEqual(await state(), known, "the contract has not heard of it");
    const now = await generationOf();
    say(`Taira is at generation ${now}, the contract at ${known.generation}`);
    const second = await lock(5);
    assert.equal(second.generation, now);
    const call = { from: relayer.address, to: address, data: mintCall(second.bundle) };
    await h.expectRevert(chain.rpc("eth_call", [call, "latest"]), "CommitteeNotAccepted");
    const next = await until("the unsigned checkpoint", 60, () => emitted(second.id));
    assert.equal(next.action, "checkpoint", "the command asks for the missing generation first");
    say(`the contract refuses the mint of generation ${now} at generation ${known.generation}: CommitteeNotAccepted`);

    // 5. The missing generation reaches the contract, then the same mint succeeds.
    await passOn(now);
    say(`committee-sync passed generation ${now} on`);
    await mint(second, 5);
    generations.push(String(old), String(now));
    if (network.confirmed) await burn(5);
  });
  await independent("the stop of the other route", () => meanwhile(process.env.SCCP_DRILL_DIR, 14_400, "the stop of the other route"));
  // Another EVM can execute them again, for example a node of the real Sepolia in a simulation.
  writeFileSync(file("transactions.json"), `${JSON.stringify([...sent.values()], null, 2)}\n`);
  if (late.length) throw Error(`the trial has NOT passed. Not done in time: ${late.join(", ")}`);

  // 6. Nothing was created or lost.
  const left = (network.confirmed ? 990n : 1005n) * UNIT;
  const route = (await sccp("user", "routes")).find((entry) => JSON.stringify(entry).includes("ethereum_sepolia"));
  writeFileSync(file("route.json"), JSON.stringify(route, null, 2));
  assert.equal(await contract.view("totalSupply"), left);
  assert.equal(BigInt(route.revisions["1"].liability), left);
  assert.equal(await escrowed(route.escrow), left);
  const last = await head();
  assert(last.latest_finalized.source_height > first.latest_finalized.source_height, "the light client followed its chain");
  Object.assign(record, { contract: address, generations, light_client: [first, last], supply: String(left) });
  writeFileSync(file("trial.json"), `${JSON.stringify(record, null, 2)}\n`);
  say(`done: ${ethers.formatUnits(left, 9)} XOR on the contract and in escrow on Taira; light client at block ${last.latest_finalized.source_height}`);
}

(async () => {
  const chain = await h.Chain.open(PROFILE, { hardfork: "osaka" });
  const close = await serve(chain);
  try {
    await main(chain);
  } catch (error) {
    console.error(error);
    process.exitCode = 1;
  } finally {
    await close();
    process.exit();
  }
})();
