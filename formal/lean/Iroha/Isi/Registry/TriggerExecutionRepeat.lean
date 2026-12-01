import Iroha.Isi.Registry.TriggerExecutionState

/-! Repetition debits run against the live post-callback overlay. C10 removes only the target.
Baseline sweeps all four stores, including unrelated depleted rows, with distinct stale-row
repair rules when lifecycle capture is enabled. -/
namespace Iroha.Isi.Registry.TriggerExecution
open Metadata (put)
open TriggerRegistration (Row)

def lifecycle (s : State) := s.lifecycleJournal || s.lifecycleSealed

def dropPostings (s : State) (id : Nat) : State :=
  {s with postings := fun k => (s.postings k).filter (· != id)
          reg := {s.reg with postings := fun k i => i != id && s.reg.postings k i}}

def clean (w : World State) (id : Nat) : World State :=
  let s := w.fam
  let removeConsent := DeferredCapture.enabled s.reg.consentContext == some true
  let t := {s.reg with permissions := Trigger.cleanTables id w.authz s.reg.permissions
                       consents := if removeConsent then put s.reg.consents id none else s.reg.consents}
  {w with authz := Trigger.cleaned id w.authz
          fam := {s with reg := t
                         currentConsents := if removeConsent then put s.currentConsents id none else s.currentConsents}}

def blob (row : Row) : Option Nat :=
  match row.executable with | .ivm h => some h | _ => none

def removeTyped (s : State) (k : Kind) (id : Nat) (protectedBlob : Option Nat := none) : State :=
  let r := s.reg
  let h := ((r.rows k).get? id).bind blob
  let blobs := match h with
    | none => r.blobs
    | some h =>
      match r.blobs h with
      | none => r.blobs
      | some (bytes,code,n) =>
        if n == 1 && protectedBlob == some h then r.blobs else
          put r.blobs h (if n ≤ 1 then none else some (bytes,code,n-1))
  {s with reg := {r with rows := put r.rows k ((r.rows k).erase id)
                         active := put r.active k (put (r.active k) id false), blobs := blobs}}

def clearDirectory (s : State) (id : Nat) : State :=
  {s with reg := {s.reg with ids := put s.reg.ids id none
                             generations := put s.reg.generations id none
                             eligibility := put s.reg.eligibility id none}}

def removeDirectory (s : State) (id : Nat) : State :=
  match s.reg.ids id with
  | none => s
  | some k =>
    let removed := clearDirectory (removeTyped s k id) id
    if k == .data then dropPostings removed id else removed

def sweepOne (k : Kind) (w : World State) (id : Nat) : World State := Id.run do
  let s := w.fam
  if lifecycle s then
    let regKind := s.reg.ids id
    if regKind != some k then
      if let some preserved := regKind.bind (fun k' => (s.reg.rows k').get? id) then
        let rest := removeTyped s k id (blob preserved)
        if k == .data then
          let rest := dropPostings rest id
          return {w with fam := {rest with reg := {rest.reg with eligibility := put rest.reg.eligibility id none}}}
        return {w with fam := rest}
      let rest := removeDirectory s id
      return clean {w with fam := dropPostings (clearDirectory (removeTyped rest k id) id) id} id
  return clean {w with fam := dropPostings (clearDirectory (removeTyped s k id) id) id} id

def sweep (w : World State) (k : Kind) : World State :=
  let zeros := (w.fam.reg.rows k).toList.filterMap (fun (id,r) => if r.repeats == some 0 then some id else none)
  zeros.foldl (sweepOne k) w

def debitBaseline (s : State) (id : Nat) : State := Id.run do
  let some k := s.reg.ids id | return s
  let some r := (s.reg.rows k).get? id | return s
  if r.repeats.isNone && lifecycle s then return s
  let next := {r with repeats := r.repeats.map (fun n => UInt32.ofNat (n.toNat - 1))}
  let act := enabled s next && next.repeats != some 0
  return {s with reg := {s.reg with rows := put s.reg.rows k ((s.reg.rows k).insert id next)
                                    active := put s.reg.active k (put (s.reg.active k) id act)}}

def consume (w : World State) (id : Nat) : World State :=
  let s := w.fam
  match c10 s id with
  | some r =>
    match r.repeats with
    | none => w
    | some n => if n ≤ 1 then
       let reg := {s.reg with c10 := put s.reg.c10 id none, candidates := s.reg.candidates.erase id
                              generations := put s.reg.generations id none, eligibility := put s.reg.eligibility id none}
       let event : Event := ⟨s.deletedBytes id,s.deletedFields id,[.any,.subject .trigger none,.subject .trigger (some id)]⟩
       clean {w with fam := {s with reg := reg, pending := s.pending ++ [event],
                                    published := s.published ++ [.deleted id]}} id
      else {w with fam := {s with c10Payload := put s.c10Payload id {r with repeats := some (n-1)}}}
  | none =>
    ([.data,.pipeline,.time,.byCall] : List Kind).foldl sweep {w with fam := debitBaseline s id}

def settle (w : World State) (id : Nat) (snapshot : UInt64) : World State :=
  if generation w.fam id == snapshot then consume w id else w

/-- No stale completion writes any repeat, cleans any permission, or sweeps unrelated zeros. -/
theorem replaced_settles_unchanged (w : World State) (id snapshot)
    (newer : generation w.fam id ≠ snapshot) : settle w id snapshot = w := by simp [settle,newer]

/-- Apply a projected update that only writes the family and permission tables. -/
def setTables (w : World State) : Prog State Unit := do
  setFam w.fam
  setAuthz w.authz

theorem setTables_ok (w target next : World State) :
    (setTables target).run w = .ok ((),next) ↔ next = ⟨w.ledger,target.authz,target.fam⟩ := by
  isi_ok [setTables]

theorem setTables_within (w : World State) {c : Effects} (hf : c.fam = true) (ha : c.authz = true) :
    (setTables w).Within c := by
  exact ⟨hf,ha,trivial⟩

end Iroha.Isi.Registry.TriggerExecution
