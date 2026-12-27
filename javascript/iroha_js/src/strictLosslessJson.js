const STRICT_JSON_MAX_DEPTH = 128;
const STRICT_JSON_MAX_NODES = 2_000_000;

/**
 * Serialize the integer-only JSON profile without rounding bigint values.
 *
 * Native `JSON.stringify` rejects bigint and cannot represent integer tokens
 * above `Number.MAX_SAFE_INTEGER`. This writer emits bigint as a raw canonical
 * integer token, accepts only safe integer `number` values, rejects accessors,
 * symbols, sparse arrays, cycles, and unsupported object prototypes, and uses
 * the same Unicode scalar policy and structural budgets as the lossless decoder.
 *
 * @param {unknown} value JSON-compatible value containing integer numbers.
 * @param {string} context human-readable error context.
 * @returns {string} lossless JSON text.
 */
export function stringifyStrictLosslessIntegerJson(value, context) {
  return stringifyStrictLosslessJsonValue(value, context, []);
}

/**
 * Serialize exact integer tokens while admitting finite JSON floats only inside
 * named metadata subtrees. This is the writer for {@link parseStrictLosslessJson}.
 * An integer outside the safe `number` range must be a bigint everywhere.
 */
export function stringifyStrictLosslessJson(value, context, { floatingPointPaths = [] } = {}) {
  assertFloatingPointPaths(floatingPointPaths);
  return stringifyStrictLosslessJsonValue(value, context, floatingPointPaths);
}

function assertFloatingPointPaths(floatingPointPaths) {
  if (!Array.isArray(floatingPointPaths) || floatingPointPaths.some(
    (path) => !Array.isArray(path) || path.length === 0
      || path.some((key) => typeof key !== "string"),
  )) {
    throw new TypeError("floatingPointPaths must contain non-empty string paths");
  }
}

function insideFloatingPointPath(floatingPointPaths, path) {
  return floatingPointPaths.some(
    (prefix) => prefix.length <= path.length
      && prefix.every((key, index) => path[index] === key),
  );
}

function stringifyStrictLosslessJsonValue(value, context, floatingPointPaths) {
  if (typeof context !== "string" || context.length === 0) {
    throw new TypeError("strict lossless JSON context must be a non-empty string");
  }

  let nodes = 0;
  const keys = [];
  const ancestors = new Set();
  const fail = (path, message, ErrorType = TypeError) => {
    throw new ErrorType(`${context} cannot encode ${path}: ${message}`);
  };
  const consumeNode = (depth, path) => {
    nodes += 1;
    if (nodes > STRICT_JSON_MAX_NODES) {
      fail(path, `value exceeds the ${STRICT_JSON_MAX_NODES}-node limit`, RangeError);
    }
    if (depth > STRICT_JSON_MAX_DEPTH) {
      fail(path, `value exceeds the ${STRICT_JSON_MAX_DEPTH}-level nesting limit`, RangeError);
    }
  };
  const encodeString = (text, path) => {
    for (let index = 0; index < text.length; index += 1) {
      const codeUnit = text.charCodeAt(index);
      if (codeUnit >= 0xd800 && codeUnit <= 0xdbff) {
        const low = text.charCodeAt(index + 1);
        if (!(low >= 0xdc00 && low <= 0xdfff)) {
          fail(path, "strings must contain only Unicode scalar values");
        }
        index += 1;
      } else if (codeUnit >= 0xdc00 && codeUnit <= 0xdfff) {
        fail(path, "strings must contain only Unicode scalar values");
      }
    }
    return JSON.stringify(text);
  };

  const encode = (current, depth, path) => {
    consumeNode(depth, path);
    if (current === null) return "null";
    switch (typeof current) {
      case "string":
        return encodeString(current, path);
      case "boolean":
        return current ? "true" : "false";
      case "number":
        if (floatingPointPaths.length !== 0 && insideFloatingPointPath(floatingPointPaths, keys)) {
          if (!Number.isFinite(current) || (Number.isInteger(current) && !Number.isSafeInteger(current))) {
            fail(path, "number values must be finite and integers must be safe");
          }
          return JSON.stringify(current);
        }
        if (!Number.isSafeInteger(current) || Object.is(current, -0)) {
          fail(path, "number values must be canonical safe integers");
        }
        return current.toString(10);
      case "bigint":
        return current.toString(10);
      case "object": {
        if (ancestors.has(current)) fail(path, "cyclic values are forbidden");
        const prototype = Object.getPrototypeOf(current);
        if (!Array.isArray(current) && prototype !== Object.prototype && prototype !== null) {
          fail(path, "objects must have the default or null prototype");
        }
        ancestors.add(current);
        try {
          if (Array.isArray(current)) {
            const items = [];
            for (let index = 0; index < current.length; index += 1) {
              const descriptor = Object.getOwnPropertyDescriptor(current, index);
              if (!descriptor) {
                fail(`${path}[${index}]`, "sparse arrays are forbidden");
              }
              if (!("value" in descriptor)) {
                fail(`${path}[${index}]`, "accessor properties are forbidden");
              }
              keys.push(index);
              items.push(encode(descriptor.value, depth + 1, `${path}[${index}]`));
              keys.pop();
            }
            return `[${items.join(",")}]`;
          }

          const fields = [];
          for (const key of Reflect.ownKeys(current)) {
            const descriptor = Object.getOwnPropertyDescriptor(current, key);
            if (!descriptor?.enumerable) continue;
            if (typeof key !== "string") {
              fail(path, "enumerable symbol keys are forbidden");
            }
            if (!("value" in descriptor)) {
              fail(`${path}.${key}`, "accessor properties are forbidden");
            }
            keys.push(key);
            fields.push(
              `${encodeString(key, path)}:${encode(descriptor.value, depth + 1, `${path}.${key}`)}`,
            );
            keys.pop();
          }
          return `{${fields.join(",")}}`;
        } finally {
          ancestors.delete(current);
        }
      }
      default:
        fail(path, `unsupported ${typeof current} value`);
    }
  };

  return encode(value, 0, "root");
}

