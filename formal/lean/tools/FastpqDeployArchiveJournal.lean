import FastpqDeployArchiveRecord
import FastpqArchiveBinding

/-! Relate the indexed tape retained by recovery to the iterator's
normalized effects and bare payload. An entry hash selects a lookup key,
not a tape identity. The store projection agrees with every recovered
position exactly when repeated keys have identical bare bytes.

TODO: connect the funds, addresses and read observations to native execution
and derive successful iterator admission from the verifier call. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::impl SourceOwner
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::impl AuthenticatedRecoveredFastpqSource
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::fn execution_effects_digest_v1(

namespace Fastpq.Security.DeployArchiveJournal
open DeployArchiveRecord (data hashTape Context Contents Funded entry read)
open SourceAdmission (Hash Leaf Tape)
open NoritoProof (Bytes)
open IteratorExecution (Request)
open ArchiveJournal (Store specialize)
open ArchiveBinding (Submitted Bound)
open FundedTape (Effect Limits)
set_option maxHeartbeats 1750000
set_option maxRecDepth 12288

abbrev Original := Tape Effect
abbrev Normalized := Tape EffectSelection.Record

def tapes : Contents Effect → List Original
  | .empty _ => []
  | .complete r => r.tapes

def pair (t : Original) := (t.entry.hash,EffectTape.body (data t))

def store (x : Contents Effect) : Store := (tapes x).map pair

def consistent (x : Contents Effect) : Bool :=
  (tapes x).all fun t =>
    decide ((store x).lookup t.entry.hash = some (EffectTape.body (data t)))

variable {x : Contents Effect} {i : Nat} {l : Leaf} {t : Original}

theorem member (hit : entry x i = some (t,l)) : t ∈ tapes x := by
  cases x with
  | empty => cases hit
  | complete => exact List.mem_of_getElem? (DeployArchiveRecord.entry_iff.mp hit).1

theorem consistent_iff : consistent x = true ↔
    ∀ a ∈ tapes x, ∀ b ∈ tapes x, a.entry.hash = b.entry.hash →
      EffectTape.body (data a) = EffectTape.body (data b) := by
  simp only [consistent,List.all_eq_true,decide_eq_true_eq]
  constructor
  · intro selected a ma b mb eq
    have ha := selected a ma
    rw [eq,selected b mb] at ha
    exact (Option.some.inj ha).symm
  · intro agree a ma
    have present : ((store x).lookup a.entry.hash).isSome = true :=
      List.lookup_isSome_iff.mpr ⟨pair a,List.mem_map.mpr ⟨a,ma,rfl⟩,by simp [pair]⟩
    obtain ⟨v,get⟩ := Option.isSome_iff_exists.mp present
    obtain ⟨before,after,eq,_⟩ := List.lookup_eq_some_iff.mp get
    have mem : (a.entry.hash,v) ∈ store x := by rw [eq]; simp
    obtain ⟨b,mb,both⟩ := List.mem_map.mp mem
    have key : b.entry.hash = a.entry.hash := congrArg Prod.fst both
    have val : EffectTape.body (data b) = v := congrArg Prod.snd both
    rw [get,← val,agree b mb a ma key]

theorem lookup (ok : consistent x = true) (hit : entry x i = some (t,l)) :
    (store x).lookup t.entry.hash = some (EffectTape.body (data t)) := by
  simp only [consistent,List.all_eq_true,decide_eq_true_eq] at ok
  exact ok t (member hit)

variable {files : Store} {budget : Limits} {q : Request} {raw : Bytes}

/-- On the same parsed bytes, the only remaining checks needed for the
iterator digest are context, normalization and effect alignment. -/
theorem digest_iff {u : Normalized} {h : Hash}
    (found : ArchiveJournal.fetch files u = some raw)
    (wire : EffectTape.read raw = some (data t)) :
    ArchiveJournal.digest files budget u = some h ↔
    (t.source,t.entry) = (u.source,u.entry) ∧ hashTape t = some h ∧
      ∃ o, FundedTape.prepare t.effects budget = some o ∧
        FundedOrigin.align t.effects o.rows u.effects = true := by
  simp only [ArchiveJournal.digest,found,wire,bind,Option.bind_some]
  change (if (t.source,t.entry) ≠ (u.source,u.entry) then none else
    (FundedTape.prepare t.effects budget).bind fun o =>
      if FundedOrigin.align t.effects o.rows u.effects then hashTape t else none) = some h ↔ _
  constructor
  · intro ok
    split at ok
    · cases ok
    · rename_i same
      obtain ⟨o,built,rest⟩ := Option.bind_eq_some_iff.mp ok
      split at rest
      · exact ⟨by simpa using same,rest,o,built,by assumption⟩
      · cases rest
  · rintro ⟨eq,hash,o,prep,align⟩
    simp only [eq,ne_eq,not_true_eq_false,↓reduceIte,prep,Option.bind_some,align,hash]

/-- The context in the submitted batch selects the lookup result itself. -/
theorem submitted_bytes (pass : Submitted (specialize q files budget)) :
    q.ctx.selection.tape.entry = q.offered.entry ∧
    q.data.tape = ArchiveJournal.bytes files q.ctx.selection.tape ∧
    ArchiveJournal.digest files budget q.ctx.selection.tape = some q.offered.digest := by
  have leaf : q.offered = q.ctx.selection.leaf := pass.2.1
  have same : q.ctx.selection.tape.entry = q.ctx.selection.leaf.entry := pass.1.2.2.2.1
  have digest : ArchiveJournal.digest files budget q.ctx.selection.tape =
      some q.ctx.selection.leaf.digest := pass.1.2.2.2.2.2.1
  obtain ⟨_,batch⟩ := pass.2.2
  exact ⟨by rw [leaf]; exact same,
    congrArg (fun b : EffectFrame.Batch => b.payload.tape) batch,
    by rw [leaf]; exact digest⟩

variable {P : Type} [DecidableEq P] {c : Context P} {lim : DeployArchiveRecord.Limits}
  {fs : Option (Funded Effect)}

structure Origin (c : Context P) (lim : DeployArchiveRecord.Limits) (t : Original)
    (l : Leaf) (i : Nat) : Prop where
  source : t.source = c.native.source
  leaf : l.source = c.native.source
  same : t.entry = l.entry
  index : l.index.toNat = i
  lower : i ≤ l.entryIndex.toNat
  positive : l.count ≠ 0
  count : t.effects.length = l.count.toNat
  limit : t.effects.length ≤ lim.effects
  hash : hashTape t = some l.digest

theorem origin (ok : read hashTape c lim fs = some x) (hit : entry x i = some (t,l)) :
    Origin c lim t l i := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,source,leaf,same,index,lower,positive,
    count,limit,ordered,exactHash⟩ := DeployArchiveRecord.read_selected ok hit
  rw [← source,← same] at exactHash
  have bound : t.effects.length < 2^32 := by rw [count]; exact l.count.toNat_lt
  exact ⟨source,leaf,same,index,lower,positive,count,limit,
    DeployArchiveRecord.hashTape_iff.mpr ⟨ordered,bound,exactHash⟩⟩

structure Joined (c : Context P) (lim : DeployArchiveRecord.Limits) (q : Request)
    (files : Store) (budget : Limits) (t : Original) : Prop where
  origin : Origin c lim t q.offered q.ctx.index
  bound : Bound q files budget (data t)
  native : q.ctx.block.source = c.native.source
  source : q.ctx.selection.tape.source = t.source
  same : q.ctx.selection.tape.entry = t.entry
  fetched : files.lookup t.entry.hash = some q.data.tape
  digest : ArchiveJournal.digest files budget q.ctx.selection.tape = hashTape t
  aligned : ∃ o, FundedTape.prepare t.effects budget = some o ∧
    FundedOrigin.align t.effects o.rows q.ctx.selection.tape.effects = true

theorem joined (ok : read hashTape c lim fs = some x)
    (hit : entry x q.ctx.index = some (t,q.offered))
    (wire : EffectTape.read q.data.tape = some (data t))
    (pass : Submitted (specialize q files budget)) : Joined c lim q files budget t := by
  have src := origin ok hit
  have accepted := ArchiveBinding.accepted wire pass
  have fetch : ArchiveJournal.fetch files q.ctx.selection.tape = some q.data.tape := by
    rw [accepted.bare]
    exact accepted.committed.fetched
  have digest := (submitted_bytes pass).2.2
  obtain ⟨eq,_,aligned⟩ := (digest_iff fetch wire).mp digest
  have ctx : q.ctx.block.source = t.source := (congrArg Prod.fst accepted.context).symm
  have key : q.ctx.selection.tape.entry = t.entry := (congrArg Prod.snd eq).symm
  exact ⟨src,accepted,ctx.trans src.source,(congrArg Prod.fst eq).symm,key,
    by rw [← key]; exact fetch,digest.trans src.hash.symm,aligned⟩

/-- Exact criterion at one selected position. There is no side condition
on any other entry or on how the store was constructed. -/
theorem payload_iff (ok : read hashTape c lim fs = some x)
    (hit : entry x q.ctx.index = some (t,q.offered))
    (pass : Submitted (specialize q files budget)) :
    q.data.tape = raw ↔ files.lookup t.entry.hash = some raw := by
  obtain ⟨same,bytes,matched⟩ := submitted_bytes pass
  obtain ⟨d,committed⟩ := ArchiveJournal.committed matched
  have found := committed.fetched
  unfold ArchiveJournal.fetch at found
  rw [same,← (origin ok hit).same] at found
  unfold ArchiveJournal.bytes ArchiveJournal.fetch at bytes
  rw [same,← (origin ok hit).same,found,Option.getD_some] at bytes
  rw [bytes,found,Option.some.injEq]

theorem from_lookup (ok : read hashTape c lim fs = some x)
    (hit : entry x q.ctx.index = some (t,q.offered))
    (wire : EffectTape.read raw = some (data t))
    (atKey : files.lookup t.entry.hash = some raw)
    (pass : Submitted (specialize q files budget)) :
    q.data.tape = raw ∧ Joined c lim q files budget t := by
  have eq := (payload_iff ok hit pass).mpr atKey
  exact ⟨eq,joined ok hit (by rw [eq]; exact wire) pass⟩

theorem from_store (ok : read hashTape c lim fs = some x)
    (hit : entry x q.ctx.index = some (t,q.offered))
    (wire : EffectTape.read raw = some (data t))
    (same : consistent x = true)
    (pass : Submitted (specialize q (store x) budget)) :
    q.data.tape = raw ∧ Joined c lim q (store x) budget t := by
  apply from_lookup ok hit wire _ pass
  rw [(EffectTape.read_iff.mp wire).2]
  exact lookup same hit

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn materialize_source_execution_effect_statement<'a>(
omit [DecidableEq P] in
/-- Every normalized row identifies an effect at the original ordinal.
For a transfer, both routed ports agree with those of that exact effect. -/
theorem selected (ok : Joined c lim q files budget t) {m : EffectSelection.Record}
    (hit : q.ctx.selection.tape.effects[i]? = some m) :
    ∃ o e, FundedTape.prepare t.effects budget = some o ∧
      t.effects[i]? = some e ∧ e.ordinal.toNat = i ∧ m.ordinal = e.ordinal ∧
      m.authority = e.authority ∧ m.purpose = e.purpose ∧ o.rows[i]? = some m.entry ∧
      FundedTape.derive t.effects o.table e = some m.entry ∧
      EffectExecution.check m.entry = true ∧
      ∀ a l b r v, e.op = .transfer a l b r v → m.source = l.project ∧ m.destination = r.project := by
  obtain ⟨o,built,same⟩ := ok.aligned
  obtain ⟨len,aligned⟩ := FundedOrigin.aligned same
  obtain ⟨bound,_⟩ := List.getElem?_eq_some_iff.mp hit
  have lt : i < t.effects.length := len.symm ▸ bound
  have get := List.getElem?_eq_getElem lt
  obtain ⟨u,v,row,atM,ord,authority,purpose,entryEq,ports⟩ := aligned i _ get
  obtain rfl := Option.some.inj (atM.symm.trans hit)
  obtain ⟨index,z,atZ,derive,check⟩ := FundedTape.selected built get
  obtain rfl := Option.some.inj (row.symm.trans atZ)
  rw [entryEq]
  exact ⟨o,_,built,get,index,ord,authority,purpose,row,derive,check,ports⟩

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_source_leaf(
/-- The digest is calculated on the ordered original effects. Successful
recovery discharges the marker, count, index and context checks of the
64-bit preflight. Only the four submitted public fields remain to compare. -/
theorem preflight (ok : read hashTape c lim fs = some x) (hit : entry x i = some (t,l))
    (inputs : SourceAdmission.Inputs) :
    SourceAdmission.preflight (2^64-1) t inputs l (ArchiveJournal.source (data t)) = true ↔
    inputs = SourceAdmission.expected l := by
  have src := origin ok hit
  have hash : ArchiveJournal.source (data t) = l.digest :=
    (DeployArchiveRecord.hashTape_iff.mp src.hash).2.2
  have marker : l.digest[31].toNat % 2 = 1 := by
    rw [← hash,ArchiveJournal.source,EffectJournal.source,EffectJournal.link,
      HashWriter.new,HashWriter.mark,Vector.getElem_set_self,UInt8.toNat_or,Nat.or_mod_two_eq_one]
    exact Or.inr rfl
  have height : l.source.height ≠ 0 := by
    cases x with
    | empty => cases hit
    | complete r =>
      obtain ⟨_,_,_,checked,_⟩ := DeployArchiveRecord.complete_iff.mp ok
      have auth := (DeployArchiveRecord.check_iff.mp checked).2.2.2
      have valid := (DeployArchiveRecord.authenticate_iff.mp auth).2.2.2
      rw [src.leaf,← valid.1]
      exact valid.2.1
  have fits : l.count.toNat ≤ 2^64-1 := by have := l.count.toNat_lt; omega
  have position : l.index ≤ l.entryIndex := by
    rw [UInt32.le_iff_toNat_le,src.index]
    exact src.lower
  rw [SourceAdmission.preflight_iff]
  exact ⟨fun h => h.1.2.2.2.2.2.2.2.2,fun eq =>
    ⟨⟨marker,height,src.positive,fits,src.count.symm,position,
      src.source.trans src.leaf.symm,src.same,eq⟩,hash⟩⟩

theorem normalized_preflight (ok : read hashTape c lim fs = some x)
    (hit : entry x q.ctx.index = some (t,q.offered))
    (link : Joined c lim q files budget t) (inputs : SourceAdmission.Inputs) :
    SourceAdmission.preflight (2^64-1) q.ctx.selection.tape inputs q.offered
      (ArchiveJournal.source (data t)) = true ↔ inputs = SourceAdmission.expected q.offered := by
  have same : t.effects.length = q.ctx.selection.tape.effects.length :=
    link.bound.committed.length
  have original := preflight ok hit inputs
  rw [SourceAdmission.preflight_iff,SourceAdmission.Matches] at original ⊢
  rw [link.source,link.same,← same]
  exact original

#print axioms preflight
#print axioms normalized_preflight
#print axioms member
#print axioms consistent_iff
#print axioms lookup
#print axioms digest_iff
#print axioms submitted_bytes
#print axioms origin
#print axioms joined
#print axioms payload_iff
#print axioms from_lookup
#print axioms from_store
#print axioms selected
end Fastpq.Security.DeployArchiveJournal
