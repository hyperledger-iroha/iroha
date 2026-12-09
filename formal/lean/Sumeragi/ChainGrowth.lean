import Sumeragi.Chain
import Sumeragi.LaneLiveness

/-! Repeated-height progress under finite admission, work and committee handoffs.
The agreed prefix selects the next height's committee, signing history and local
clock. Height-local traces measure elapsed time from readiness at that prefix.
The last requested height requires neither subsequent work nor a next committee. -/
namespace Sumeragi.ChainGrowth
open LaneLiveness (Height Live Installed)

/-- Finite service obligations, only at reached prefixes shorter than the target.
A ready prefix has a serviced fresh view and eligible work. Handoff starts a
successor height after a real installation, allowing a prefix-specific delay. -/
structure Service (height : List Value → Height) (target : Nat) where
  ready : List Value → Nat → Prop
  handoff : List Value → Nat
  live : ∀ {past start}, ready past start → past.length < target → Live (height past)
  next : ∀ {past start x}, ready past start → past.length + 1 < target →
    Installed (height past) x →
    ready (x :: past) (start + (height past).deadline + handoff past)

/-- A timed extension records the actual peer installations and their certificates
at each height. The absolute deadline sums exactly the traversed local budgets
and inter-height handoff allowances. -/
inductive Settled (height : List Value → Height) (handoff : List Value → Nat) :
    List Value → Nat → List Value → Nat → Prop
  | empty {past start} : Settled height handoff past start [] start
  | last {past start x v} : CommitQC (height past).history v x →
      Installed (height past) x → Settled height handoff past start [x] (start + (height past).deadline)
  | more {past start x v y rest finish} : CommitQC (height past).history v x →
      Installed (height past) x →
      Settled height handoff (x :: past) (start + (height past).deadline + handoff past) (y :: rest) finish →
      Settled height handoff past start (x :: y :: rest) finish

private theorem heightFinality {h : Height} (service : Live h) :
    ∃ x v, CommitQC h.history v x ∧ Installed h x := by
  obtain ⟨x, done⟩ := LaneLiveness.certifiedHeight service
  obtain ⟨p, hp, _⟩ := h.live.honestSigner
  have online := service.execution.running p hp
  obtain ⟨v, observed⟩ := done p online
  exact ⟨x, v, service.observations.certificate online observed, done⟩

/-- Any requested finite number of heights up to the serviced horizon becomes a
certified chain with timed installations. Committees, budgets and live peers can
change at every height, and the chain can go idle immediately after the goal. -/
theorem reachesHeight {height target} (service : Service height target) (count : Nat)
    {past start} (ready : service.ready past start) (within : past.length + count ≤ target) :
    ∃ suffix finish, suffix.length = count ∧ Settled height service.handoff past start suffix finish := by
  induction count generalizing past start with
  | zero => exact ⟨[], start, rfl, .empty⟩
  | succ n ih =>
    obtain ⟨x, v, qc, installed⟩ := heightFinality (service.live ready (by omega))
    cases n with
    | zero => exact ⟨[x], _, rfl, .last qc installed⟩
    | succ k =>
      have next := service.next ready (by omega) installed
      obtain ⟨tail, finish, length, settled⟩ := ih next (by simpa [Nat.add_assoc, Nat.add_comm, Nat.add_left_comm] using within)
      cases tail with
      | nil => simp at length
      | cons y rest => exact ⟨x :: y :: rest, finish, by simp_all, .more qc installed settled⟩

/-- A common cap per height and per handoff gives a closed absolute time bound.
There is no handoff charge before the first height or after the last. -/
theorem Settled.timeBound {height handoff past start suffix finish blockCap handoffCap}
    (settled : Settled height handoff past start suffix finish)
    (blocks : ∀ prior : List Value, past.length ≤ prior.length → prior.length < past.length + suffix.length →
      (height prior).deadline ≤ blockCap)
    (gaps : ∀ prior : List Value, past.length ≤ prior.length → prior.length + 1 < past.length + suffix.length →
      handoff prior ≤ handoffCap) :
    finish ≤ start + suffix.length * blockCap + (suffix.length - 1) * handoffCap := by
  induction settled with
  | empty => simp
  | @last past start x v qc installed =>
    simpa using Nat.add_le_add_left (blocks past (by omega) (by simp)) start
  | @more past start x v y rest finish qc installed more ih =>
    simp only [List.length_cons] at *
    have block := blocks past (by omega) (by omega)
    have gap := gaps past (by omega) (by omega)
    have tail := ih (fun p lower upper => blocks p (by omega) (by omega))
      (fun p lower upper => gaps p (by omega) (by omega))
    simp only [Nat.add_one_sub_one, Nat.add_mul, Nat.one_mul] at tail ⊢
    omega

/-- A non-idle stretch of `count` heights settles by the sum of the height and
handoff bounds, including through a prefix-selected committee change. -/
theorem reachesBy {height target} (service : Service height target) (count : Nat)
    {past start blockCap handoffCap} (ready : service.ready past start)
    (within : past.length + count ≤ target)
    (blocks : ∀ prior : List Value, past.length ≤ prior.length → prior.length < past.length + count →
      (height prior).deadline ≤ blockCap)
    (gaps : ∀ prior : List Value, past.length ≤ prior.length → prior.length + 1 < past.length + count →
      service.handoff prior ≤ handoffCap) :
    ∃ suffix finish, suffix.length = count ∧ Settled height service.handoff past start suffix finish ∧
      finish ≤ start + count * blockCap + (count - 1) * handoffCap := by
  obtain ⟨suffix, finish, length, settled⟩ := reachesHeight service count ready within
  subst count
  exact ⟨suffix, finish, rfl, settled, settled.timeBound blocks gaps⟩

/-- The prefix that chose the committee also identifies the safety history. -/
def execution (height : List Value → Height) (rules : ∀ past, HonestRules (height past).history) :
    Chain.Execution := ⟨fun past => (height past).committee, fun past => (height past).history, rules⟩

theorem Settled.committed {height handoff past start suffix finish}
    (settled : Settled height handoff past start suffix finish)
    (rules : ∀ prior, HonestRules (height prior).history) :
    Chain.Committed (execution height rules) past suffix := by
  induction settled with
  | empty => exact .stop
  | last qc _ => exact .next qc .stop
  | more qc _ _ ih => exact .next qc ih

/-- Other certified observers see the same sequence through their common height,
including if their handoff timing and signer subsets differ. -/
theorem agreesWithLedger {height handoff past start suffix finish}
    (settled : Settled height handoff past start suffix finish)
    (rules : ∀ prior, HonestRules (height prior).history) {other}
    (ledger : Chain.Committed (execution height rules) past other) :
    suffix <+: other ∨ other <+: suffix :=
  Chain.prefixAgreement (settled.committed rules) ledger

end Sumeragi.ChainGrowth