/**
 * Parse the integer-only JSON profile emitted by typed Torii endpoints.
 *
 * Native `JSON.parse` rounds integer tokens beyond `Number.MAX_SAFE_INTEGER`
 * and silently keeps only the last occurrence of a duplicate object key. This
 * decoder preserves unsafe integer tokens as `bigint`, rejects duplicate keys,
 * and accepts no non-canonical numeric spelling or malformed Unicode scalar.
 *
 * @param {string} text raw UTF-8-decoded JSON text.
 * @param {string} context human-readable error context.
 * @returns {unknown} the losslessly decoded JSON value.
 */
export function parseStrictLosslessIntegerJson(text, context) {
  return parseStrictLosslessJsonValue(text, context, []);
}

const OUTSIDE_BASE64_ALPHABET = /[^A-Za-z0-9+/]/u;

/**
 * Whether text holds only the standard base64 alphabet and at most two trailing "=" characters.
 *
 * Do not write this as `/^[A-Za-z0-9+/]*={0,2}$/u`. That pattern keeps backtracking state for every
 * character, and V8 12 (Node 22) throws RangeError on 8 MiB of text it stores as two-byte. Every
 * string read from a response that also holds an I105 account address is stored that way.
 *
 * It lives beside the JSON reader that returns such text, in a module every browser bundle that
 * needs the check already includes.
 */
export function isStandardBase64Text(text) {
  const end = text.search(OUTSIDE_BASE64_ALPHABET);
  if (end === -1) return true;
  const padding = text.slice(end);
  return padding === "=" || padding === "==";
}

/**
 * Require a selected top-level value to be a bounded JSON string when
 * present. The limit counts UTF-16 code units after JSON escape decoding.
 * The field still consumes a node and all other values use the usual limits.
 */
export function parseStrictIntegerJsonWithBoundedString(text, context, field, maximumLength) {
  if (typeof field !== "string" || !field || !Number.isSafeInteger(maximumLength) || maximumLength < 1) {
    throw new TypeError("bounded string requires a field name and a positive length limit");
  }
  return parseStrictLosslessJsonValue(text, context, [], { field, maximumLength });
}

/**
 * Preserve integer tokens while admitting finite JSON floats only inside named
 * metadata subtrees. Numeric spellings elsewhere remain canonical integers.
 */
export function parseStrictLosslessJson(text, context, { floatingPointPaths = [] } = {}) {
  assertFloatingPointPaths(floatingPointPaths);
  return parseStrictLosslessJsonValue(text, context, floatingPointPaths);
}

