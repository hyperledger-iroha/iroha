import Iroha.Isi.Musubi.Records

/-! Package authority and `plan_package_governance_advance`: every governance change moves the
revision, rebinds each pending invitation to it, and retires expired ones. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

/-! ## Authority -/

/-- `ensure_package_owner`. -/
def Gov.owns (g : Gov) (p : PackageId) (a : AccountId) : Bool :=
  (g.packages.get p).any (fun r => r.owners.contains a)

/-- `ensure_package_capability`. -/
def Gov.can (g : Gov) (p : PackageId) (a : AccountId) (c : Capability) : Bool :=
  (g.packages.get p).any (fun r => r.owners.contains a ||
    (g.members.get (p, a)).any (fun m => m.role.grants c))

/-! ## Governance advance -/

def Gov.entries (g : Gov) (p : PackageId) : List (DirKey × DirEntry) :=
  g.directory.filter (fun e => e.1.1 == p)

def Gov.pendings (g : Gov) (p : PackageId) : List (DirKey × Invitation) :=
  (g.entries p).filterMap fun e => match e.2 with
    | .pending i => some (e.1, i)
    | .accepted _ => none

/-- A pending directory entry agrees with the invitation table and the current revision. -/
def pendingOk (g : Gov) (p : Package) (e : DirKey × Invitation) : Bool :=
  e.2.valid && e.1 == (e.2.package, e.2.account, some e.2.id) && e.2.package == p.id &&
  e.2.state == .pending && e.2.expected == p.govRev && g.invitations.get e.2.id == some e.2

/-- The requested terminal transition, if any: invitation and state. -/
abbrev Target := Option (Nat × InviteState)

def step (height rev : Nat) (t : Target) (i : Invitation) : Invitation × Bool :=
  if t.any (fun x => x.1 == i.id) then
    ({ i with expected := rev, state := (t.map (·.2)).getD .pending }, false)
  else if i.expires < height then ({ i with expected := rev, state := .expired }, false)
  else ({ i with expected := rev }, true)

structure Plan where
  rev : Nat
  updates : List (DirKey × Invitation × Bool)
  terminal : Option Invitation

def targetOk (height : Nat) (ps : List (DirKey × Invitation)) : Target → Bool
  | none => true
  | some (id, st) => (st == .accepted || st == .revoked) &&
      ((ps.map (·.2)).find? (fun i => i.id == id)).any (fun i => decide (height ≤ i.expires))

def planUpdates (height rev : Nat) (t : Target) (ps : List (DirKey × Invitation)) :
    List (DirKey × Invitation × Bool) := ps.map fun e => (e.1, step height rev t e.2)

/-- `plan_package_governance_advance`. -/
def Gov.plan (g : Gov) (p : Package) (height : Nat) (t : Target) : Option Plan :=
  match addMax u64Max p.govRev 1 with
  | none => none
  | some rev =>
    if decide ((g.entries p.id).length ≤ maxMembers + maxPending) &&
        decide ((g.pendings p.id).length ≤ maxPending) && (g.pendings p.id).all (pendingOk g p) &&
        targetOk height (g.pendings p.id) t then
      some ⟨rev, planUpdates height rev t (g.pendings p.id),
        (t.bind fun x => ((g.pendings p.id).map (·.2)).find? (fun i => i.id == x.1)).map
          (fun i => (step height rev t i).1)⟩
    else none

def Gov.apply1 (g : Gov) (u : DirKey × Invitation × Bool) : Gov :=
  { g with
    invitations := g.invitations.put u.2.1.id u.2.1
    directory := if u.2.2 then
        g.directory.put (u.2.1.package, u.2.1.account, some u.2.1.id) (.pending u.2.1)
      else g.directory.del u.1 }

/-- `apply_invitation_updates`. -/
def Gov.applyUpdates (g : Gov) (us : List (DirKey × Invitation × Bool)) : Gov := us.foldl Gov.apply1 g

@[simp] theorem applyUpdates_packages (us) : ∀ g : Gov, (g.applyUpdates us).packages = g.packages := by
  induction us with
  | nil => exact fun _ => rfl
  | cons u t ih => exact fun g => ih (g.apply1 u)

@[simp] theorem applyUpdates_members (us) : ∀ g : Gov, (g.applyUpdates us).members = g.members := by
  induction us with
  | nil => exact fun _ => rfl
  | cons u t ih => exact fun g => ih (g.apply1 u)

theorem plan_rev {g : Gov} {p : Package} {h : Nat} {t : Target} {x : Plan}
    (hp : g.plan p h t = some x) : x.rev = p.govRev + 1 ∧ p.govRev + 1 ≤ u64Max := by
  unfold Gov.plan at hp
  split at hp
  · cases hp
  · rename_i r hr
    obtain ⟨h1, rfl⟩ := addMax_some.1 hr
    split at hp
    · cases hp; exact ⟨rfl, h1⟩
    · cases hp

