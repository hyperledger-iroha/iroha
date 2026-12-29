import { spawn } from "node:child_process";
import net from "node:net";

const SERVER_PATH = __SERVER_PATH__;
const STATE_FILE = __STATE_FILE__;

__NODE_SNIPPET_2__

__NODE_SNIPPET_0__

function startServer(port) {
  const child = spawn(process.execPath, [SERVER_PATH], {
    env: {
      ...process.env,
      PORT: String(port),
      SORACLOUD_HTTP_PORT: String(port),
      SORACLOUD_VAULT_DEV_STATE_FILE: STATE_FILE
    },
    stdio: ["ignore", "pipe", "pipe"]
  });
  let logs = "";
  child.stdout.on("data", (chunk) => {
    logs += chunk.toString("utf8");
  });
  child.stderr.on("data", (chunk) => {
    logs += chunk.toString("utf8");
  });
  return { child, logs: () => logs };
}

__NODE_SNIPPET_14__

__NODE_SNIPPET_7__

__NODE_SNIPPET_3__

__NODE_SNIPPET_8__

__NODE_SNIPPET_11__

async function main() {
  let server = null;
  try {
    const port = await freePort();
    server = startServer(port);
    await waitForHealth(port);

    const me = await jsonRequest(port, "GET", "/auth/me");
    assert(me.status === 200, `auth me failed: ${JSON.stringify(me)}`);
    assert(me.body.wallet === "dev-wallet", "vault dev shim should expose default wallet");
    assert(me.body.authenticated === true, "vault dev shim should start authenticated");

    const challenge = await jsonRequest(port, "POST", "/auth/challenge", { wallet: "dev-wallet" });
    assert(challenge.status === 200, `challenge failed: ${JSON.stringify(challenge)}`);
    assert(typeof challenge.body.challenge_id === "string", "challenge id missing");

    const preferencesPut = await jsonRequest(port, "PUT", "/v1/user/preferences", {
      preferences: { home_airport: "BNE", cabin_preference: "business" }
    });
    assert(preferencesPut.status === 200, `preferences put failed: ${JSON.stringify(preferencesPut)}`);
    assert(preferencesPut.body.preferences.home_airport === "BNE", "preferences should persist");

    const preferencesGet = await jsonRequest(port, "GET", "/v1/user/preferences");
    assert(preferencesGet.status === 200, `preferences get failed: ${JSON.stringify(preferencesGet)}`);
    assert(preferencesGet.body.preferences.cabin_preference === "business", "preferences get mismatch");

    const savedSearchPut = await jsonRequest(port, "POST", "/v1/user/saved-searches", {
      query: { origin: "BNE", destination: "HND" }
    });
    assert(savedSearchPut.status === 200, `saved search failed: ${JSON.stringify(savedSearchPut)}`);

    const savedSearches = await jsonRequest(port, "GET", "/v1/user/saved-searches");
    assert(savedSearches.status === 200, `saved searches failed: ${JSON.stringify(savedSearches)}`);
    assert(savedSearches.body.saved_searches.length === 1, "saved search should be retained");
    assert(
      savedSearches.body.saved_searches[0].query.destination === "HND",
      "saved search destination mismatch"
    );

    const logout = await jsonRequest(port, "POST", "/auth/logout");
    assert(logout.status === 200, `logout failed: ${JSON.stringify(logout)}`);
    assert(logout.body.authenticated === false, "logout should clear auth state");
  } finally {
    await stopServer(server);
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
