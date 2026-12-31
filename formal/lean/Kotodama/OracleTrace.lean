import Kotodama.TraceBudget
import Kotodama.SubscriptionBudget

/-!
# Ordered Oracle queues in a directly billed execution

Use the Oracle formula-18 native prices only for calls that select those rows.
Assume a public dispatch with a healthy active logger, no capture refusal,
the exact quoted argument lengths and the listed successful callback replies
unless a fault is supplied explicitly. The work of a callback is contained
in its reply. The VM first pays 5 gas per SCALL. Unused document allowances
and the conditional second instruction are refunded before the next call.
The threshold is conditional on this particular ordered sequence. It does
not predict branch choices, prove the Rust measurement or activate a profile.
-/
namespace Kotodama.OracleTrace

open Kotodama.NativeGas
open Kotodama.TraceBudget (Event step trace invoke)
open Kotodama.Dispatch (Reply)
open Kotodama.DirectBudget (Tariff Tail applied project)

/-- Public dispatch with the quote reserved before the callback. -/
def dispatch (c : Call) (reply : Reply) : Event :=
  .scall fun _ => ⟨false, .active, false, some (.ok (quote c)), some reply, false⟩

/-- A successful Oracle reply measures exactly the instructions actually queued. -/
def event (c : Call) : Event := dispatch c (.ok (prices c).sum)

/-- Include the instruction debit exactly once, before the native reservation. -/
def required : List Call → Nat
  | [] => 0
  | c :: cs => 5 + max (quote c) ((prices c).sum + required cs)

def spent (cs : List Call) : Nat := cs.length * 5 + net cs

theorem spent_cons (c : Call) (cs : List Call) :
    spent (c :: cs) = 5 + (prices c).sum + spent cs := by
  simp [spent, net, Nat.add_mul]
  omega

theorem funded_net (cs : List Call) : spent cs ≤ required cs := by
  induction cs with
  | nil => simp [spent, net, required]
  | cons c cs ih =>
    rw [spent_cons, required]
    omega

variable {limit v rest : Nat}

/-- If the opcode is affordable but the queue is not, debit only the opcode.
No callback runs on the unfunded branch. -/
theorem unfunded (c : Call) (reply : Reply) (short : v < 5 + quote c) :
    step limit v (dispatch c reply) = some ⟨if v < 5 then v else v - 5, .trap⟩ := by
  by_cases below : v < 5
  · simp [step, dispatch, below]
  have notEnough : v - 5 < quote c := by omega
  simp only [step, dispatch, below, ↓reduceIte, invoke]
  rw [Dispatch.clean_dispatch _ _ _ _ (.inr rfl),
      (Dispatch.insufficient _ _ _ _ notEnough).1]
  rfl

theorem funded (c : Call) (inside : v ≤ limit) (valid : limit ≤ ceiling)
    (fits : 5 + quote c ≤ v) :
    step limit v (event c) = some ⟨v - 5 - (prices c).sum, .success⟩ := by
  have entry : ¬v < 5 := by omega
  simp only [event, dispatch, step, entry, ↓reduceIte, invoke]
  rw [Dispatch.end_to_end _ (by omega) valid (by omega) (covers c).1]
  rfl

/-- A successful sequence is possible exactly at and above the reservation
threshold. At any such budget its final balance is unique. -/
theorem success_iff (cs : List Call) (inside : v ≤ limit) (valid : limit ≤ ceiling) :
    trace limit (cs.map event) v = some ⟨rest, .success⟩ ↔
      required cs ≤ v ∧ rest + spent cs = v := by
  induction cs generalizing v with
  | nil =>
    simp [trace, spent, net, required, eq_comm]
  | cons c cs ih =>
    by_cases fits : 5 + quote c ≤ v
    · have covered := (covers c).1
      simp only [List.map_cons, trace, funded c inside valid fits, ↓reduceIte]
      rw [ih (by omega), required, spent_cons]
      omega
    · have low := unfunded (limit := limit) c (.ok (prices c).sum) (Nat.lt_of_not_ge fits)
      change step limit v (event c) = _ at low
      simp [trace, low, required]
      omega

/-- Concatenating a postlude requires only the net debit of a fully funded
prefix. This also preserves a later local refusal or trap. -/
theorem suffix (cs : List Call) (later : List Event)
    (inside : v ≤ limit) (valid : limit ≤ ceiling) (fits : required cs ≤ v) :
    trace limit (cs.map event ++ later) v = trace limit later (v - spent cs) := by
  have done := (success_iff (rest := v - spent cs) cs inside valid).mpr
    ⟨fits, Nat.sub_add_cancel (Nat.le_trans (funded_net cs) fits)⟩
  simp [TraceBudget.append, done]

/-- Ordinary successful instructions before a queue cost their full sum.
This excludes any instruction with an independent reservation or effect. -/
theorem instructions_iff (costs : List Nat) (cs : List Call)
    (inside : v ≤ limit) (valid : limit ≤ ceiling) :
    trace limit (costs.map (fun n => .debit n false) ++ cs.map event) v =
        some ⟨rest, .success⟩ ↔
      costs.sum + required cs ≤ v ∧ rest + costs.sum + spent cs = v := by
  induction costs generalizing v with
  | nil => simpa using success_iff (rest := rest) cs inside valid
  | cons n ns ih =>
    simp only [List.map_cons, List.cons_append, List.sum_cons, trace, step]
    by_cases short : v < n
    · simp [short]
      omega
    simp only [short, ↓reduceIte, Bool.false_eq_true]
    rw [ih (by omega)]
    omega

/-- Include argument moves between two sequences. A refund in the first
sequence can pay these instructions, but the second quote cannot. -/
theorem interleaved_iff (cs ds : List Call) (costs : List Nat)
    (inside : v ≤ limit) (valid : limit ≤ ceiling) :
    trace limit (cs.map event ++ (costs.map (fun n => .debit n false) ++ ds.map event)) v =
        some ⟨rest, .success⟩ ↔
      max (required cs) (spent cs + costs.sum + required ds) ≤ v ∧
        rest + spent cs + costs.sum + spent ds = v := by
  by_cases fits : required cs ≤ v
  · have covered := Nat.le_trans (funded_net cs) fits
    rw [suffix _ _ inside valid fits, instructions_iff costs ds (by omega) valid]
    omega
  rw [TraceBudget.append]
  cases eq : trace limit (cs.map event) v with
  | none => simp; omega
  | some r =>
    rcases r with ⟨balance, outcome⟩
    cases outcome with
    | success => exact (fits ((success_iff cs inside valid).mp eq).1).elim
    | trap | quoteExceeded => simp; omega

theorem business_iff (cs : List Call) (rate : Tariff) (recordGas : Nat)
    (abandoned fits : Bool) (tail : Tail) (valid : limit ≤ ceiling) :
    (∃ row, TraceBudget.publish rate recordGas limit (cs.map event) abandoned fits tail =
      some row ∧ row.business = true) ↔
      abandoned = false ∧ fits = true ∧ required cs ≤ limit := by
  rw [TraceBudget.business_iff]
  simp only [success_iff cs (Nat.le_refl _) valid]
  constructor
  · rintro ⟨ha, hf, _, ok, _⟩
    exact ⟨ha, hf, ok⟩
  · rintro ⟨ha, hf, ok⟩
    exact ⟨ha, hf, limit - spent cs, ok, Nat.sub_add_cancel (Nat.le_trans (funded_net cs) ok)⟩

