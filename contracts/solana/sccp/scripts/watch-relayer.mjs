#!/usr/bin/env node
// Says if the relayer stands still, or if a part of it has failed for too long (specs/sccp_solana.md §5.4). It only reads.
//
//   watch-relayer.mjs <status.json of the relayer>
//
// It ends with 0 if all is well, 21 if something fails without which returns stop after 72 hours, and 22 if only transfers wait. Every
// other end means that the look itself does not work. A task that never worked has no time in the status, and a restart
// forgets the last one. So this script keeps the times in STATE_DIRECTORY, and the time of its look for the daily sign of life.
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const MINUTE = 60_000
/** Minutes after which a relayer that writes nothing stands still, and after which Taira should have the validators of the next epoch. */
const SILENT = 30, MISSING = 120
/** Minutes that a task may go without a success. `boundary` can fail for longer for good reasons, and an alarm for it would say nothing. */
const TASKS = { validators: 120, handover: 120, outbound: 120, inbound: 120, purse: 120, generations: 24 * 60 }
/** The tasks without which Taira loses the validators of Solana. */
const VITAL = ['validators', 'handover']
/** Failures of one transfer, about an hour and a half of them. The task goes on and counts as working. A refusal is no failure: it can have good reasons. */
const TRIES = 12
/** Minutes after which a transfer has waited too long because the bridge changes faster than a proof of its state can be used. */
const PASSED = 30
/** Part of the XOR of a day after which somebody should know, before claims and refunds stop until the next day. */
const SPENT = 3 / 4

const now = Date.now(), minutes = since => Math.round((now - since) / MINUTE), directory = process.env.STATE_DIRECTORY
const saved = name => { try { return JSON.parse(readFileSync(join(directory, name), 'utf8')) } catch { return {} } }

const { time, tasks, missingOnTaira: missing, spendable, claims, held, messages, burns } = JSON.parse(readFileSync(process.argv[2], 'utf8')), vital = [], warnings = []
if (!(minutes(Date.parse(time)) < SILENT)) vital.push(`the relayer has written nothing for ${minutes(Date.parse(time))} minutes`)
if (missing && !(minutes(Date.parse(missing.since)) < MISSING)) vital.push(`Taira lacks the validators of Solana's epoch ${missing.epoch} for ${minutes(Date.parse(missing.since))} minutes. After 72 hours returns stop`)
if (typeof spendable === 'number' && spendable <= 0) warnings.push('the fee money of the relayer is low')
if (typeof claims?.xor !== 'number') warnings.push(`nobody knows the XOR of the relayer on Taira: ${tasks?.purse?.error ?? 'no error is known'}`)
else if (claims.xor < claims.low) warnings.push(`the relayer holds only ${claims.xor} XOR on Taira`)
if (claims?.spent >= SPENT * claims?.limit) warnings.push(`the relayer has paid ${Number(claims.spent.toFixed(6))} of the ${claims.limit} XOR that it may pay on Taira today`)
const worked = directory ? saved('worked.json') : {}
for (const [name, limit] of Object.entries(TASKS)) {
  // A task that nobody has seen working counts from the first look, or without a directory from the beginning of time.
  const known = [worked[name], Date.parse(tasks?.[name]?.ok)].filter(time => time <= now)
  worked[name] = known.length ? Math.max(...known) : directory ? now : 0
  if (minutes(worked[name]) >= limit) (VITAL.includes(name) ? vital : warnings).push(`"${name}" has not worked for ${worked[name] ? `${minutes(worked[name])} minutes` : 'as long as the relayer runs'}: ${tasks?.[name]?.error ?? 'no error is known'}`)
}
const open = [...Object.entries(messages ?? {}).map(([nonce, job]) => [`message ${nonce}`, job]), ...(burns ?? []).map(burn => [`burn ${burn.id}`, burn])]
const stuck = open.filter(([, job]) => job.tries >= TRIES), slow = open.filter(([, job]) => job.passed && !(minutes(job.passed) < PASSED))
if (slow.length) warnings.push(`${slow.length} transfers wait because the bridge changes faster than the relayer can prove its state, for example ${slow[0][0]} for ${minutes(slow[0][1].passed)} minutes: ${slow[0][1].error}`)
for (const [kind, why] of Object.entries(held ?? {})) if (why) warnings.push(`${kind === 'refunds' ? kind : `${kind} transfers`} wait: ${why}`)
if (stuck.length) warnings.push(`${stuck.length} transfers fail again and again, for example ${stuck[0][0]}: ${stuck[0][1].error}`)
const found = [...vital, ...warnings]
console.log(found.length ? found.map(warning => `WARNING: ${warning}`).join('\n') : `${new Date(now).toISOString()}: the relayer works`)
process.exitCode = vital.length ? 21 : warnings.length ? 22 : 0
// This comes last, because a full disk must not hide what the look has found.
if (directory) {
  try {
    writeFileSync(join(directory, 'worked.json'), JSON.stringify(worked))
    writeFileSync(join(directory, 'looked'), String(now))
  } catch (error) {
    console.error(`WARNING: this look cannot be noted: ${error.message}`)
    process.exitCode ||= 23
  }
}
