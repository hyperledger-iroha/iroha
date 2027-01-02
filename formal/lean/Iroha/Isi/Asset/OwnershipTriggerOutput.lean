import Iroha.Isi.Asset.OwnershipTrigger

/-! Ordered repetition effects observed by the selected execution-output producer. The
typed before/after rows project the action fields read by these ISIs. Encoding, work-budget
and allocation admission belong to the transaction journal. Its deterministic limit may
reject the transaction after the native handler has succeeded. Only admitted captures
enter the complete execution-output row in state/output_lifecycle.rs::take_inner. -/
namespace Iroha.Isi.Asset.Repetitions.Lifecycle

inductive Mutation where
  | update (before after : Row)
  | remove (before : Row)

inductive Origin where
  | network (item : UInt32)
  | derived (callback : Option UInt32)
  | policy (callback : UInt32) (kind : Fin 7)

structure Effect where
  ordinal : Nat
  id : Nat
  origin : Origin
  c10 : Bool
  mutation : Mutation

/-- Projection of admitted snapshots in call order. A baseline burn sets zero before it
removes the depleted row. A C10 burn removes the original row directly. -/
def sequence (ordinal id : Nat) (origin : Origin) (e : Edit) (deplete : Bool) : List Effect :=
  let after := {e.row with repeats := some e.count}
  let entry n op := Effect.mk n id origin e.c10 op
  if deplete then
    if e.c10 then [entry ordinal (.remove e.row)]
    else [entry ordinal (.update e.row after),entry (ordinal+1) (.remove after)]
  else [entry ordinal (.update e.row after)]

def captured (s : State) (minting : Bool) (id : Nat) (q : UInt32) (prior : List Effect)
    (origin : Origin) : Except Err (List Effect) := do
  let e ← proposed s minting id q
  return prior ++ sequence prior.length id origin e (!minting && e.count == 0)

theorem mint_capture {a id q w v} (h : (Mint.exec a id q).run w = .ok ((),v)) (prior origin) :
    ∃ e, proposed w.fam true id q = .ok e ∧ captured w.fam true id q prior origin =
      .ok (prior ++ [⟨prior.length,id,origin,e.c10,.update e.row {e.row with repeats := some e.count}⟩]) := by
  obtain ⟨_,_,e,he,_⟩ := (Mint.ok_iff ..).1 h
  exact ⟨e,he,by simp [captured,he,sequence,Bind.bind,Except.bind,Pure.pure,Except.pure]⟩

theorem depleted_capture {a id q w v e} (h : (Burn.exec a id q).run w = .ok ((),v))
    (hp : proposed w.fam false id q = .ok e) (zero : e.count = 0) (prior origin) :
    let after := {e.row with repeats := some 0}
    if e.c10 then
      v.fam.c10 id = none ∧ captured w.fam false id q prior origin =
        .ok (prior ++ [⟨prior.length,id,origin,true,.remove e.row⟩])
    else
      v.fam.typed (e.row.kind,id) = none ∧ captured w.fam false id q prior origin =
        .ok (prior ++ [⟨prior.length,id,origin,false,.update e.row after⟩,
          ⟨prior.length+1,id,origin,false,.remove after⟩]) := by
  obtain ⟨_,ed,he,rfl⟩ := (Burn.ok_iff ..).1 h
  rw [hp] at he
  cases he
  cases hc : e.c10 <;>
    simp [captured,hp,sequence,hc,zero,Bind.bind,Except.bind,Pure.pure,Except.pure,
      Burn.after,writeRow,onRemove,Id.run,replace]

inductive Failure where | limit | allocation | refused
  deriving DecidableEq, BEq
structure Pending where
  effects : List Effect
  refusal : Option Failure
  failedCallback : Bool
structure Owner where
  selected : Bool
  journal : Option Pending
  sealed : Option Bool

def allowsApply (s : Owner) :=
  (!s.selected || s.sealed == some false) && s.sealed != some true &&
    s.journal.all (fun j => j.refusal.isNone && !j.failedCallback)

/-- take_lifecycle_journal precedes moving original snapshots into a complete output row.
This operation acts at the transaction output boundary after all native instructions. -/
def take (s : Owner) : Except Failure (Option (List Effect) × Owner) := do
  if s.sealed == some true then throw .refused
  if let some f := s.journal.bind Pending.refusal then throw f
  if s.journal.any Pending.failedCallback then throw .refused
  if s.sealed.isSome then throw .refused
  match s.journal with
  | none => return (none,s)
  | some j => return (some j.effects,{s with journal := none,sealed := some false})

theorem take_once {s v es} (h : take s = .ok (some es,v)) :
    allowsApply v = true ∧ take v = .error .refused := by
  cases s with
  | mk selected journal sealed =>
    cases sealed with
    | some b =>
      cases b <;> cases journal <;> simp [take] at h
      all_goals repeat first | contradiction | (cases h; done) | split at h
    | none =>
      cases journal with
      | none => cases h
      | some j =>
        cases hr : j.refusal <;> cases hf : j.failedCallback <;>
          simp [take,hr,hf,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
        obtain ⟨rfl,rfl⟩ := h
        simp [allowsApply,take]
        rfl

end Iroha.Isi.Asset.Repetitions.Lifecycle
