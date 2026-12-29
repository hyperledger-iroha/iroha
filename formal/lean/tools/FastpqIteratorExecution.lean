import FastpqIteratorExports
import FastpqIteratorOwner
import FastpqIteratorOrigin
import FastpqSealedView

/-! A selected effect with symbol lookup, checked vector reservations,
and replay from published entries. A reveal does not supply a decoded
record or an authorization bit. Its key addresses the publication's own
pre-block view. Both the authority check and the loop share a single
wire, caller, owner table, and memory image.

TODO: establish the supplied world snapshots, physical addresses, grants
and loader placements from the native node, and derive the remaining
typed relations and outer identities. -/
namespace Fastpq.Security.IteratorExecution
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open IteratorAdmission (Input)
open IteratorWire (Bundle preflight)
open IteratorOwner (reserve plan)
open AuthenticatedExecution (Evidence)
open Link.NativeLoading (placement)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 1100000
set_option maxRecDepth 16384

inductive Entry where
  | external (wire : Bytes)
  | commitment (outer : Hash)
  | reveal (x : LedgerReveal.Input) (permit : Bool) (mode : LedgerReveal.Encoding)
  | ballot (outer : Hash)

structure Publication where
  height : UInt64
  replace : Bool
  hash : Hash
  edits : List SealedView.Edit
  entries : List Entry

def entry (world : SealedRecord.World) : Entry → IteratorOrigin.Entry
  | .external wire => .external wire
  | .commitment outer => .commitment outer
  | .reveal x permit mode => .reveal x (SealedRecord.lookup world x.commitment permit mode)
  | .ballot outer => .ballot outer

def step (s : SealedView.State) (a : Publication) :=
  SealedView.run (SealedView.acquire s a.replace) a.edits

def publish (s : SealedView.State) (a : Publication) : IteratorOrigin.Publication :=
  ⟨a.height,a.replace,a.hash,a.entries.map (entry (SealedView.before (step s a)))⟩

def publications : SealedView.State → List Publication → List IteratorOrigin.Publication
  | _, [] => []
  | s, a::xs => publish s a :: publications (step s a) xs

theorem at_cut (s : SealedView.State) (before after : List Publication) (p : Publication) :
    (publications s (before ++ p::after))[before.length]? =
      some (publish (before.foldl step s) p) := by
  induction before generalizing s with
  | nil => rfl
  | cons a xs ih => simp only [List.cons_append,publications,List.length_cons,
      List.getElem?_cons_succ,List.foldl_cons];exact ih _

structure Request where
  bytes : Bytes
  policy : IteratorWire.Limits
  limits : Codegen.Segment
  offered : SourceAdmission.Leaf
  data : EffectFrame.Payload
  initial : ReturnBytes.Memory
  addresses : IteratorOwner.Addresses
  grants : HeapGrants.Response
  world : SealedRecord.World
  history : List Publication
  ctx : PaymentInput.Context
  signedBytes : Bytes
  candidate : Implementation.Submission
  position : Nat
  slide : UInt64
  mapped : placement slide
  base : Nat
  aligned : base%4096 = 0
  room : base+16384+24 ≤ 2^64
  other : Nat → Implementation.Submission × Oracle.Table

def decode (q : Request) :=
  preflight .effect q.policy q.limits q.offered.count.toNat q.bytes

structure Reservation (q : Request) where
  wire : Bundle
  owners : ReportDrop.Owners
  actions : List LedgerReplay.Action
  read : decode q = some wire
  small : q.limits.allocation < 2^64
  fit : ∀ k ∈ BundleVerify.limits q.limits, k < 2^64
  ready : reserve q.grants q.addresses wire.frames = .ready owners
  past : (publications ⟨q.world,[]⟩ q.history).mapM IteratorOrigin.translate = some actions

def acquire (q : Request) : Option (Reservation q) :=
  match past : (publications ⟨q.world,[]⟩ q.history).mapM IteratorOrigin.translate with
  | none => none
  | some actions =>
    match read : decode q with
    | none => none
    | some w =>
      if small : q.limits.allocation < 2^64 then
        if fit : ∀ k ∈ BundleVerify.limits q.limits, k < 2^64 then
          match ready : reserve q.grants q.addresses w.frames with
          | .stopped _ _ => none
          | .ready owners => some ⟨w,owners,actions,read,small,fit,ready,past⟩
        else none
      else none