/-- Direct execution with no other work charges the actual queue, SCALLs
and the separate controller gas exactly once. -/
theorem receipt (cs : List Call) (rate : Tariff) (recordGas : Nat) (tail : Tail)
    (valid : limit ≤ ceiling) (fits : required cs ≤ limit) :
    TraceBudget.publish rate recordGas limit (cs.map event) false true tail =
      some (applied rate (spent cs + recordGas)) := by
  have paid := Nat.le_trans (funded_net cs) fits
  have done := (success_iff (rest := limit - spent cs) cs (Nat.le_refl _) valid).mpr
    ⟨fits, Nat.sub_add_cancel paid⟩
  simp [TraceBudget.publish, done, project, Nat.sub_sub_self paid]

/-- A completed callback error keeps its explicit meter, including zero.
Only an unmetered failure keeps the entire reservation. -/
theorem failed_step (c : Call) (cost : Option Nat) (inside : v ≤ limit)
    (valid : limit ≤ ceiling) (fits : 5 + quote c ≤ v)
    (priced : cost.getD (quote c) ≤ quote c) :
    step limit v (dispatch c (.trap cost)) =
      some ⟨v - 5 - cost.getD (quote c), .trap⟩ := by
  have entry : ¬v < 5 := by omega
  have enough : quote c ≤ v - 5 := by omega
  simp only [step, dispatch, entry, ↓reduceIte, invoke]
  rw [Dispatch.clean_dispatch _ _ _ _ (.inr rfl), Dispatch.quote_debited _ _ _ enough,
      (Dispatch.records _ _).1]
  cases cost with
  | none =>
    rw [Dispatch.unmetered _ _ (by omega) valid enough]
    rfl
  | some a =>
    rw [Dispatch.charged_trap _ _ (by omega) valid enough (show a ≤ quote c from priced)]
    rfl

/-- Paying a prefix cannot consume a later reservation twice. -/
theorem required_append (cs ds : List Call) :
    required (cs ++ ds) = max (required cs) (spent cs + required ds) := by
  induction cs with
  | nil => simp [required, spent, net]
  | cons c cs ih =>
    rw [List.cons_append, required, ih, required, spent_cons]
    omega

theorem required_next (cs : List Call) (c : Call) :
    required (cs ++ [c]) = max (required cs) (spent cs + 5 + quote c) := by
  rw [required_append, required, required]
  have bound := (covers c).1
  omega

/-- If an ordinary trap follows the successful prefix, the penalty path sees
only completed work. It cannot keep the business effects or charge a suffix. -/
theorem rejected_prefix (cs : List Call) (c : Call) (cost : Option Nat)
    (later : List Event) (rate : Tariff) (recordGas : Nat) (tail : Tail)
    (valid : limit ≤ ceiling) (fits : required (cs ++ [c]) ≤ limit)
    (priced : cost.getD (quote c) ≤ quote c) :
    TraceBudget.publish rate recordGas limit
        (cs.map event ++ dispatch c (.trap cost) :: later) false true tail =
      DirectBudget.rejected rate (spent cs + 5 + cost.getD (quote c)) recordGas tail := by
  rw [required_next, Nat.max_le] at fits
  have paid := failed_step (v := limit - spent cs) c cost (by omega) valid (by omega) priced
  unfold TraceBudget.publish
  rw [suffix _ _ (Nat.le_refl _) valid fits.1]
  have bill : limit - (limit - spent cs - 5 - cost.getD (quote c)) =
      spent cs + 5 + cost.getD (quote c) := by omega
  simp [trace, paid, project, bill]

/-- Admission failure after a paid prefix discards the suffix. Below five
the failing opcode is free. Otherwise only its own five units are charged. -/
theorem refused_prefix (cs : List Call) (c : Call) (reply : Reply) (later : List Event)
    (rate : Tariff) (recordGas : Nat) (tail : Tail) (valid : limit ≤ ceiling)
    (fits : required cs ≤ limit) (short : limit < required (cs ++ [c])) :
    TraceBudget.publish rate recordGas limit
        (cs.map event ++ dispatch c reply :: later) false true tail =
      DirectBudget.rejected rate
        (spent cs + if limit - spent cs < 5 then 0 else 5) recordGas tail := by
  rw [required_next] at short
  have covered := Nat.le_trans (funded_net cs) fits
  have failed := unfunded (limit := limit) (v := limit - spent cs) c reply (by omega)
  unfold TraceBudget.publish
  rw [suffix _ _ (Nat.le_refl _) valid fits]
  have bill : limit - (if limit - spent cs < 5 then limit - spent cs else limit - spent cs - 5)
      = spent cs + if limit - spent cs < 5 then 0 else 5 := by split <;> omega
  simp [trace, failed, project, bill]

/-- Initial reservation succeeded, yet the body reported an impossible
debit. The entire attempt is local. It cannot sign a failure receipt. -/
theorem overrun (cs : List Call) (c : Call) (a : Nat) (reply : Reply) (later : List Event)
    (rate : Tariff) (recordGas : Nat) (tail : Tail) (valid : limit ≤ ceiling)
    (fits : required (cs ++ [c]) ≤ limit) (excess : quote c < a)
    (metered : reply = .ok a ∨ reply = .trap (some a)) :
    TraceBudget.publish rate recordGas limit (cs.map event ++ dispatch c reply :: later)
      false true tail = none := by
  rw [required_next, Nat.max_le] at fits
  have refused : step limit (limit - spent cs) (dispatch c reply) = none := by
    have entry : ¬limit - spent cs < 5 := by omega
    have funds : quote c ≤ limit - spent cs - 5 := by omega
    simp only [step, dispatch, entry, ↓reduceIte, invoke]
    rw [Dispatch.clean_dispatch _ _ _ _ (.inr rfl), Dispatch.quote_debited _ _ _ funds,
        (Dispatch.records _ _).1]
    rcases metered with rfl | rfl
    · rw [(Dispatch.overrun _ _ funds excess).1]
      rfl
    · rw [(Dispatch.overrun _ _ funds excess).2]
      rfl
  unfold TraceBudget.publish
  rw [suffix _ _ (Nat.le_refl _) valid fits.1]
  simp [trace, refused]

