import Iroha.Isi.Kaigi.State

/-! `apply_with_record_authorized`: decode, associate, run the action, authorize, store. Events and
telemetry are not state. -/

namespace Iroha.Isi.Kaigi

/-- What an action decided. -/
structure Edit where
  /-- `none` is `NoRecordUpdate`. -/
  record : Option Record
  /-- A verified private action or permissionless expiry replaces the account association. -/
  privacy : Bool
  /-- Writes outside the call record (proof charge, relay feedback). -/
  effect : State → State

abbrev Body := State → Ledger → Record → Option Edit

/-- Association of the signer with the call before the action. The handler reads only the signer's own
rekey graph here. -/
def association (f : State) (l : Ledger) (r : Record) (who : AccountId) (open_ : Bool) : Option Bool :=
  if open_ then some false
  else (shares (f.lineage.seeded who) l who r.host).bind fun h =>
    if h then some true else associated (f.lineage.seeded who) l r who

def finish (ctx : Ctx) (old : Record) : Option Record → Prog State Unit
  | none => pure ()
  | some r => store ctx old.dependents r

def edit (ctx : Ctx) (id : CallId) (who : AccountId) (open_ : Bool) (body : Body) :
    Prog State Unit := do
  let w ← view
  require (w.fam.domains id.domain) .notFound
  let r ← expect (stored ctx w.fam id) .notFound
  require (w.fam.lineage.graphOk [who]) .policy
  let a ← expect (association w.fam w.ledger r who open_) .policy
  let e ← expect (body w.fam w.ledger r) .policy
  -- Only End can return an ended record. This is the same acceptance
  -- boundary as Core's pre-action expiry check on every other edit.
  require ((open_ || a || e.privacy) &&
    (decide (ctx.now < callExpiry r) || e.record.any (·.ended))) .unauthorized
  setFam (e.effect w.fam)
  finish ctx r e.record

