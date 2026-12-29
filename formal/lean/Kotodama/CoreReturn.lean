import Kotodama.Dispatch
import Kotodama.QueryBudget

/-!
# Measured Core charges on normal return

These fifteen rows match the returned-scope branch in
`kotodama_toolchain/src/bin/koto/gas/charges.rs`. Assume the selected ABI V1
or runtime lifecycle Core handler, successful argument and state checks,
a retained queue, correct tariffs and faithful measurement. As in Dispatch,
assume public registers, healthy logging, successful isolation and no
independent balance change. In `charged`, v is the available balance after
the five-gas SCALL. The entire balance is reserved.

`Fits` uses the compiler's conservative envelope limit as a payload bound.
`Framed` makes the additional header and digest premise explicit. Neither
predicate establishes that any particular payload can be decoded or allocated.
The trap lemmas concern supplied replies. No result bounds the physical
reservation by the returned price or establishes authorization, finality,
rollback of state, fees or freedom from panics.
-/
namespace Kotodama.CoreReturn
open Kotodama.NativeGas Kotodama.Dispatch
open Kotodama.QueryBudget (setup rate weight)

inductive Operation
  | availability | daily | holding | propose | approve | cancel | finalize
  | depth | bulk | touch | verifyProof | spend | accountAlias | parameter | instance
  deriving DecidableEq, Repr

/-- `first` is the depth register, complete register/transfer pair count,
AXT payload length or serialized query reply length as appropriate.
Touch charges the data space ID and the optional manifest separately.
An absent manifest or proof contributes zero payload bytes. -/
structure Work where
  first : Nat
  manifest : Nat
  deriving Repr

def Fits (r : Operation) (w : Work) : Prop :=
  match r with
  | .bulk => w.first ≤ 256
  | .touch => w.first ≤ 1048576 ∧ w.manifest ≤ 1048576
  | .verifyProof | .spend | .accountAlias | .parameter | .instance => w.first ≤ 1048576
  | _ => True

def amount (r : Operation) (w : Work) : Nat :=
  match r with
  | .availability | .daily | .holding | .propose | .approve | .cancel =>
    measured (.control false)
  | .finalize => measured (.control true)
  | .depth => if w.first = 0 then 16 else max 16 128
  | .bulk => max 16 (w.first * 200 + w.first * 180)
  | .touch => 16 + (w.first + w.manifest)
  | .verifyProof => 64 + w.first
  | .spend => 16 + w.first
  | .accountAlias | .parameter | .instance =>
    setup .singular + weight (rate .singular) 1 w.first

/-- Upper bound on the successful host debit, excluding SCALL. The three singular queries
bill a single item and the published payload, without page traversal. -/
def limit : Operation → Nat
  | .availability | .daily | .holding | .propose | .approve | .cancel | .depth => 128
  | .finalize => 32896
  | .bulk => 97280
  | .touch => 2097168
  | .verifyProof => 1048640
  | .spend => 1048592
  | .accountAlias | .parameter | .instance => 2098402

def floor : Operation → Nat
  | .accountAlias | .parameter | .instance => 1000
  | _ => 1

theorem bounded (r : Operation) (w : Work) (valid : Fits r w) :
    floor r ≤ amount r w ∧ amount r w ≤ limit r := by
  cases r <;> simp [Fits, amount, measured, limit, floor, setup, rate, weight,
    QueryBudget.base, QueryBudget.offset] at * <;> (first | split <;> omega | omega)

/-- A validated or published envelope includes a seven-byte header
and a 32-byte digest. The one-MiB maximum applies to each envelope
independently. The zero-length branch also covers an absent argument. -/
def Framed (r : Operation) (w : Work) : Prop :=
  match r with
  | .touch => 7 + w.first + 32 ≤ 1048576 ∧ 7 + w.manifest + 32 ≤ 1048576
  | .verifyProof | .spend | .accountAlias | .parameter | .instance =>
    7 + w.first + 32 ≤ 1048576
  | _ => Fits r w

