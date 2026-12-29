import Kotodama.TraceBudget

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

/-- A mint for the current owner can release its transfer reservation to
a subsequent toggle. One unit less than the peak fails at the first quote. -/
theorem checked :
    let cs := [Call.mintNft false, .toggle true]
    let xs := cs.map event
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

end Kotodama.OracleTrace