/-- A host deferral after preparation discards the entire attempt, including
previously successful calls. It is distinct from a deterministic trap. -/
theorem deferred (cs : List Call) (c : Call) (owner : Nat) (later : List Event)
    (rate : Tariff) (recordGas : Nat) (tail : Tail) (valid : limit ≤ ceiling)
    (fits : required (cs ++ [c]) ≤ limit) :
    TraceBudget.publish rate recordGas limit
      (cs.map event ++ dispatch c (.deferHost owner) :: later) false true tail = none := by
  rw [required_next, Nat.max_le] at fits
  have localStop : step limit (limit - spent cs) (dispatch c (.deferHost owner)) = none := by
    have entry : ¬limit - spent cs < 5 := by omega
    have funds : quote c ≤ limit - spent cs - 5 := by omega
    simp only [step, dispatch, entry, ↓reduceIte, invoke]
    rw [Dispatch.clean_dispatch _ _ _ _ (.inr rfl), Dispatch.quote_debited _ _ _ funds,
        (Dispatch.records _ _).1, Dispatch.body_local _ _ (by omega) valid funds]
    rfl
  unfold TraceBudget.publish
  rw [suffix _ _ (Nat.le_refl _) valid fits.1]
  simp [trace, localStop]

/-- Reconcile an ordinary successful queue against the signed ceiling.
The ledger controller charge is external to the VM's effective allowance. -/
theorem ceiling_balance (cs : List Call) (rate : Tariff) (signed blockWork recordGas : Nat)
    (fits : required cs ≤ min signed blockWork) :
    (applied rate (spent cs + recordGas)).burn +
      rate.gasRate * (signed - min signed blockWork + (min signed blockWork - spent cs)) =
        DirectBudget.amount rate (signed + recordGas) := by
  have paid := Nat.le_trans (funded_net cs) fits
  have h := DirectBudget.ceiling_refund rate (signed := signed) (blockWork := blockWork)
    (remaining := min signed blockWork - spent cs) recordGas (by omega)
  rw [Nat.sub_sub_self paid] at h
  exact h

/-- Oracle batch application and lock opening require 16 after SCALL.
The asset controls and all four recovery calls need one unit to enter. -/
def dynamicFloor : NativeGas.Dynamic → Floor
  | .batch _ | .lockOpen _ => .batchOrLock
  | .control _ => .nonempty

/-- Core rejects a decoded empty transfer batch before pricing the queue. -/
def emptyBatch : NativeGas.Dynamic → Bool
  | .batch 0 => true
  | _ => false

/-- Model only public, decoded requests, with the correct lock TLV size,
no pending transfer batch and successful non-gas checks apart from emptiness.
A failed measured preflight reports exactly the reserve as its meter. -/
def dynamicReply (c : NativeGas.Dynamic) (budget : Nat) : Reply :=
  if emptyBatch c then .trap none
  else
    let (cost, queued) := preflight budget c
    if queued then .ok cost else .trap (some cost)

/-- The price may be unknown at preparation. Reserve the whole balance
after the opcode when the floor is met. A refusal here has no meter. -/
def dynamicEvent (c : NativeGas.Dynamic) : Event :=
  .scall fun budget =>
    let prep := match reserve (dynamicFloor c) budget with
      | none => Reply.trap none
      | some q => Reply.ok q
    ⟨false, .active, false, some prep, some (dynamicReply c budget), false⟩

/-- Separate the unaffordable opcode, preparation refusal, empty batch,
failed gas preflight and exact refund. Only the last path can stage a queue. -/
theorem dynamic_step (c : NativeGas.Dynamic) (inside : v ≤ limit) (valid : limit ≤ ceiling) :
    step limit v (dynamicEvent c) = some (
      if v < 5 then ⟨v, .trap⟩
      else if v - 5 < minimum (dynamicFloor c) then ⟨v - 5, .trap⟩
      else if emptyBatch c then ⟨0, .trap⟩
      else runDynamic limit (v - 5) c) := by
  by_cases op : v < 5
  · simp [step, dynamicEvent, op]
  have bound : v - 5 ≤ limit := by omega
  simp only [step, dynamicEvent, op, ↓reduceIte, invoke, reserve]
  by_cases low : v - 5 < minimum (dynamicFloor c)
  · simp only [low, ↓reduceIte]
    rfl
  simp only [low, ↓reduceIte, dynamicReply]
  rw [Dispatch.clean_dispatch _ _ _ _ (.inr rfl),
      Dispatch.quote_debited _ _ _ (Nat.le_refl _)]
  by_cases empty : emptyBatch c = true
  · simp only [empty, ↓reduceIte]
    rw [(Dispatch.records _ _).1, Dispatch.unmetered _ _ bound valid (Nat.le_refl _),
        Nat.sub_self]
    rfl
  rw [(preflight_exact c bound valid).1]
  simp only [empty, Bool.false_eq_true, ↓reduceIte, preflight]
  by_cases short : v - 5 < measured c
  · simp only [short, ↓reduceIte, Bool.false_eq_true]
    rw [(Dispatch.records _ _).1,
        Dispatch.charged_trap _ _ bound valid (Nat.le_refl _) (Nat.le_refl _),
        Nat.sub_self, Nat.sub_eq_zero_of_le (Nat.le_of_lt short)]
    rfl
  simp only [short, ↓reduceIte]
  rw [(Dispatch.records _ _).1,
      Dispatch.charged_return _ _ bound valid (Nat.le_refl _) (Nat.le_of_not_lt short)]
  rfl

/-- A successful callback after an arbitrary paid prefix leaves the refund
available for the rest of the program, including any protected return. -/
theorem dynamic_suffix (c : NativeGas.Dynamic) (earlier later : List Event) (valid : limit ≤ ceiling)
    (start : trace limit earlier limit = some ⟨v, .success⟩)
    (nonempty : emptyBatch c = false) (paid : 5 + measured c ≤ v) :
    trace limit (earlier ++ dynamicEvent c :: later) limit =
      trace limit later (v - 5 - measured c) := by
  have floor : minimum (dynamicFloor c) ≤ measured c := by
    cases c with
    | batch n =>
      cases n with
      | zero => contradiction
      | succ n => simp only [dynamicFloor, minimum, measured, ceiling]; omega
    | lockOpen n => simp only [dynamicFloor, minimum, measured]; omega
    | control b => cases b <;> decide
  have inside : v ≤ limit := (TraceBudget.trace_bound start).1
  have enough : ¬v - 5 < measured c := by omega
  have enters : ¬v - 5 < minimum (dynamicFloor c) := by omega
  rw [TraceBudget.append, start]
  simp [trace, dynamic_step c inside valid, show ¬v < 5 by omega, enters, nonempty,
    (preflight_exact c (show v - 5 ≤ limit by omega) valid).1, enough]