def slack : Operation → Nat
  | .touch | .accountAlias | .parameter | .instance => 78
  | .verifyProof | .spend => 39
  | _ => 0

theorem framed (r : Operation) (w : Work) (valid : Framed r w) :
    Fits r w ∧ amount r w + slack r ≤ limit r := by
  cases r <;> simp [Framed, Fits, amount, measured, limit, slack, setup, rate,
    weight, QueryBudget.base, QueryBudget.offset] at * <;> (first | split <;> omega | omega)

theorem fits_machine (r : Operation) : limit r + 5 < ceiling := by
  cases r <;> decide

theorem not_saturated (r : Operation) (w : Work) (valid : Fits r w) :
    min ceiling (amount r w) = amount r w := by
  have := (bounded r w valid).2
  have := fits_machine r
  omega

theorem charged (r : Operation) (w : Work) (valid : Fits r w)
    {v cap : Nat} (inside : v ≤ cap) (machine : cap ≤ ceiling) (funded : amount r w ≤ v)
    (logging : Bool) :
    floor r ≤ v ∧
    completed (bill cap v v logging false (.ok (amount r w))) =
      some ⟨v - amount r w, .success⟩ ∧
    v + 5 - (v - amount r w) ≤ limit r + 5 := by
  have h := bounded r w valid
  rw [charged_return false logging inside machine (Nat.le_refl _) funded]
  exact ⟨by omega, rfl, by omega⟩

theorem metered_rejection {v cap a : Nat} (inside : v ≤ cap) (machine : cap ≤ ceiling)
    (funded : a ≤ v) (logging : Bool) :
    completed (bill cap v v logging false (.trap (some a))) = some ⟨v - a, .trap⟩ := by
  rw [charged_trap false logging inside machine (Nat.le_refl _) funded]
  rfl

theorem unmetered_loss {v cap : Nat} (inside : v ≤ cap) (machine : cap ≤ ceiling)
    (logging : Bool) :
    completed (bill cap v v logging false (.trap none)) = some ⟨0, .trap⟩ := by
  rw [unmetered false logging inside machine (Nat.le_refl _), Nat.sub_self]
  rfl

theorem return_only (r : Operation) :
    ∃ v, floor r ≤ v ∧ v + 5 ≤ ceiling ∧ limit r < v ∧
      completed (bill ceiling v v false false (.trap none)) = some ⟨0, .trap⟩ := by
  have h := fits_machine r
  have hf : floor r ≤ limit r := by cases r <;> decide
  refine ⟨limit r + 1, by omega, by omega, by omega, ?_⟩
  exact unmetered_loss (by omega) (Nat.le_refl _) false

theorem no_export {v cap : Nat} (inside : v ≤ cap) (machine : cap ≤ ceiling)
    (logging : Bool) (owner : Nat) :
    completed (bill cap v v logging false (.deferHost owner)) = none := by
  rw [body_local false logging inside machine (Nat.le_refl _) owner]
  rfl

structure Step where
  op : Operation
  work : Work
  ok : Fits op work

def actual : List Step → Nat
  | [] => 0
  | s :: rest => 5 + amount s.op s.work + actual rest

def budget : List Step → Nat
  | [] => 0
  | s :: rest => 5 + limit s.op + budget rest

theorem sequence_bound (xs : List Step) : actual xs ≤ budget xs := by
  induction xs with
  | nil => exact Nat.le_refl _
  | cons step tail ih =>
    have h := (bounded _ _ step.ok).2
    simp only [actual, budget]
    omega

/-- Net refund is available to the next syscall. No separate caller debits are modeled. -/
def admitted : List Step → Nat → Prop
  | [], _ => True
  | s :: rest, v => 5 + amount s.op s.work ≤ v ∧
      admitted rest (v - 5 - amount s.op s.work)

