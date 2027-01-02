// The hint that `SubmitCheckpoint` needs: two square roots and one inverse of hash-to-G2 (RFC 9380).
//
// Computing them on chain does not fit in a transaction, checking them does. The program checks
// each by multiplication, so a wrong hint fails and never selects another point.
import { createHash } from 'node:crypto'

const P = 0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaabn
const DST = Buffer.from('BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_\x2b', 'latin1')
export const HINT_BYTES = 288

const mod = a => ((a % P) + P) % P
const sha = (...parts) => { const h = createHash('sha256'); for (const p of parts) h.update(p); return h.digest() }

// Elements of Fp2 are pairs `c0 + c1 I` with `I^2 = -1`.
const ONE = [1n, 0n]
const add = (a, b) => [mod(a[0] + b[0]), mod(a[1] + b[1])]
const neg = a => [mod(-a[0]), mod(-a[1])]
const mul = (a, b) => [mod(a[0] * b[0] - a[1] * b[1]), mod(a[0] * b[1] + a[1] * b[0])]
const same = (a, b) => a[0] === b[0] && a[1] === b[1]
const zero = a => a[0] === 0n && a[1] === 0n
const product = (...factors) => factors.reduce(mul)
function power(base, exponent) {
  let out = ONE
  for (let e = exponent, b = base; e > 0n; e >>= 1n, b = mul(b, b)) if (e & 1n) out = mul(out, b)
  return out
}
const invert = a => mul([a[0], mod(-a[1])], power([mod(a[0] * a[0] + a[1] * a[1]), 0n], P - 2n))
function sqrt(a) {
  const a1 = power(a, (P - 3n) / 4n), x0 = mul(a1, a), alpha = mul(a1, x0)
  const root = same(alpha, neg(ONE)) ? [mod(-x0[1]), x0[0]] : mul(power(add(alpha, ONE), (P - 1n) / 2n), x0)
  return same(mul(root, root), a) ? root : null
}

// The curve 3-isogenous to the twist, and the denominators of the isogeny (RFC 9380, E.3).
const A = [0n, 240n], B = [1012n, 1012n], Z = [mod(-2n), mod(-1n)]
const X_DEN = [[0n, mod(-72n)], [12n, mod(-12n)]]
const Y_DEN = [[mod(-432n), mod(-432n)], [0n, mod(-216n)], [18n, mod(-18n)]]

function field(message) {
  const b0 = sha(Buffer.alloc(64), message, Buffer.from([1, 0, 0]), DST), blocks = []
  for (let i = 1, last = Buffer.alloc(32); i <= 8; i++) blocks.push(last = sha(last.map((x, at) => x ^ b0[at]), Buffer.from([i]), DST))
  const wide = Buffer.concat(blocks)
  const element = i => mod(BigInt('0x' + wide.subarray(64 * i, 64 * i + 64).toString('hex')))
  return [[element(0), element(1)], [element(2), element(3)]]
}

/** The root for one field element, and the denominator of its point on the twist. */
function half(u) {
  const zu2 = product(Z, u, u), tv = add(mul(zu2, zu2), zu2)
  if (zero(tv)) throw Error('an exceptional message')
  const n1 = neg(mul(B, add(tv, ONE))), d = mul(A, tv), d2 = mul(d, d), d3 = mul(d2, d)
  const g1 = add(add(product(n1, n1, n1), product(A, d2, n1)), mul(B, d3))
  if (zero(g1)) throw Error('an exceptional message')
  const inverse = invert(d3), first = sqrt(mul(g1, inverse))
  const root = first ?? sqrt(product(zu2, zu2, zu2, g1, inverse))
  const n = first ? n1 : mul(zu2, n1)
  const m = [d3, mul(n, d2), product(n, n, d), product(n, n, n)]
  const sum = coefficients => coefficients.map((k, i) => mul(k, m[i])).reduce(add)
  return { root, denominator: mul(add(sum(X_DEN), m[2]), add(sum(Y_DEN), m[3])) }
}

/** The 288-byte hint for a 32-byte signed message. */
export function hint(message) {
  if (message.length !== 32) throw RangeError('a signed message has 32 bytes')
  const [a, b] = field(message).map(half)
  const out = Buffer.alloc(HINT_BYTES)
  ;[a.root, b.root, invert(mul(a.denominator, b.denominator))].flat().forEach((value, at) => {
    for (let i = 0; i < 48; i++) out[48 * at + i] = Number((value >> BigInt(8 * i)) & 0xffn)
  })
  return out
}

/** The message that Taira's committee signs for a header (specs/sccp.md §3.6 and §3.7). */
export function signedMessage(instance, qc, header) {
  const result = sha('iroha/sumeragi/result/v1', header, qc.subarray(80, 112))
  return sha('sumeragi/sig\x03', instance, qc.subarray(0, 40), header.subarray(48, 56), qc.subarray(40, 80), result)
}
