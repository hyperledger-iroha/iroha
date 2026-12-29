import FastpqDeployArchiveWire
import FastpqDeployArchiveRecord
import FastpqDeployArchiveFinish

/-! Complete nonempty archive recovery. The D7 value uses its own
header. Its copy inside SourceRef and each element of the tape sequence
are bare payloads. Compare the complete manifest bytes before using its
authenticated fields. On successful reads the order of independent
checks does not affect the result.

TODO: recover the file, certified ordinary writes, retained spans and
charge identities from the same Kura and native context operations.
The inner tape codec still relies on typed account and identifier decoding. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source.rs::struct SourceRef<'a> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::struct PendingRef<'a> {
namespace Fastpq.Security.DeployArchiveRead
open NoritoProof (Bytes)
open SourceAdmission (Leaf)
open DeployArchiveRecord (Limits Manifest data hashTape)
set_option maxHeartbeats 700000
set_option maxRecDepth 8192

abbrev Tape := SourceAdmission.Tape FundedTape.Effect
abbrev Full := DeployArchiveRecord.Record FundedTape.Effect
abbrev Body := DeployArchiveWire.Record

def fromData (d : EffectTape.Data) : Tape := ⟨d.context.1,d.context.2,d.effects⟩

def bytes (t : Tape) : Bytes := EffectTape.body (data t)

def tapes : List Bytes → Option (List Tape)
  | [] => some []
  | raw::rest => do
    let d ← EffectTape.read raw
    let ts ← tapes rest
    return fromData d :: ts

theorem tapes_iff {raw ts} :
    tapes raw = some ts ↔ raw = ts.map bytes ∧ ∀ t ∈ ts, EffectTape.Valid (data t) := by
  induction raw generalizing ts with
  | nil =>
    cases ts <;> simp [tapes]
  | cons x xs ih =>
    constructor
    · intro ok
      obtain ⟨d,parsed,next⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨ys,tail,eq⟩ := Option.bind_eq_some_iff.mp next
      cases eq
      obtain ⟨rfl,valid⟩ := ih.mp tail
      obtain ⟨head,rfl⟩ := EffectTape.read_iff.mp parsed
      exact ⟨rfl,by simp only [List.forall_mem_cons];exact ⟨head,valid⟩⟩
    · cases ts with
      | nil => simp
      | cons y ys =>
        simp only [List.map_cons,List.cons.injEq,List.forall_mem_cons]
        rintro ⟨⟨rfl,rfl⟩,head,tail⟩
        have ok := ih.mpr ⟨rfl,tail⟩
        simp only [tapes,bytes,EffectTape.recover head,ok,bind,Option.bind_some]
        rfl

def body (r : Full) : Body :=
  ⟨r.height,r.carrier,(DeployArchiveRecord.frame r.manifest).drop 40,r.entries,
    r.leaves,r.tapes.map bytes⟩

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionEffectV1 {
-- Rust: crates/iroha_crypto/src/hash.rs::impl<'a> norito::core::DecodeFromSlice<'a> for Hash {
def marked (t : Tape) : Bool :=
  t.effects.all fun e => SourceAdmission.marked e.authority && SourceAdmission.marked e.purpose

def decode (raw : Bytes) (lim : Limits) (m : Manifest) : Option Full := do
  let w ← DeployArchiveWire.boundedFrame raw lim.entries.toNat lim.statements.toNat
  if w.manifest ≠ (DeployArchiveRecord.frame m).drop 40 then none else
    let ts ← tapes w.tapes
    if ts.all marked then some ⟨w.height,w.carrier,m,w.entries,w.leaves,ts⟩ else none

theorem decoded {raw lim m r} : decode raw lim m = some r ↔
    r.manifest = m ∧ DeployArchiveWire.boundedFrame raw lim.entries.toNat lim.statements.toNat =
      some (body r) ∧ r.tapes.all marked = true ∧
      ∀ t ∈ r.tapes, EffectTape.Valid (data t) := by
  constructor
  · intro ok
    obtain ⟨w,parsed,next⟩ := Option.bind_eq_some_iff.mp ok
    split at next
    · cases next
    · rename_i same
      obtain ⟨ts,read,eq⟩ := Option.bind_eq_some_iff.mp next
      split at eq <;> try contradiction
      rename_i marks
      cases eq
      obtain ⟨bytesEq,valid⟩ := tapes_iff.mp read
      refine ⟨rfl,parsed.trans ?_,marks,valid⟩
      simp only [body,← bytesEq,← Classical.byContradiction same]
  · rintro ⟨rfl,parsed,marks,valid⟩
    have ts := tapes_iff.mpr ⟨rfl,valid⟩
    simp only [decode,parsed,bind,Option.bind_some,body,ne_eq,not_true_eq_false,
      ↓reduceIte,ts,marks]

structure Media where
  raw : Bytes
  owners : DeployArchiveRecord.Owners
  stable : Bool

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : Limits} {file : Media} {r : Full}

def funded (file : Media) (lim : Limits) (m : Manifest) :=
  (decode file.raw lim m).map fun r =>
    (⟨r,file.owners,file.stable⟩ : DeployArchiveRecord.Funded FundedTape.Effect)

/-- The empty D7 path never calls this function. -/
def recover (c : DeployArchiveRecord.Context P) (lim : Limits) (file : Media) : Option Full := do
  let m ← DeployArchiveRecord.check c lim
  if m.statements = 0 then none else
    let .complete r ← DeployArchiveRecord.read hashTape c lim (funded file lim m) | none
    return r

structure Accepted (c : DeployArchiveRecord.Context P) (lim : Limits) (file : Media)
    (r : Full) : Prop where
  checked : DeployArchiveRecord.check c lim = some r.manifest
  positive : r.manifest.statements ≠ 0
  parse : decode file.raw lim r.manifest = some r
  owned : DeployArchiveRecord.belongs c.pool file.owners r = true
  verified : DeployArchiveRecord.verify hashTape c.native r.manifest lim r = true
  stable : c.contextStable = true ∧ file.stable = true

theorem accepted : recover c lim file = some r ↔ Accepted c lim file r := by
  constructor
  · intro ok
    obtain ⟨m,checked,next⟩ := Option.bind_eq_some_iff.mp ok
    split at next
    · cases next
    obtain ⟨x,read,done⟩ := Option.bind_eq_some_iff.mp next
    cases x with
    | empty => cases done
    | complete y =>
      cases done
      obtain ⟨f,eq,matched,auth,pos,pool,verified,stable⟩ :=
        DeployArchiveRecord.complete_iff.mp read
      cases Option.some.inj (checked.symm.trans auth)
      obtain ⟨z,decodeOk,rfl⟩ := Option.map_eq_some_iff.mp eq
      cases matched
      exact ⟨auth,pos,decodeOk,pool,verified,stable⟩
  · intro ok
    have read : DeployArchiveRecord.read hashTape c lim (funded file lim r.manifest) =
        some (.complete r) :=
      DeployArchiveRecord.complete_iff.mpr
        ⟨⟨r,file.owners,file.stable⟩,by simp [funded,ok.parse],rfl,ok.checked,ok.positive,
         ok.owned,ok.verified,ok.stable⟩
    simp [recover,ok.checked,ok.positive,read]

theorem read (ok : recover c lim file = some r) :
    DeployArchiveRecord.read hashTape c lim (funded file lim r.manifest) =
      some (.complete r) := by
  have h := accepted.mp ok
  exact DeployArchiveRecord.complete_iff.mpr
    ⟨⟨r,file.owners,file.stable⟩,by simp [funded,h.parse],rfl,h.checked,h.positive,
      h.owned,h.verified,h.stable⟩

theorem canonical (ok : recover c lim file = some r) :
    DeployArchiveWire.unframe file.raw = some (body r) := by
  obtain ⟨valid,eq,_⟩ := DeployArchiveWire.boundedFrame_iff.mp
    (decoded.mp (accepted.mp ok).parse).2.1
  exact DeployArchiveWire.frame_iff.mpr ⟨valid,eq⟩

/-- File continuity suffices for equality of the whole vector, without
assuming that two records with the same root must be equal. -/
theorem retained (ok : recover c lim file = some r) {w : Body}
    (same : file.raw = DeployArchiveWire.frame w) : body r = w := by
  obtain ⟨valid,eq⟩ := DeployArchiveWire.frame_iff.mp (canonical ok)
  apply DeployArchiveWire.unique valid
  rw [← DeployArchiveWire.frameBody,← DeployArchiveWire.frameBody w,← eq,same]

theorem markedHashes (ok : recover c lim file = some r) {t : Tape}
    (member : t ∈ r.tapes) {e : FundedTape.Effect} (effect : e ∈ t.effects) :
    SourceAdmission.marked e.authority = true ∧ SourceAdmission.marked e.purpose = true := by
  have all := (decoded.mp (accepted.mp ok).parse).2.2.1
  have good := List.all_eq_true.mp all t member
  unfold marked at good
  simpa only [Bool.and_eq_true] using List.all_eq_true.mp good e effect

theorem selected (ok : recover c lim file = some r) {i : Nat} {l : Leaf}
    (hit : r.leaves[i]? = some l) :
    ∃ t, DeployArchiveRecord.entry (.complete r) i = some (t,l) ∧
      EffectTape.read (bytes t) = some (data t) ∧
      DeployArchiveWire.Selected (file.raw.drop 40) (body r) 4
        (r.leaves.map DeployArchiveWire.leafBody) i (DeployArchiveWire.leafBody l) ∧
      DeployArchiveWire.Selected (file.raw.drop 40) (body r) 5
        (r.tapes.map bytes) i (bytes t) ∧
      t.entry = l.entry ∧ l.index.toNat = i ∧ hashTape t = some l.digest := by
  have a := accepted.mp ok
  obtain ⟨t,row,_,entry,_,idx,_,_,_,_,_,_,digest⟩ := DeployArchiveRecord.selected a.verified hit
  have valid := (decoded.mp a.parse).2.2.2 t (List.mem_of_getElem? row)
  have raw := DeployArchiveWire.inner (canonical ok)
  have span : (body r).tapes[i]? = some (bytes t) := by
    simp only [body,List.getElem?_map,row,Option.map_some]
  exact ⟨t,DeployArchiveRecord.entry_iff.mpr ⟨row,hit⟩,EffectTape.recover valid,
    DeployArchiveWire.leafSpan raw hit,DeployArchiveWire.tapeSpan raw span,entry,idx,digest⟩


abbrev TapeOwner := DeployArchiveFinish.Owner EffectContext.Context
  (List FundedTape.Effect) Nat

/-- Project the ledger pool first, followed by the nested pool labels.
These labels are a custody summary, not physical allocation identities.
The round trip below reconstructs the completed owners from the projection. -/
def owner (p : Tape × DeployArchiveRecord.TapeOwners) : TapeOwner :=
  ⟨(p.1.source,p.1.entry),p.1.effects,p.2.effects,p.2.ledger :: p.2.nested⟩

def release (o : TapeOwner) : Tape := ⟨o.context.1,o.context.2,o.effects⟩

def moved (r : Full) (file : Media) :=
  (r.tapes.zip file.owners.inner).map owner

theorem released (ok : recover c lim file = some r) (parsers : Nat → Option Nat)
    (spans : List Nat) :
    let os := moved r file
    let pending := os.map fun o => DeployArchiveFinish.pending o parsers spans
    DeployArchiveFinish.take true r.tapes.length r.tapes.length pending [] =
      (false,some os) ∧ os.map release = r.tapes ∧
    ∀ o ∈ os, o.charge = c.pool ∧ ∀ k ∈ o.ledger, k = c.pool := by
  have a := accepted.mp ok
  obtain ⟨_,_,_,size,all⟩ := DeployArchiveRecord.belongs_iff.mp a.owned
  have v := DeployArchiveRecord.verify_iff.mp a.verified
  have len : (moved r file).length = r.tapes.length := by
    simp [moved,size]
  have sm : (moved r file).length < 2^64 := by
    rw [len,v.lengths]
    have := v.leaves
    have := lim.statements.toNat_lt
    omega
  refine ⟨?_,?_,?_⟩
  · have inv := DeployArchiveFinish.inventory (moved r file) parsers spans sm
    rw [len] at inv
    exact inv
  · change ((r.tapes.zip file.owners.inner).map owner).map release = _
    rw [List.map_map]
    change (r.tapes.zip file.owners.inner).map Prod.fst = _
    simp [List.map_fst_zip,size]
  · intro o mem
    obtain ⟨⟨t,z⟩,h,rfl⟩ := List.mem_map.mp mem
    obtain ⟨eff,ledger,nested⟩ := all z (List.of_mem_zip h).2
    exact ⟨eff,by simp only [owner,List.forall_mem_cons];exact ⟨ledger,nested⟩⟩

#print axioms released

#print axioms tapes_iff
#print axioms decoded
#print axioms accepted
#print axioms read
#print axioms canonical
#print axioms retained
#print axioms markedHashes
#print axioms selected
end Fastpq.Security.DeployArchiveRead
