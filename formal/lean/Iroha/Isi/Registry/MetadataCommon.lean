import Iroha.Core.Catalog

/-! Ordered metadata guards and extensional representations of keyed tables. The models start
at Initial executor instruction-specific admission on an overlay. JSON values retain their exact
encoded text, and byte lengths use UTF-8. Codec projections denote only typed Norito decoding. -/

namespace Iroha.Isi.Registry.Metadata

/-- Rust map insertion, also used with an optional value for removal. -/
def put [DecidableEq α] (m : α → β) (k : α) (v : β) (q : α) : β :=
  if q = k then v else m q

abbrev Fields := String → Option String

/-- Read fields used by the genesis exception and the configurable per-value bound.
`configuredBound` is the optional successful u64 decode of the custom parameter. -/
structure Context where
  height : Nat
  committedHashes : Nat
  configuredBound : Option UInt64

def Context.genesis (c : Context) : Bool := c.height == 1 && c.committedHashes == 0

def Context.fits (c : Context) (v : String) : Bool :=
  decide (v.utf8ByteSize ≤ (c.configuredBound.map UInt64.toNat).getD 1048576)

abbrev Guards := List (Bool × Err)

/-- Ordered short-circuit evaluation, preserving the error of the earliest failed guard. -/
def checks : Guards → Prog σ Unit
  | [] => pure ()
  | (condition, err) :: rest => do require condition err; checks rest

theorem checks_ok (g : Guards) (w w' : World σ) {u : Unit} :
    (checks g).run w = .ok (u, w') ↔ (∀ p ∈ g, p.1 = true) ∧ w' = w := by
  cases u
  induction g generalizing w w' with
  | nil => simp only [checks, pure_ok_iff, List.not_mem_nil, false_implies, implies_true, true_and]
  | cons p ps ih =>
    rcases p with ⟨b,e⟩
    simp only [checks, bind_ok_iff, require_ok_iff, ih, exists_and_left, exists_eq_left, exists_const, and_assoc, List.forall_mem_cons]

theorem checks_within (g : Guards) : (checks (σ := σ) g).Within c := by
  induction g with
  | nil => exact Prog.Within.pure _
  | cons p ps ih => cases p; unfold checks; effects [ih]

/-- All the guards precede the table update. -/
def update (guards : World σ → Guards) (after : World σ → σ) : Prog σ Unit := do
  let w ← view
  checks (guards w)
  setFam (after w)

theorem update_ok (gs : World σ → Guards) (after : World σ → σ) (w w' : World σ) :
    (update gs after).run w = .ok ((), w') ↔
    (∀ p ∈ gs w, p.1 = true) ∧ w' = { w with fam := after w } := by
  isi_ok [update, checks_ok]

theorem update_within (gs : World σ → Guards) (after : World σ → σ) :
    (update gs after).Within Effects.tables := by unfold update; effects [checks_within]

/-- `authority_owns_domain` and `authority_owns_asset_definition` first look up the row.
A missing account errors only on the non-owner permission branch. -/
def ownerOrToken (skip : Bool) (owner : Option AccountId) (who : AccountId)
    (p : Perm) (w : World σ) : Guards :=
  if skip then [] else
    [(owner.isSome, .notFound)] ++
    (if owner == some who then [] else
      [(w.ledger.account who, .notFound), (w.authz.holds who p, .unauthorized)])

theorem ownerOrToken_authority {skip : Bool} {owner : Option AccountId} {who : AccountId}
    {p : Perm} {w : World σ}
    (h : ∀ g ∈ ownerOrToken skip owner who p w, g.1 = true) :
    skip = true ∨ owner = some who ∨ w.ledger.account who = true ∧ w.authz.holds who p = true := by
  by_cases hskip : skip = true
  · exact Or.inl hskip
  by_cases howner : owner = some who
  · exact Or.inr (Or.inl howner)
  exact Or.inr (Or.inr ⟨h (w.ledger.account who, .notFound) (by simp [ownerOrToken, hskip, howner]),
    h (w.authz.holds who p, .unauthorized) (by simp [ownerOrToken, hskip, howner])⟩)

/-- A list of successful family instructions. -/
inductive Reach (step : α → α → Prop) (start : α) : α → Prop
  | refl : Reach step start start
  | next : Reach step start a → step a b → Reach step start b

end Iroha.Isi.Registry.Metadata
