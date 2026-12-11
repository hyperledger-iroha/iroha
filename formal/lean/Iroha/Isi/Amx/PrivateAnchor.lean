import Iroha.Isi.Amx.PrivateRoot

/-! `AnchorPrivateDataspace`, and what no history of registrations and anchors can change. -/

namespace Iroha.Isi.Amx.Private
open Iroha.Isi.Game (u64Max Guards checkAll Passed passed_cons passed_nil checkAll_ok checkAll_within)

/-! ## Anchors -/

/-- A decoded anchor with its certificate's public header. -/
structure Anchor where
  parent : Nat
  dataspace : Nat
  child : Nat
  block : Cursor
  parentHash : Nat
  parentResult : Nat
  id : Nat
  deriving DecidableEq

/-- `certified`: the registered four-validator committee certified the block and the block schedules
no other committee. -/
def anchored (cert : Registration → Anchor → Bool) (r : Record) (x : Anchor) : Option Cursor :=
  if x.parent = r.registration.parent ∧ x.dataspace = r.registration.dataspace ∧
      x.child = r.registration.child ∧ cert r.registration x = true then
    if x.block = r.cursor then some r.cursor
    else if r.cursor.height + 1 = x.block.height ∧ x.block.height ≤ u64Max ∧
        x.parentHash = r.cursor.hash ∧ x.parentResult = r.cursor.result then some x.block
    else none
  else none

def anchorGuards (ctx : Ctx) (f : State) (r : Record) : Guards :=
  [ (r.registration.parent == ctx.network, .policy),
    (activeOwner ctx f r.alias r.registration.dataspace == some (r.owner, r.generation),
      .unauthorized) ]

def withCursor (f : State) (d : Nat) (k : Cursor) : State :=
  { f with records := f.records.map fun r =>
      if r.registration.dataspace = d then { r with cursor := k } else r }

def anchor (ctx : Ctx) (cert : Registration → Anchor → Bool) (who : AccountId) (d : Nat)
    (x : Option Anchor) : Prog State Unit := do
  let w ← view
  checkAll (parentGuards w.fam w.ledger who)
  let x ← expect x .malformed
  let r ← expect (w.fam.record d) .notFound
  checkAll (anchorGuards ctx w.fam r)
  let k ← expect (anchored cert r x) .verification
  setFam { withCursor w.fam d k with written := w.fam.written ++ [{ r with cursor := k }] }

