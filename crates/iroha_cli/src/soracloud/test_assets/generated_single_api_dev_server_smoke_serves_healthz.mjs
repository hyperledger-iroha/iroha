import { spawn } from "node:child_process";
import net from "node:net";

const SERVER_PATH = __SERVER_PATH__;

__NODE_SNIPPET_2__

__NODE_SNIPPET_0__

function startServer(port) {
  const child = spawn(process.execPath, [SERVER_PATH], {
    env: {
      ...process.env,
      PORT: String(port),
      SORACLOUD_HTTP_PORT: String(port)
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

async function waitForHealth(port) {
  for (let attempt = 0; attempt < 160; attempt += 1) {
    try {
      const response = await fetch(`http://127.0.0.1:${port}/api/healthz`);
      if (response.status === 200) {
        return;
      }
    } catch {
      // keep retrying while process boots
    }
    await sleep(25);
  }
  throw new Error(`server failed healthcheck on port ${port}`);
}

async function main() {
  let server = null;
  try {
    const port = await freePort();
    server = startServer(port);
    await waitForHealth(port);

    const response = await fetch(`http://127.0.0.1:${port}/api/healthz`);
    const payload = await response.json();
    assert(response.status === 200, `healthz failed: ${JSON.stringify(payload)}`);
    assert(payload.route === "/api/healthz", "healthz route mismatch");
    assert(payload.runtime === "local_dev_shim", "healthz runtime mismatch");
  } finally {
    await stopServer(server);
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