/-- A short or empty request cannot charge a continuation. Rejection retains
the prior work, adds only the affordable opcode below the floor, and consumes
the entire balance once the failing callback has entered. -/
theorem dynamic_rejection (c : NativeGas.Dynamic) (earlier later : List Event) (rate : Tariff)
    (recordGas : Nat) (fits : Bool) (tail : Tail) (valid : limit ≤ ceiling)
    (start : trace limit earlier limit = some ⟨v, .success⟩)
    (fail : v < 5 + measured c ∨ emptyBatch c = true) :
    TraceBudget.publish rate recordGas limit (earlier ++ dynamicEvent c :: later)
        false fits tail =
      DirectBudget.rejected rate
        (if v < 5 then limit - v
         else if v - 5 < minimum (dynamicFloor c) then limit - v + 5 else limit)
        recordGas tail := by
  have inside : v ≤ limit := (TraceBudget.trace_bound start).1
  unfold TraceBudget.publish
  rw [TraceBudget.append, start]
  simp only [↓reduceIte, trace, dynamic_step c inside valid]
  by_cases op : v < 5
  · simp [op, project]
  by_cases low : v - 5 < minimum (dynamicFloor c)
  · simp [op, low, project, show limit - (v - 5) = limit - v + 5 by omega]
  by_cases empty : emptyBatch c = true
  · simp [op, low, empty, project]
  have short : v - 5 < measured c := by
    have under := fail.resolve_right empty
    omega
  simp [op, low, empty, (preflight_exact c (show v - 5 ≤ limit by omega) valid).1,
    short, Nat.sub_eq_zero_of_le (Nat.le_of_lt short), project]

/-- A mint for the current owner can release its transfer reservation to
a subsequent toggle. One unit less than the peak fails at the first quote. -/
theorem checked :
    let cs := [Call.mintNft false, .toggle true]
    let xs := cs.map event
    step 4 4 (dynamicEvent (.batch 2)) = some ⟨4, .trap⟩ ∧
    step 20 20 (dynamicEvent (.batch 2)) = some ⟨15, .trap⟩ ∧
    step 21 21 (dynamicEvent (.batch 2)) = some ⟨0, .trap⟩ ∧
    step 21 21 (dynamicEvent (.batch 0)) = some ⟨0, .trap⟩ ∧
    step 364 364 (dynamicEvent (.batch 2)) = some ⟨0, .trap⟩ ∧
    step 365 365 (dynamicEvent (.batch 2)) = some ⟨0, .success⟩ ∧
    step 382 382 (dynamicEvent (.batch 2)) = some ⟨17, .success⟩ ∧
    step 6 6 (dynamicEvent (.control false)) = some ⟨0, .trap⟩ ∧
    step 32901 32901 (dynamicEvent (.control true)) = some ⟨0, .success⟩ ∧
    step 267 267 (dynamicEvent (.lockOpen 96)) = some ⟨0, .trap⟩ ∧
    step 268 268 (dynamicEvent (.lockOpen 96)) = some ⟨0, .success⟩ ∧
    required cs = 385 ∧ spent cs = 278 ∧
    required cs.reverse = 458 ∧ spent cs.reverse = 278 ∧
    trace 457 (cs.reverse.map event) 457 = some ⟨379, .trap⟩ ∧
    required [.mintNft true, .toggle false] = 459 ∧
    spent [.mintNft true, .toggle false] = 459 ∧
    required [.flat 64 2 (by decide)] = 197 ∧
    spent [.flat 64 2 (by decide)] = 69 ∧
    required [.metadata 10 16 (by decide) (by decide)] = 85 ∧
    spent [.metadata 10 16 (by decide) (by decide)] = 79 ∧
    trace 385 xs 385 = some ⟨107, .success⟩ ∧
    trace 384 xs 384 = some ⟨379, .trap⟩ ∧
    trace 4 xs 4 = some ⟨4, .trap⟩ ∧
    trace 500 [dispatch (.mintNft false) (.trap none)] 500 = some ⟨115, .trap⟩ ∧
    trace 500 [dispatch (.mintNft false) (.trap (some 0))] 500 = some ⟨495, .trap⟩ ∧
    trace 500 [dispatch (.mintNft false) (.trap (some 381))] 500 = none ∧
    trace 500 [dispatch (.mintNft false) (.ok 381)] 500 = none ∧
    trace 500 [dispatch (.mintNft false) (.deferHost 9)] 500 = none ∧
    TraceBudget.publish ⟨3, 5, 7, 11⟩ 2 500
        (event (.toggle true) :: dispatch (.mintNft false) (.trap (some 4)) :: xs)
        false true .funded = some ⟨false, 84, some 84, 962, true⟩ ∧
    TraceBudget.publish ⟨3, 5, 7, 11⟩ 2 500
        (event (.toggle true) :: dispatch (.mintNft false) (.ok 381) :: xs)
        false true .funded = none ∧
    TraceBudget.publish ⟨3, 5, 7, 11⟩ 2 457 (cs.reverse.map event) false true .funded =
      some ⟨false, 80, some 80, 918, true⟩ ∧
    TraceBudget.publish ⟨3, 5, 7, 11⟩ 2 385 xs false true .funded =
      some ⟨true, 280, some 280, 3118, true⟩ := by
  decide

/-- Instantiation for the Core host probe after the root prologue and
before the protected return. Each move costs one unit. -/
theorem restaged :
    let mint := event (.mintNft false)
    let enable := event (.toggle true)
    let move := Event.debit 1 false
    trace 385 [mint, move, move, enable] 385 = some ⟨105, .success⟩ ∧
    trace 384 [mint, move, move, enable] 384 = some ⟨379, .trap⟩ ∧
    trace 460 [enable, move, move, mint] 460 = some ⟨180, .success⟩ ∧
    trace 459 [enable, move, move, mint] 459 = some ⟨379, .trap⟩ := by
  decide +kernel

/-- Every possible opening balance for the two Core probe bodies. The
balance starts after root preparation and excludes the protected return.
Both callbacks are assumed to return the measured queue price if invoked.
At 74 gas the toggle leaves one unit for the two moves. At 75 through 79
both moves finish but the mint opcode cannot debit its five units. -/
theorem restaged_balance (inside : v ≤ limit) (valid : limit ≤ ceiling) :
    let mint := event (.mintNft false)
    let enable := event (.toggle true)
    let move := Event.debit 1 false
    trace limit [mint, move, move, enable] v =
        some (if v < 385 then ⟨if v < 5 then v else v - 5, .trap⟩
              else ⟨v - 280, .success⟩) ∧
    trace limit [enable, move, move, mint] v =
        some (if v < 74 then ⟨if v < 5 then v else v - 5, .trap⟩
              else if v < 80 then ⟨v - 75, .trap⟩
              else if v < 460 then ⟨v - 80, .trap⟩
              else ⟨v - 280, .success⟩) := by
  dsimp only
  have short (c : Call) {b : Nat} (h : b < 5 + quote c) :
      step limit b (event c) = some ⟨if b < 5 then b else b - 5, .trap⟩ :=
    unfunded c (.ok (prices c).sum) h
  constructor
  · split
    · rename_i low
      have stop := short (.mintNft false) (b := v) (by exact low)
      simp [trace, stop]
    · apply (interleaved_iff [.mintNft false] [.toggle true] [1, 1] inside valid).mpr
      change 385 ≤ v ∧ v - 280 + 205 + 2 + 73 = v
      omega
  · split
    · rename_i low
      have stop := short (.toggle true) (b := v) (by exact low)
      simp [trace, stop]
    · rename_i enough
      have first := funded (.toggle true) inside valid (by change 74 ≤ v; omega)
      change step limit v (event (.toggle true)) = some ⟨v - 5 - 68, .success⟩ at first
      by_cases done : 460 ≤ v
      · rw [if_neg (by omega), if_neg (by omega)]
        apply (interleaved_iff [.toggle true] [.mintNft false] [1, 1] inside valid).mpr
        change 460 ≤ v ∧ v - 280 + 73 + 2 + 205 = v
        omega
      have last := short (.mintNft false) (b := v - 5 - 68 - 1 - 1)
        (by change v - 5 - 68 - 1 - 1 < 385; omega)
      have moveStep (a : Nat) : step limit a (.debit 1 false) =
          if a < 1 then some ⟨a, .trap⟩ else some ⟨a - 1, .success⟩ := by
        simp [step]
      by_cases one : v = 74
      · subst v
        simp [trace, first, moveStep]
      have m1 : ¬v - 5 - 68 < 1 := by omega
      have m2 : ¬v - 5 - 68 - 1 < 1 := by omega
      simp only [trace, first, moveStep, m1, m2, ↓reduceIte, last]
      by_cases low : v < 80
      · simp [low, show v - 5 - 68 - 1 - 1 < 5 by omega]
        <;> omega
      · simp [low, show v < 460 by omega, show ¬v - 5 - 68 - 1 - 1 < 5 by omega]
        <;> omega