structure Prepared where
  input : Input
  env : IteratorBatch.Environment input
  wire : Bundle
  owners : ReportDrop.Owners

def assemble (q : Request) (r : Reservation q) : Prepared :=
  let i : Input := ⟨q.bytes,q.policy,q.limits,q.offered,q.data,q.initial,
    plan q.addresses r.wire.frames,r.actions,q.ctx,q.signedBytes,q.candidate,q.position,
    q.slide,q.mapped,IteratorOwner.allocated r.read r.small r.fit r.ready⟩
  ⟨i,IteratorExports.environment i q.base q.aligned q.room q.other,r.wire,r.owners⟩

def prepare (q : Request) := (acquire q).map (assemble q)

/-- A total address projection for a game. The failure branch has zero
permitted segments, hence cannot enter the single-payment checker. -/
def failed (q : Request) : Input :=
  ⟨q.bytes,{q.policy with segments := 0},q.limits,q.offered,q.data,q.initial,
    plan q.addresses [],[],q.ctx,q.signedBytes,q.candidate,q.position,q.slide,q.mapped,by
      intro w h
      obtain ⟨_,_,_,positive,cap,_⟩ := (IteratorWire.admitted ..).mp h
      change q.offered.count.toNat ≤ 0 at cap
      omega⟩

def project (q : Request) : Input :=
  ((prepare q).map Prepared.input).getD (failed q)

theorem projected {q a} (ok : prepare q = some a) : project q = a.input := by
  rw [project,ok];rfl

theorem rejected {q} (ok : prepare q = none) : IteratorAdmission.prepare (project q) = none := by
  rw [project,ok]
  change IteratorAdmission.prepare (failed q) = none
  cases h : IteratorAdmission.prepare (failed q) with
  | none => rfl
  | some t =>
    obtain ⟨_,_,_,pos,cap,_⟩ := (IteratorWire.admitted ..).mp
      ((IteratorAdmission.prepared ..).mp h).2.1
    change q.offered.count.toNat ≤ 0 at cap
    change 0 < q.offered.count.toNat at pos
    omega

def close (a : Prepared) :=
  IteratorOwner.release a.owners a.input.initial a.input.layout a.wire.frames a.input.limits

theorem cleanup {q a} (ok : prepare q = some a) :
    ∃ t, close a = some t ∧ IteratorOwner.Released a.owners q.initial
      a.input.layout a.wire.frames q.limits t := by
  obtain ⟨r,_,rfl⟩ := Option.map_eq_some_iff.mp ok
  obtain ⟨_,_,_,t,done⟩ := IteratorOwner.lifetime r.read r.small r.fit r.ready q.initial
  exact ⟨t,done.ran,done⟩

/-- No retained block that checks this reveal against its own prior
record can have published the admitted transfer's signed replay key. -/
def Previous (q : Request) (t : IteratorAdmission.Prepared) (d : Evidence) : Prop :=
  ∀ before a after, q.history = before ++ a::after →
    let s := before.foldl step ⟨q.world,[]⟩
    ∀ act, IteratorOrigin.translate (publish s a) = some act →
    act.block ∈ LedgerHistory.retained t.blocks q.ctx.origin.origin.replacing →
    ∀ x, Entry.reveal x true .ready ∈ a.entries →
    ∀ p, SealedView.before (SealedView.acquire s a.replace) (SealedRecord.key x.commitment) =
      some (SealedRecord.encode p) → SealedRecord.Valid p →
    ∀ e fields, SignedWire.decode x.wire = some e → PayloadWire.parse e.payload = some fields →
      LedgerReveal.eligible a.height (SealedRecord.payload p) fields →
      LedgerReveal.compute p.network x.wire x.salt p.deadline = p.commitment →
      p.commitment = x.commitment →
      LedgerHistory.signed e.payload ≠ LedgerHistory.signed d.tx.payloadBytes

