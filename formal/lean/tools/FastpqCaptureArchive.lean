import FastpqCaptureBatch
import FastpqArchiveBinding
import FastpqTransitionMaterial

/-! Run all committed batches from one physical snapshot. Index their final
bare tapes by transaction hash in the same order as the archive reader.
Selection uses the first matching key even if later keys repeat. -/
namespace Fastpq.Security.CaptureArchive
open CaptureLedger (World)
open CaptureBatch (Batch Committed)
open CaptureStamp (Saved aligned start)
open EffectContext (Context)
open FundedTape (Effect)
open SourceAdmission (Hash)
open IteratorExecution (Request)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def drive (c : Context) (s : Saved) : List Batch → Option Saved
  | [] => some s
  | b::bs => (CaptureBatch.apply c s b).bind fun m => drive c m bs

def Sound (c : Context) (s : Saved) : List Batch → Prop
  | [] => True
  | b::bs => CaptureBatch.Sound b s.ledger ∧
    ∀ m, CaptureBatch.apply c s b = some m → Sound c m bs

inductive Steps (c : Context) : Saved → List Batch → Saved → Prop
  | nil (s) : Steps c s [] s
  | cons {s m b bs z} (one : Committed c s b m) (tail : Steps c m bs z) :
      Steps c s (b::bs) z

theorem checked {c s w bs z} (prior : aligned c s)
    (hist : CaptureTrace.History w s.effects s.ledger) (sound : Sound c s bs)
    (ok : drive c s bs = some z) :
    Steps c s bs z ∧ aligned c z ∧ CaptureTrace.History w z.effects z.ledger := by
  induction bs generalizing s with
  | nil =>
    cases ok
    exact ⟨.nil _,prior,hist⟩
  | cons b bs ih =>
    obtain ⟨m,app,rest⟩ := Option.bind_eq_some_iff.mp ok
    have step := CaptureBatch.committed prior sound.1 app
    have hx : CaptureTrace.History w m.effects m.ledger := by
      rw [step.effects]
      exact CaptureGroup.append hist step.world
    obtain ⟨steps,final,h⟩ := ih step.journal hx (sound.2 m app) rest
    exact ⟨.cons step steps,final,h⟩

def Origin (c : Context) (bs : List Batch) (i : Nat) (e : Effect) :=
  ∃ s b next k, b ∈ bs ∧ Committed c s b next ∧ i = s.effects.length + k ∧
    b.source.kinds[k]? = some e.op ∧ e.ordinal.toNat = i ∧
    e.authority = FundedAuthority.digest b.source.authority ∧ e.purpose = b.source.purpose

theorem locate {c s bs z i e} (steps : Steps c s bs z) (hit : z.effects[i]? = some e) :
    s.effects[i]? = some e ∨ Origin c bs i e := by
  induction steps with
  | nil => exact .inl hit
  | @cons s m b bs z one _ ih =>
    rcases ih hit with old | ⟨u,a,v,k,mem,h⟩
    · rw [one.effects] at old
      by_cases lt : i < s.effects.length
      · rw [List.getElem?_append_left lt] at old
        exact .inl old
      · rw [List.getElem?_append_right (by omega)] at old
        have bound := (CaptureStamp.size one.journal).2.2
        rw [one.effects,List.length_append,CaptureBatch.added,CaptureStamp.count] at bound
        obtain ⟨op,ord,auth,purpose⟩ := CaptureStamp.at_index old bound
        exact .inr ⟨s,b,m,i-s.effects.length,List.mem_cons_self,one,by omega,
          op,by omega,auth,purpose⟩
    · exact .inr ⟨u,a,v,k,List.mem_cons_of_mem _ mem,h⟩

/-- The supplier gives the initial store, API inputs and a successful run.
Canonical encoding is required independently of the submitted statement. -/
structure Snapshot (α : Type) (view : α → World) where
  context : Context
  initial : α
  explicitEmpty : Bool
  batches : List Batch
  finalState : Saved
  passed : drive context (start context (view initial) explicitEmpty) batches = some finalState
  sound : Sound context (start context (view initial) explicitEmpty) batches
  typed : EffectTape.Valid ⟨context,finalState.effects⟩

variable {α : Type} {view : α → World}
def Snapshot.data (p : Snapshot α view) : EffectTape.Data := ⟨p.context,p.finalState.effects⟩

def files (ps : List (Snapshot α view)) : ArchiveJournal.Store :=
  ps.map fun p => (p.context.2.hash,EffectTape.body p.data)

def find (ps : List (Snapshot α view)) (key : Hash) :=
  ps.find? fun p => key == p.context.2.hash

theorem fetch {ps : List (Snapshot α view)} {h p} (atKey : find ps h = some p) :
    (files ps).lookup h = some (EffectTape.body p.data) := by
  induction ps with
  | nil => simp [find] at atKey
  | cons a ps ih =>
    by_cases eq : h = a.context.2.hash
    · simp [find,eq] at atKey
      subst p
      simp [files,eq]
    · simp [find,eq] at atKey
      have ne : (h == a.context.2.hash) = false := Bool.eq_false_iff.mpr (fun e => eq (eq_of_beq e))
      simpa only [files,List.map_cons,List.lookup_cons,ne] using ih atKey

theorem selected {ps : List (Snapshot α view)} {q : Request} {lim d p}
    (atKey : find ps q.offered.entry.hash = some p)
    (bound : ArchiveBinding.Bound q (files ps) lim d) : d = p.data := by
  have key := bound.committed.context.symm.trans bound.context
  have identity := congrArg (fun x : Context => x.2.hash) key
  have body := bound.committed.fetched
  unfold ArchiveJournal.fetch at body
  rw [show q.ctx.selection.tape.entry.hash = q.offered.entry.hash from identity,fetch atKey] at body
  exact (EffectTape.body_eq bound.committed.valid p.typed).mp (Option.some.inj body.symm)

structure Linked (q : Request) (d : EffectTape.Data) (p : Snapshot α view)
    (prod : TransitionMaterial.Product) : Prop where
  exactData : d = p.data
  batches : Steps p.context (start p.context (view p.initial) p.explicitEmpty) p.batches p.finalState
  journal : EffectJournal.digest p.finalState.journal = q.offered.digest
  storage : CaptureTrace.Backed d.effects prod.out prod.roots (view p.initial) p.finalState.ledger
  origin : ∀ i e, d.effects[i]? = some e → Origin p.context p.batches i e

theorem linked {ps : List (Snapshot α view)} {q : Request} {lim d p policy updates prod}
    (atKey : find ps q.offered.entry.hash = some p)
    (bound : ArchiveBinding.Bound q (files ps) lim d)
    (made : TransitionMaterial.Made q.offered d lim policy updates prod)
    (nonempty : d.effects ≠ []) : Linked q d p prod := by
  have eq := selected atKey bound
  subst d
  obtain ⟨steps,fin,hist⟩ := checked (CaptureStamp.empty _ _ _) (.nil _) p.sound p.passed
  obtain ⟨j,hj,_,_,digest⟩ := bound.committed.journal
  have same : j = p.finalState.journal := Option.some.inj (hj.symm.trans fin)
  subst j
  refine ⟨rfl,steps,digest,CaptureTrace.backed made.prepared nonempty made.derived hist,?_⟩
  intro i e hit
  exact (locate steps hit).resolve_left (by simp [start])

end Fastpq.Security.CaptureArchive
