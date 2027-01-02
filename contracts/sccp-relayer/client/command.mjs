// The commands of `iroha sccp` for a bridge whose other chain the command reaches itself, which is every one but Solana's.
import { lastState, Taira } from '../../solana/sccp/client/taira.mjs'

/** What `committee-sync` remarks if the bridge has Taira's newest generation and its newest control. It says nothing else then. */
export const CURRENT = 'Destination committee and newest control are current.'

export class Command extends Taira {
  /**
   * Bring a bridge to Taira's newest generation, by up to 16 generations, or go on with the transaction that an earlier run signed.
   * `retry` lets it sign another one after a failure, and `again` lets it send the same bytes once more.
   * @returns the last `state` of a transaction, if there was one, and whether nothing is left to do according to `server`
   */
  async renew({ network, revision, key, wallet }, server, { retry = false, again = false } = {}) {
    const { stdout, stderr } = await this.proven('committee-sync', '--network', network, '--revision', revision, '--rpc-url', server, '--key-file', key,
      ...(isTon(network) ? ['--ton-wallet', wallet] : []), ...(retry ? ['--retry'] : []), ...(again ? ['--rebroadcast'] : []))
    return { state: lastState(stdout), current: `${stdout}${stderr}`.includes(CURRENT) }
  }

  /** Bring Taira's light client of a chain to its newest final block. */
  async advance(network) { await this.command(this.config, 'light-client', 'advance', '--network', network) }

  /** What the bridge shows, compared with the blocks of Taira. It reads the servers of the client file and signs nothing. */
  async look({ network, revision }) {
    const [report] = JSON.parse((await this.proven('monitor', '--network', network, '--revision', revision)).stdout)
    if (!report?.observation) throw Error(`iroha sccp monitor saw nothing: ${report?.warnings?.join(' ').slice(0, 500) || 'no reason is known'}`)
    return report
  }

  /** Prove a burn on Taira, or go on with the proof that an earlier run signed. */
  claim({ network, transaction, log }, retry) {
    return this.step('claim', retry, '--network', network, '--tx-hash', transaction, ...(log === undefined ? [] : ['--log-index', log]))
  }
}

export const isTon = network => network.startsWith('ton-')
