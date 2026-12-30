import FastpqDeployTapePrepared

/-! Fresh archive decode and transfer of the retained owners. The pending
buffer is granted at the count read from the frame. The final buffer uses
the issued allocation. Only the successful-allocation branch is modeled.
TODO: derive the physical grant of the pending buffer from the allocator. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::if pending.capacity() != count {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pending.push_reserved(PendingFastpqEffectsDecodeV1::new(
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pub(super) fn take_complete(&mut self) -> Result<FundedRecord, SourceReadError> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::while let Some(original) = pending.as_mut_slice().last_mut() {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pending.truncate(pending.as_slice().len() - 1);
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::tapes.as_mut_slice().reverse();

namespace Fastpq.Security.DeployTapeDrain
open NoritoProof (Bytes)
open DeployArchiveRead (Full)
open DeployArchiveRecord (Limits)
open DeployTapePools (Recovered)
open DeployTapeAllocate (Supply Issued ceiling)
open DeployTapeDeposit (Outputs)
open DeployTapePending (Owner attempt start finish)
open DeployTapePrepared (Read Result collect)
open DeployTapeInputs (Schedule)
open FieldDebit (Tls)
set_option maxHeartbeats 850000
set_option maxRecDepth 12288

def enter (u : Supply) (lim : Limits) (raw : Bytes) (p : Schedule) (i : Nat)
    (d : Read) : Option Owner :=
  let (done,ok) := attempt start d.x raw p i (ceiling lim).toNat
    (u.effects i).backing.capacity (u.ledgers i).backing.capacity d.reply.ok d.exactEnd
  if ok then some done else none

def stage (u : Supply) (lim : Limits) (base : Nat) (raw : Bytes)
    (p : Schedule) (tls : Nat → Tls) (i : Nat) : Option Owner :=
  (DeployTapePrepared.read base raw i (ceiling lim).toNat (tls i)).bind (enter u lim raw p i)

/-- Consume one spare pending slot before invoking each fresh callback.
The successful slot retains its owner in increasing index order. -/
def fill (f : Nat → Option Owner) : Nat → List Nat → Option (List Owner)
  | _, [] => some []
  | 0, _ :: _ => none
  | n+1, i :: is => do
    let x ← f i
    return x :: (← fill f n is)

theorem length {f : Nat → Option Owner} {n : Nat} {is : List Nat} {ps : List Owner}
    (ok : fill f n is = some ps) : ps.length = is.length ∧ is.length ≤ n := by
  induction is generalizing n ps with
  | nil =>
    rw [fill] at ok
    cases ok
    simp
  | cons i is ih =>
    cases n with
    | zero => contradiction
    | succ n =>
      obtain ⟨_,_,tail⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨_,ran,eq⟩ := Option.bind_eq_some_iff.mp tail
      cases eq
      obtain ⟨len,room⟩ := ih ran
      simp [len,room]

/-- In the pending projection the complete phase includes the decoded
context. The two charged arrays move together. -/
def ready (x : Owner) : Bool := x.id.phase == .complete && x.arrays.isSome

def release (x : Owner) : Option Result := do
  let (s,v) := finish x
  return (s,← v)

theorem usable (x : Owner) : (release x).isSome = ready x := by
  rcases x with ⟨⟨phase,source,ctx⟩,arrays⟩
  cases phase <;> cases arrays <;> rfl

theorem point (u : Supply) (lim : Limits) (base : Nat) (raw : Bytes)
    (p : Schedule) (tls : Nat → Tls) (i : Nat) :
    (stage u lim base raw p tls i).bind release =
      DeployTapePrepared.step u lim base raw p i (tls i) := by
  unfold stage DeployTapePrepared.step
  cases DeployTapePrepared.read base raw i (ceiling lim).toNat (tls i) with
  | none => rfl
  | some d =>
    simp only [Option.bind_some,enter,DeployTapePrepared.dispatch]
    cases attempt start d.x raw p i (ceiling lim).toNat (u.effects i).backing.capacity
        (u.ledgers i).backing.capacity d.reply.ok d.exactEnd with
    | mk done ok => cases ok <;> rfl

/-- The head is the last occupied slot of the pending buffer. Each
successful push removes that slot before the next iteration. -/
def drain (cap : Nat) : List Owner → List Result → Option (List Result)
  | [], out => some out.reverse
  | x :: xs, out => do
    let y ← release x
    if out.length < cap then drain cap xs (out ++ [y]) else none

def values (ps : List Owner) := ps.filterMap release

theorem order (cap : Nat) (ps : List Owner) (out : List Result)
    (fits : ps.length + out.length = cap) (ok : ∀ p ∈ ps, ready p = true) :
    drain cap ps out = some ((values ps).reverse ++ out.reverse) := by
  induction ps generalizing out with
  | nil => simp [drain,values]
  | cons p ps ih =>
    rw [List.length_cons] at fits
    have yes := (usable p).trans (ok p (by simp))
    obtain ⟨v,eq⟩ := Option.isSome_iff_exists.mp yes
    have step := ih (out ++ [v]) (by simp; omega)
      (fun x hx => ok x (List.mem_cons_of_mem _ hx))
    simp only [drain,eq,bind,Option.bind_some,show out.length < cap by omega,
      ↓reduceIte,step,values,List.filterMap_cons,List.reverse_cons,List.reverse_append,
      List.reverse_nil,List.nil_append,List.append_assoc,List.singleton_append]

def guard (valid : Bool) (cap space : Nat) (ps : List Owner) (out : List Result) :=
  valid && decide (space = cap ∧ cap < 2^64 ∧ ps.length + out.length = cap) && ps.all ready

/-- The input flag includes presence of the other source fields and
buffers. A failed preflight leaves the destination's valid bit unchanged. -/
def take (valid : Bool) (cap space : Nat) (ps : List Owner) (out : List Result) :
    Bool × Option (List Result) :=
  if guard valid cap space ps out then (false,drain space ps.reverse out) else (valid,none)

theorem accepted {valid cap space ps out} (ok : guard valid cap space ps out = true) :
    take valid cap space ps out = (false,some (values ps ++ out.reverse)) := by
  simp only [take,ok,↓reduceIte]
  simp only [guard,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true] at ok
  obtain ⟨⟨_,rfl,_,fits⟩,all⟩ := ok
  rw [order _ _ _ (by simpa using fits) (by simpa using all)]
  simp [values,List.filterMap_reverse]

def complete (ps : List Owner) : Option (List Result) :=
  if ps.all ready then some (values ps) else none

theorem fresh (ps : List Owner) (n : Nat) (full : ps.length = n) (fits : n < 2^64) :
    (take true n n ps []).2 = complete ps := by
  cases h : ps.all ready with
  | false => simp [take,guard,h,complete]
  | true =>
    have ok : guard true n n ps [] = true := by simp [guard,h,full,fits]
    simp [accepted ok,complete,h]

theorem prepend (x : Owner) (xs : List Owner) :
    complete (x::xs) = (do let y ← release x; return y :: (← complete xs)) := by
  cases h : release x <;> cases k : xs.all ready <;>
    simp [complete,values,← usable,h,k]

theorem ordered (f : Nat → Option Owner) (is : List Nat) :
    (fill f is.length is).bind complete = collect (fun i => (f i).bind release) is := by
  induction is with
  | nil => rfl
  | cons i is ih =>
    rw [List.length_cons,fill,collect,← ih]
    cases h : f i with
    | none => rfl
    | some x =>
      cases k : fill f is.length is with
      | none => rw [Option.bind_some]; cases release x <;> rfl
      | some xs => exact prepend x xs

theorem twoPhase (f : Nat → Option Owner) (n space : Nat)
    (count : space = n) (fits : n < 2^64) :
    (fill f n (List.range n)).bind (fun ps => (take true n space ps []).2) =
      collect (fun i => (f i).bind release) (List.range n) := by
  rw [← ordered,List.length_range,count]
  cases h : fill f n (List.range n) with
  | none => rfl
  | some ps => exact fresh ps n (by simpa using (length h).1) fits

def traverse (u : Supply) (lim : Limits) (base : Nat) (raw : Bytes)
    (p : Schedule) (tls : Nat → Tls) : Option (List Result) := do
  let record ← DeployArchiveWire.unframe raw
  let n := record.tapes.length
  if n ≤ lim.statements.toNat then
    let pending ← fill (stage u lim base raw p tls) n (List.range n)
    (take true n u.tapes.backing.capacity pending []).2
  else none

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P} {u : Supply}
  {r : Full} {lim : Limits} {g : Issued u r lim} {os : Outputs}
  {budget base : Nat} {raw : Bytes} {stable : Bool} {p : Schedule} {tls : Nat → Tls}

theorem agree (ok : Recovered c g os budget raw stable) :
    traverse u lim base raw p tls = DeployTapePrepared.traverse u lim base raw p tls := by
  have frame : DeployArchiveWire.unframe raw = some (DeployArchiveRead.body r) :=
    DeployArchiveRead.canonical ok
  obtain ⟨count,limit,_⟩ := DeployTapeBacking.allocated g.tapes
  have bound := u.tapes.backing.admitted
  rw [count,limit] at bound
  have fits : r.tapes.length < 2^64 := by
    have := lim.statements.toNat_lt
    omega
  rw [DeployTapePrepared.walk ok]
  simp only [traverse,frame,bind,Option.bind_some,DeployArchiveRead.body,List.length_map,
    bound,↓reduceIte]
  rw [twoPhase _ _ _ count fits]
  simp only [point]

#print axioms usable
#print axioms point
#print axioms length
#print axioms order
#print axioms accepted
#print axioms fresh
#print axioms prepend
#print axioms ordered
#print axioms twoPhase
#print axioms agree
end Fastpq.Security.DeployTapeDrain