/-- A paid opening can leave too little for the restaged body. Only the
opening and the debits completed before the trap reach the direct rejection
rule. No later work, including the protected return, runs. The projection
assumes no independent abandonment and leaves penalty funding to the tail. -/
theorem restaged_rejection (earlier later : List Event) (rate : Tariff)
    (recordGas : Nat) (fits : Bool) (tail : Tail) (valid : limit ≤ ceiling)
    (start : trace limit earlier limit = some ⟨v, .success⟩) :
    let mint := event (.mintNft false)
    let enable := event (.toggle true)
    let move := Event.debit 1 false
    (v < 385 → TraceBudget.publish rate recordGas limit
        (earlier ++ ([mint, move, move, enable] ++ later)) false fits tail =
      DirectBudget.rejected rate (limit - v + if v < 5 then 0 else 5) recordGas tail) ∧
    (v < 460 → TraceBudget.publish rate recordGas limit
        (earlier ++ ([enable, move, move, mint] ++ later)) false fits tail =
      DirectBudget.rejected rate (limit - v +
        if v < 74 then (if v < 5 then 0 else 5)
        else if v < 80 then min v 75 else 80) recordGas tail) := by
  dsimp only
  have inside : v ≤ limit := (TraceBudget.trace_bound start).1
  have bill (body : List Event) (left work : Nat)
      (stop : trace limit body v = some ⟨left, .trap⟩)
      (paid : limit - left = limit - v + work) :
      TraceBudget.publish rate recordGas limit (earlier ++ (body ++ later)) false fits tail =
        DirectBudget.rejected rate (limit - v + work) recordGas tail := by
    have stopped := TraceBudget.trap_stop limit v left body later stop
    unfold TraceBudget.publish
    rw [TraceBudget.append, start]
    simp [stopped, project, paid]
  have entry : limit - (if v < 5 then v else v - 5) =
      limit - v + if v < 5 then 0 else 5 := by split <;> omega
  obtain ⟨forward, reverse⟩ := restaged_balance inside valid
  constructor
  · intro short
    rw [if_pos short] at forward
    exact bill _ _ _ forward entry
  · intro short
    by_cases low : v < 74
    · rw [if_pos low] at reverse ⊢
      exact bill _ _ _ reverse entry
    rw [if_neg low] at reverse ⊢
    by_cases moves : v < 80
    · rw [if_pos moves] at reverse ⊢
      exact bill _ _ _ reverse (by omega)
    rw [if_neg moves] at reverse ⊢
    rw [if_pos short] at reverse
    exact bill _ _ _ reverse (by omega)

/-- A short sequence of ordinary debits has a first unaffordable instruction. -/
private theorem first_unpaid (costs : List Nat) {gas : Nat} (short : gas < costs.sum) :
    ∃ paid n skipped, costs = paid ++ n :: skipped ∧ paid.sum ≤ gas ∧ gas < paid.sum + n := by
  induction costs generalizing gas with
  | nil => simp at short
  | cons n ns ih =>
    by_cases low : gas < n
    · exact ⟨[], n, ns, rfl, by simp, by simpa⟩
    rw [List.sum_cons] at short
    obtain ⟨paid, k, skipped, rfl, fits, fails⟩ := ih (gas := gas - n) (by omega)
    exact ⟨n :: paid, k, skipped, rfl, by rw [List.sum_cons]; omega,
      by rw [List.sum_cons]; omega⟩

/-- After a successful opening, either probe order can pay a protected return
from the refunded balance. Supply its ordinary debits in execution order, with
no independent reservation or fault. An unpaid debit preserves the units left
by the completed prefix. Assume no local abandonment and fitting output on
success. The penalty tail still determines whether a trap funds a receipt. -/
theorem restaged_return (earlier body : List Event) (peak : Nat) (costs : List Nat)
    (rate : Tariff) (recordGas : Nat) (tail : Tail) (valid : limit ≤ ceiling)
    (start : trace limit earlier limit = some ⟨v, .success⟩)
    (order :
      (body = [event (.mintNft false), .debit 1 false, .debit 1 false, event (.toggle true)] ∧
        peak = 385) ∨
      (body = [event (.toggle true), .debit 1 false, .debit 1 false, event (.mintNft false)] ∧
        peak = 460)) :
    let whole := earlier ++ (body ++ costs.map (fun n => Event.debit n false))
    (∀ left, trace limit whole limit = some ⟨left, .success⟩ ↔
      max peak (280 + costs.sum) ≤ v ∧ left + 280 + costs.sum = v) ∧
    (max peak (280 + costs.sum) ≤ v →
      TraceBudget.publish rate recordGas limit whole false true tail =
        some (applied rate (limit - v + 280 + costs.sum + recordGas))) ∧
    (peak ≤ v → v < 280 + costs.sum →
      ∃ paid n skipped, costs = paid ++ n :: skipped ∧ paid.sum ≤ v - 280 ∧
        v - 280 - paid.sum < n ∧
        trace limit whole limit = some ⟨v - 280 - paid.sum, .trap⟩ ∧
        TraceBudget.publish rate recordGas limit whole false true tail =
          DirectBudget.rejected rate (limit - v + 280 + paid.sum) recordGas tail) := by
  intro whole
  have inside : v ≤ limit := (TraceBudget.trace_bound start).1
  have floor : 280 ≤ peak := by rcases order with ⟨_, rfl⟩ | ⟨_, rfl⟩ <;> decide
  have calls (r : Nat) :
      trace limit body v = some ⟨r, .success⟩ ↔ peak ≤ v ∧ r + 280 = v := by
    obtain ⟨forward, reverse⟩ := restaged_balance inside valid
    rcases order with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩
    · rw [forward]
      split <;> simp <;> omega
    · rw [reverse]
      repeat' split
      all_goals simp <;> omega
  have post (ns : List Nat) (r : Nat) :
      trace limit (ns.map (fun n => Event.debit n false)) (v - 280) =
        some ⟨r, .success⟩ ↔ ns.sum ≤ v - 280 ∧ r + ns.sum = v - 280 := by
    simpa [required, spent, net] using
      instructions_iff (v := v - 280) (rest := r) ns [] (by omega) valid
  have opened : trace limit whole limit =
      trace limit (body ++ costs.map (fun n => Event.debit n false)) v := by
    unfold whole
    rw [TraceBudget.append, start]
    rfl
  have resume (enough : peak ≤ v) : trace limit whole limit =
      trace limit (costs.map (fun n => Event.debit n false)) (v - 280) := by
    have ran := (calls (v - 280)).mpr ⟨enough, by omega⟩
    rw [opened, TraceBudget.append, ran]
    rfl
  have complete (left : Nat) : trace limit whole limit = some ⟨left, .success⟩ ↔
      max peak (280 + costs.sum) ≤ v ∧ left + 280 + costs.sum = v := by
    by_cases enough : peak ≤ v
    · rw [resume enough, post]
      omega
    rw [opened, TraceBudget.append]
    cases h : trace limit body v with
    | none => simp; omega
    | some r =>
      rcases r with ⟨balance, outcome⟩
      cases outcome with
      | success => exact (enough ((calls balance).mp h).1).elim
      | trap | quoteExceeded => simp; omega
  refine ⟨complete, ?_, ?_⟩
  · intro enough
    have done := (complete (v - 280 - costs.sum)).mpr ⟨enough, by omega⟩
    have bill : limit - (v - 280 - costs.sum) = limit - v + 280 + costs.sum := by omega
    simp [TraceBudget.publish, done, project, bill]
  · intro enough short
    obtain ⟨paid, n, skipped, split, fits, low⟩ :=
      first_unpaid costs (gas := v - 280) (by omega)
    have unpaid : v - 280 - paid.sum < n := by omega
    have done := (post paid (v - 280 - paid.sum)).mpr ⟨fits, Nat.sub_add_cancel fits⟩
    have stop : trace limit whole limit = some ⟨v - 280 - paid.sum, .trap⟩ := by
      rw [resume enough, split, List.map_append, TraceBudget.append, done]
      simp [trace, step, unpaid]
    refine ⟨paid, n, skipped, split, fits, unpaid, stop, ?_⟩
    have bill : limit - (v - 280 - paid.sum) = limit - v + 280 + paid.sum := by omega
    simp [TraceBudget.publish, stop, project, bill]

