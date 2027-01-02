// The Taira side of the relayer: claims and refunds through the `iroha` command, which builds each
// proof from Solana itself and checks Taira's state from the signed genesis.
import { execFile } from 'node:child_process'
import { readdirSync, rmSync } from 'node:fs'
import { readFile, rm } from 'node:fs/promises'
import { join } from 'node:path'
import { setTimeout as wait } from 'node:timers/promises'
import { promisify } from 'node:util'

const run = promisify(execFile)
/** One command. The proofs of an old burn take several transactions. */
const COMMAND = 10 * 60_000
/**
 * Every transfer of anybody changes the route, and every advance the light client. A command that reads such a value after
 * its cut was made refuses it (`CutPassed`), and only a newer cut helps. That is no fault, so it is run again at once this often.
 * An error about a transaction that is already on its way is never such a one.
 */
const PASSED = /^(?!.*the transaction was sent).*export a newer cut/s, NEWER_CUTS = 5
/**
 * A node can refuse the read of a block's proof with 500 and answer the same read a moment later. Then the same command runs again after
 * each of these pauses. An error about a transaction that is already on its way is never such a one: the next turn of its job looks it up.
 */
const UNREAD = /^(?!.*the transaction was sent).*sumeragi\.finality_proof\.read; status: 500 /s, READ_PAUSES = [1_000, 1_500, 2_000]
/** XOR, in which Taira takes its fees. Every Taira has the same one (`SCCP_TAIRA_XOR_ASSET_DEFINITION_ID_V1`), and not every one an alias for it. */
export const XOR = '6TEAJqbb8oEPmLncoNiMRbLEK6tw'
/** The file in `directory` with the keys that validators had when an epoch began (§5.4). */
export const NOTED_KEYS = 'noted-keys.json'

/** What became of the last transaction in the output of a journaled command: `confirmed`, `failed`, `waiting`, or nothing if there was none. */
export function lastState(text) {
  const [, last] = [...text.matchAll(/"state":\s*"(confirmed|superseded|failed|awaiting_reconciliation)"/g)].at(-1) ?? []
  return { confirmed: 'confirmed', superseded: 'confirmed', failed: 'failed', awaiting_reconciliation: 'waiting' }[last]
}

export class Taira {
  /**
   * @param iroha the command's path
   * @param config the client file of the account that pays the fees
   * @param exporter the client file of an account with `CanReadCertifiedOriginals`
   * @param genesis `signed_genesis`, `genesis_manifest`, `genesis_public_key`, `genesis_hash` and `world_schema_hash`
   * @param tlsRoot a DER certificate that vouches for the node of `exporter`, if the system does not trust it
   * @param torii the address of a Taira node
   * @param directory for the journal of the command, its short-lived cuts and the noted keys
   * @param network the profile of the cluster
   */
  constructor(options) {
    Object.assign(this, { cuts: 0, patience: COMMAND, pauses: READ_PAUSES }, options)
    this.genesis = Object.entries(options.genesis ?? {}).flatMap(([name, value]) => [`--${name.replaceAll('_', '-')}`, value])
  }

  /** Delete the cuts that a process left when it was killed. Each holds megabytes, and only one relayer uses the directory. */
  tidy() { for (const name of readdirSync(this.directory)) if (/^cut-\d+-\d+\.nrt/.test(name)) rmSync(join(this.directory, name), { force: true }) }

  /** What one command below `iroha sccp` wrote: its answer to `stdout`, and its remarks to `stderr`. */
  output(config, ...args) { return this.start(config, 'sccp', ...args) }

  /** Runs a command, and the same one again if it ended because Taira could not read a proof (`UNREAD`). */
  async start(config, ...args) {
    for (let tries = 0; ; tries++) {
      try { return await this.once(config, ...args) } catch (error) {
        if (!error.unread || tries === this.pauses.length) throw error
        await wait(this.pauses[tries])
        if (this.stopped) throw error
      }
    }
  }

