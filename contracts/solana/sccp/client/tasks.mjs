// What the unattended relayers of all bridges have in common: they save their state, run each task at its own pace, and
// give a step that fails its own pause (specs/sccp_solana.md §5.6).
import { readFileSync, renameSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { timed } from './relay.mjs'

export const DAY = 86_400_000
const FIRST_PAUSE = 15_000
/** The longest pause after a failure that costs nothing, such as a node that does not answer. */
const MAX_PAUSE = 10 * 60_000
/** The least pause after a command that the bridge was too fast for, and the time for which later transfers then let the oldest one go first. */
const PASSED_PAUSE = 5_000, OLDEST_FIRST = 30 * 60_000

/** The error of a step that a network has looked at and refused, which costs money each time. */
export const refusal = message => Object.assign(Error(message), { code: 'Refused' })

export class Tasks {
  /**
   * @param torii the address of a Taira node
   * @param taira the commands of Taira
   * @param directory where the state is saved
   * @param limits `jobsPerDay` paid steps for others of each kind (see `mayPay`), and what the relayer itself needs
   */
  constructor({ torii, taira, directory, limits, log = () => {}, now = Date.now }) {
    Object.assign(this, { torii: torii.replace(/\/+$/, ''), taira, directory, limits, log, now, tasks: {}, wakes: new Set(), held: {}, tooFast: {} })
  }

  /** A saved file, or `start` if there is none. One that is damaged is set aside. */
  load(name, start) {
    const path = join(this.directory, name)
    try {
      const saved = JSON.parse(readFileSync(path, 'utf8'))
      if (Object.keys(start).some(key => saved?.[key] === undefined)) throw SyntaxError('it is incomplete')
      return saved
    } catch (error) {
      if (error.code === 'ENOENT') return start
      if (!(error instanceof SyntaxError)) throw error
      const aside = `${path}.damaged-${this.now()}`
      renameSync(path, aside)
      this.log(`${path} is damaged (${error.message}); it is now ${aside}, and everything is read again`)
      return start
    }
  }

  save(name = 'state.json', value = this.state) {
    const path = join(this.directory, name)
    writeFileSync(`${path}.new`, JSON.stringify(value), { mode: 0o600, flush: true })
    renameSync(`${path}.new`, path)
  }

  /** `path` below `/v1/sccp/` of the node. */
  async read(path) {
    const response = await timed(20_000)(`${this.torii}/v1/sccp/${path}`)
    if (!response.ok) throw Error(`Taira answers ${response.status} for ${path.split('?')[0]}`)
    return response.json()
  }

  /** The time since a saved moment. One in the future comes from a clock that was wrong, so it counts as long ago. */
  since(time) {
    const age = this.now() - time
    return age < 0 ? Infinity : age
  }

  // --- Steps --------------------------------------------------------------------------------------

  /** Whether a network has looked at a step and refused it. */
  refused({ code }) { return code === 'Refused' }

  /**
   * Move one transfer on by one step. `work` returns whether it is finished. A failure is kept with
   * the transfer and holds up no other. After a refusal the pauses grow up to a day, because each
   * further try costs money.
   *
   * If the bridge only was too fast for the command, nothing is wrong and the pause is short. It is so for all, so nobody else
   * asks Taira in this round, and the oldest transfer goes first. If that lasts, each one gets its turn.
   */
  async step(direction, name, job, work) {
    const young = () => {
      const since = Object.values(this.state[direction].open).map(({ passed }) => passed ?? Infinity)
      return this.since(Math.min(...since)) < OLDEST_FIRST
    }
    if (job.until > this.now() && job.until <= this.now() + DAY) { // No pause is longer. A later end comes from a wrong clock.
      if (job.passed && young()) this.tooFast[direction] = true
      return false
    }
    try { return await work() === true } catch (error) {
      if (error.code === 'Passed') {
        this.tooFast[direction] = true
        if (!(job.passed <= this.now())) job.passed = this.now()
        const pause = young() ? Math.round(PASSED_PAUSE * (1 + Math.random())) : MAX_PAUSE
        Object.assign(job, { until: this.now() + pause, error: error.message.slice(0, 300) })
        this.log(`${name}: the bridge changed faster than the command could run, for ${Math.round(this.since(job.passed) / 60_000)} minutes now: ${error.message}`)
        return false
      }
      delete job.passed
      const refused = this.refused(error), count = refused ? 'refusals' : 'tries'
      job[count] = (job[count] ?? 0) + 1
      job.until = this.now() + Math.min(FIRST_PAUSE * 2 ** job[count], refused ? DAY : MAX_PAUSE)
      job.error = error.message.slice(0, 300)
      this.log(`${name}: ${error.message}`)
      return false
    }
  }

  /**
   * Whether the relayer may pay for a step of this `kind`: `outbound`, `inbound`, or `refunds` of what went out. Anybody can
   * make it pay with small transfers, for example for the deposit of a new wallet. So each kind has its own limit, and none can
   * use up that of another. Upkeep never asks, because without it the bridge ends.
   */
  async mayPay(kind) {
    const { paid } = this.state, day = Math.floor(this.now() / DAY)
    if (paid.day !== day) Object.assign(paid, { day, outbound: 0, inbound: 0, refunds: 0 })
    const low = await this.funds() <= 0
    this.held[kind] = low ? 'the fee money is low' : paid[kind] >= this.limits.jobsPerDay ? 'the limit of the day is reached' : null
    return this.held[kind] === null
  }

  pay(kind) {
    const { paid } = this.state
    paid[kind] = (paid[kind] ?? 0) + 1 // An older state does not know every kind.
    this.save()
  }

  /**
   * The XOR that the relayer's account on Taira may still pay today: no more than `xorPerDay`, and never the last `lowXor`. What the account
   * lost since the last reading was paid. Two readings at once would count a payment twice, so one waits for the other.
   */
  xorLeft() {
    const read = async () => {
      const { paid } = this.state, { lowXor, xorPerDay } = this.limits, held = await this.taira.held(), day = Math.floor(this.now() / DAY)
      if (paid.xorDay !== day) Object.assign(paid, { xorDay: day, spent: 0 })
      if (held < paid.held) paid.spent += paid.held - held
      paid.held = held
      this.save()
      return Math.min(held - lowXor, xorPerDay - paid.spent)
    }
    return this.reading = (this.reading ?? Promise.resolve()).then(read, read)
  }

  /**
   * Whether half of a day's limits is used. A transfer of this `kind` that Taira has refused before then waits for the next day, where it goes
   * first again. So neither can use up every day of the other: transfers that Taira never takes, and new ones.
   */
  halfSpent(kind) {
    const { paid } = this.state, { jobsPerDay, xorPerDay } = this.limits
    return paid[kind] >= jobsPerDay / 2 || paid.spent >= xorPerDay / 2
  }

  /** A new look at all transfers of this direction, and at the steps of these other `kinds` in it. */
  begin(direction, ...kinds) {
    this.tooFast[direction] = null
    for (const kind of [direction, ...kinds]) this.held[kind] = null
  }

  /** One run of a command of Taira, which goes on with the transaction that it signed before. */
  async ask(kind, job, run) {
    const { unproven } = job
    job.unproven = true // Until the command has a proof. A new spend of the witness can cure it.
    const outcome = await run(job.retry === true).catch(error => {
      if (error.code === 'Passed') job.unproven = unproven // This says nothing about the proof.
      throw error
    })
    job.unproven = false
    delete job.passed
    job.retry = outcome === 'failed'
    if (!job.retry) return outcome
    this.pay(kind)
    throw refusal('Taira refused the transaction')
  }

  /** Release or refund what Taira holds back although it has the proof. */
  async settle(kind, job, reason, run) {
    if (job.settled) {
      // It changed nothing. Only a new transaction can find out that the reason is gone.
      Object.assign(job, { settled: false, retry: true })
      throw refusal(`Taira holds it back: ${JSON.stringify(reason)}`)
    }
    const outcome = await run(job.retry === true)
    delete job.passed
    Object.assign(job, { settled: outcome !== 'waiting', retry: false })
    if (job.settled) this.pay(kind)
  }

  // --- The loop -----------------------------------------------------------------------------------

  /** Run the task of each name in `paces` every so many seconds until `stop`. A failure slows down only the task that failed. */
  async run(paces) {
    await Promise.all(Object.entries(paces).map(async ([name, seconds]) => {
      for (let failures = 0; !this.stopped;) {
        const task = this.tasks[name] ??= {}
        try {
          await this[name]()
          failures = 0
          Object.assign(task, { ok: new Date(this.now()).toISOString(), error: null })
        } catch (error) {
          failures++
          task.error = error.message.slice(0, 300)
          this.log(`${name}: ${error.message}`)
        }
        await this.describe().catch(error => this.log(`status: ${error.message}`))
        await this.pause(failures ? Math.min(1000 * seconds * 2 ** failures, MAX_PAUSE) : 1000 * seconds)
      }
    }))
  }

  pause(ms) {
    if (this.stopped) return
    return new Promise(resolve => {
      const wake = () => { clearTimeout(timer); this.wakes.delete(wake); resolve() }, timer = setTimeout(wake, ms)
      this.wakes.add(wake)
    })
  }

  stop() {
    this.stopped = this.taira.stopped = true
    for (const wake of this.wakes) wake()
  }
}
