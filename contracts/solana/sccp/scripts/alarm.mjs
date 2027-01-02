#!/usr/bin/env node
// Tells a person that something is wrong with the bridge, or once a day that somebody still watches (specs/sccp_solana.md §5.3).
// The relayer of the bridges to TON and Ethereum Sepolia (contracts/sccp-relayer) uses it too.
//
//   alarm.mjs <name of the unit that failed> <file with the address>
//   alarm.mjs daily|relayer-daily <file with the address> <file with the time of the last look>...
//
// The file holds one https address that takes a POST: a topic of ntfy, or an incoming webhook of Slack, Discord or Telegram.
// The texts are fixed. They name no server, no key and no line of a log, because the address belongs to somebody else.
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const HOUR = 60 * 60_000
const [unit, file, ...looks] = process.argv.slice(2)
if (!/^[\w.-]+$/.test(unit ?? '')) throw Error('name the unit that failed')
const daily = unit === 'daily' || unit === 'relayer-daily', others = /^(sccp-)?relayer-/.test(unit)
// systemd 251 and newer tell how the unit ended. Without that, every problem of a unit is of one kind.
const kind = !daily && /^\w+$/.test(process.env.MONITOR_EXIT_STATUS ?? '') ? process.env.MONITOR_EXIT_STATUS : ''
const state = process.env.STATE_DIRECTORY && join(process.env.STATE_DIRECTORY, `${unit}${kind && `-${kind}`}.last`)

const freeze = 'If nobody can explain it at once, pause the route and freeze the light client first, and look afterwards (specs/sccp_solana.md §5.3).'
const texts = {
  'sccp-solana-gates': {
    '': `the look for changes of Solana reports a problem. ${freeze}`,
    21: `A FEATURE OF SOLANA IS NEW OR HAS BECOME ACTIVE. ${freeze}`,
    22: `much of the stake of Solana runs versions that nobody has read. ${freeze}`,
    other: 'the look for changes of Solana does not work, so nobody knows whether something changes.',
  },
  'sccp-solana-relayer-watch': {
    21: 'THE RELAYER STANDS STILL OR CANNOT RENEW THE VALIDATORS. No money is lost, but after 72 hours returns stop (specs/sccp_solana.md §5.4).',
    22: 'transfers wait, or the fee money of the relayer is low. No money is lost. This is said once a day at most.',
    other: 'the look at the relayer reports a problem or does not work, so nobody knows whether returns stop after 72 hours (specs/sccp_solana.md §5.4).',
  },
  'sccp-relayer-watch': {
    24: 'A BRIDGE ENDS FOR GOOD WITHIN 3 DAYS, HAS ENDED, OR SOMEBODY FORGED A CERTIFICATE. Somebody has to act today (specs/sccp.md §7.4).',
    21: 'A BRIDGE ENDS WITHIN 7 DAYS, AND NOBODY CAN SEND ANY MORE until somebody renews it (specs/sccp.md §7.4).',
    22: 'the relayer needs a person, for example because its fee money is low. No money is lost. This is said once a day at most.',
    other: 'the look at the relayer does not work, so nobody knows how long the bridges still live (specs/sccp.md §7.4).',
  },
  test: { other: 'this is a test of the alarm. All is well if you can read it.' },
}
texts['relayer-test'] = texts.test
/** How often one kind of problem of a unit is reported. A single transfer can stay stuck for long. */
const PAUSE = { 'sccp-solana-relayer-watch 22': 24 * HOUR, 'sccp-relayer-watch 22': 24 * HOUR, 'sccp-relayer-watch 21': 6 * HOUR }[`${unit} ${kind}`] ?? HOUR

function text() {
  const start = `${others ? 'TON and Sepolia bridges' : 'Solana bridge'} of the Taira test network: `
  if (!daily) return `${start}${texts[unit]?.[kind] ?? texts[unit]?.other ?? 'a unit reports a problem.'} Read it with: journalctl -u ${unit} -n 20`
  if (!looks.length) throw Error('name the files with the times of the last looks')
  const old = looks.some(look => !(Math.abs(Date.now() - Number(readFileSync(look, 'utf8') || NaN)) < HOUR))
  return old ? `${start}THE WATCH DOES NOT RUN. Somebody has to look at the server: systemctl list-timers` : `${start}the watch is running. If this message is missing for a day, somebody has to look at the server.`
}

function last() { try { return Number(readFileSync(state, 'utf8')) } catch { return 0 } }

const message = text(), age = state && !daily ? Date.now() - last() : Infinity
if (age >= 0 && age < PAUSE) console.log(`${unit} was reported ${Math.round(age / 60_000)} minutes ago`)
else {
  let address
  try { address = new URL(readFileSync(file, 'utf8').trim()) } catch { throw Error('the file with the address of the alarm is missing or holds no address') }
  if (address.protocol !== 'https:' && address.hostname !== '127.0.0.1') throw Error('the address of the alarm has to begin with https://')
  // ntfy shows the body as it is, and the others take a field of a JSON object.
  const field = { 'hooks.slack.com': 'text', 'api.telegram.org': 'text', 'discord.com': 'content' }[address.hostname]
  for (let i = 1; ; i++) {
    const answer = await fetch(address, {
      method: 'POST', signal: AbortSignal.timeout(20_000), redirect: 'error', ...(field ? { headers: { 'content-type': 'application/json' }, body: JSON.stringify({ [field]: message }) } : { body: message }),
    }).then(response => response.status, () => 'nothing')
    if (answer >= 200 && answer < 300) break
    // The address can hold a key, so no message names it.
    if (i === 3) throw Error(`the alarm was not sent: the address answers ${answer}`)
    await new Promise(done => setTimeout(done, 2_000 * i))
  }
  if (state) writeFileSync(state, String(Date.now()))
  console.log(`${unit} was reported`)
}
