import FastpqDeployTapeSpans
import FastpqDeployTapeWork
import FastpqDeployTapePending

/-! Prepare each effect sequence from the file. The context and row decoders
consume independent slices. The work reply is computed from the actual row
lengths. A refusal, a missing callback or a trailing byte blocks the move.

The traversal takes a snapshot of the live budget layers at each Vec field.
TODO: derive the snapshots and the intervening callback costs from the
thread execution and connect physical span grants to the allocator. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn decode_payload(&mut self, bytes: &[u8]) -> Result<(), Error> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::if prepared.used() != bytes.len() || prepared.len() > self.max_effects {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::prepared.decode_elements::<FastpqExecutionEffectV1, Error>(|index, field| {
-- Rust: crates/norito/src/core/prepared_sequence.rs::let element = span.get(self.bytes)?;
namespace Fastpq.Security.DeployTapePrepared
open NoritoProof (Bytes)
open DeployArchiveRead (Tape Full)
open DeployArchiveRecord (Limits)
open DeployTapePools (Recovered)
open DeployTapeAllocate (Supply Issued ceiling)
open DeployTapeDeposit (Outputs)
open DeployTapeIdentity (identify packet Input)
open DeployTapePending (Owner attempt start finish move Complete)
open DeployTapePushes (Output)
open DeployTapeInputs (Schedule)
open DeployTapeWork (admit Fits)
open FieldDebit (Tls)
open DeployTapeWalk (next nextField)
open StatementBinding (field)
set_option maxHeartbeats 850000
set_option maxRecDepth 12288

def decode : List Bytes → Option (List FundedTape.Effect)
  | [] => some []
  | b :: rest => do
    let e ← EffectWire.read b
    return e :: (← decode rest)

theorem decoded {es : List FundedTape.Effect}
    (good : ∀ e ∈ es, FundedBinding.valid e = true) :
    decode (es.map EffectWire.body) = some es := by
  induction es with
  | nil => rfl
  | cons e es ih =>
    rw [List.forall_mem_cons] at good
    simp only [List.map_cons,decode,EffectWire.recover good.1,bind,Option.bind_some,ih good.2]
    rfl

def sizes (t : Tape) := (t.effects.map EffectWire.body).map List.length

structure Read where
  x : Input
  reply : DeployTapeWork.Reply
  exactEnd : Bool

def read (base : Nat) (raw : Bytes) (i limit : Nat) (s : Tls) : Option Read := do
  let span ← DeployTapeWindow.locate raw i
  let bs ← span.get raw
  let (ctx,tail) ← next bs
  let c ← EffectContext.read ctx
  let (_,rest) ← next tail
  let rows ← DeployTapeSpans.rows bs
  let quote := admit s limit (rows.map List.length)
  let es ← decode rows
  let a := base + span.start
  let addr := a+(bs.length-tail.length-ctx.length)
  return ⟨⟨identify a bs,identify addr ctx,DeployArchiveRead.fromData ⟨c,es⟩⟩,
    quote,rest.isEmpty⟩

abbrev Result := Owner × Output

def dispatch (u : Supply) (lim : Limits) (raw : Bytes) (p : Schedule) (i : Nat)
    (d : Read) : Option Result := do
  let (done,ok) := attempt start d.x raw p i (ceiling lim).toNat
    (u.effects i).backing.capacity (u.ledgers i).backing.capacity d.reply.ok d.exactEnd
  if ok then
    let (s,v) := finish done
    return (s,← v)
  else none

def step (u : Supply) (lim : Limits) (base : Nat) (raw : Bytes) (p : Schedule)
    (i : Nat) (s : Tls) : Option Result :=
  (read base raw i (ceiling lim).toNat s).bind (dispatch u lim raw p i)

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P} {u : Supply}
  {r : Full} {lim : Limits} {g : Issued u r lim} {os : Outputs}
  {budget i : Nat} {raw : Bytes} {stable : Bool} {t : Tape} {p : Schedule}
  {hist : DeployTapeLifetimes.Heap}

theorem loaded (ok : Recovered c g os budget raw stable) (hit : r.tapes[i]? = some t) :
    ∃ span, DeployTapeWindow.locate raw i = some span ∧
      span.get raw = some (DeployArchiveRead.bytes t) ∧
      ∀ base limit s, read base raw i limit s =
        some ⟨packet base span.start t,admit s limit (sizes t),true⟩ := by
  obtain ⟨span,found,got,_⟩ := DeployTapeIdentity.view ok hit
  obtain ⟨_,parsed⟩ := DeployTapeWindow.borrowed ok hit
  refine ⟨span,found,got,?_⟩
  intro base limit s
  let ctx := EffectContext.body (DeployArchiveRecord.data t).context
  let seq := EffectTape.sequence t.effects
  have head : next (DeployArchiveRead.bytes t) = some (ctx,field seq) :=
    nextField _ _
  have body : next (field seq) = some (seq,[]) := by simpa using nextField seq []
  have context : EffectContext.read ctx = some (DeployArchiveRecord.data t).context :=
    EffectContext.read_iff.mpr rfl
  have width : (DeployArchiveRead.bytes t).length - (field seq).length = (field ctx).length := by
    change (field ctx ++ field seq).length - _ = _
    rw [List.length_append,Nat.add_sub_cancel]
  have table := DeployTapeSpans.members parsed
  have rows := decoded (EffectTape.read_iff.mp parsed).1.2
  simp only [read,found,bind,Option.bind,got,head,body,context,width,table,rows]
  rfl

theorem refused (u : Supply) (lim : Limits) (raw : Bytes) (p : Schedule)
    (i : Nat) (d : Read) (no : d.reply.ok = false) : dispatch u lim raw p i d = none := by
  have init := DeployTapeIdentity.initial d.x
  simp only [dispatch,attempt,start,init,no,Bool.false_eq_true,and_false,Bool.not_true,↓reduceIte]

theorem agreement (ok : Recovered c g os budget raw stable) (hit : r.tapes[i]? = some t)
    (base : Nat) (s : Tls) (plan : Schedule) :
    step u lim base raw plan i s =
      if (admit s (ceiling lim).toNat (sizes t)).ok then move u lim base raw plan i else none := by
  obtain ⟨span,found,_,load⟩ := loaded ok hit
  obtain ⟨sp,found',_,prior⟩ := DeployTapeIdentity.view ok hit
  rw [found] at found'
  cases found'
  rw [step,load,Option.bind_some]
  cases h : (admit s (ceiling lim).toNat (sizes t)).ok with
  | false => exact refused _ _ _ _ _ _ h
  | true =>
    simp only [dispatch,h,move,prior,bind,Option.bind,↓reduceIte]

def collect (f : Nat → Option Result) : List Nat → Option (List Result)
  | [] => some []
  | i :: is => do
    let a ← f i
    return a :: (← collect f is)

theorem collects (f : Nat → Option Result) (is : List Nat) :
    (collect f is).isSome = true ↔ ∀ i ∈ is, (f i).isSome = true := by
  induction is with
  | nil => simp [collect]
  | cons i is ih =>
    rw [List.forall_mem_cons,← ih]
    cases h : f i <;> cases k : collect f is <;> simp [collect,h,k]

theorem position {f : Nat → Option Result} {is : List Nat} {ys : List Result}
    (ok : collect f is = some ys) :
    ys.length = is.length ∧ ∀ j i : Nat, is[j]? = some i → ys[j]? = f i := by
  induction is generalizing ys with
  | nil =>
    cases ok
    exact ⟨rfl,by simp⟩
  | cons i is ih =>
    obtain ⟨a,head,tail⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨rest,h,eq⟩ := Option.bind_eq_some_iff.mp tail
    cases eq
    obtain ⟨len,get⟩ := ih h
    refine ⟨congrArg Nat.succ len,?_⟩
    intro j k hit
    cases j with
    | zero =>
      cases hit
      exact head.symm
    | succ j => exact get j k hit

def traverse (u : Supply) (lim : Limits) (base : Nat) (raw : Bytes)
    (p : Schedule) (tls : Nat → Tls) : Option (List Result) := do
  let record ← DeployArchiveWire.unframe raw
  collect (fun i => step u lim base raw p i (tls i)) (List.range record.tapes.length)

def Funded (lim : Limits) (r : Full) (tls : Nat → Tls) :=
  ∀ i t, r.tapes[i]? = some t → Fits (tls i) (ceiling lim).toNat (sizes t)

variable {base : Nat} {tls : Nat → Tls} {ys : List Result}

theorem walk (ok : Recovered c g os budget raw stable) (base : Nat)
    (p : Schedule) (tls : Nat → Tls) :
    traverse u lim base raw p tls =
      collect (fun i => step u lim base raw p i (tls i)) (List.range r.tapes.length) := by
  have frame : DeployArchiveWire.unframe raw = some (DeployArchiveRead.body r) :=
    DeployArchiveRead.canonical ok
  simp only [traverse,frame,bind,Option.bind,DeployArchiveRead.body,List.length_map]

theorem success (ok : Recovered c g os budget raw stable) :
    (traverse u lim base raw p tls).isSome = true ↔
    Complete u lim base r raw p ∧ Funded lim r tls := by
  rw [walk ok,collects]
  have each : ∀ i t, r.tapes[i]? = some t →
      ((step u lim base raw p i (tls i)).isSome = true ↔
      (move u lim base raw p i).isSome = true ∧ Fits (tls i) (ceiling lim).toNat (sizes t)) := by
    intro i t hit
    rw [agreement ok hit,← DeployTapeWork.admit_iff]
    split <;> simp_all only [Option.isSome_none,Bool.false_eq_true,and_true,and_false]
  constructor
  · intro all
    have ready := fun i t (hit : r.tapes[i]? = some t) =>
      (each i t hit).mp (all i (List.mem_range.mpr (List.getElem?_eq_some_iff.mp hit).1))
    exact ⟨fun i t h => (ready i t h).1,fun i t h => (ready i t h).2⟩
  · rintro ⟨done,paid⟩ i mem
    have hi := List.mem_range.mp mem
    have hit := List.getElem?_eq_getElem hi
    exact (each i _ hit).mpr ⟨done _ _ hit,paid _ _ hit⟩

theorem criteria (ok : Recovered c g os budget raw stable)
    (steps : DeployTapeDeposit.History g os hist) :
    (traverse u lim base raw p tls).isSome = true ↔
    DeployTapeResolve.passed r raw p = true ∧ Funded lim r tls := by
  rw [success ok,DeployTapePending.criteria ok steps]

theorem received (ok : Recovered c g os budget raw stable)
    (ran : traverse u lim base raw p tls = some ys) (hit : r.tapes[i]? = some t) :
    ys.length = r.tapes.length ∧ ys[i]? = move u lim base raw p i ∧
    let s := tls i
    let bill := admit s (ceiling lim).toNat (sizes t)
    bill.ok = true ∧
    (∀ a ∈ s.active.ids, CompoundDebit.delta s.thread.store bill.store a =
      ⟨t.effects.length,529*t.effects.length + (sizes t).sum⟩) ∧
    ∀ z ∈ sizes t, DeployTapeWork.field s z = true := by
  have enough := ((success ok).mp (show (traverse u lim base raw p tls).isSome = true by
    rw [ran];rfl)).2 i t hit
  have billed := (DeployTapeWork.admit_iff ..).mpr enough
  rw [walk ok] at ran
  obtain ⟨len,get⟩ := position ran
  have eq := get _ _ (List.getElem?_range (List.getElem?_eq_some_iff.mp hit).1)
  simp only [agreement ok hit,billed,↓reduceIte] at eq
  rw [List.length_range] at len
  refine ⟨len,eq,billed,?_,fun _ mem => DeployTapeWork.recheck billed mem⟩
  intro a mem
  simpa only [sizes,List.length_map] using DeployTapeWork.paid billed mem

#print axioms decoded
#print axioms loaded
#print axioms refused
#print axioms agreement
#print axioms collects
#print axioms position
#print axioms walk
#print axioms success
#print axioms criteria
#print axioms received
end Fastpq.Security.DeployTapePrepared
