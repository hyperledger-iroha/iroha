function assertThrows(fn, expectedMessage) {
  try {
    fn();
  } catch (error) {
    if (String(error?.message ?? error).includes(expectedMessage)) {
      return;
    }
    throw new Error(`unexpected error: ${error?.stack ?? String(error)}`);
  }
  throw new Error(`expected error containing: ${expectedMessage}`);
}
