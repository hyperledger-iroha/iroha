// Keeps the bridges to TON and Ethereum Sepolia alive without a person: it passes every new generation of Taira's validators on to
// them (specs/sccp.md §7.4). A bridge that gets none for 14 days ends for good, and after 7 days nobody can send any more.
// It also claims on Taira what users have burned on the other side and left behind. It never mints there.
//
// It holds fee money and no power. Losing its state costs nothing: the bridges and Taira say what is left to do.
import { DAY, refusal, Tasks } from '../../solana/sccp/client/tasks.mjs'
import { ether, etherBurns, tonBurns } from './burns.mjs'
import { timed } from '../../solana/sccp/client/relay.mjs'
import { isTon } from './command.mjs'

/** The bridges that this relayer knows, and the light client of Taira that each one needs. Two tokens on TON share theirs. */
export const LIGHT_CLIENTS = { 'ton-testnet': 'ton-testnet', 'ton-testnet-kusd': 'ton-testnet', 'ethereum-sepolia': 'ethereum-sepolia' }

/** Servers that have to say that nothing is left to do. One alone could hide it until the bridge has ended. */
export const AGREED = 2
/** Time after which a signed transaction that nobody has seen is sent again. The bytes are the same, so it cannot happen twice. */
const RESEND = 30 * 60_000
/** Time in which Ethereum makes a block final. */
const FINAL = 15 * 60_000
/** Runs that may pay for one bridge on one day. One run passes up to 16 generations on, so only a server that lies needs more. */
const RUNS = 12
/** Time in which the owner of a burn can claim it. Whoever comes second pays for nothing. */
const LEFT = 20 * 60_000
/** Least time between two moves of a light client for claims. */
const MOVE = 10 * 60_000
/** The most open claims that Taira has not looked at. A server that invents burns gets no further, and costs no fee. */
const OPEN = 1_000

export class Routes extends Tasks {
  /**
   * @param routes `{ network, revision, servers, key, wallet, low, from }` of each bridge; the address `wallet` pays, `low` is in units of its
   *   chain, and `from` is the block of Ethereum from which on there can be burns
   * @param taira a `Command`
   * @param torii the address of a Taira node
   * @param tonApi the address of an HTTP API of TON, for balances and burns
   * @param directory where the state is saved
   * @param limits `jobsPerDay` paid claims, the XOR that they may cost on one day as `xorPerDay`, `lowXor`, and `smallestClaim` in units
   */
  constructor({ routes, tonApi, ...options }) {
    super(options)
    Object.assign(this, { routes, tonApi, said: {}, balances: {}, moves: {} })
    this.state = this.load('state.json', { upkeep: { open: {} }, looks: {}, inbound: { open: {}, read: {} }, paid: { day: 0, inbound: 0, xorDay: 0, spent: 0 } })
  }

  // --- Upkeep -------------------------------------------------------------------------------------

  /** Renew every bridge once a day. One transaction of a wallet at a time, but no chain waits for another one. */
  async upkeep() {
    const wallets = Map.groupBy(this.routes, ({ key }) => key)
    await Promise.all([...wallets.values()].map(async routes => {
      for (const route of routes) {
        const job = this.state.upkeep.open[route.network] ??= {}
        if (this.stopped || this.since(job.ok ?? 0) < DAY) continue
        await this.step('upkeep', `upkeep of ${route.network}`, job, () => this.renew(route, job))
        this.save()
      }
    }))
  }

  /** One run for one bridge. The next one asks another server, so none can stand in the way for long. */
  async renew(route, job) {
    const { network, servers } = route, said = this.said[network] ??= { turn: 0, current: new Set() }
    const day = Math.floor(this.now() / DAY), server = said.turn++ % servers.length
    if (job.day !== day) Object.assign(job, { day, runs: 0 })
    if (job.runs >= RUNS) throw refusal(`${RUNS} transactions today have not brought the bridge to the newest generation. One of the servers may lie`)
    /** Whether a transaction is on its way and this was not done for so long. */
    const again = (name, pause) => job.sent !== undefined && this.since(job[name] ?? job.sent) >= pause && Boolean(job[name] = this.now())
    // Taira checks a transaction on Ethereum by a later block, and its nodes ask for one only every few days.
    if (!isTon(network) && again('moved', FINAL)) await this.taira.advance(network).catch(error => this.log(`light client of ${network}: ${error.message}`))
    const { state, current } = await this.taira.renew(route, servers[server], { retry: job.retry === true, again: again('resent', RESEND) }).catch(error => {
      // The address of a server can hold a key, and the log should say which one it was.
      error.message = `server ${server + 1}: ${error.message.replaceAll(servers[server], '…')}`
      throw error
    })
    delete job.passed
    if (!current) said.current.clear()
    // A transaction counts once, when it is sent or, if one run saw it all, when it is done.
    if (state && job.sent === undefined) job.runs++
    if (state === 'waiting') { job.sent ??= this.now(); return }
    if (state) for (const name of ['sent', 'moved', 'resent']) delete job[name]
    job.retry = state === 'failed'
    if (job.retry) throw refusal('the bridge refused the transaction')
    if (!current) return
    said.current.add(server)
    if (said.current.size < AGREED) return
    said.current.clear()
    for (const name of ['error', 'tries', 'refusals', 'until', 'runs', 'day']) delete job[name]
    job.ok = this.now()
    this.log(`${network} has Taira's newest generation`)
  }

