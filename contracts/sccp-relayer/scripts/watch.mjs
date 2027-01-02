#!/usr/bin/env node
// Says how long each bridge to TON and Ethereum Sepolia still lives, and what is wrong with its relayer (specs/sccp.md §7.4). It only reads.
//
//   watch.mjs <status.json of the relayer>
//
// It ends with
//   0   if all is well,
//   24  if a bridge ends within 3 days, has ended, or somebody forged a certificate,
//   21  if a bridge ends within 7 days, so nobody can send any more, or if nobody has known for a day when it ends,
//   22  if something else needs a person, but not today.
// Every other end means that the look itself does not work. The end of a bridge counts down here, so it comes nearer also if
// the relayer has stopped or no server answers. STATE_DIRECTORY keeps since when that is unknown, and the time of this look for the daily sign of life.
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR
/** Days before the end of a bridge from which on it is urgent, and very urgent. New transfers stop at the first one. */
const URGENT = 7, LAST = 3
/** Time after which a relayer that writes nothing stands still, a bridge should have been renewed again, and somebody should have looked at it. */
const SILENT = 30 * MINUTE, RENEWED = 36 * HOUR, LOOKED = 6 * HOUR
/** Time after which Taira's light client should have moved. Its nodes move that of TON every hour, and that of Ethereum every three and a half days. After 14 days without it that one ends. */
const MOVED = network => network.startsWith('ton-') ? 12 * HOUR : 5 * DAY
/** Time after which a burn should have been claimed. The relayer leaves the first 20 minutes to its owner, and Ethereum needs its time. */
const CLAIMED = 2 * HOUR
/** Time after which a bridge that changes faster than the relayer can prove its state is worth a word. */
const PASSED = 30 * MINUTE
/** Part of the XOR of a day after which somebody should know, before the claims stop until the next day. */
const SPENT = 3 / 4

const now = Date.now(), directory = process.env.STATE_DIRECTORY
/** The time since `time`. One that is missing or lies in the future says nothing, so it counts as long ago. */
const since = time => time <= now ? now - time : Infinity
const ago = time => since(time) === Infinity ? 'never' : since(time) < 2 * DAY ? `${Math.round(since(time) / HOUR)} hours ago` : `${Math.floor(since(time) / DAY)} days ago`
const known = (() => { try { return JSON.parse(readFileSync(join(directory, 'known.json'), 'utf8')) } catch { return {} } })()

const { time, tasks, claims, routes } = JSON.parse(readFileSync(process.argv[2], 'utf8')), last = [], urgent = [], other = [], lines = []
if (since(Date.parse(time)) >= SILENT) other.push(`the relayer has written nothing since ${time}`)
if (claims.held) other.push(`no more claims: ${claims.held}`)
else if (claims.spent >= SPENT * claims.limit) other.push(`claims have cost ${Number(claims.spent.toFixed(6))} of the ${claims.limit} XOR that they may cost today`)
if (typeof claims.xor !== 'number') other.push(`nobody knows the XOR of the relayer on Taira: ${tasks?.purse?.error ?? 'no error is known'}`)
else if (claims.xor < claims.low) other.push(`the relayer holds only ${claims.xor} XOR on Taira`)
for (const [network, { upkeep, look, returns, moved, frozen, balance, low }] of Object.entries(routes)) {
  const days = (look.until - now) / DAY, left = `${Math.max(0, Math.floor(10 * days) / 10)} days left`
  if (look.ok) known[network] = now
  known[network] ??= directory ? now : 0
  if (look.ended) last.push(`${network} HAS ENDED: it saw two different blocks of Taira of the same height`)
  else if (look.forged) last.push(`${network}: SOMEBODY FORGED A CERTIFICATE of Taira`)
  else if (days <= 0) last.push(`${network} HAS ENDED, because nobody renewed it in time`)
  else if (days < LAST) last.push(`${network} ENDS FOR GOOD: ${left}`)
  else if (days < URGENT) urgent.push(`${network}: ${left}, and nobody can send any more`)
  else if (!(days > 0) && since(known[network]) >= DAY) urgent.push(`${network}: nobody has known for a day when it ends`)
  else if (!(days > 0)) other.push(`${network}: nobody knows yet when it ends`)
  if (since(upkeep.ok) >= RENEWED) other.push(`${network} was renewed ${ago(upkeep.ok)}: ${upkeep.error ?? 'no error is known'}`)
  if (upkeep.passed && since(upkeep.passed) >= PASSED) other.push(`${network} changes faster than the relayer can prove its state, since ${new Date(upkeep.passed).toISOString()}`)
  if (returns.since && since(returns.since) >= CLAIMED) other.push(`${network}: a burn waits for its claim since ${new Date(returns.since).toISOString()}: ${returns.error ?? 'no error is known'}`)
  if (returns.passed && since(returns.passed) >= PASSED) other.push(`${network}: Taira changes faster than the relayer can claim, since ${new Date(returns.passed).toISOString()}`)
  if (look.ok && since(look.ok) >= LOOKED) other.push(`${network} was looked at ${ago(look.ok)}: ${look.error ?? 'no error is known'}`)
  if (frozen) other.push(`${network}: Taira's light client is frozen`)
  else if (since(moved) >= MOVED(network)) other.push(`${network}: Taira's light client moved ${ago(moved)}`)
  if (typeof balance !== 'number') other.push(`${network}: nobody knows the balance of the fee wallet: ${tasks?.purse?.error ?? 'no error is known'}`)
  else if (balance < low) other.push(`${network}: the fee wallet holds only ${balance}`)
  lines.push(`${network}: ${days > 0 ? left : 'end unknown'}, renewed ${ago(upkeep.ok)}, light client moved ${ago(moved)}, ${returns.open ? `${returns.open} burns wait, the oldest since ${new Date(returns.since).toISOString()}` : 'no burn waits'}, fee wallet ${balance ?? 'unknown'}${look.paused ? ', paused' : ''}`)
}
lines.push(`claims today: ${claims.today}, for ${Number(claims.spent.toFixed(6))} XOR of ${claims.xor ?? 'an unknown amount'}`)
console.log([...lines, ...[...last, ...urgent, ...other].map(line => `WARNING: ${line}`)].join('\n'))
process.exitCode = last.length ? 24 : urgent.length ? 21 : other.length ? 22 : 0
// This comes last, because a full disk must not hide what the look has found.
if (directory) {
  try {
    writeFileSync(join(directory, 'known.json'), JSON.stringify(known))
    writeFileSync(join(directory, 'looked'), String(now))
  } catch (error) {
    console.error(`WARNING: this look cannot be noted: ${error.message}`)
    process.exitCode ||= 23
  }
}
