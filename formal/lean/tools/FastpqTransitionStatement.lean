import FastpqTransitionWire
import FastpqEffectPublic
import FastpqExactWriter

/-! Complete execution-effect statement. The borrowed serializer emits
bare fields within the statement, while the ordering hash uses a separate
nominal vector frame. The caller payload is exactly the borrowed body. -/
namespace Fastpq.Security.TransitionStatement
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open TransitionWire (Transition)
open TransferWire (splitField split_append split_single fixed fixed_eq)
open StatementBinding (field)
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384

structure Statement where
  inputs : EffectPublic.Public
  ordering : Hash
  transitions : List Transition
  tape : EffectTape.Data

def schema : Bytes := [247,69,215,115,187,22,106,159,223,194,124,151,58,148,40,100]
def domain : Bytes := "fastpq:execution-effects:v1:statement|".toUTF8.data.toList

def payload (s : Statement) : EffectFrame.Payload :=
  ⟨EffectPublic.body s.inputs,s.ordering,s.transitions.map TransitionWire.body,EffectTape.body s.tape⟩

def body (s : Statement) : Bytes := EffectFrame.payload (payload s)
def frame (s : Statement) : Bytes := StatementBinding.frame schema (body s)
def digest (s : Statement) := HashWriter.new PaymentDigest.payment (domain ++ frame s)

theorem sequence (xs : List Transition) :
    EffectFrame.sequence (xs.map TransitionWire.body) = TransitionWire.sequence xs := by
  have rows : (xs.map TransitionWire.body).flatMap field = TransitionWire.records xs := by
    induction xs with
    | nil => rfl
    | cons x xs ih => simp only [List.map_cons,List.flatMap_cons,TransitionWire.records,ih]
  rw [EffectFrame.sequence,rows,List.length_map,TransitionWire.sequence]

theorem borrowed (s : Statement) : body s =
    field (EffectPublic.body s.inputs) ++ (field s.ordering.toList ++
    (field (TransitionWire.sequence s.transitions) ++ field (EffectTape.body s.tape))) := by
  simp only [body,payload,EffectFrame.payload,sequence]

def Valid (s : Statement) :=
  s.inputs.inputs.dataSpace.length = 16 ∧ s.transitions.length < 2^64 ∧ EffectTape.Valid s.tape

instance (s : Statement) : Decidable (Valid s) := by unfold Valid;infer_instance

def project (raw : Bytes) : Option Statement := do
  let p := splitField raw
  let h := splitField p.2
  let q := splitField h.2
  let inputs ← EffectPublic.read p.1
  let xs ← TransitionWire.readSequence q.1
  let d ← EffectTape.read (splitField q.2).1
  return ⟨inputs,fixed 32 h.1,xs,d⟩

theorem project_eq {s} (ok : Valid s) : project (body s) = some s := by
  have p := EffectPublic.read_iff.mpr ⟨ok.1,rfl⟩
  have xs := TransitionWire.sequence_iff.mpr ⟨ok.2.1,rfl⟩
  simp only [project,borrowed,split_append,split_single,fixed_eq,p,xs,
    EffectTape.recover ok.2.2,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

def read (raw : Bytes) : Option Statement := do
  let s ← project raw
  if Valid s ∧ raw = body s then some s else none

theorem read_iff {raw s} : read raw = some s ↔ Valid s ∧ raw = body s := by
  constructor
  · intro h
    obtain ⟨_,_,test⟩ := Option.bind_eq_some_iff.mp h
    split at test
    · cases test;assumption
    · contradiction
  · rintro ⟨ok,rfl⟩
    simp [read,project_eq ok,ok]

def readFrame (raw : Bytes) : Option Statement := do
  let s ← read (raw.drop 40)
  if raw = frame s then some s else none

theorem frame_iff {raw s} : readFrame raw = some s ↔ Valid s ∧ raw = frame s := by
  constructor
  · intro h
    obtain ⟨_,parsed,test⟩ := Option.bind_eq_some_iff.mp h
    split at test
    · cases test;exact ⟨(read_iff.mp parsed).1,by assumption⟩
    · contradiction
  · rintro ⟨ok,rfl⟩
    have inner : (frame s).drop 40 = body s := EffectContext.inner (s := schema) (by decide) _
    simp [readFrame,inner,read_iff.mpr ⟨ok,rfl⟩]

theorem payload_eq {x y} (left : Valid x) (right : Valid y) :
    payload x = payload y ↔ x = y := by
  constructor
  · intro eq
    have same := congrArg (fun b => read (EffectFrame.payload b)) eq
    exact Option.some.inj ((read_iff.mpr ⟨left,rfl⟩).symm.trans
      (same.trans (read_iff.mpr ⟨right,rfl⟩)))
  · intro eq; rw [eq]

theorem segment {b c : EffectFrame.Batch} {i j x y} (left : Valid x) (right : Valid y)
    (first : b.payload = payload x) (second : c.payload = payload y)
    (eq : EffectFrame.segment b i = EffectFrame.segment c j) : x = y ∧ i = j := by
  obtain ⟨rfl,rfl⟩ := EffectFrame.segment_eq eq
  exact ⟨(payload_eq left right).mp (first.symm.trans second),rfl⟩

theorem bounded {s cap result} :
    ExactWriter.bounded domain (frame s) cap = some result ↔
    (frame s).length < 2^64 ∧ (frame s).length ≤ cap ∧ result = (digest s,(frame s).length) :=
  ExactWriter.bounded_iff

theorem ordering (xs : List Transition) (cap : Nat) :
    ExactWriter.bounded TransitionWire.domain (TransitionWire.frame xs) cap =
      TransitionWire.bounded xs cap := by
  apply Option.ext
  rintro ⟨h,n⟩
  rw [ExactWriter.bounded_iff,TransitionWire.bounded_iff,Prod.mk.injEq]
  rfl

end Fastpq.Security.TransitionStatement
