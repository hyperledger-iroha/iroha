async function stopServer(server) {
  if (!server || !server.child || childExited(server.child)) {
    return;
  }
  server.child.kill("SIGTERM");
  await waitForExit(server.child, 800);
  if (!childExited(server.child)) {
    server.child.kill("SIGKILL");
    await waitForExit(server.child, 1500);
  }
}
