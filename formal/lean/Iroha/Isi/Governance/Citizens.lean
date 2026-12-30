import Iroha.Isi.Governance.PublicState

/-!
# `RegisterCitizen` and `UnregisterCitizen`

The bond moves between the citizen and the configured citizenship escrow. Both keys come from the
configuration of the executing block (`citizenship_asset_ids`): the citizen record keeps only the
amount and the first bonded height. The events are consensus visible and are not state.
-/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

def ownerKey (s : State P) (o : AccountId) : AssetKey := ⟨o, s.cfg.citizenAsset, .global⟩
def citizenKey (s : State P) : AssetKey := ⟨s.cfg.citizenEscrow, s.cfg.citizenAsset, .global⟩

/-- `numeric_spec_for(..)?` followed by `assert_numeric_spec_with`. -/
def specChecks (l : Ledger) (d : AssetDefId) (q : Nat) : List (Bool × Err) :=
  [((l.spec d).isSome, .notFound), ((l.spec d).all (·.admits q), .spec)]

def bonded (s : State P) (o : AccountId) : Nat := ((s.citizens.get o).map Citizen.amount).getD 0

namespace RegisterCitizen

def checks (a o : AccountId) (q : Nat) (w : World (State P)) : List (Bool × Err) :=
  let s := w.fam
  [(o == a || s.genesis, .unauthorized),
   (decide (s.cfg.bondAmount ≤ q), .policy),
   ((s.citizens.get o).isSome || decide (s.citizens.length < s.cfg.maxCitizens), .policy),
   ((s.citizens.get o).all (fun r => decide (r.amount ≤ q)), .policy),
   ((checkedSub q (bonded s o)).isSome, .arithmetic)]

/-- A top-up continues the original citizenship interval. -/
def recorded (o : AccountId) (q : Nat) (s : State P) : State P :=
  let r : Citizen := ⟨q, ((s.citizens.get o).map Citizen.bondedHeight).getD s.height⟩
  { s with citizens := s.citizens.set o r }

def exec (K : Kernel P) (a o : AccountId) (q : Nat) : Prog (State P) Unit := do
  let w ← view
  checkAll (checks a o q w)
  if q - bonded w.fam o = 0 then modifyFam (recorded o q) else do
    checkAll (specChecks w.ledger w.fam.cfg.citizenAsset (q - bonded w.fam o))
    transfer K slot (.citizenshipBond w.fam.genesis) a (ownerKey w.fam o) (citizenKey w.fam)
      (q - bonded w.fam o)
    modifyFam (recorded o q)