/-- The record part of the result. -/
def Finished (ctx : Ctx) (old : Record) (o : Option Record) (w w' : World State) : Prop :=
  (o = none ∧ w' = w) ∨
  ∃ r, o = some r ∧ Passed (storeGuards ctx w.fam old.dependents r) ∧
    w' = { w with fam := withRecord w.fam old.dependents r }

theorem finish_ok {ctx : Ctx} {old : Record} {o : Option Record} {w w' : World State} {u : Unit} :
    (finish ctx old o).run w = .ok (u, w') ↔ Finished ctx old o w w' := by
  cases o with
  | none =>
    unfold finish Finished
    rw [pure_ok_iff]
    constructor
    · rintro ⟨_, rfl⟩; exact .inl ⟨rfl, rfl⟩
    · rintro (⟨_, rfl⟩ | ⟨_, h, _⟩)
      · exact ⟨rfl, rfl⟩
      · cases h
  | some r =>
    unfold finish Finished
    rw [store_ok]
    constructor
    · rintro ⟨h1, h2⟩; exact .inr ⟨r, rfl, h1, h2⟩
    · rintro (⟨h, _⟩ | ⟨_, h, h1, h2⟩)
      · cases h
      · cases h; exact ⟨h1, h2⟩

theorem finish_within (ctx : Ctx) (old : Record) (o : Option Record) :
    (finish ctx old o).Within Effects.tables := by
  cases o with
  | none => exact .pure _
  | some r => exact store_within ..

attribute [irreducible] finish

/-- Complete result of an accepted action. -/
structure Edited (ctx : Ctx) (id : CallId) (who : AccountId) (open_ : Bool) (body : Body)
    (w w' : World State) (r : Record) (a : Bool) (e : Edit) : Prop where
  domain : w.fam.domains id.domain = true
  record : stored ctx w.fam id = some r
  graph : w.fam.lineage.graphOk [who] = true
  assoc : association w.fam w.ledger r who open_ = some a
  action : body w.fam w.ledger r = some e
  allowed : (open_ = true ∨ a = true ∨ e.privacy = true) ∧
    (ctx.now < callExpiry r ∨ e.record.any (·.ended) = true)
  result : Finished ctx r e.record { w with fam := e.effect w.fam } w'

theorem edit_ok {ctx : Ctx} {id : CallId} {who : AccountId} {open_ : Bool} {body : Body}
    {w w' : World State} {u : Unit} :
    (edit ctx id who open_ body).run w = .ok (u, w') ↔
      ∃ r a e, Edited ctx id who open_ body w w' r a e := by
  unfold edit
  constructor
  · intro r0
    obtain ⟨w0, m0, a0, r1⟩ := bind_ok_iff.1 r0
    obtain ⟨e1, e2⟩ := view_ok_iff.1 a0
    rw [e1, e2] at r1
    obtain ⟨_, m1, a1, r2⟩ := bind_ok_iff.1 r1
    obtain ⟨h1, e3⟩ := require_ok_iff.1 a1
    rw [e3] at r2
    obtain ⟨r, m2, a2, r3⟩ := bind_ok_iff.1 r2
    obtain ⟨h2, e4⟩ := expect_ok_iff.1 a2
    rw [e4] at r3
    obtain ⟨_, m3, a3, r4⟩ := bind_ok_iff.1 r3
    obtain ⟨h3, e5⟩ := require_ok_iff.1 a3
    rw [e5] at r4
    obtain ⟨a, m4, a4, r5⟩ := bind_ok_iff.1 r4
    obtain ⟨h4, e6⟩ := expect_ok_iff.1 a4
    rw [e6] at r5
    obtain ⟨e, m5, a5, r6⟩ := bind_ok_iff.1 r5
    obtain ⟨h5, e7⟩ := expect_ok_iff.1 a5
    rw [e7] at r6
    obtain ⟨_, m6, a6, r7⟩ := bind_ok_iff.1 r6
    obtain ⟨h6, e8⟩ := require_ok_iff.1 a6
    rw [e8] at r7
    obtain ⟨_, m7, a7, r8⟩ := bind_ok_iff.1 r7
    obtain rfl := setFam_ok_iff.1 a7
    exact ⟨r, a, e, h1, h2, h3, h4, h5, by simpa [or_assoc] using h6, finish_ok.1 r8⟩
  · rintro ⟨r, a, e, h⟩
    exact bind_ok_iff.2 ⟨w, w, view_ok_iff.2 ⟨rfl, rfl⟩, bind_ok_iff.2 ⟨(), w,
      require_ok_iff.2 ⟨h.domain, rfl⟩, bind_ok_iff.2 ⟨r, w, expect_ok_iff.2 ⟨h.record, rfl⟩,
        bind_ok_iff.2 ⟨(), w, require_ok_iff.2 ⟨h.graph, rfl⟩, bind_ok_iff.2 ⟨a, w,
          expect_ok_iff.2 ⟨h.assoc, rfl⟩, bind_ok_iff.2 ⟨e, w, expect_ok_iff.2 ⟨h.action, rfl⟩,
            bind_ok_iff.2 ⟨(), w, require_ok_iff.2 ⟨by simpa [or_assoc] using h.allowed, rfl⟩,
              bind_ok_iff.2 ⟨(), _, setFam_ok_iff.2 rfl, finish_ok.2 h.result⟩⟩⟩⟩⟩⟩⟩⟩

theorem edit_within (ctx : Ctx) (id : CallId) (who : AccountId) (open_ : Bool) (body : Body) :
    (edit ctx id who open_ body).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ => .bind (.expect _ _) fun _ =>
      .bind (.require _ _) fun _ => .bind (.setFam rfl _) fun _ => finish_within ..

attribute [irreducible] edit

/-- A condition inside an action. -/
def need (b : Bool) : Option Unit := if b then some () else none

theorem need_eq {b : Bool} {u : Unit} : need b = some u ↔ b = true := by
  unfold need; cases b <;> simp

end Iroha.Isi.Kaigi
