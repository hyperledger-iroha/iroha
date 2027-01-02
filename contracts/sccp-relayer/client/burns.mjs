// Finds the burns that Taira has to pay out (specs/sccp.md §4.12.2, §5.1.6 and §5.2.2). What a server says here is only a hint, and
// signs nothing: `iroha sccp claim` proves each burn from the blocks of its chain.
import { timed } from '../../solana/sccp/client/relay.mjs'
import { readAmount } from '../../solana/sccp/client/service.mjs'

/** `SccpTransferToTaira(bytes32 indexed messageId, address indexed sender, uint64 nonce, bytes payload)`. */
export const BURNED = '0x79ac1cc63262b80bfbf96e55b2d49d96bd82f018ce0192f7002168724c7d264b'
/** The first 32 bits of `sccp_transfer_to_taira`. */
const TRANSFER_TO_TAIRA = 0x53435454n
/** Blocks in one question, of which the first is about 33 hours of Ethereum. Each of the last three is what some public server allows without a key. */
const RANGES = [10_000, 1_000, 100, 50]
/** Transactions in one answer, and the pause between two questions, which the public API of TON asks for. */
const PAGE = 50, PACE = 1_100

/** One question to a server of Ethereum. No error names the server, because its address can hold a key. */
export async function ether(server, method, ...params) {
  const response = await timed(30_000)(server, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }) })
  const { result, error } = await response.json()
  if (result === undefined || result === null) throw Object.assign(Error(`${method}: ${error?.message?.slice(0, 200) ?? `the server answers ${response.status}`}`), { refused: Boolean(error) })
  return result
}

/** The burns at `contracts` in the final blocks of Ethereum from `from` on, as many as `server` lets one ask for, and the block to go on with. */
export async function etherBurns(server, contracts, from) {
  const left = Number((await ether(server, 'eth_getBlockByNumber', 'finalized', false)).number) - from + 1
  if (!(left > 0)) return { burns: [], next: from }
  const hex = number => `0x${number.toString(16)}`, ranges = [...new Set(RANGES.map(range => Math.min(range, left)))]
  let logs, last
  for (const range of ranges) {
    last = from + range - 1
    try {
      logs = await ether(server, 'eth_getLogs', { address: contracts, topics: [BURNED], fromBlock: hex(from), toBlock: hex(last) })
      break
    } catch (error) { if (!error.refused || range === ranges.at(-1)) throw error }
  }
  const burns = logs.map(readLog).filter(burn => burn && contracts.includes(burn.contract))
  // The command counts the logs of one transaction, and the server those of the whole block.
  for (const burn of burns) burn.log -= Number((await ether(server, 'eth_getTransactionReceipt', burn.transaction)).logs[0].logIndex)
  return { burns, next: last + 1 }
}

/** What a log says about a burn, or null if it is none. */
function readLog({ address, topics, data, transactionHash, blockNumber, logIndex }) {
  const bytes = Buffer.from(data.slice(2), 'hex')
  if (topics[0] !== BURNED || !/^0x[0-9a-f]{64}$/.test(transactionHash) || bytes.length < 96) return null
  const payload = bytes.subarray(96, 96 + Number(bytes.readBigUInt64BE(88)))
  if (payload.length < 53) return null
  return { id: topics[1].slice(2), contract: address.toLowerCase(), transaction: transactionHash, log: Number(logIndex), amount: String(readAmount(payload)), order: Number(blockNumber) * 1e5 + Number(logIndex) }
}

/**
 * The burns in the transactions of `minter` that are newer than the one with the logical time `seen`, and the newest logical time.
 * `api` answers from the newest transaction back, so everything is read before `seen` moves.
 */
export async function tonBurns(api, minter, seen, pause = PACE) {
  const burns = []
  let newest = seen
  for (let at = null; ;) {
    const query = new URLSearchParams({ address: minter, limit: PAGE, archival: 'true', ...(at && { lt: at.lt, hash: at.hash }) })
    const response = await timed(30_000)(`${api}/getTransactions?${query}`), { ok, result } = await response.json().catch(() => ({}))
    if (!ok || !Array.isArray(result)) throw Error(`the API of TON answers ${response.status} for transactions`)
    const older = result.filter(({ transaction_id: { lt } }) => !at || BigInt(lt) < BigInt(at.lt)) // A page begins with the end of the last one.
    for (const { transaction_id: { lt, hash }, out_msgs: messages = [] } of older) {
      if (BigInt(lt) <= BigInt(seen)) return { burns, next: newest }
      if (BigInt(lt) > BigInt(newest)) newest = lt
      const event = messages[0]?.destination ? null : readEvent(messages[0]?.msg_data?.body) // The command reads the first message, too.
      if (event) burns.push({ ...event, transaction: `${lt}:${Buffer.from(hash, 'base64').toString('hex')}`, order: Number(lt) })
    }
    if (!older.length) return { burns, next: newest }
    at = older.at(-1).transaction_id
    await new Promise(resolve => setTimeout(resolve, pause))
  }
}

/** The message ID and the amount in the event `sccp_transfer_to_taira`, or null if `body`, a bag of cells in base64, is something else. */
export function readEvent(body) {
  const bits = rootCell(Buffer.from(body ?? '', 'base64'))
  if (!bits) return null
  const field = (at, length) => (bits.value >> BigInt(bits.length - at - length)) & ((1n << BigInt(length)) - 1n)
  // op 32, message ID 256, nonce 64, sender 267, and an amount whose first 4 bits are its length in bytes
  if (bits.length < 623 || field(0, 32) !== TRANSFER_TO_TAIRA) return null
  const length = 8 * Number(field(619, 4))
  if (bits.length < 623 + length) return null
  return { id: field(32, 256).toString(16).padStart(64, '0'), amount: String(field(623, length)) }
}

/** The bits of the first root of a bag of cells, or null if it is none. */
function rootCell(bytes) {
  if (bytes.length < 6 || bytes.readUInt32BE(0) !== 0xb5ee9c72) return null
  const size = bytes[4] & 7, width = bytes[5], at = 6
  if (!size || size > 4 || !width || width > 8 || bytes.length < at + 4 * size + width) return null
  const cells = bytes.readUIntBE(at, size), roots = bytes.readUIntBE(at + size, size), root = bytes.readUIntBE(at + 3 * size + width, size)
  let cell = at + (3 + roots) * size + width + (bytes[4] & 0x80 ? cells * width : 0)
  for (let i = 0; cell + 2 <= bytes.length; i++) {
    const [first, second] = bytes.subarray(cell), length = Math.ceil(second / 2)
    if (first & 0x10) return null // A cell that carries hashes is part of a proof, never of a message.
    const data = bytes.subarray(cell + 2, cell + 2 + length)
    if (i === root) {
      if (data.length < length || !length) return null
      const value = BigInt(`0x${data.toString('hex')}`)
      if (second % 2 === 0) return { value, length: 8 * length }
      const marker = data[length - 1] & -data[length - 1] // The last 1 ends a cell whose bits do not fill its last byte.
      if (!marker) return null
      const unused = Math.log2(marker) + 1
      return { value: value >> BigInt(unused), length: 8 * length - unused }
    }
    cell += 2 + length + (first & 7) * size
  }
  return null
}