open Kotodama.SubscriptionBudget (Instruction queue cost)

/-- Unselected Oracle only. Assume the branch, payment and renewal flags,
bounded final JSON lengths and successful output retention of SubscriptionBudget.
An underfunded gas preflight reports the entire reserve as its explicit charge. -/
def subscriptionEvent (a : SubscriptionBudget.Action) : Event :=
  .scall fun budget =>
    let actual := SubscriptionBudget.accumulated 0 (queue a)
    let reply := if budget < actual then Reply.trap (some budget) else Reply.ok actual
    TraceBudget.reserveAll (minimum .subscription) (some reply) budget

/-- The opcode, the minimum for preparation and the measured queue price
are three separate checks. Only a successful callback refunds gas. -/
theorem subscription_step (a : SubscriptionBudget.Action) (inside : v ≤ limit)
    (valid : limit ≤ ceiling) :
    step limit v (subscriptionEvent a) = some (
      if 5 + max 4096 (cost a) ≤ v then ⟨v - (5 + cost a), .success⟩
      else ⟨if v < 5 then v else if v - 5 < 4096 then v - 5 else 0, .trap⟩) := by
  by_cases op : v < 5
  · simp [step, subscriptionEvent, op, show ¬5 + max 4096 (cost a) ≤ v by omega]
  simp only [step, subscriptionEvent, op, ↓reduceIte, invoke, TraceBudget.reserveAll,
    minimum, SubscriptionBudget.measured]
  by_cases low : v - 5 < 4096
  · simp only [low, ↓reduceIte, show ¬5 + max 4096 (cost a) ≤ v by omega]
    rfl
  have bound : v - 5 ≤ limit := by omega
  simp only [low, ↓reduceIte]
  rw [Dispatch.clean_dispatch _ _ _ _ (.inr rfl), Dispatch.quote_debited _ _ _ (Nat.le_refl _)]
  by_cases short : v - 5 < cost a
  · simp only [short, ↓reduceIte, show ¬5 + max 4096 (cost a) ≤ v by omega]
    rw [(Dispatch.records _ _).1,
        Dispatch.charged_trap _ _ bound valid (Nat.le_refl _) (Nat.le_refl _), Nat.sub_self]
    rfl
  simp only [short, ↓reduceIte, show 5 + max 4096 (cost a) ≤ v by omega, Nat.sub_add_eq]
  rw [(Dispatch.records _ _).1,
      Dispatch.charged_return _ _ bound valid (Nat.le_refl _) (Nat.le_of_not_lt short)]
  rfl

/-- Once preparation succeeds, the stage and the VM agree on completion.
A failed preflight preserves the prior queue even if publication is permitted. -/
theorem subscription_stage (prior : List Instruction) (a : SubscriptionBudget.Action)
    (accepted : Bool) (inside : v ≤ limit) (valid : limit ≤ ceiling) (entry : 5 + 4096 ≤ v) :
    SubscriptionBudget.dispatch prior limit (v - 5) accepted a =
      (step limit v (subscriptionEvent a),
        if accepted ∧ 5 + cost a ≤ v then prior ++ queue a else prior) := by
  rw [SubscriptionBudget.admission prior a accepted valid (by omega),
      subscription_step a inside valid]
  have op : ¬v < 5 := by omega
  have floor : ¬v - 5 < 4096 := by omega
  by_cases short : v - 5 < cost a
  · simp [op, floor, short, show ¬5 + max 4096 (cost a) ≤ v by omega,
      show ¬5 + cost a ≤ v by omega, Nat.not_le.mpr short, Nat.sub_eq_zero_of_le (Nat.le_of_lt short)]
  simp [floor, short, show 5 + max 4096 (cost a) ≤ v by omega,
    show 5 + cost a ≤ v by omega, Nat.le_of_not_lt short, Nat.sub_add_eq]

/-- After the reservation, a completed output error traps without a meter.
A resource refusal defers the invocation. Assume accurate error classification. -/
def subscriptionRefusal (isLocal : Bool) (owner : Nat) : Event :=
  let reply := if isLocal then Reply.deferHost owner else Reply.trap none
  .scall (TraceBudget.reserveAll (minimum .subscription) (some reply))

