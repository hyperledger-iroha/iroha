import assert from "node:assert/strict";
import test from "node:test";

import { ToriiClient } from "../src/toriiClient.js";

const BASE_URL = "https://torii.example";

test("SoraFS orderbook pages require their own continuation ID", async () => {
  const id = "ab".repeat(32);
  for (const [method, field, cursor] of [
    ["listSorafsOrderbookTrades", "trades", "next_after_trade_id"],
    ["listSorafsOrderbookChannels", "channels", "next_after_channel_id"],
    ["listSorafsOrderbookReceipts", "receipts", "next_after_receipt_id"],
  ]) {
    const page = {
      finalized_cursor: { height: 1, block_hash: id },
      [field]: [],
      has_more: true,
      [cursor]: id.toUpperCase(),
    };
    const client = new ToriiClient(BASE_URL, {
      fetchImpl: async (url) => {
        assert.equal(url, `${BASE_URL}/v1/sorafs/orderbook/${field}?after_id_hex=${id}`);
        return Response.json({ source: "finalized_chain", [field]: page });
      },
    });
    const read = () => client[method]({ afterIdHex: id.toUpperCase() });
    assert.equal((await read())[field][cursor], id);
    delete page[cursor];
    await assert.rejects(read, new RegExp(`has_more must agree with ${cursor}`));
  }
});

test("SoraFS reputation reads distinguish cache misses from invalid JSON payloads", async () => {
  const snapshot = "ab".repeat(16);
  const witness = Buffer.from("canonical-witness").toString("base64");
  const options = { headers: { "X-Iroha-Witness": witness }, ifNoneMatch: '"old"' };
  for (const [method, path, ...args] of [
    ["getSorafsReputationLatest", "latest"],
    ["getSorafsReputationWeights", "weights"],
    ["getSorafsReputationProvider", "providers/provider:alpha", "provider:alpha"],
    ["getSorafsReputationSnapshot", `snapshots/${snapshot}`, snapshot],
  ]) {
    let status = 304;
    const client = new ToriiClient(BASE_URL, {
      fetchImpl: async (url, init) => {
        assert.equal(url, `${BASE_URL}/v1/sorafs/reputation/${path}`);
        assert.equal(init.redirect, "error");
        assert.equal(init.headers["If-None-Match"], options.ifNoneMatch);
        assert.equal(init.headers["X-Iroha-Witness"], witness);
        return status === 200 ? Response.json(null) : new Response(null, { status });
      },
    });
    const read = () => client[method](...args, options);
    assert.equal(await read(), null);
    status = 404;
    assert.equal(await read(), null);
    status = 200;
    await assert.rejects(read, /sorafs reputation .* endpoint/);
    await assert.rejects(client[method](...args, { limit: 1 }), new RegExp(`${method} options`));
  }
});

test("SoraFS event sockets only receive the supplied constructor arguments", () => {
  class Socket {
    constructor(...args) {
      this.args = args;
    }
  }
  const client = new ToriiClient(BASE_URL);
  const url = client.buildSorafsOrderbookEventsWebSocketUrl();
  const protocols = ["iroha.sorafs.orderbook.v1"];
  const websocketOptions = { perMessageDeflate: false };
  for (const [options, expected] of [
    [{}, [url]],
    [{ protocols }, [url, protocols]],
    [{ websocketOptions }, [url, websocketOptions]],
    [{ protocols, websocketOptions }, [url, protocols, websocketOptions]],
  ]) {
    const socket = client.openSorafsOrderbookEventsWebSocket({ WebSocketImpl: Socket, ...options });
    assert.deepEqual(socket.args, expected);
  }
});
