/** Shared session ID parsing for the browser journal and Node diagnostics. */

/** Return a byte source for the caller to copy, or null for unsupported input. */
export function sessionByteSource(value, label, ErrorType) {
  if (value instanceof Uint8Array) return value;
  if (ArrayBuffer.isView(value)) {
    return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  }
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (!Array.isArray(value) && (!value || typeof value.length !== "number")) return null;

  const bytes = Array.from(value);
  bytes.forEach((byte, index) => {
    if (!Number.isInteger(byte) || byte < 0 || byte > 0xff) {
      throw new ErrorType(`${label}[${index}] must be a byte`);
    }
  });
  return bytes;
}

/** Normalize either alphabet and omitted padding. Callers check the decoded bytes round-trip. */
export function paddedSessionBase64(value) {
  const normalized = value.replace(/-/g, "+").replace(/_/g, "/");
  if (!/^[0-9A-Za-z+/]+={0,2}$/u.test(normalized)) return null;
  const remainder = normalized.length % 4;
  if (remainder === 0) return normalized;
  if (remainder === 1 || normalized.endsWith("=")) return null;
  return normalized + "=".repeat(4 - remainder);
}
