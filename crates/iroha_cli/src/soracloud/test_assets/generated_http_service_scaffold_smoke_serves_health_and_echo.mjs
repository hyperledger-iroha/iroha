import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";

const SERVER_PATH = __SERVER_PATH__;
const APP_DATA_DIR = __APP_DATA_DIR__;

__NODE_SNIPPET_2__

__NODE_SNIPPET_0__

function startServer(port) {
  const child = spawn(process.execPath, [SERVER_PATH], {
    env: {
      ...process.env,
      PORT: String(port),
      SORACLOUD_HTTP_PORT: String(port),
      SORACLOUD_LEASE_VOLUME_APP_DATA_DIR: APP_DATA_DIR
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

    const health = await jsonRequest(port, "GET", "/health");
    assert(health.status === 200, `health failed: ${JSON.stringify(health)}`);
    assert(health.body.lease_volumes.app_data === APP_DATA_DIR, "health must expose app_data lease path");

    const echo = await jsonRequest(port, "POST", "/echo", { message: "hello" });
    assert(echo.status === 200, `echo failed: ${JSON.stringify(echo)}`);
    assert(echo.body.body.message === "hello", "echo body must round-trip request JSON");
    assert(fs.existsSync(`${APP_DATA_DIR}/last-echo.json`), "echo must persist its last payload");
  } finally {
    await stopServer(server);
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