  // --- Returns ------------------------------------------------------------------------------------

  /** Find new burns, and claim on Taira what their owners have left. The oldest goes first. */
  async returns() {
    const { open } = this.state.inbound
    this.begin('inbound')
    const failure = await this.find().then(() => null, error => error) // Known burns do not wait for a server that fails.
    const oldest = ([, a], [, b]) => a.found - b.found || a.order - b.order
    for (const [id, burn] of Object.entries(open).sort(oldest)) {
      if (this.stopped) break
      if (this.since(burn.found) < LEFT) continue
      const before = JSON.stringify(burn)
      if (await this.step('inbound', `burn ${id} on ${burn.network}`, burn, () => this.claim(id, burn))) delete open[id]
      if (!open[id] || JSON.stringify(burn) !== before) this.save()
    }
    if (failure) throw failure
  }

  /** Read the new burns of every bridge. Each server of Ethereum has its own place, so one that hides a burn hides nothing. */
  async find() {
    const { open, read } = this.state.inbound, registry = await this.read('registry'), failures = []
    const add = (network, burns) => {
      for (const { id, transaction, log, amount, order } of burns) {
        if (open[id]) continue
        // Tiny burns stay provable by their owners. They must not drain the relayer.
        if (BigInt(amount) < BigInt(this.limits.smallestClaim)) this.log(`burn ${id} of ${amount} units is below the smallest claim and is left to its owner`)
        else open[id] = { network, transaction, log, amount, order, found: this.now() }
      }
    }
    for (const { network, servers, from } of this.routes) {
      if (Object.values(open).filter(({ refusals }) => !refusals).length >= OPEN) throw Error(`${OPEN} burns are open, so nobody looks for more`)
      const of = registry.find(route => route.network.network.replaceAll('_', '-') === network)
      // A revision that was replaced still pays returns.
      const contracts = Object.values(of?.revisions ?? {}).filter(({ activation }) => !['staged', 'retired'].includes(activation.activation)).map(({ deployment }) => deployment.deployment)
      const places = read[network] ??= {}
      const sources = isTon(network)
        ? contracts.map(({ master_account: account }) => [`0:${plain(account)}`, (seen = '0') => tonBurns(this.tonApi, `0:${plain(account)}`, seen)])
        : contracts.length ? servers.map((server, i) => [String(i), (block = from) => etherBurns(server, contracts.map(({ address }) => `0x${plain(address)}`), block)])
          : [] // A question without an address would get the events of all contracts.
      for (const [place, look] of sources) {
        try {
          const { burns, next } = await look(places[place])
          add(network, burns)
          places[place] = next
          this.save()
        } catch (error) { failures.push(Error(`burns on ${network}${isTon(network) ? '' : `, server ${Number(place) + 1}`}: ${error.message}`)) }
      }
    }
    if (failures.length) throw failures[0]
  }

  /** Move one burn on. Returns whether nothing is left to do for it. */
  async claim(id, burn) {
    const { direction, detail } = await this.read(`messages/${id}`)
    const pending = direction === 'inbound' && detail.record.status
    if (pending && pending.status !== 'pending') { this.log(`Taira has ${pending.status} burn ${id}`); return true }
    if (this.tooFast.inbound || this.held.inbound || !await this.mayPay('inbound') || burn.refusals && this.halfSpent('inbound')) return false
    if (pending) return this.settle('inbound', burn, pending.detail, retry => this.taira.settle(id, retry))
    await this.follow(burn)
    await this.ask('inbound', burn, retry => this.taira.claim(burn, retry))
    // `ask` counts a transaction that Taira refused, and with it the next one.
    if (!burn.sent) { burn.sent = this.now(); this.pay('inbound') }
    return false // Taira says itself when the burn is claimed, also if somebody else was faster.
  }