theorem anchor_ok {ctx : Ctx} {cert : Registration → Anchor → Bool} {who : AccountId} {d : Nat}
    {x : Option Anchor} {w w' : World State} {u : Unit} :
    (anchor ctx cert who d x).run w = .ok (u, w') ↔
      Passed (parentGuards w.fam w.ledger who) ∧ ∃ y r k, x = some y ∧ w.fam.record d = some r ∧
        Passed (anchorGuards ctx w.fam r) ∧ anchored cert r y = some k ∧
        w' = { w with
          fam := { withCursor w.fam d k with
            written := w.fam.written ++ [{ r with cursor := k }] } } := by
  simp only [anchor, bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, y, _, ⟨h2, rfl⟩, r, _, ⟨h3, rfl⟩, _, _, ⟨h4, rfl⟩,
      k, _, ⟨h5, rfl⟩, rfl⟩
    exact ⟨h1, y, r, k, h2, h3, h4, h5, rfl⟩
  · rintro ⟨h1, y, r, k, h2, h3, h4, h5, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, y, w, ⟨h2, rfl⟩, r, w, ⟨h3, rfl⟩, (), w, ⟨h4, rfl⟩,
      k, w, ⟨h5, rfl⟩, rfl⟩

theorem anchor_within (ctx : Ctx) (cert : Registration → Anchor → Bool) (who : AccountId) (d : Nat)
    (x : Option Anchor) : (anchor ctx cert who d x).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ =>
      .setFam rfl _

/-- The recorded owner still holds the same lease generation and the child committee certified the
anchor; the submitter itself only needs an account. -/
theorem anchor_authority {ctx : Ctx} {cert : Registration → Anchor → Bool} {who : AccountId}
    {d : Nat} {x : Option Anchor} {w w' : World State}
    (h : (anchor ctx cert who d x).run w = .ok ((), w')) :
    ∃ y r, x = some y ∧ w.fam.record d = some r ∧ cert r.registration y = true ∧
      activeOwner ctx w.fam r.alias r.registration.dataspace = some (r.owner, r.generation) := by
  obtain ⟨_, y, r, k, hx, hr, hg, ha, _⟩ := anchor_ok.1 h
  simp only [anchorGuards, passed_cons, beq_iff_eq] at hg
  unfold anchored at ha
  split at ha
  · rename_i hc; exact ⟨y, r, hx, hr, hc.2.2.2, hg.2.1⟩
  · cases ha

/-- The cursor either stays or extends by exactly one certified, hash-linked block. -/
theorem anchored_contiguous {cert : Registration → Anchor → Bool} {r : Record} {x : Anchor}
    {k : Cursor} (h : anchored cert r x = some k) : k = r.cursor ∨
      (k = x.block ∧ k.height = r.cursor.height + 1 ∧ x.parentHash = r.cursor.hash ∧
        x.parentResult = r.cursor.result) := by
  unfold anchored at h
  split at h
  · split at h
    · cases h; exact .inl rfl
    · split at h
      · rename_i hc; cases h; exact .inr ⟨rfl, hc.1.symm, hc.2.2.1, hc.2.2.2⟩
      · cases h
  · cases h

theorem anchor_contiguous {ctx : Ctx} {cert : Registration → Anchor → Bool} {who : AccountId}
    {d : Nat} {x : Option Anchor} {w w' : World State}
    (h : (anchor ctx cert who d x).run w = .ok ((), w')) :
    ∃ r k, w.fam.record d = some r ∧ (k = r.cursor ∨ k.height = r.cursor.height + 1) ∧
      w'.fam.records = (withCursor w.fam d k).records := by
  obtain ⟨_, y, r, k, _, hr, _, ha, rfl⟩ := anchor_ok.1 h
  exact ⟨r, k, hr, (anchored_contiguous ha).imp id (fun h => h.2.1), rfl⟩

isi "iroha.private_dataspace.anchor.v1" where
  rust := ["crates/iroha_core/src/sumeragi/private_dataspace.rs::impl Execute for AnchorPrivateDataspace",
    "crates/iroha_data_model/src/private_dataspace/registry.rs::pub fn apply_authorized",
    "crates/iroha_data_model/src/private_dataspace.rs::pub fn apply("]
  model := anchor
  characterization := [anchor_ok]
  effects := [anchor_within]
  authority := [anchor_authority]
  invariant := [anchor_contiguous]

/-! ## Over all histories -/

inductive Step : World State → World State → Prop
  | register {w v} (ctx who a) : (register ctx who a).run w = .ok ((), v) → Step w v
  | anchor {w v} (ctx cert who d x) : (anchor ctx cert who d x).run w = .ok ((), v) → Step w v

inductive Reachable (w : World State) : World State → Prop
  | refl : Reachable w w
  | next {v u} : Reachable w v → Step v u → Reachable w u

/-- What a registered root keeps for ever: its authority, alias and owner; its cursor never falls. -/
def Extends (o r : Record) : Prop :=
  r.registration = o.registration ∧ r.alias = o.alias ∧ r.owner = o.owner ∧
  r.generation = o.generation ∧ o.cursor.height ≤ r.cursor.height

def Distinct (f : State) : Prop := (f.records.map (·.registration.dataspace)).Nodup

theorem distinct_same {f : State} (h : Distinct f) {a b : Record} (ha : a ∈ f.records)
    (hb : b ∈ f.records) (he : a.registration.dataspace = b.registration.dataspace) : a = b := by
  unfold Distinct at h
  generalize f.records = xs at h ha hb
  induction xs with
  | nil => cases ha
  | cons x xs ih =>
    simp only [List.map_cons, List.nodup_cons, List.mem_map, not_exists, not_and] at h
    rcases List.mem_cons.1 ha with p | p <;> rcases List.mem_cons.1 hb with q | q
    · rw [p, q]
    · exact absurd (by rw [← he, p]) (h.1 b q)
    · exact absurd (by rw [he, q]) (h.1 a p)
    · exact ih h.2 p q

theorem step_distinct {w v : World State} (h : Step w v) (hd : Distinct w.fam) : Distinct v.fam := by
  cases h with
  | register ctx who a h =>
    obtain ⟨_, r, rs, x, _, _, hr, _, rfl⟩ := register_ok.1 h
    rcases (registered_keeps hr).2 with h' | ⟨h', hn, _⟩
    · show (rs.map _).Nodup; rw [h']; exact hd
    · show (rs.map _).Nodup
      rw [h', List.map_append, List.nodup_append]
      refine ⟨hd, by simp, fun a ha b hb => ?_⟩
      obtain ⟨y, hy, rfl⟩ := List.mem_map.1 ha
      simp only [List.map_cons, List.map_nil, List.mem_singleton] at hb
      subst hb
      simp only [State.record, List.find?_eq_none, beq_iff_eq] at hn
      exact hn y hy
  | anchor ctx cert who d x h =>
    obtain ⟨_, y, r, k, _, _, _, _, rfl⟩ := anchor_ok.1 h
    show ((w.fam.records.map _).map _).Nodup
    rw [List.map_map]
    have : ((fun r : Record => r.registration.dataspace) ∘ fun r : Record =>
        if r.registration.dataspace = d then { r with cursor := k } else r) =
        fun r : Record => r.registration.dataspace := by
      funext r; simp only [Function.comp]; split <;> rfl
    rw [this]; exact hd

theorem step_extends {w v : World State} (h : Step w v) (hd : Distinct w.fam) {o : Record}
    (ho : o ∈ w.fam.records) : ∃ r ∈ v.fam.records, Extends o r := by
  cases h with
  | register ctx who a h =>
    exact ⟨o, register_immutable h o ho, rfl, rfl, rfl, rfl, Nat.le_refl _⟩
  | anchor ctx cert who d x h =>
    obtain ⟨_, y, r, k, _, hr, _, ha, rfl⟩ := anchor_ok.1 h
    have hm : r ∈ w.fam.records ∧ r.registration.dataspace = d :=
      ⟨List.mem_of_find?_eq_some hr, by simpa using List.find?_some hr⟩
    refine ⟨if o.registration.dataspace = d then { o with cursor := k } else o,
      List.mem_map.2 ⟨o, ho, rfl⟩, ?_⟩
    split
    · rename_i he
      refine ⟨rfl, rfl, rfl, rfl, ?_⟩
      have : o = r := distinct_same hd ho hm.1 (he.trans hm.2.symm)
      subst this
      rcases anchored_contiguous ha with h1 | ⟨_, h1, _⟩
      · exact Nat.le_of_eq (by rw [h1])
      · show o.cursor.height ≤ k.height; omega
    · exact ⟨rfl, rfl, rfl, rfl, Nat.le_refl _⟩

/-- No history silently replaces a registered root, its owner generation or its certified past. -/
theorem reachable_extends {w v : World State} (h : Reachable w v) (hd : Distinct w.fam) {o : Record}
    (ho : o ∈ w.fam.records) : Distinct v.fam ∧ ∃ r ∈ v.fam.records, Extends o r := by
  induction h with
  | refl => exact ⟨hd, o, ho, rfl, rfl, rfl, rfl, Nat.le_refl _⟩
  | next _ st ih =>
    obtain ⟨hd', r, hr, e1, e2, e3, e4, e5⟩ := ih
    obtain ⟨t, ht, f1, f2, f3, f4, f5⟩ := step_extends st hd' hr
    exact ⟨step_distinct st hd', t, ht, f1.trans e1, f2.trans e2, f3.trans e3, f4.trans e4,
      Nat.le_trans e5 f5⟩

end Iroha.Isi.Amx.Private