/-- The package with its advanced revision. -/
def Package.at_ (p : Package) (x : Plan) : Package := { p with govRev := x.rev }

/-! ## Ownership invariant -/

/-- Owners and members of every package agree with the member rows, and some owner remains. -/
structure Owned (g : Gov) : Prop where
  key : ∀ i p, g.packages.get i = some p → p.id = i
  owner : ∀ i p, g.packages.get i = some p → p.owners ≠ []
  subset : ∀ i p a, g.packages.get i = some p → a ∈ p.owners → a ∈ p.members
  member : ∀ i p a, g.packages.get i = some p → (a ∈ p.members ↔ (g.members.get (i, a)).isSome)
  role : ∀ i p a m, g.packages.get i = some p → g.members.get (i, a) = some m →
    (a ∈ p.owners ↔ m.role = .owner)
  /-- Member rows belong to registered packages. -/
  rooted : ∀ i a m, g.members.get (i, a) = some m → (g.packages.get i).isSome

theorem Owned.congr {g h : Gov} (hg : Owned g) (hp : h.packages = g.packages)
    (hm : h.members = g.members) : Owned h := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · rw [hp]; exact hg.key
  · rw [hp]; exact hg.owner
  · rw [hp]; exact hg.subset
  · rw [hp, hm]; exact hg.member
  · rw [hp, hm]; exact hg.role
  · rw [hp, hm]; exact hg.rooted

/-- Every owner holds every capability, and only owners and members hold any. -/
theorem Owned.capability {g : Gov} (_hg : Owned g) {p : PackageId} {a : AccountId} {c : Capability}
    (h : g.can p a c = true) : g.owns p a = true ∨ (g.members.get (p, a)).isSome := by
  unfold Gov.can at h
  cases hp : g.packages.get p with
  | none => rw [hp] at h; cases h
  | some r =>
    rw [hp] at h
    simp only [Option.any_some, Bool.or_eq_true] at h
    rcases h with h | h
    · left; unfold Gov.owns; rw [hp]; exact h
    · right
      cases hm : g.members.get (p, a) with
      | none => rw [hm] at h; cases h
      | some m => rfl

/-- Rewriting one existing package and at most one of its member rows. -/
theorem Owned.update {g h : Gov} (hg : Owned g) {i : PackageId} {p q : Package}
    (hp : g.packages.get i = some p) (hid : q.id = p.id) (hne : q.owners ≠ [])
    (hsub : ∀ a ∈ q.owners, a ∈ q.members) (hps : h.packages = g.packages.put i q)
    (hother : ∀ j a, j ≠ i → h.members.get (j, a) = g.members.get (j, a))
    (hmem : ∀ a, a ∈ q.members ↔ (h.members.get (i, a)).isSome)
    (hrole : ∀ a m, h.members.get (i, a) = some m → (a ∈ q.owners ↔ m.role = .owner)) : Owned h := by
  have get : ∀ j r, h.packages.get j = some r → (i = j ∧ r = q) ∨ (i ≠ j ∧ g.packages.get j = some r) := by
    intro j r hj
    rw [hps, Table.get_put] at hj
    split at hj
    · rename_i e; cases hj; exact Or.inl ⟨e, rfl⟩
    · rename_i e; exact Or.inr ⟨e, hj⟩
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro j r hj
    rcases get j r hj with ⟨rfl, rfl⟩ | ⟨_, hj⟩
    · exact hid.trans (hg.key _ _ hp)
    · exact hg.key j r hj
  · intro j r hj
    rcases get j r hj with ⟨rfl, rfl⟩ | ⟨_, hj⟩
    · exact hne
    · exact hg.owner j r hj
  · intro j r a hj ha
    rcases get j r hj with ⟨rfl, rfl⟩ | ⟨_, hj⟩
    · exact hsub a ha
    · exact hg.subset j r a hj ha
  · intro j r a hj
    rcases get j r hj with ⟨rfl, rfl⟩ | ⟨e, hj⟩
    · exact hmem a
    · rw [hother j a (fun x => e x.symm)]; exact hg.member j r a hj
  · intro j r a m hj hm
    rcases get j r hj with ⟨rfl, rfl⟩ | ⟨e, hj⟩
    · exact hrole a m hm
    · rw [hother j a (fun x => e x.symm)] at hm; exact hg.role j r a m hj hm
  · intro j a m hm
    rw [hps, Table.get_put]
    split
    · rfl
    · rename_i e
      rw [hother j a (fun x => e x.symm)] at hm
      exact hg.rooted j a m hm

end Iroha.Isi.Musubi