  /** Bring Taira's light client past a burn. Its nodes move the one of Ethereum only every few days. */
  async follow({ network, found, tries }) {
    const chain = LIGHT_CLIENTS[network], { light_client: { head } } = await this.read(`light-clients/${chain}`)
    if (Number(head.last_progress_taira_ms) > found && !tries || this.since(this.moves[chain] ?? 0) < MOVE) return
    this.moves[chain] = this.now()
    await this.taira.advance(chain).catch(error => this.log(`light client of ${chain}: ${error.message}`))
  }

  /** The XOR that claims may still cost today. Nothing else costs any here. */
  funds() { return this.xorLeft() }

  async mayPay(direction) {
    const may = await super.mayPay(direction), { paid } = this.state
    if (paid.spent >= this.limits.xorPerDay) this.held[direction] = 'the claims of the day have cost too much'
    return may
  }

  // --- What the watch needs ------------------------------------------------------------------------

  /** Ask how long each bridge still lives, and whether somebody forged something. */
  async look() {
    const failures = []
    for (const { network, revision } of this.routes) {
      const seen = this.state.looks[network] ??= {}
      try {
        const { observation: { generation, until_ms: until, default_send_until_ms: sendUntil, equivocated, effective_pause: paused }, candidates, warnings } = await this.taira.look({ network, revision })
        Object.assign(seen, { ok: this.now(), generation, until: Number(until), sendUntil: Number(sendUntil), ended: equivocated, paused, forged: candidates.length > 0, warnings: warnings.map(line => line.slice(0, 300)), error: null })
      } catch (error) {
        seen.error = error.message.slice(0, 300)
        failures.push(Error(`${network}: ${error.message}`))
      }
      this.save()
    }
    if (failures.length) throw failures[0]
  }

  /** Read when Taira's light clients moved last, and what the wallets hold. */
  async purse() {
    const failures = [], or = work => work.catch(error => { failures.push(error) })
    for (const { network, servers, wallet } of this.routes) {
      const seen = this.balances[network] ??= {}
      await or(this.read(`light-clients/${LIGHT_CLIENTS[network]}`).then(({ light_client: { head, frozen } }) => Object.assign(seen, { moved: Number(head.last_progress_taira_ms), frozen: frozen !== null })))
      await or((isTon(network) ? this.tonBalance(wallet) : this.etherBalance(servers, wallet)).then(balance => Object.assign(seen, { balance })))
    }
    await or(this.funds())
    if (failures.length) throw failures[0]
  }

  async tonBalance(wallet) {
    const response = await timed(20_000)(`${this.tonApi}/getAddressBalance?address=${encodeURIComponent(wallet)}`)
    const { ok, result } = await response.json()
    if (!ok || !/^\d+$/.test(result)) throw Error(`the API of TON answers ${response.status} for a balance`)
    return Number(result) / 1e9
  }

  async etherBalance(servers, wallet) {
    const answers = await Promise.allSettled(servers.map(async server => Number(BigInt(await ether(server, 'eth_getBalance', wallet, 'latest'))) / 1e18))
    const known = answers.filter(({ status }) => status === 'fulfilled').map(({ value }) => value)
    if (!known.length) throw Error('no server of Ethereum tells the balance')
    return Math.min(...known) // A server that is behind or lies must not hide an empty wallet.
  }

  run(paces = { upkeep: 60, returns: 60, look: 3600, purse: 600 }) { return super.run(paces) }

  /** Write what an operator and the watch need to see. No address of a server gets into it. */
  async describe() {
    const { tasks, state, balances } = this, time = new Date(this.now()).toISOString(), burns = Object.values(state.inbound.open)
    /** What waits for a claim on a bridge, and since when the oldest does. */
    const waiting = network => {
      const own = burns.filter(burn => burn.network === network).sort((a, b) => a.found - b.found)
      return { open: own.length, since: own[0]?.found ?? null, passed: own.find(({ passed }) => passed)?.passed ?? null, error: own.find(({ error }) => error)?.error ?? null }
    }
    const { inbound: claims, held: xor = null, spent } = state.paid
    this.save('status.json', {
      time, tasks, claims: { today: claims, spent, xor, low: this.limits.lowXor, limit: this.limits.xorPerDay, held: this.held.inbound ?? null }, routes: Object.fromEntries(this.routes.map(({ network, revision, low }) => {
        const { ok, passed, tries, refusals, sent, error = null } = state.upkeep.open[network] ?? {}
        return [network, { revision, low, upkeep: { ok, passed, tries, refusals, sent, error }, look: state.looks[network] ?? {}, returns: waiting(network), ...balances[network] }]
      })),
    })
  }
}

/** The registry of Taira writes bytes in capital letters, and a bridge may put 0x before them. */
const plain = hex => hex.replace(/^0x/i, '').toLowerCase()