private theorem refusal_after_entry (earlier later : List Event) (isLocal : Bool) (owner : Nat)
    (rate : Tariff) (recordGas : Nat) (fits : Bool) (tail : Tail) (valid : limit ≤ ceiling)
    (start : trace limit earlier limit = some ⟨v, .success⟩) (entry : 5 + 4096 ≤ v) :
    let events := earlier ++ subscriptionRefusal isLocal owner :: later
    trace limit events limit = (if isLocal then none else some ⟨0, .trap⟩) ∧
    TraceBudget.publish rate recordGas limit events false fits tail =
      (if isLocal then none else DirectBudget.rejected rate limit recordGas tail) := by
  have inside : v ≤ limit := (TraceBudget.trace_bound start).1
  have refused : step limit v (subscriptionRefusal isLocal owner) =
      (if isLocal then none else some ⟨0, .trap⟩) := by
    cases isLocal
    · exact TraceBudget.full_unmetered inside valid entry
    have op : ¬v < 5 := by omega
    have floor : ¬v - 5 < 4096 := by omega
    simp only [step, subscriptionRefusal, op, ↓reduceIte, invoke, TraceBudget.reserveAll,
      minimum, floor]
    rw [Dispatch.clean_dispatch _ _ _ _ (.inr rfl), Dispatch.quote_debited _ _ _ (Nat.le_refl _),
        (Dispatch.records _ _).1, Dispatch.body_local _ _ (by omega) valid (Nat.le_refl _)]
    rfl
  simp only [TraceBudget.publish, TraceBudget.append, start, trace, refused]
  cases isLocal <;> simp [project]

/-- A checked document error can follow other staged effects, including a
payment. Restore even that prefix and settle only the completed error. -/
theorem subscription_error (prior pending : List Instruction) (earlier later : List Event)
    (isLocal : Bool) (owner : Nat) (rate : Tariff) (recordGas : Nat) (fits : Bool) (tail : Tail)
    (valid : limit ≤ ceiling) (start : trace limit earlier limit = some ⟨v, .success⟩)
    (entry : 5 + 4096 ≤ v) :
    let events := earlier ++ subscriptionRefusal isLocal owner :: later
    SubscriptionBudget.failed prior pending limit (v - 5) isLocal =
      (trace limit events limit, prior) ∧
    TraceBudget.publish rate recordGas limit events false fits tail =
      (if isLocal then none else DirectBudget.rejected rate limit recordGas tail) := by
  have inside : v ≤ limit := (TraceBudget.trace_bound start).1
  have rb := SubscriptionBudget.partial_rollback prior pending valid (show v - 5 ≤ limit by omega)
  have out := refusal_after_entry earlier later isLocal owner rate recordGas fits tail valid start entry
  refine ⟨?_, out.2⟩
  rw [out.1]
  cases isLocal
  · exact rb.2
  · exact rb.1

/-- The sticky output check precedes gas preflight. No affordability of
the attempted queue is required. No suffix executes or affects the fee. -/
theorem subscription_sticky (prior : List Instruction) (a : SubscriptionBudget.Action)
    (first : Fin (queue a).length) (why : SubscriptionBudget.Sticky) (owner : Nat)
    (earlier later : List Event) (rate : Tariff) (recordGas : Nat) (fits : Bool) (tail : Tail)
    (valid : limit ≤ ceiling) (start : trace limit earlier limit = some ⟨v, .success⟩)
    (entry : 5 + 4096 ≤ v) :
    let obs := SubscriptionBudget.blocked prior limit (v - 5) why a first
    let events := earlier ++ subscriptionRefusal (SubscriptionBudget.deferred why) owner :: later
    obs.internal = prior ∧ obs.exported = none ∧ obs.completed = trace limit events limit ∧
    TraceBudget.publish rate recordGas limit events false fits tail =
      (if SubscriptionBudget.deferred why then none else DirectBudget.rejected rate limit recordGas tail) := by
  have inside : v ≤ limit := (TraceBudget.trace_bound start).1
  have rb := SubscriptionBudget.no_export prior valid (show v - 5 ≤ limit by omega) why a first
  have out := refusal_after_entry earlier later (SubscriptionBudget.deferred why) owner rate
    recordGas fits tail valid start entry
  exact ⟨rb.2.2, rb.1, rb.2.1.trans out.1.symm, out.2⟩

/-! A single path may interleave ordinary debits, formula-18 rows and queues
that reserve the remaining gas. Assume the same decoded requests, measured
charges and healthy dispatch as above. Ordinary debits have no other effects.
All arithmetic in the funding calculation is unbounded. A threshold above
the machine ceiling cannot be reached by saturating a signed limit. -/
namespace Mixed

inductive Action where
  | plain (amount : Nat)
  | fixed (call : Call)
  | dynamic (call : NativeGas.Dynamic)
  | subscription (call : SubscriptionBudget.Action)

def encode : Action → Event
  | .plain n => .debit n false
  | .fixed c => event c
  | .dynamic c => dynamicEvent c
  | .subscription a => subscriptionEvent a

/-- The successful debit includes exactly one opcode for each dispatch. -/
def charge : Action → Nat
  | .plain n => n
  | .fixed c => 5 + (prices c).sum
  | .dynamic c => 5 + measured c
  | .subscription a => 5 + cost a

/-- Gas needed at entry, including the opcode. A dynamic queue also has
to pass the floor before it can test its measured price. -/
def demand : Action → Nat
  | .plain n => n
  | .fixed c => 5 + quote c
  | .dynamic c => 5 + max (minimum (dynamicFloor c)) (measured c)
  | .subscription a => 5 + max 4096 (cost a)

/-- No amount of gas can make a decoded empty batch succeed. -/
def allowed : Action → Bool
  | .dynamic c => !emptyBatch c
  | _ => true

/-- Balance left by a failed action. Before the preparation floor, only
an affordable opcode is charged. An entered dynamic failure keeps it all. -/
def unspent (v : Nat) : Action → Nat
  | .plain _ => v
  | .fixed _ => if v < 5 then v else v - 5
  | .dynamic c =>
    if v < 5 then v else if v - 5 < minimum (dynamicFloor c) then v - 5 else 0
  | .subscription _ =>
    if v < 5 then v else if v - 5 < 4096 then v - 5 else 0

theorem covered (a : Action) : charge a ≤ demand a := by
  cases a with
  | plain n => exact Nat.le_refl _
  | fixed c => exact Nat.add_le_add_left (covers c).1 _
  | dynamic _ | subscription _ => exact Nat.add_le_add_left (Nat.le_max_right _ _) _

theorem step_exact (a : Action) (inside : v ≤ limit) (valid : limit ≤ ceiling) :
    step limit v (encode a) = some (
      if allowed a ∧ demand a ≤ v then ⟨v - charge a, .success⟩
      else ⟨unspent v a, .trap⟩) := by
  cases a with
  | plain n =>
    simp only [encode, step, allowed, demand, charge, unspent]
    split <;> simp_all <;> omega
  | fixed c =>
    simp only [encode, allowed, demand, charge, unspent, true_and]
    split
    · rw [funded _ inside valid (by assumption), Nat.sub_add_eq]
    · exact unfunded c _ (by omega)
  | dynamic c =>
    simp only [encode, dynamic_step c inside valid, allowed, demand, charge, unspent,
      (preflight_exact c (show v - 5 ≤ limit by omega) valid).1, Nat.sub_add_eq]
    by_cases low : v < 5
    · simp [low, show ¬5 + max (minimum (dynamicFloor c)) (measured c) ≤ v by omega]
    by_cases floor : v - 5 < minimum (dynamicFloor c)
    · simp [low, floor, show ¬5 + max (minimum (dynamicFloor c)) (measured c) ≤ v by omega]
    by_cases short : v - 5 < measured c
    · simp [low, floor, short, show ¬5 + max (minimum (dynamicFloor c)) (measured c) ≤ v by omega,
        Nat.sub_eq_zero_of_le (Nat.le_of_lt short)]
    cases emptyBatch c <;>
      simp [low, floor, short, show 5 + max (minimum (dynamicFloor c)) (measured c) ≤ v by omega]
  | subscription b =>
    simp only [encode, subscription_step b inside valid, allowed, demand, charge, unspent, true_and]

