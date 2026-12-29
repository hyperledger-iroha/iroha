import Fastpq.Security.CompactFields
import Fastpq.Security.RuntimeScopes

/-! The charged slice length reader before and after the TLS change in
norito/core.rs (baseline 1d2221496371). Observations are the returned length
and prefix size or failure stage, the payload high-water mark and the store
of counter owners. The synchronous Runtime semantics assumes live scopes,
an accurate cached minimum and no interfering counter writes. The failure
stage omits decode-attempt diagnostics. The models concern normal returns. -/

namespace Fastpq.Security.FieldDebit
open Fastpq.Security.Runtime NoritoScope NoritoScope.Order
open NoritoProof (Bytes digits)
open DecoderRefinement (writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 600000
noncomputable section

/-- decode_varint_from_slice. The tenth group has only one bit left.
Combine disjoint payloads from the high end using base 128. -/
def groups : Nat → Bool → Bytes → Option (Nat × Nat)
  | 0, _, _ | _, _, [] => none
  | k+1, later, b::bs =>
    if b.toNat < 128 then
      if (later = true ∧ b.toNat = 0) ∨ (k = 0 ∧ 1 < b.toNat) then none
      else some (b.toNat,1)
    else (groups k true bs).map (fun r => (b.toNat-128+128*r.1,1+r.2))

private theorem bound (k : Nat) (later : Bool) (bs : Bytes) (n used : Nat)
    (ok : groups (k+1) later bs = some (n,used)) : n < 2*128^k := by
  induction k generalizing later bs n used with
  | zero =>
    cases bs with
    | nil => contradiction
    | cons b bs =>
      simp only [groups,Option.map_none] at ok
      split at ok
      · split at ok
        · contradiction
        · rename_i valid
          have limit : ¬1 < b.toNat := fun h => valid (Or.inr ⟨trivial,h⟩)
          cases ok; simp; omega
      · contradiction
  | succ k ih =>
    cases bs with
    | nil => contradiction
    | cons b bs =>
      rw [groups] at ok
      rw [Nat.pow_succ]
      have pos : 0 < 128^k := Nat.pow_pos (by decide)
      split at ok
      · split at ok
        · contradiction
        · cases ok; omega
      · cases hg : groups (k+1) true bs with
        | none => simp [hg] at ok
        | some p =>
          have small := ih true bs p.1 p.2 hg
          have := b.toNat_lt
          rw [hg,Option.map_some] at ok
          cases ok
          omega

private theorem takeThen {p : Prop} [Decidable p] {α : Type} {x y : α} (h : p) :
    (if p then x else y) = x := by simp [h]

private theorem takeElse {p : Prop} [Decidable p] {α : Type} {x y : α} (h : ¬p) :
    (if p then x else y) = y := by simp [h]

private theorem encoded (k n : Nat) (later : Bool) (tail : Bytes)
    (fit : n < 2*128^k) (minimal : later = true → 0 < n) :
    groups (k+1) later (digits (k+1) n ++ tail) =
      some (n,(digits (k+1) n).length) := by
  induction k generalizing n later with
  | zero =>
    simp only [Nat.pow_zero,Nat.mul_one] at fit
    have h : n.toUInt8.toNat = n := by rw [Nat.toUInt8,UInt8.toNat_ofNat']; omega
    rw [digits,takeThen (by omega),List.cons_append,groups,h,takeThen (by omega),
      takeElse (fun bad => bad.elim (fun z => (Nat.ne_of_gt (minimal z.1)) z.2)
        (fun z => (show ¬1 < n by omega) z.2))]
    rfl
  | succ k ih =>
    rw [digits]
    split
    · next lt =>
      have h : n.toUInt8.toNat = n := by rw [Nat.toUInt8,UInt8.toNat_ofNat']; omega
      rw [List.cons_append,groups,h,takeThen lt,
        takeElse (fun bad => bad.elim (fun z => (Nat.ne_of_gt (minimal z.1)) z.2)
          (fun z => Nat.succ_ne_zero _ z.1))]
      rfl
    · rw [Nat.pow_succ] at fit
      have h : (128+n%128).toUInt8.toNat = 128+n%128 := by
        rw [Nat.toUInt8,UInt8.toNat_ofNat']; omega
      rw [List.cons_append,groups,h,takeElse (by omega),ih _ true (by omega) (by omega)]
      simp only [Option.map_some,List.length_cons,Option.some.injEq,Prod.mk.injEq]
      constructor <;> omega

/-- No layout validation is inserted into this charged reader. The
compact bit alone selects the layout. A fixed field needs eight bytes. -/
def readPrefix (flags : UInt8) (bs : Bytes) : Option (Nat × Nat) :=
  if flags &&& 2 != 0 then groups 10 false bs
  else (CompactFields.fixed 8 (bs.take 8)).map fun n => (n,8)

theorem width (flags : UInt8) (bs : Bytes) (n used : Nat)
    (ok : readPrefix flags bs = some (n,used)) : n < 2^64 := by
  unfold readPrefix at ok
  split at ok
  · exact bound 9 false bs n used ok
  · cases hf : CompactFields.fixed 8 (bs.take 8) with
    | none => simp [hf] at ok
    | some m =>
      rw [hf,Option.map_some] at ok
      cases ok
      exact (CompactFields.fixed_iff.mp hf).1

def encode (flags : UInt8) (n : Nat) :=
  if flags &&& 2 != 0 then digits 10 n else writeLE 8 n

theorem roundtrip (flags : UInt8) (n : Nat) (tail : Bytes) (fit : n < 2^64) :
    readPrefix flags (encode flags n ++ tail) = some (n,(encode flags n).length) := by
  unfold readPrefix encode
  split
  · exact encoded 9 n false tail fit (by simp)
  · have take : (writeLE 8 n ++ tail).take 8 = writeLE 8 n := by
      simpa only [CompactFields.width] using List.take_left (l₁ := writeLE 8 n) (l₂ := tail)
    rw [take,CompactFields.fixed_iff.mpr ⟨fit,rfl⟩,CompactFields.width]
    rfl

structure Payload where
  base : Nat
  len : Nat
  high : Nat
  flags : Option UInt8

/-- DecodeTls::record_access, including a pointer before the payload
and saturated end offsets on 64-bit hosts. -/
def mark (ptr used : Nat) (p : Option Payload) : Option Payload :=
  p.map fun s =>
    if used = 0 ∨ ptr < s.base then s
    else
      let stop := min (2^64-1) (ptr-s.base+used)
      { s with high := if stop > s.len then s.len else max stop s.high }

structure Active where
  chain : Chain
  start : Nat

def Active.ids (a : Active) := layers a.chain a.start

structure Tls where
  thread : Thread
  start : Nat
  payload : Option Payload
  selected : Option UInt8

def Tls.active (s : Tls) : Active := ⟨s.thread.scope.head,s.start⟩

def Tls.effective (s : Tls) : UInt8 :=
  (s.selected.or (s.payload.bind Payload.flags)).getD 2

/-- The TLS cache is the minimum of the visible owners' field limits.
Without any owners the ceiling is u64::MAX. -/
def tightest (s : Store) : List Address → Nat
  | [] => 2^64-1
  | i :: is => min (s i).field (tightest s is)

private theorem tightest_exact (s : Store) (ids : List Address) (n : Nat) (fit : n < 2^64) :
    n ≤ tightest s ids ↔ ∀ i ∈ ids, n ≤ (s i).field := by
  induction ids with
  | nil => simp [tightest]; omega
  | cons i ids ih => simp [tightest,Nat.le_min,ih]

private theorem sameOwners (a : Active) (i : Address) :
    i ∈ a.ids ↔ i ∈ visible a.chain := by
  rw [Active.ids,layers_exact,Runtime.ordered,List.mem_append,or_comm,← List.mem_append,
    List.take_append_drop]

def allows (a : Active) (s : Store) (n : Nat) : Bool :=
  a.ids.all fun i => decide (n ≤ (s i).field)

/-- The old check_decode_field_length and the receiver method both call
refuse_decode_field_length on the cold path. That walk rereads TLS. -/
def checkField (cached cold : Active) (s : Store) (n : Nat) : Bool :=
  if n ≤ tightest s (visible cached.chain) then true else allows cold s n

theorem ceiling (a : Active) (s : Store) (n : Nat) (fit : n < 2^64) :
    checkField a a s n = allows a s n := by
  unfold checkField
  split
  · next h =>
    have ok := (tightest_exact s _ n fit).mp h
    symm
    exact List.all_eq_true.mpr fun i hi => decide_eq_true (ok i ((sameOwners a i).mp hi))
  · rfl

inductive Reply where
  | lengthMismatch | fieldLimit | allocationLimit
  | ok (value used : Nat)
  deriving Repr, DecidableEq

structure Return where
  reply : Reply
  payload : Option Payload
  store : Store

/-- The checked usize conversion follows the debit, even for a small host. -/
def finish (bits n used : Nat) (p : Option Payload) (r : Bool × Store) : Return :=
  if r.1 then
    if n < 2^bits then ⟨.ok n used,p,r.2⟩ else ⟨.lengthMismatch,p,r.2⟩
  else ⟨.allocationLimit,p,r.2⟩

/-- Separate TLS acquisitions in the old free functions. The prefix read
mutates payload access only. The global counters are shared across calls. -/
structure Lookups where
  check : Active
  cold : Active
  debit : Active

def NonReentrant (s : Tls) (l : Lookups) : Prop :=
  l.check = s.active ∧ l.cold = s.active ∧ l.debit = s.active

def previous (s : Tls) (l : Lookups) (bits ptr : Nat) (flags : UInt8) (bs : Bytes) : Return :=
  match readPrefix flags bs with
  | none => ⟨.lengthMismatch,s.payload,s.thread.store⟩
  | some (n,used) =>
    let p := mark ptr used s.payload
    if checkField l.check l.cold s.thread.store n then
      finish bits n used p (reserve .bytes n s.thread.store l.debit.ids)
    else ⟨.fieldLimit,p,s.thread.store⟩

/-- DecodeTls::read_charged_field_len reuses the receiver for the cached
check and with_active_in. Only the cold refusal walk reacquires the slot. -/
def charged (s : Tls) (cold : Active) (bits ptr : Nat) (flags : UInt8) (bs : Bytes) : Return :=
  match readPrefix flags bs with
  | none => ⟨.lengthMismatch,s.payload,s.thread.store⟩
  | some (n,used) =>
    let p := mark ptr used s.payload
    if checkField s.active cold s.thread.store n then
      finish bits n used p (reserve .bytes n s.thread.store s.active.ids)
    else ⟨.fieldLimit,p,s.thread.store⟩

/-- No restriction on input bytes, flag words, budget order or host width. -/
theorem explicit (s : Tls) (l : Lookups) (bits ptr : Nat) (flags : UInt8) (bs : Bytes)
    (stable : NonReentrant s l) :
    previous s l bits ptr flags bs = charged s s.active bits ptr flags bs := by
  unfold previous charged
  rw [stable.1,stable.2.1,stable.2.2]

/-- The old wrapper acquired the effective flags before the prefix call. -/
theorem ambient (s before : Tls) (l : Lookups) (bits ptr : Nat) (bs : Bytes)
    (flags : before.selected = s.selected)
    (payloadFlags : before.payload.bind Payload.flags = s.payload.bind Payload.flags)
    (stable : NonReentrant s l) :
    previous s l bits ptr before.effective bs = charged s s.active bits ptr s.effective bs := by
  rw [explicit _ _ _ _ _ _ stable]
  unfold Tls.effective
  rw [flags,payloadFlags]

abbrev Observation := Reply × Option Payload × List Usage

def observe (ids : List Address) (r : Return) : Observation :=
  (r.reply,r.payload,snapshot r.store ids)

def debitReply (n used : Nat) (p : Option Payload) (r : Bool × List Usage) : Observation :=
  (if r.1 then .ok n used else .allocationLimit,p,r.2)

/-- Independent residual-budget description. Every layer must admit the
field before the first cumulative debit. A later refusal retains the
debits made to earlier owners. -/
def expected (ptr : Nat) (p : Option Payload) (balances : List Usage)
    (raw : Option (Nat × Nat)) : Observation :=
  match raw with
  | none => (.lengthMismatch,p,balances)
  | some (n,used) =>
    let next := mark ptr used p
    if balances.all (fun b => decide (n ≤ b.field)) then
      debitReply n used next (debit .bytes n balances)
    else (.fieldLimit,next,balances)

private theorem paid64 (a : Active) (s : Store) (p : Option Payload) (n used : Nat)
    (fit : n < 2^64) :
    observe a.ids (finish 64 n used p (reserve .bytes n s a.ids)) =
      debitReply n used p (debit .bytes n (snapshot s a.ids)) := by
  rw [← reserve_exact .bytes n s a.ids (layers_nodup a.chain a.start)]
  cases ok : (reserve .bytes n s a.ids).1 <;>
    simp [observe,finish,debitReply,Runtime.project,ok,fit]

/-- Both explicit readers refine the same residual-budget program. Width
follows from the prefix parser, including the tenth compact group. -/
theorem current64 (s : Tls) (ptr : Nat) (flags : UInt8) (bs : Bytes) :
    observe s.active.ids (charged s s.active 64 ptr flags bs) =
      expected ptr s.payload (snapshot s.thread.store s.active.ids) (readPrefix flags bs) := by
  unfold charged
  cases ok : readPrefix flags bs with
  | none => rfl
  | some p =>
    rcases p with ⟨n,used⟩
    have fit := width _ _ _ _ ok
    have eq : allows s.active s.thread.store n =
        (snapshot s.thread.store s.active.ids).all (fun b => decide (n ≤ b.field)) := by
      simp [allows,snapshot,List.all_map,Function.comp_def,view]
    simp only [expected,ceiling _ _ _ fit,eq]
    split
    · exact paid64 _ _ _ _ _ fit
    · rfl

theorem previous64 (s : Tls) (l : Lookups) (ptr : Nat) (flags : UInt8) (bs : Bytes)
    (stable : NonReentrant s l) :
    observe s.active.ids (previous s l 64 ptr flags bs) =
      expected ptr s.payload (snapshot s.thread.store s.active.ids) (readPrefix flags bs) := by
  rw [explicit _ _ _ _ _ _ stable,current64]

theorem refused (s : Tls) (ptr : Nat) (flags : UInt8) (bs : Bytes) (n used : Nat)
    (parsed : readPrefix flags bs = some (n,used)) (before : List Usage)
    (b : Usage) (after : List Usage)
    (live : snapshot s.thread.store s.active.ids = before ++ b::after)
    (admit : ∀ a ∈ before ++ b::after, n ≤ a.field)
    (paid : ∀ a ∈ before, n ≤ a.bytes) (short : b.bytes < n) :
    observe s.active.ids (charged s s.active 64 ptr flags bs) =
      (.allocationLimit,mark ptr used s.payload,before.map (spend .bytes n) ++ b::after) := by
  rw [current64,parsed,live]
  have h : (before ++ b::after).all (fun a => decide (n ≤ a.field)) = true :=
    List.all_eq_true.mpr fun a ha => decide_eq_true (admit a ha)
  simp only [expected,h,refusal .bytes n before b after paid short]
  rfl

-- Compact minimality, truncation, tenth-group overflow, fixed-width
-- truncation and a tail byte past a valid length.
example : readPrefix 2 [128,0] = none := by decide
example : readPrefix 2 [129] = none := by decide
example : readPrefix 2 [128,128,128,128,128,128,128,128,128,2] = none := by decide
example : readPrefix 0 [0,0,0,0,0,0,0] = none := by decide
example : readPrefix 255 [128,1,42] = some (128,2) := by decide
example : readPrefix 0 [1,2,0,0,0,0,0,0,42] = some (513,8) := by decide

end
end Fastpq.Security.FieldDebit
