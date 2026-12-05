import Sumeragi.CompiledBodyProgram
import Sumeragi.CompiledFlush
import Sumeragi.CompiledWanted

/-! The admission helper supplies its optional key. The accepted branch uses
that key for every map update and the original body for custody and StoreBody.
The observation ends just after the call to flush in after_body. -/
namespace Sumeragi.CompiledBody
open CommitInstall DelayedApply

structure Observed where
  stored : List Body
  held : Held
  drain : Option Result

def run (s : Held) (pending : List Entry) (body : Body) (key : Option Nat) : Observed :=
  let k := key.getD body.hash
  (operations key.isSome (s.blocks k).isSome).foldl (fun obs op =>
    match op with
    | .store => {obs with stored := obs.stored ++ [body]}
    | .removeWant => {obs with held.wants := DelayedApply.removeWant obs.held.wants k}
    | .insert => {obs with held.blocks := fun i => if i = k then some body else obs.held.blocks i}
    | .flush =>
      let result := CompiledFlush.run obs.held.blocks pending
      {obs with held.blocks := result.blocks, drain := some result})
    ⟨[], s, none⟩

theorem rejected (s : Held) (pending : List Entry) (body : Body) :
    run s pending body none = ⟨[], s, none⟩ := by
  cases found : s.blocks body.hash <;> simp [run, operations, found]

/-- The duplicate keeps the first immutable owner. A fresh body requests a
StoreBody action and consumes the want before the flush sees the new owner. -/
theorem accepted (s : Held) (pending : List Entry) (body : Body) :
    let arrival := admitBody s pending body
    let obs := run s pending body (some body.hash)
    obs.stored = arrival.stored.toList ∧ obs.held.wants = arrival.wants ∧
      obs.held.blocks = arrival.result.blocks ∧ obs.drain = some arrival.result := by
  cases found : s.blocks body.hash <;>
    simp [run, operations, admitBody, found, CompiledFlush.refines]
  exact ⟨rfl, rfl⟩

/-- A delivered, authenticated body for the original outstanding want resumes
the same pending entry. The admission helper is interpreted by its reviewed
height, allocation pool, source and live-configuration checks. -/
theorem late {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
    {f : VoteAuthentication.Formation h d} {s : CertifiedApply.Site f} (l : Late s) :
    let key := CompiledWanted.key l.authority l.held.wants l.native
    let obs := run l.held s.installed.result.pending l.body key
    obs.stored = [l.body] ∧ obs.held.wants l.body.hash = none ∧
    obs.drain.map Result.emitted = some [l.available.item] := by
  have ok := (accepts_iff ..).mpr ⟨l.stillWanted.2,l.frame,l.payload,l.instanceId,l.selected⟩
  obtain ⟨r, delivered, saved, emitted, _, _, removed⟩ := l.output
  change onBody l.authority l.held s.installed.result.pending l.native l.parent = some r at delivered
  simp only [onBody, ok, if_true, Option.some.injEq] at delivered
  change admitBody l.held s.installed.result.pending l.body = r at delivered
  have obs := accepted l.held s.installed.result.pending l.body
  simp only [delivered, saved, Option.toList_some] at obs
  simp only [CompiledWanted.key_eq, ok, if_true]
  refine ⟨obs.1, obs.2.1 ▸ removed, ?_⟩
  change ((run _ _ _ (some l.body.hash)).drain.map _) = _
  rw [obs.2.2.2, Option.map_some, emitted]

end Sumeragi.CompiledBody
