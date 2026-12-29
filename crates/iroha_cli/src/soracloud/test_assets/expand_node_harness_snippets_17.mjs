function jsonReq(body, headers = { host: "clinic.test" }) {
  const encoded = Buffer.from(JSON.stringify(body), "utf8");
  return {
    headers,
    [Symbol.asyncIterator]: async function* () {
      yield encoded;
    }
  };
}