/-- What a successful bond did to ledger, asset tables and citizens. -/
def Bonded (K : Kernel P) (a o : AccountId) (q : Nat) (w w' : World (State P)) : Prop :=
  (q - bonded w.fam o = 0 ∧ w' = { w with fam := recorded o q w.fam }) ∨
  (q - bonded w.fam o ≠ 0 ∧
    (∀ g ∈ specChecks w.ledger w.fam.cfg.citizenAsset (q - bonded w.fam o), g.1 = true) ∧
    ∃ pol l, Paid K w.authz (.citizenshipBond w.fam.genesis) a (ownerKey w.fam o)
        (citizenKey w.fam) (q - bonded w.fam o) w.fam.pol w.ledger pol l ∧
      w' = ⟨l, w.authz, recorded o q { w.fam with pol := pol }⟩)

theorem ok_iff (K : Kernel P) (a o : AccountId) (q : Nat) (w w' : World (State P)) :
    (exec K a o q).run w = .ok ((), w') ↔
      (∀ g ∈ checks a o q w, g.1 = true) ∧ Bonded K a o q w w' := by
  unfold exec Bonded
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, ite_ok_iff, modifyFam_ok_iff, transfer_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, ⟨hz, rfl⟩ | ⟨hz, _, _, ⟨hs, rfl⟩, _, _,
      ⟨pol, l, hp, rfl⟩, rfl⟩⟩
    · exact ⟨hc, .inl ⟨hz, rfl⟩⟩
    · exact ⟨hc, .inr ⟨hz, hs, pol, l, hp, rfl⟩⟩
  · rintro ⟨hc, ⟨hz, rfl⟩ | ⟨hz, hs, pol, l, hp, rfl⟩⟩
    · exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, .inl ⟨hz, rfl⟩⟩
    · exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩,
        .inr ⟨hz, (), _, ⟨hs, rfl⟩, (), _, ⟨pol, l, hp, rfl⟩, rfl⟩⟩

theorem within (K : Kernel P) (a o : AccountId) (q : Nat) :
    (exec K a o q).Within Effects.transfers := by
  unfold exec
  effects [checkAll_within, transfer_within Effects.transfers rfl rfl]

/-- Only the owner bonds its own balance; the signed initial genesis seeds citizens. -/
theorem authority {K : Kernel P} {a o q w w'} (h : (exec K a o q).run w = .ok ((), w')) :
    o = a ∨ w.fam.genesis = true := by
  have := ((ok_iff ..).1 h).1 _ (show (o == a || w.fam.genesis, Err.unauthorized) ∈ _ from
    by simp [checks])
  simpa using this

/-- The recorded bond reaches the minimum, never decreases and keeps the original interval. -/
theorem monotone {K : Kernel P} {a o q w w'} (h : (exec K a o q).run w = .ok ((), w')) :
    ∃ r, w'.fam.citizens.get o = some r ∧ r.amount = q ∧ w.fam.cfg.bondAmount ≤ r.amount ∧
      (∀ r₀, w.fam.citizens.get o = some r₀ → r₀.amount ≤ r.amount ∧
        r.bondedHeight = r₀.bondedHeight) := by
  obtain ⟨hc, hb⟩ := (ok_iff ..).1 h
  have hm := hc (decide (w.fam.cfg.bondAmount ≤ q), .policy) (by simp [checks])
  have hd := hc ((w.fam.citizens.get o).all (fun r => decide (r.amount ≤ q)), .policy)
    (by simp [checks])
  refine ⟨⟨q, ((w.fam.citizens.get o).map Citizen.bondedHeight).getD w.fam.height⟩, ?_, rfl,
    of_decide_eq_true hm, fun r₀ hr => ⟨?_, by simp [hr]⟩⟩
  · rcases hb with ⟨_, rfl⟩ | ⟨_, _, _, _, _, rfl⟩ <;> simp [recorded, Table.get_set]
  · simpa [hr] using hd

/-- The registry never exceeds its cap. -/
theorem capped {K : Kernel P} {a o q w w'} (h : (exec K a o q).run w = .ok ((), w'))
    (hn : w.fam.citizens.get o = none) : w.fam.citizens.length < w.fam.cfg.maxCitizens := by
  have := ((ok_iff ..).1 h).1 ((w.fam.citizens.get o).isSome ||
    decide (w.fam.citizens.length < w.fam.cfg.maxCitizens), .policy) (by simp [checks])
  simpa [hn] using this

/-- Exactly the increase of the bond enters custody: supply is unchanged. -/
theorem conserved {K : Kernel P} {a o q w w'} (h : (exec K a o q).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (within K a o q).supply_eq rfl rfl rfl h

end RegisterCitizen

namespace UnregisterCitizen

/-- `ensure_citizenship_bond_releasable`: a lock in a referendum whose stored status is not closed.
The citizen's own referendum is judged at the executing height instead (`previousClosed`). -/
def activeBallot (s : State P) (o : AccountId) : Bool :=
  s.locks.any fun e => e.1.2 == o &&
    (s.referenda e.1.1).all (fun r => r.status != .closed)

def checks (a o : AccountId) (w : World (State P)) : List (Bool × Err) :=
  let s := w.fam
  [(o == a, .unauthorized), ((s.citizens.get o).isSome, .notFound), (!s.retained o, .policy),
   (!activeBallot s o, .policy), (previousClosed s o, .policy)] ++ specChecks w.ledger s.cfg.citizenAsset (bonded s o)

def removed (o : AccountId) (s : State P) : State P := { s with citizens := s.citizens.del o }

def exec (K : Kernel P) (a o : AccountId) : Prog (State P) Unit := do
  let w ← view
  checkAll (checks a o w)
  transfer K slot .citizenshipRelease o (citizenKey w.fam) (ownerKey w.fam o) (bonded w.fam o)
  modifyFam (removed o)

theorem ok_iff (K : Kernel P) (a o : AccountId) (w w' : World (State P)) :
    (exec K a o).run w = .ok ((), w') ↔
      (∀ g ∈ checks a o w, g.1 = true) ∧
      ∃ pol l, Paid K w.authz .citizenshipRelease o (citizenKey w.fam) (ownerKey w.fam o)
          (bonded w.fam o) w.fam.pol w.ledger pol l ∧
        w' = ⟨l, w.authz, removed o { w.fam with pol := pol }⟩ := by
  unfold exec
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, modifyFam_ok_iff, transfer_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, ⟨pol, l, hp, rfl⟩, rfl⟩
    exact ⟨hc, pol, l, hp, rfl⟩
  · rintro ⟨hc, pol, l, hp, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, ⟨pol, l, hp, rfl⟩, rfl⟩

theorem within (K : Kernel P) (a o : AccountId) : (exec K a o).Within Effects.transfers := by
  unfold exec
  effects [checkAll_within, transfer_within Effects.transfers rfl rfl]

theorem authority {K : Kernel P} {a o w w'} (h : (exec K a o).run w = .ok ((), w')) : o = a := by
  have := ((ok_iff ..).1 h).1 (o == a, .unauthorized) (by simp [checks])
  simpa using this

/-- A retained member, an open ballot or an open referendum of its own blocks the release. -/
theorem releasable {K : Kernel P} {a o w w'} (h : (exec K a o).run w = .ok ((), w')) :
    w.fam.retained o = false ∧ previousClosed w.fam o = true ∧
      ∀ r k, ((r, o), k) ∈ w.fam.locks →
        ∃ f, w.fam.referenda r = some f ∧ f.status = .closed := by
  have hr := ((ok_iff ..).1 h).1 (!w.fam.retained o, .policy) (by simp [checks])
  have hb := ((ok_iff ..).1 h).1 (!activeBallot w.fam o, .policy) (by simp [checks])
  refine ⟨by simpa using hr, ((ok_iff ..).1 h).1 (previousClosed w.fam o, .policy)
    (by simp [checks]), fun r k hk => ?_⟩
  simp only [Bool.not_eq_true', activeBallot, List.any_eq_false] at hb
  have := hb _ hk
  cases hf : w.fam.referenda r with
  | none => simp [hf] at this
  | some f => exact ⟨f, rfl, by simpa [hf] using this⟩

/-- A bond is released once. -/
theorem no_replay {K : Kernel P} {a o w w'} (h : (exec K a o).run w = .ok ((), w')) :
    ∀ v, (exec K a o).run w' ≠ .ok ((), v) := by
  intro v hv
  obtain ⟨_, pol, l, _, rfl⟩ := (ok_iff ..).1 h
  have := ((ok_iff ..).1 hv).1 (((removed o { w.fam with pol := pol }).citizens.get o).isSome,
    .notFound) (by simp [checks])
  simp [removed, Table.get_del] at this

theorem conserved {K : Kernel P} {a o w w'} (h : (exec K a o).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (within K a o).supply_eq rfl rfl rfl h

end UnregisterCitizen
end Iroha.Isi.Governance.Public