theorem previous {q : Request} {t d} (r : Reservation q)
    (b : IteratorAdmission.Bound (assemble q r).input t d) : Previous q t d := by
  intro before a _ _ s act translated prior x mem p record valid e fields wire parsed
    eligible computed same equal
  have found : IteratorOrigin.Entry.reveal x
      (SealedView.read (step s a) x true .ready) ∈ (publish s a).entries :=
    List.mem_map.mpr ⟨_,mem,rfl⟩
  have hit := SealedView.alias (s := SealedView.acquire s a.replace) (edits := a.edits)
    translated found record valid wire parsed eligible computed same
  rw [equal] at hit
  exact b.unused _ prior hit

noncomputable section
variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)

def execute : Option (Evidence × BundleWork.State) := do
  let a ← prepare q
  let result ← IteratorBatch.execute v p h raw f a.input a.env calls
  let _ ← close a
  return result

structure Verified (a : Prepared) (t : IteratorAdmission.Prepared)
    (d : Evidence) (s : BundleWork.State) : Prop where
  prepared : prepare q = some a
  accepted : IteratorBatch.execute v p h raw f a.input a.env calls = some (d,s)
  batch : IteratorBatch.Verified v p h raw f a.input a.env calls t d s
  candidate : a.input.candidate = q.candidate
  ctx : a.input.ctx = q.ctx
  signedBytes : a.input.signedBytes = q.signedBytes
  position : a.input.position = q.position
  wire : a.wire = t.wire
  read : decode q = some t.wire
  exports : a.env.resolver = IteratorExports.resolver q.base
  history : IteratorOrigin.run (publications ⟨q.world,[]⟩ q.history) = some (t.blocks,t.lookup)
  previous : Previous q t d
  source : IteratorSource.registers (IteratorAdmission.memory a.input t.wire)
    a.input.layout.outer q.position = some t.args
  reserved : reserve q.grants q.addresses t.wire.frames = .ready a.owners
  backing : a.owners.live a.input.layout.base = some (.allocation (a.input.layout.capacity*24) 8)
  payload : t.args.bytes.toNat = a.input.layout.buffer q.position ∧
    a.owners.live t.args.bytes.toNat = some (.allocation (a.input.layout.reserved q.position) 1)
  retired : ∃ z, close a = some z ∧ IteratorOwner.Released a.owners q.initial
    a.input.layout t.wire.frames q.limits z

theorem verified {d s} (ok : execute v p h raw f q calls = some (d,s)) :
    ∃ a, prepare q = some a ∧
      IteratorBatch.execute v p h raw f a.input a.env calls = some (d,s) ∧
      ∃ t, Verified v p h raw f q calls a t d s := by
  obtain ⟨a,prep,next⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨result,accepted,done⟩ := Option.bind_eq_some_iff.mp next
  obtain ⟨z,closed,eq⟩ := Option.bind_eq_some_iff.mp done
  cases eq
  obtain ⟨t,b⟩ := IteratorBatch.verified v p h raw f a.input a.env calls accepted
  refine ⟨a,prep,accepted,t,?_⟩
  obtain ⟨r,_,rfl⟩ := Option.map_eq_some_iff.mp prep
  have decoded : decode q = some t.wire := ((IteratorAdmission.prepared ..).mp b.prepared).2.1
  have matchWire := Option.some.inj (r.read.symm.trans decoded)
  have ready : reserve q.grants q.addresses t.wire.frames = .ready r.owners := by
    rw [← matchWire];exact r.ready
  obtain ⟨_,base,borrow,_⟩ := IteratorOwner.lifetime r.read r.small r.fit r.ready q.initial
  obtain ⟨bs,get,_⟩ := b.bound.proof
  have atPos : r.wire.frames[q.position]? = some bs := by rw [matchWire];exact get
  obtain ⟨x,reg,_,_,_,ptr,live⟩ := borrow _ _ atPos
  have register := ((IteratorAdmission.prepared ..).mp b.prepared).2.2
  rw [← matchWire] at register
  cases Option.some.inj (reg.symm.trans register)
  exact ⟨prep,accepted,b,rfl,rfl,rfl,rfl,matchWire,decoded,rfl,
    (IteratorOrigin.history r.past b.bound).1,previous r b.bound,
    IteratorOrigin.source b.prepared,ready,base,⟨ptr,by rw [ptr];exact live⟩,
    by rw [← matchWire];exact cleanup prep⟩

end
end Fastpq.Security.IteratorExecution
