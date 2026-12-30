import FastpqDeployTapeDigitGrant

/-! Retained destination for one admitted Quantity. Each visit supplies
the signed mantissa payload, the reply of the logical work probe and
the result of the remaining exact field walk. A grant first occurs at
the mantissa callback, before scale or decimal checks. A retry retains
the original allocation even when the rest of that walk fails.

The request stored with a lease records its origin for the proof.
TODO: connect the field replies and work charges to the enclosing
Norito walk and its unchanged-source check across attempts. -/

-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn decode_payload_retained(
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn recheck_payload(bytes: &[u8]) -> Result<(), Error> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn reset(&mut self) {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn finish(self) -> Result<ChargedQuantity, Self> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn finish(self) -> Result<QuantityDecodePlan, Error> {
-- Rust: crates/iroha_primitives/src/numeric.rs::fn validate_decimal_parts_observed<E>(
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) fn canonical_twos_payload(bytes: &[u8]) -> Result<(&[u8], usize), ncore::Error> {
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) struct CanonicalNativeDigits {
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) fn from_prepared_quantity_digits(digits: Vec<NativeBigDigit>) -> Self {
-- Rust: crates/iroha_allocation/src/lib.rs::impl std::ops::Deref for RefundRoute {
-- Rust: crates/iroha_allocation/src/lib.rs::impl AllocationCharge {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct QuantityDestination {
namespace Fastpq.Security.DeployTapeRetained
open DeployTapeBacking (Input Failure)
open DeployTapeDigitGrant (Lease acquire)
open DeployTapeDigits (pack prepare magnitude)
open FundedTape (Quantity)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
set_option maxHeartbeats 520000
set_option maxRecDepth 8192
set_option exponentiation.threshold 640

def canonical (bs : Bytes) : Bool :=
  decide (bs.length ≤ 512) && match bs.reverse with
    | [0] => false
    | high :: low :: _ =>
        !((high == 0 && low < 128) || (high == 255 && low ≥ 128))
    | _ => true

def negative (bs : Bytes) : Bool := decide (128 ≤ (bs.getLast?.getD 0).toNat)

def absolute (bs : Bytes) : Bytes :=
  if negative bs then writeLE bs.length (256^bs.length - little bs) else bs

def digits (bs : Bytes) := prepare (absolute bs)

theorem minimal (bs : Bytes) :
    (digits bs).getLast? ≠ some 0 ∧ magnitude (digits bs) = little (absolute bs) :=
  let h := DeployTapeDigits.loaded (absolute bs) _ rfl
  ⟨h.2.2,h.2.1⟩

theorem digitCount {bs : Bytes} (ok : canonical bs = true) : (digits bs).length ≤ 64 := by
  simp only [canonical,Bool.and_eq_true,decide_eq_true_eq] at ok
  have short := ok.1
  have len : (absolute bs).length = bs.length := by
    unfold absolute
    split
    · exact TransferWire.written _ _
    · rfl
  have h := DeployTapeDigits.used_le (absolute bs)
  rw [digits,prepare,(DeployTapeDigits.loaded _ _ rfl).1]
  omega

theorem size {bs : Bytes} (short : bs.length ≤ 64) (pos : negative bs = false) :
    magnitude (digits bs) < 2^511 := by
  simp only [(minimal bs).2,absolute,pos,Bool.false_eq_true,↓reduceIte]
  cases last : bs.getLast? with
  | none =>
    have e : bs = [] := List.getLast?_eq_none_iff.mp last
    rw [e,little]
    decide
  | some high =>
    have top : high.toNat < 128 := by simp [negative,last] at pos; exact pos
    obtain ⟨lo,rfl⟩ := List.getLast?_eq_some_iff.mp last
    have lim : lo.length ≤ 63 := by simp at short; omega
    have bound : 256^lo.length ≤ 256^63 := Nat.pow_le_pow_right (by decide) lim
    have mul := Nat.mul_le_mul_left (256^lo.length) (show high.toNat ≤ 127 by omega)
    have small := DeployTapeDigits.bound lo
    rw [DeployTapeDigits.append,little,little,Nat.mul_zero,Nat.add_zero]
    omega

/-- A normalized little-endian vector has exactly one representation. -/
theorem unique {ds es : List UInt64} (d : ds.getLast? ≠ some 0)
    (e : es.getLast? ≠ some 0) (same : magnitude ds = magnitude es) : ds = es := by
  induction ds generalizing es with
  | nil =>
    have empty (ys : List UInt64) (h : ys.getLast? ≠ some 0) (z : magnitude ys = 0) :
        ys = [] := by
      induction ys with
      | nil => rfl
      | cons y ys ih =>
        rw [magnitude] at z
        have zero : y = 0 := UInt64.toNat_inj.mp (by change y.toNat = 0;omega)
        cases ys with
        | nil => exact False.elim (h (by simp [zero]))
        | cons t ts => exact absurd (ih h (by omega)) (by simp)
    exact (empty es e same.symm).symm
  | cons a as ih =>
    cases es with
    | nil =>
      rw [magnitude,magnitude] at same
      have zero : a = 0 := UInt64.toNat_inj.mp (by change a.toNat = 0;omega)
      cases as with
      | nil => exact False.elim (d (by simp [zero]))
      | cons t ts =>
        have z := ih (es:=[]) d (by decide) (by rw [magnitude];omega)
        contradiction
    | cons b bs =>
      rw [magnitude,magnitude] at same
      have := a.toNat_lt
      have := b.toNat_lt
      have head := UInt64.toNat_inj.mp (show a.toNat = b.toNat by omega)
      have ad : as.getLast? ≠ some 0 := by cases as with
        | nil => decide
        | cons => exact d
      have be : bs.getLast? ≠ some 0 := by cases bs with
        | nil => decide
        | cons => exact e
      rw [head,ih ad be (by omega)]

inductive Refusal where
  | foreign | before | work | length | after | scale | width | decimal | negative
  | allocation (why : Failure)
  deriving DecidableEq

/-- A missing early payload precedes the callback. A missing scale
includes a field, trailing-byte or enclosing consumption error after
that callback. Work is the codec's reply at the native-digit probe. -/
structure Visit where
  request : Input
  payload : Option Bytes
  work : Bool
  scale : Option UInt32

structure Cell where
  request : Input
  lease : Lease
  digits : List UInt64

structure Pending where
  cell : Cell
  scale : Option (Fin 29)

structure Owned extends Cell where
  value : Quantity

def reset (p : Pending) : Pending := ⟨p.cell,none⟩

def bindComplete (c : Cell) (s : Fin 29) : Owned := ⟨c,⟨magnitude c.digits,s⟩⟩

def finish (p : Pending) : Except Pending Owned :=
  match p.scale with
  | none => .error p
  | some s => .ok (bindComplete p.cell s)

/-- The signed width check follows the scale check. Canonical decimal
validation uses the absolute magnitude even on the negative branch. -/
def check (bs : Bytes) (tail : Option UInt32) : Except Refusal (Fin 29) :=
  match tail with
  | none => .error .after
  | some s =>
    if hs : s.toNat < 29 then
      if bs.length ≤ 64 then
        if s.toNat = 0 ∨ magnitude (digits bs) % 10 ≠ 0 then
          if negative bs then .error .negative else .ok ⟨s.toNat,hs⟩
        else .error .decimal
      else .error .width
    else .error .scale

variable {bs : Bytes} {v : Visit} {p : Pending} {c : Cell} {s : Fin 29}
  {x : Input} {q : Quantity} {w : Lease} {o : Owned}

theorem checked (h : check bs v.scale = .ok s) :
    EffectQuantity.Valid ⟨magnitude (digits bs),s⟩ ∧
    pack ⟨magnitude (digits bs),s⟩ = digits bs ∧ v.scale = some s.val.toUInt32 := by
  unfold check at h
  split at h
  · contradiction
  rename_i scale eq
  split at h
  · split at h
    · rename_i short
      split at h
      · rename_i decimal
        split at h
        · contradiction
        rename_i pos
        cases h
        have valid : EffectQuantity.Valid ⟨magnitude (digits bs),⟨scale.toNat,by assumption⟩⟩ :=
          ⟨size short (by simpa using pos),decide_eq_true decimal⟩
        obtain ⟨_,_,val,top⟩ := DeployTapeDigits.packed valid
        exact ⟨valid,unique top (minimal bs).1 val,by simpa using eq⟩
      · contradiction
    · contradiction
  · contradiction

def budget (x : Input) := x.reserve.m (x.reserve.m x.reserve.budget+8)

/-- A retained charge is compared with the budget's actual pool handle.
A transient attempt and the root budget can reach one pool through
distinct refund routes. -/
def belongs (x : Input) (c : Cell) : Bool :=
  decide (x.reserve.m (c.lease.owner+8) = budget x)

theorem samePool :
    belongs x c = true ↔
      x.reserve.m (c.lease.owner+8) = x.reserve.m (x.reserve.m x.reserve.budget+8) := by
  constructor
  · exact of_decide_eq_true
  · exact decide_eq_true

def probe (v : Visit) : Except Refusal Bytes :=
  match v.payload with
  | none => .error .before
  | some bs =>
    if canonical bs then
      if v.work then .ok bs else .error .work
    else .error .before

/-- At every callback return the fixed buffer is full. For zero capacity
the push loop executes zero times. On a retry capacity and every digit
are compared before the remaining fields are examined. -/
def retain (old : Option Cell) (x : Input) (bs : Bytes) : Except Refusal Cell :=
  let ds := digits bs
  match old with
  | none =>
    match acquire x ds.length with
    | .error err => .error (.allocation err)
    | .ok w => .ok ⟨x,w,ds⟩
  | some c =>
    if c.digits.length ≠ ds.length then .error .length
    else if c.digits = ds then .ok c else .error .length

structure Reply where
  pending : Option Pending
  error : Option Refusal

def complete (c : Cell) (bs : Bytes) (v : Visit) : Reply :=
  match check bs v.scale with
  | .error why => ⟨some ⟨c,none⟩,some why⟩
  | .ok scale => ⟨some ⟨c,some scale⟩,none⟩

def visit (old : Option Pending) (v : Visit) : Reply :=
  if old.any (fun p => !belongs v.request p.cell) then ⟨old,some .foreign⟩
  else
    let cleared := old.map reset
    match probe v with
    | .error why => ⟨cleared,some why⟩
    | .ok bytes =>
      match retain (cleared.map Pending.cell) v.request bytes with
      | .error why => ⟨cleared,some why⟩
      | .ok backing => complete backing bytes v

/-- A blocked or aborted allocator does not return a refusal to retry. -/
def stopped (r : Reply) : Bool :=
  match r.error with
  | some (.allocation .pending) | some (.allocation .abort) | some (.allocation .raised)
  | some (.allocation .invalidPointer) | some (.allocation .shortSplit) => true
  | _ => false

def advance (r : Reply) (v : Visit) := if stopped r then r else visit r.pending v

def run (vs : List Visit) := vs.foldl advance ⟨none,none⟩

def close (vs : List Visit) : Option Owned := do
  let r := run vs
  if r.error.isSome then none
  else
    let pending ← r.pending
    (finish pending).toOption

def Closed (x : Input) (q : Quantity) :=
  ∃ vs o, close vs = some o ∧ o.request = x ∧ o.value = q

theorem initial (h : probe v = .ok bs)
    (g : acquire v.request (digits bs).length = .ok w) :
    visit none v = complete ⟨v.request,w,digits bs⟩ bs v := by
  simp [visit,h,retain,g]

theorem refusal {why : Failure} (h : probe v = .ok bs)
    (g : acquire v.request (digits bs).length = .error why) :
    visit none v = ⟨none,some (.allocation why)⟩ := by
  simp [visit,h,retain,g]

theorem foreign (bad : belongs v.request p.cell = false) :
    visit (some p) v = ⟨some p,some .foreign⟩ := by simp [visit,bad]

theorem work (payload : v.payload = some bs) (ok : canonical bs = true)
    (failed : v.work = false) (same : belongs v.request p.cell = true) :
    visit none v = ⟨none,some .work⟩ ∧
    visit (some p) v = ⟨some (reset p),some .work⟩ := by
  simp [visit,same,probe,payload,ok,failed]

theorem retry (same : belongs v.request p.cell = true) (h : probe v = .ok bs)
    (eq : p.cell.digits = digits bs) :
    visit (some p) v = complete p.cell bs v := by
  simp [visit,same,h,retain,reset,eq]

theorem mismatch (same : belongs v.request p.cell = true) (h : probe v = .ok bs)
    (diff : p.cell.digits ≠ digits bs) :
    visit (some p) v = ⟨some (reset p),some .length⟩ := by
  simp [visit,same,h,retain,reset,diff]

theorem lateScale {scale : UInt32} (got : v.scale = some scale) (high : 29 ≤ scale.toNat) :
    complete c bs v = ⟨some ⟨c,none⟩,some .scale⟩ := by
  simp [complete,check,got,Nat.not_lt.mpr high]

theorem resetFinish (p : Pending) : finish (reset p) = .error (reset p) := rfl

theorem completeCell (c : Cell) (bs : Bytes) (v : Visit) :
    (complete c bs v).pending.map Pending.cell = some c := by
  unfold complete
  split <;> rfl

theorem retained (p : Pending) (v : Visit) :
    (visit (some p) v).pending.map Pending.cell = some p.cell := by
  cases same : belongs v.request p.cell with
  | false => rw [foreign same];rfl
  | true =>
    cases h : probe v with
    | error why => simp [visit,same,h,reset]
    | ok bs =>
      by_cases eq : p.cell.digits = digits bs
      · rw [retry same h eq,completeCell]
      · rw [mismatch same h eq];rfl

variable {vs : List Visit} {r : Reply}

theorem preserved (keep : r.pending.map Pending.cell = some c) (later : List Visit) :
    (later.foldl advance r).pending.map Pending.cell = some c := by
  induction later generalizing r with
  | nil => exact keep
  | cons v vs ih =>
    obtain ⟨p,h,rfl⟩ := Option.map_eq_some_iff.mp keep
    apply ih
    unfold advance
    split
    · rw [h];rfl
    · rw [h,retained]

theorem runAppend (vs : List Visit) (v : Visit) :
    run (vs ++ [v]) = advance (run vs) v := by simp [run,List.foldl_append]

/-- Once the callback has populated a buffer, every later visit keeps
the request, pointer, charge, length and complete digit vector. -/
theorem history (keep : (run vs).pending.map Pending.cell = some c) (later : List Visit) :
    (run (vs ++ later)).pending.map Pending.cell = some c := by
  rw [run,List.foldl_append]
  exact preserved keep later

theorem first (hit : (visit none v).pending.map Pending.cell = some c) :
    ∃ bs, probe v = .ok bs ∧ c.request = v.request ∧ c.digits = digits bs ∧
      acquire c.request c.digits.length = .ok c.lease := by
  cases h : probe v with
  | error => simp [visit,h] at hit
  | ok bs =>
    cases g : acquire v.request (digits bs).length with
    | error why => rw [refusal h g] at hit;contradiction
    | ok w =>
      rw [initial h g,completeCell] at hit
      cases hit
      exact ⟨bs,rfl,rfl,rfl,g⟩

private theorem inductLast {motive : List Visit → Prop} (vs : List Visit)
    (nil : motive []) (snoc : ∀ pre v, motive pre → motive (pre ++ [v])) : motive vs := by
  suffices ∀ ys : List Visit, motive ys.reverse by simpa using this vs.reverse
  intro ys
  induction ys with
  | nil => exact nil
  | cons v ys ih => rw [List.reverse_cons];exact snoc ys.reverse v ih

theorem origin (hit : (run vs).pending.map Pending.cell = some c) :
    ∃ pre v post bs, vs = pre ++ v :: post ∧ (run pre).pending = none ∧
      probe v = .ok bs ∧ c.request = v.request ∧ c.digits = digits bs ∧
      acquire c.request c.digits.length = .ok c.lease := by
  induction vs using inductLast with
  | nil => contradiction
  | snoc pre v ih =>
    rw [runAppend,advance] at hit
    have earlier (prev : (run pre).pending.map Pending.cell = some c) :
        ∃ left t post bs, pre ++ [v] = left ++ t :: post ∧ (run left).pending = none ∧
          probe t = .ok bs ∧ c.request = t.request ∧ c.digits = digits bs ∧
          acquire c.request c.digits.length = .ok c.lease := by
      obtain ⟨left,t,post,bs,e,hp,hb,hx,hd,g⟩ := ih prev
      exact ⟨left,t,post ++ [v],bs,by simp [e,List.append_assoc],hp,hb,hx,hd,g⟩
    split at hit
    · exact earlier hit
    cases was : (run pre).pending with
    | none =>
      rw [was] at hit
      obtain ⟨bs,h,x,d,g⟩ := first hit
      exact ⟨pre,v,[],bs,rfl,was,h,x,d,g⟩
    | some p =>
      rw [was,retained] at hit
      exact earlier (by rw [was];exact hit)

theorem sameDigits {old : Option Cell} (ok : retain old x bs = .ok c) :
    c.digits = digits bs := by
  cases old with
  | none =>
    cases h : acquire x (digits bs).length <;> simp [retain,h] at ok
    cases ok
    rfl
  | some prev =>
    simp only [retain] at ok
    split at ok
    · contradiction
    split at ok
    · cases ok;assumption
    · contradiction

theorem accepted {old : Option Pending} (ok : (visit old v).error = none) :
    ∃ bs c s, probe v = .ok bs ∧ check bs v.scale = .ok s ∧
      c.digits = digits bs ∧ (visit old v).pending = some ⟨c,some s⟩ := by
  cases guard : old.any (fun p => !belongs v.request p.cell) with
  | true => simp [visit,guard] at ok
  | false =>
    cases h : probe v with
    | error => simp [visit,guard,h] at ok
    | ok bs =>
      cases fill : retain ((old.map reset).map Pending.cell) v.request bs with
      | error => simp [-Option.map_map,visit,guard,h,fill] at ok
      | ok c =>
        cases tail : check bs v.scale with
        | error => simp [-Option.map_map,visit,guard,h,fill,complete,tail] at ok
        | ok s =>
          exact ⟨bs,c,s,rfl,tail,sameDigits fill,by simp [-Option.map_map,visit,guard,h,fill,complete,tail]⟩

theorem finalVisit (ok : close vs = some o) :
    ∃ pre v bs s, vs = pre ++ [v] ∧ probe v = .ok bs ∧ check bs v.scale = .ok s ∧
      (run vs).pending = some ⟨o.toCell,some s⟩ ∧
      o.digits = digits bs ∧ o.value = ⟨magnitude (digits bs),s⟩ := by
  induction vs using inductLast with
  | nil => contradiction
  | snoc pre v _ =>
    have clean : (run (pre ++ [v])).error = none := by
      cases h : (run (pre ++ [v])).error with
      | none => rfl
      | some => simp [close,h] at ok
    rw [runAppend,advance] at clean
    have start : stopped (run pre) = false := by
      cases stop : stopped (run pre) with
      | false => rfl
      | true =>
        simp only [stop,↓reduceIte] at clean
        simp [stopped,clean] at stop
    simp only [start,Bool.false_eq_true,↓reduceIte] at clean
    obtain ⟨bs,c,s,seen,tail,values,done⟩ := accepted clean
    have state : run (pre ++ [v]) = visit (run pre).pending v := by
      simp [runAppend,advance,start]
    have eq : bindComplete c s = o := by
      simpa [close,state,clean,done,finish,Except.toOption] using ok
    cases eq
    exact ⟨pre,v,bs,s,rfl,seen,tail,by rw [state];exact done,values,
      congrArg (fun ds => Quantity.mk (magnitude ds) s) values⟩

/-- Return the original grant, even when a later visit supplied a
different request. The final digit count is derived from the accepted
value. Neither an address equality nor a grant is a premise. -/
theorem acquired (h : close vs = some o) :
    acquire o.request (pack o.value).length = .ok o.lease ∧
    o.digits = pack o.value ∧ EffectQuantity.Valid o.value := by
  obtain ⟨_,v,bs,s,_,_,tail,stored,ds,qeq⟩ := finalVisit h
  have identity : (run vs).pending.map Pending.cell = some o.toCell := by rw [stored];rfl
  obtain ⟨_,_,_,_,_,_,_,_,_,grant⟩ := origin identity
  obtain ⟨valid,packed,_⟩ := checked tail
  have result : o.digits = pack o.value := by rw [qeq,packed,ds]
  exact ⟨by rw [← result];exact grant,result,by rw [qeq];exact valid⟩

theorem issued (h : Closed x q) : ∃ w, acquire x (pack q).length = .ok w := by
  obtain ⟨vs,o,ok,rfl,rfl⟩ := h
  exact ⟨o.lease,(acquired ok).1⟩

theorem owner (h : close vs = some o) :
    o.lease.ptr = DeployTapeBacking.base o.request o.digits.length ∧
    o.lease.owner = DeployReserve.route o.request.reserve ∧
    o.lease.bytes = 8*o.digits.length ∧ o.lease.bytes ≤ 64 ∧
    DeployTapeDigits.wire o.digits o.value.scale.val.toUInt32 = EffectQuantity.body o.value := by
  obtain ⟨g,ds,good⟩ := acquired h
  obtain ⟨_,cost,ptr,route⟩ := DeployTapeDigitGrant.extent (q:=o.value) g
  rw [ds]
  exact ⟨ptr,route,cost,(DeployTapeDigitGrant.finalSize good g).1,
    (DeployTapeDigits.roundtrip good).2⟩

theorem single (ok : probe v = .ok bs) (valid : check bs v.scale = .ok s)
    (grant : acquire v.request (digits bs).length = .ok w) :
    close [v] = some (bindComplete ⟨v.request,w,digits bs⟩ s) := by
  have start : run [v] = visit none v := rfl
  simp [close,start,initial ok grant,complete,valid,finish,Except.toOption]

theorem terminal (stuck : stopped (run vs) = true) (more : List Visit) :
    run (vs ++ more) = run vs ∧ close (vs ++ more) = none := by
  have blocked : (run vs).error.isSome = true := by
    cases eq : (run vs).error with
    | none => simp [stopped,eq] at stuck
    | some => rfl
  have frozen : run (vs ++ more) = run vs := by
    induction more using inductLast with
    | nil => simp
    | snoc prior next ih =>
      rw [← List.append_assoc,runAppend,ih,advance]
      simp only [stuck,↓reduceIte]
  exact ⟨frozen,by simp [close,frozen,blocked]⟩

/-- Once the outer effect decoder holds a completed owner it invokes
recheck_payload. Only the field walk and logical probe repeat. The
unchanged source is authenticated by its enclosing record owner. -/
def recheck (v : Visit) : Except Refusal Unit := do
  let bs ← probe v
  let _ ← check bs v.scale
  pure ()

def cached (o : Owned) (v : Visit) : Owned × Except Refusal Unit := (o,recheck v)

theorem cachedVisit (o : Owned) (v : Visit) :
    (cached o v).1 = o ∧ ((cached o v).2 = .ok () ↔
      ∃ bs s, probe v = .ok bs ∧ check bs v.scale = .ok s) := by
  refine ⟨rfl,?_⟩
  cases h : probe v with
  | error => simp [cached,recheck,h,bind,Except.bind]
  | ok bs =>
    cases t : check bs v.scale <;> simp [cached,recheck,h,bind,Except.bind,t,pure,Except.pure]

#print axioms minimal
#print axioms digitCount
#print axioms size
#print axioms unique
#print axioms checked
#print axioms samePool
#print axioms initial
#print axioms refusal
#print axioms foreign
#print axioms work
#print axioms retry
#print axioms mismatch
#print axioms lateScale
#print axioms resetFinish
#print axioms completeCell
#print axioms retained
#print axioms preserved
#print axioms runAppend
#print axioms history
#print axioms first
#print axioms inductLast
#print axioms origin
#print axioms sameDigits
#print axioms accepted
#print axioms finalVisit
#print axioms acquired
#print axioms issued
#print axioms owner
#print axioms single
#print axioms terminal
#print axioms cachedVisit
end Fastpq.Security.DeployTapeRetained
