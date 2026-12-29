async function waitForListeningPort(server) {
  const deadline = Date.now() + 10000;
  while (Date.now() < deadline) {
    const match = server.logs().match(/api listening on :(\d+)/);
    if (match) {
      return Number(match[1]);
    }
    if (server.child.exitCode !== null) {
      throw new Error(`server exited before listen: ${server.logs()}`);
    }
    await sleep(25);
  }
  throw new Error(`server did not report a listening port: ${server.logs()}`);
}