def peak : List Action → Nat
  | [] => 0
  | a :: as => max (demand a) (charge a + peak as)

def debit (actions : List Action) : Nat := (actions.map charge).sum

theorem debit_le (actions : List Action) : debit actions ≤ peak actions := by
  induction actions with
  | nil => simp [peak, debit]
  | cons a as ih =>
    simp only [debit, List.map_cons, List.sum_cons, peak] at *
    omega

/-- Success is equivalent to a well-formed path and sufficient initial
funding. Only the actual charge carries to the next event. -/
theorem success_iff (actions : List Action) (inside : v ≤ limit) (valid : limit ≤ ceiling) :
    trace limit (actions.map encode) v = some ⟨rest, .success⟩ ↔
      actions.all allowed ∧ peak actions ≤ v ∧ rest + debit actions = v := by
  induction actions generalizing v with
  | nil => simp [trace, peak, debit, eq_comm]
  | cons a as ih =>
    simp only [List.map_cons, trace, step_exact a inside valid, List.all_cons,
      Bool.and_eq_true, peak, debit, List.sum_cons]
    by_cases fits : allowed a ∧ demand a ≤ v
    · have paid := covered a
      rw [if_pos fits]
      simp only [fits.1, true_and, ↓reduceIte]
      rw [ih (by omega)]
      apply and_congr_right
      intro _
      simp only [debit]
      omega
    rw [if_neg fits]
    have impossible : ¬((allowed a ∧ as.all allowed) ∧
        max (demand a) (charge a + peak as) ≤ v ∧
        rest + (charge a + (as.map charge).sum) = v) := by
      rintro ⟨⟨ok, _⟩, enough, _⟩
      exact fits ⟨ok, by omega⟩
    simp only [impossible]
    simp

/-- Any path rejected by the funding or request checks has a funded prefix
and a first failing action at the exact post-refund balance. -/
theorem first_failure (actions : List Action)
    (fails : ¬(actions.all allowed ∧ peak actions ≤ v)) :
    ∃ before a after, actions = before ++ a :: after ∧
      before.all allowed ∧ peak before ≤ v ∧
      ¬(allowed a ∧ demand a ≤ v - debit before) := by
  induction actions generalizing v with
  | nil => simp [peak] at fails
  | cons a as ih =>
    by_cases funded : allowed a ∧ demand a ≤ v
    · have paid := covered a
      simp only [List.all_cons, funded.1, Bool.true_and, peak] at fails
      have tail : ¬(as.all allowed ∧ peak as ≤ v - charge a) := by
        rintro ⟨ok, enough⟩
        exact fails ⟨ok, by omega⟩
      obtain ⟨before, b, after, split, ok, fits, low⟩ := ih tail
      refine ⟨a :: before, b, after, by simp [split], by simp [funded.1, ok], ?_, ?_⟩
      · rw [peak]
        omega
      · simpa [debit, Nat.sub_add_eq] using low
    exact ⟨[], a, as, rfl, rfl, Nat.zero_le _, by simpa [debit] using funded⟩

/-- At that first failure the unpaid suffix cannot affect the charge.
An entered dynamic failure can therefore exhaust even a large balance. -/
theorem rejection (before : List Action) (a : Action) (later : List Event)
    (rate : Tariff) (recordGas : Nat) (fits : Bool) (tail : Tail) (valid : limit ≤ ceiling)
    (ok : before.all allowed) (funded : peak before ≤ limit)
    (fails : ¬(allowed a ∧ demand a ≤ limit - debit before)) :
    TraceBudget.publish rate recordGas limit (before.map encode ++ encode a :: later)
        false fits tail =
      DirectBudget.rejected rate (limit - unspent (limit - debit before) a) recordGas tail := by
  have paid := Nat.le_trans (debit_le before) funded
  have done := (success_iff (rest := limit - debit before) before (Nat.le_refl _) valid).mpr
    ⟨ok, funded, Nat.sub_add_cancel paid⟩
  unfold TraceBudget.publish
  rw [TraceBudget.append, done]
  simp [trace, step_exact a (Nat.sub_le limit (debit before)) valid, fails, project]

/-- A direct successful charge includes controller work once, after all
native reserves have been released. -/
theorem receipt (actions : List Action) (rate : Tariff) (recordGas : Nat) (tail : Tail)
    (valid : limit ≤ ceiling) (ok : actions.all allowed) (fits : peak actions ≤ limit) :
    TraceBudget.publish rate recordGas limit (actions.map encode) false true tail =
      some (applied rate (debit actions + recordGas)) := by
  have paid := Nat.le_trans (debit_le actions) fits
  have done := (success_iff (rest := limit - debit actions) actions (Nat.le_refl _) valid).mpr
    ⟨ok, fits, Nat.sub_add_cancel paid⟩
  simp [TraceBudget.publish, done, project, Nat.sub_sub_self paid]

/-- The two orders have the same net charge. After a mint for the
current owner, its refund is available for the batch. In reverse order
the full mint quote must still be affordable after the batch and move. -/
theorem mixed_boundaries :
    let mint := Action.fixed (.mintNft false)
    let batch := Action.dynamic (.batch 1)
    let forward := [mint, .plain 2, batch]
    let reverse := [batch, .plain 2, mint]
    (peak forward, debit forward, peak reverse, debit reverse,
      allowed (.dynamic (.batch 0)), unspent 20 batch, unspent 184 batch, unspent 384 mint) =
    (392, 392, 572, 392, false, 15, 0, 379) := by
  rfl

/-- With usage first, the batch can spend part of the returned reserve.
At the preparation floor, one more state byte changes success to a trap. -/
theorem subscription_boundaries :
    let usage := Action.subscription (.usage 3840)
    let batch := Action.dynamic (.batch 1)
    (peak [usage, batch], debit [usage, batch], peak [batch, usage], debit [batch, usage],
      step 4101 4100 (encode usage), step 4101 4101 (encode (.subscription (.usage 4032))),
      step 4101 4101 (encode (.subscription (.usage 4033))),
      step 4101 4101 (subscriptionRefusal true 0), step 4101 4101 (subscriptionRefusal false 0)) =
    (4101, 4094, 4286, 4094, some ⟨4095, .trap⟩, some ⟨0, .success⟩, some ⟨0, .trap⟩,
      none, some ⟨0, .trap⟩) := by
  rfl

end Mixed

end Kotodama.OracleTrace