function parseStrictLosslessJsonValue(text, context, floatingPointPaths, boundedString = null) {
  if (typeof text !== "string") {
    throw new TypeError(`${context} JSON source must be a string`);
  }
  if (typeof context !== "string" || context.length === 0) {
    throw new TypeError("strict lossless JSON context must be a non-empty string");
  }

  let index = 0;
  let nodes = 0;
  const path = floatingPointPaths.length === 0 ? null : [];

  const fail = (message, ErrorType = TypeError) => {
    throw new ErrorType(`${context} contains invalid JSON at character ${index}: ${message}`);
  };
  const consumeNode = (depth) => {
    nodes += 1;
    if (nodes > STRICT_JSON_MAX_NODES) {
      fail(`value exceeds the ${STRICT_JSON_MAX_NODES}-node limit`, RangeError);
    }
    if (depth > STRICT_JSON_MAX_DEPTH) {
      fail(`value exceeds the ${STRICT_JSON_MAX_DEPTH}-level nesting limit`, RangeError);
    }
  };
  const skipWhitespace = () => {
    while (
      index < text.length
      && (
        text[index] === " "
        || text[index] === "\t"
        || text[index] === "\n"
        || text[index] === "\r"
      )
    ) {
      index += 1;
    }
  };
  const appendUnicodeCodeUnit = (result, codeUnit, escaped) => {
    if (codeUnit >= 0xd800 && codeUnit <= 0xdbff) {
      let low;
      if (escaped) {
        if (text.slice(index, index + 2) !== "\\u") {
          fail("high surrogate must be followed by an escaped low surrogate");
        }
        const lowHex = text.slice(index + 2, index + 6);
        if (!/^[0-9A-Fa-f]{4}$/u.test(lowHex)) {
          fail("invalid Unicode escape");
        }
        low = Number.parseInt(lowHex, 16);
        index += 6;
      } else {
        if (index >= text.length) fail("unterminated high surrogate");
        low = text.charCodeAt(index);
        index += 1;
      }
      if (low < 0xdc00 || low > 0xdfff) {
        fail("high surrogate must be followed by a low surrogate");
      }
      return result + String.fromCharCode(codeUnit, low);
    }
    if (codeUnit >= 0xdc00 && codeUnit <= 0xdfff) {
      fail("unpaired low surrogate");
    }
    return result + String.fromCharCode(codeUnit);
  };
  const parseString = (maximumLength = Infinity) => {
    if (text[index] !== "\"") fail("expected a string");
    index += 1;
    let result = "";
    while (index < text.length) {
      // Keep long unescaped spans as slices. In particular, a full proof
      // should not allocate a concatenated string for each base64 character.
      const start = index;
      while (index < text.length) {
        const unit = text.charCodeAt(index);
        if (unit < 0x20 || unit === 0x22 || unit === 0x5c || (unit >= 0xd800 && unit <= 0xdfff)) break;
        index += 1;
      }
      if (result.length + (index - start) > maximumLength) fail("string exceeds its limit", RangeError);
      if (index > start) result += text.slice(start, index);
      if (index === text.length) break;
      const character = text[index];
      if (character === "\"") {
        index += 1;
        return result;
      }
      if (character === "\\") {
        index += 1;
        if (index >= text.length) fail("unterminated string escape");
        const escaped = text[index];
        index += 1;
        switch (escaped) {
          case "\"":
          case "\\":
          case "/":
            result += escaped;
            break;
          case "b":
            result += "\b";
            break;
          case "f":
            result += "\f";
            break;
          case "n":
            result += "\n";
            break;
          case "r":
            result += "\r";
            break;
          case "t":
            result += "\t";
            break;
          case "u": {
            const hex = text.slice(index, index + 4);
            if (!/^[0-9A-Fa-f]{4}$/u.test(hex)) fail("invalid Unicode escape");
            const codeUnit = Number.parseInt(hex, 16);
            index += 4;
            result = appendUnicodeCodeUnit(result, codeUnit, true);
            break;
          }
          default:
            fail("invalid string escape");
        }
        continue;
      }
      const codeUnit = text.charCodeAt(index);
      if (codeUnit <= 0x1f) fail("unescaped control character in string");
      index += 1;
      result = appendUnicodeCodeUnit(result, codeUnit, false);
    }
    fail("unterminated string");
  };
  const parseInteger = () => {
    const allowFloatingPoint = path !== null && insideFloatingPointPath(floatingPointPaths, path);
    const start = index;
    if (text[index] === "-") index += 1;
    if (index >= text.length) fail("incomplete number");
    if (text[index] === "0") {
      index += 1;
      if (index < text.length && /[0-9]/u.test(text[index])) {
        fail("integer tokens must not contain leading zeroes");
      }
    } else if (/[1-9]/u.test(text[index])) {
      do {
        index += 1;
      } while (index < text.length && /[0-9]/u.test(text[index]));
    } else {
      fail("invalid integer token");
    }
    if (index < text.length && /[.eE]/u.test(text[index])) {
      if (!allowFloatingPoint) fail("numeric tokens must be canonical integers");
      if (text[index] === ".") {
        index += 1;
        const digits = index;
        while (index < text.length && /[0-9]/u.test(text[index])) index += 1;
        if (index === digits) fail("fraction must contain digits");
      }
      if (index < text.length && /[eE]/u.test(text[index])) {
        index += 1;
        if (/[+-]/u.test(text[index] ?? "")) index += 1;
        const digits = index;
        while (index < text.length && /[0-9]/u.test(text[index])) index += 1;
        if (index === digits) fail("exponent must contain digits");
      }
      const number = Number(text.slice(start, index));
      if (!Number.isFinite(number)) fail("floating-point values must be finite");
      return number;
    }
    const token = text.slice(start, index);
    if (token === "-0") {
      if (allowFloatingPoint) return -0;
      fail(
        "numeric tokens must be canonical integers; negative zero is forbidden because zero must be an unsigned integer token",
      );
    }
    let integer;
    try {
      integer = BigInt(token);
    } catch {
      fail("invalid integer token");
    }
    if (
      integer >= BigInt(Number.MIN_SAFE_INTEGER)
      && integer <= BigInt(Number.MAX_SAFE_INTEGER)
    ) {
      return Number(integer);
    }
    return integer;
  };
  const parseValue = (depth, stringLimit) => {
    consumeNode(depth);
    skipWhitespace();
    if (index >= text.length) fail("unexpected end of input");
    if (stringLimit !== undefined) return parseString(stringLimit);
    switch (text[index]) {
      case "{": {
        index += 1;
        const record = Object.create(null);
        const keys = new Set();
        skipWhitespace();
        if (text[index] === "}") {
          index += 1;
          return record;
        }
        while (true) {
          skipWhitespace();
          const key = parseString();
          if (keys.has(key)) fail(`duplicate object key ${JSON.stringify(key)}`);
          keys.add(key);
          skipWhitespace();
          if (text[index] !== ":") fail("expected ':' after object key");
          index += 1;
          if (path !== null) path.push(key);
          const limit = depth === 0 && boundedString?.field === key
            ? boundedString.maximumLength
            : undefined;
          const value = parseValue(depth + 1, limit);
          if (path !== null) path.pop();
          Object.defineProperty(record, key, {
            value,
            enumerable: true,
            writable: true,
            configurable: true,
          });
          skipWhitespace();
          if (text[index] === "}") {
            index += 1;
            return record;
          }
          if (text[index] !== ",") fail("expected ',' or '}' in object");
          index += 1;
        }
      }
      case "[": {
        index += 1;
        const values = [];
        skipWhitespace();
        if (text[index] === "]") {
          index += 1;
          return values;
        }
        while (true) {
          if (path !== null) path.push(values.length);
          values.push(parseValue(depth + 1));
          if (path !== null) path.pop();
          skipWhitespace();
          if (text[index] === "]") {
            index += 1;
            return values;
          }
          if (text[index] !== ",") fail("expected ',' or ']' in array");
          index += 1;
        }
      }
      case "\"":
        return parseString();
      case "t":
        if (text.slice(index, index + 4) !== "true") fail("invalid literal");
        index += 4;
        return true;
      case "f":
        if (text.slice(index, index + 5) !== "false") fail("invalid literal");
        index += 5;
        return false;
      case "n":
        if (text.slice(index, index + 4) !== "null") fail("invalid literal");
        index += 4;
        return null;
      default:
        if (text[index] === "-" || /[0-9]/u.test(text[index])) return parseInteger();
        fail("unexpected token");
    }
  };

  skipWhitespace();
  const parsed = parseValue(0);
  skipWhitespace();
  if (index !== text.length) fail("trailing input");
  return parsed;
}