  async once(config, ...args) {
    try {
      return await run(this.iroha, ['--config', config, '--fee-payer', 'authority', ...args.map(String)],
        { cwd: this.directory, maxBuffer: 64 << 20, timeout: this.patience })
    } catch (error) {
      // A message about a client file quotes its lines, and this one goes to a log.
      const text = (error.stderr || error.stdout || (error.killed ? '' : error.message)).replace(/^.*private_key.*$/gim, '(a line with a key)')
      const ended = error.killed ? `ended after ${this.patience / 60_000} minutes without a result. ` : ''
      // The whole text decides, because the log gets only its end.
      throw Object.assign(Error(`iroha ${args.slice(0, 2).join(' ')}: ${ended}${text.trim().slice(-600)}`), { passed: PASSED.test(text), unread: UNREAD.test(text) })
    }
  }

  async command(config, ...args) { return (await this.output(config, ...args)).stdout }

  /** The XOR of the relayer's account on Taira. */
  async held() {
    const { items } = JSON.parse((await this.start(this.config, 'ledger', 'asset', 'list', '--all')).stdout)
    return items.filter(({ asset }) => asset === XOR).reduce((sum, { quantity }) => sum + Number(quantity), 0)
  }

  /** Save a certified cut of Taira's state, run `use` with the arguments that name it, and delete it. */
  async certified(use) {
    const status = await fetch(`${this.torii}/status`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(20_000) })
    if (!status.ok) throw Error(`Taira answers ${status.status} for its height`)
    const { blocks } = await status.json(), file = join(this.directory, `cut-${process.pid}-${this.cuts++}.nrt`)
    try {
      const cut = JSON.parse(await this.command(this.exporter ?? this.config, 'export-cut', ...this.genesis, '--observed-height', blocks, '--output', file,
        ...(this.tlsRoot ? ['--tls-root', this.tlsRoot] : [])))
      return await use([...this.genesis, '--at-height', cut.at_height, '--world-snapshot', file])
    } finally { await rm(file, { force: true }) }
  }

  /**
   * Run a command with a new cut, and at once with a newer one if the bridge has moved on since (`PASSED`). An error with the
   * code `Passed` says that the bridge changed faster than the command could run.
   * @returns what the command wrote, as `output` does
   */
  async proven(name, ...args) {
    for (let left = NEWER_CUTS; ; left--) {
      try { return await this.certified(origin => this.output(this.config, name, ...origin, ...args)) } catch (error) {
        if (!error.passed) throw error
        if (!left || this.stopped) throw Object.assign(error, { code: 'Passed' })
      }
    }
  }

  /**
   * Run a journaled command once. It submits a transaction, or looks up the one that it submitted
   * before. A cut cannot prove a later transaction, so the first run ends with `waiting` and a later
   * one with `confirmed` or `failed`. Only `retry` lets it sign another one, and only after a failure.
   */
  async step(name, retry, ...args) { return lastState((await this.proven(name, ...args, ...(retry ? ['--retry'] : []))).stdout) ?? 'waiting' }

  /** The option that names the noted keys, if there are any. */
  async noted() {
    const file = join(this.directory, NOTED_KEYS), text = await readFile(file, 'utf8').catch(() => '[]')
    return text === '[]' ? [] : ['--solana-noted-keys', file]
  }

  async claim(locator, retry) { return this.step('claim', retry, '--network', this.network, '--tx-hash', locator, ...await this.noted()) }
  settle(id, retry) { return this.step('settle', retry, '--message-id', id) }
  /** Refund a message by the proof that it was voided, or without a locator settle one whose proof Taira has. */
  async refund(id, locator, retry) {
    return this.step('refund', retry, '--message-id', id, ...(locator ? ['--tx-hash', locator, ...await this.noted()] : []))
  }
  /** Hand over the next validators, by the spend that `locator` names or by those that the command finds itself. */
  async handOver(locator) {
    await this.command(this.config, 'light-client', 'advance', '--network', this.network, ...(locator ? ['--solana-locator', locator] : []), ...await this.noted())
  }
}