theorem success_iff (xs : List Step) (v : Nat) : admitted xs v ↔ actual xs ≤ v := by
  induction xs generalizing v with
  | nil => simp [admitted, actual]
  | cons step rest ih =>
    rw [admitted, actual, ih]
    omega

theorem budget_suffices (xs : List Step) (v : Nat) (fits : budget xs ≤ v) : admitted xs v :=
  (success_iff xs v).mpr (Nat.le_trans (sequence_bound xs) fits)

/-- Abstract maximum witnesses for `Fits`. The framed payloads below
have strictly smaller maxima. -/
def edge : Operation → Work
  | .bulk => ⟨256, 0⟩
  | _ => ⟨1048576, 1048576⟩

theorem tight_in_model (r : Operation) : Fits r (edge r) ∧ amount r (edge r) = limit r := by
  cases r <;> simp [Fits, edge, amount, measured, limit, setup, weight, rate,
    QueryBudget.base, QueryBudget.offset]

theorem minimal (r : Operation) (n : Nat) :
    (∀ w, Fits r w → amount r w ≤ n) ↔ limit r ≤ n := by
  constructor
  · intro h
    exact (tight_in_model r).2 ▸ h (edge r) (tight_in_model r).1
  · intro h w fits
    exact Nat.le_trans (bounded r w fits).2 h

theorem callback_overrun {v cap a : Nat} (short : v < a) (logging : Bool) :
    completed (bill cap v v logging false (.ok a)) = none ∧
    completed (bill cap v v logging false (.trap (some a))) = none := by
  obtain ⟨ok, err⟩ := overrun (cap := cap) false logging (Nat.le_refl _) short
  rw [ok, err]
  exact ⟨rfl, rfl⟩

/-- A body deferral consumes the reserve internally but has no VM verdict. -/
theorem distinction (v cap : Nat) (inside : v ≤ cap) (machine : cap ≤ ceiling)
    (logging : Bool) (owner : Nat) :
    (bill cap v v logging false (.deferHost owner)).remaining = 0 ∧
    completed (bill cap v v logging false (.deferHost owner)) ≠
    completed (bill cap v v logging false (.trap none)) := by
  rw [no_export inside machine, unmetered_loss inside machine,
    body_local false logging inside machine (Nat.le_refl _) owner]
  simp

/-- Distinguish the no-op, complete NFT pairs, absent arguments and
largest abstract framed bytes. A singular lookup must pay for one item. -/
theorem checked :
    amount .depth ⟨0, 0⟩ = 16 ∧ amount .depth ⟨1, 0⟩ = 128 ∧
    amount .bulk ⟨0, 0⟩ = 16 ∧ amount .bulk ⟨1, 0⟩ = 380 ∧
    amount .bulk ⟨256, 0⟩ = 97280 ∧ amount .finalize ⟨0, 0⟩ = 32896 ∧
    amount .touch ⟨1, 0⟩ = 17 ∧ amount .touch ⟨1048537, 1048537⟩ = 2097090 ∧
    amount .verifyProof ⟨0, 0⟩ = 64 ∧ amount .verifyProof ⟨1048537, 0⟩ = 1048601 ∧
    amount .spend ⟨1048537, 0⟩ = 1048553 ∧
    amount .accountAlias ⟨0, 0⟩ = 1250 ∧ amount .parameter ⟨1048537, 0⟩ = 2098324 ∧
    floor .instance = 1000 ∧ floor .touch = 1 ∧
    completed (bill 128 128 128 true false (.trap (some 16))) = some ⟨112, .trap⟩ ∧
    completed (bill 128 128 128 false false (.trap none)) = some ⟨0, .trap⟩ ∧
    completed (bill 128 128 128 false false (.deferHost 9)) = none ∧
    completed (bill 128 128 128 false false (.ok 129)) = none := by
  decide

end Kotodama.CoreReturn
