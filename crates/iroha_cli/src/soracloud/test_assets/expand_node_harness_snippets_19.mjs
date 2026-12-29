function childExited(child) {
  return child.exitCode !== null || child.signalCode !== null;
}
