function resCapture() {
  return {
    status: null,
    headers: {},
    body: "",
    writeHead(status, headers = {}) {
      this.status = status;
      this.headers = headers;
    },
    end(body = "") {
      this.body += body ?? "";
    },
    json() {
      return this.body.length > 0 ? JSON.parse(this.body) : null;
    }
  };
}
