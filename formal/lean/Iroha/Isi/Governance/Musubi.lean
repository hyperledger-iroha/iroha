import Iroha.Isi.Governance.MusubiState

/-! The four Musubi Parliament instructions. Anyone may submit them; the enacted decision is the
only authority, and it is consumed by the instruction that uses it. -/

namespace Iroha.Isi.Governance.Musubi

/-- Success and successor of a governed handler. -/
def Executed (c : Codec) (d : Decision) (x : Action) (checks : State → List (Bool × Err))
    (after : State → State) (w w' : World State) : Prop :=
  (∀ g ∈ decisionChecks c d x w.fam ++ checks w.fam, g.1 = true) ∧
  w' = { w with fam := consume d (after w.fam) }

namespace RecoverPackage

/-- `plan_package_governance_advance`: every pending invitation is consistent with the package. -/
def pendingOk (c : Codec) (s : State) (p prev : Nat) : Bool :=
  (s.pending p).all fun i => (s.invites i).any fun v => c.validInvite v && v.package == p &&
    v.state == .pending && v.revision == prev

/-- Owners replace the old owners; other members stay. -/
def recovered (p : Package) (owners : List AccountId) (isOwner : AccountId → Bool) : Package :=
  { p with
    owners := owners
    members := owners ++ p.members.filter (fun m => !owners.contains m && !isOwner m)
    governance := p.governance + 1 }

def isOwner (s : State) (pkg : Nat) (m : AccountId) : Bool := (s.members (pkg, m)).any Member.owner

def checks (c : Codec) (pkg : Nat) (owners : List AccountId) (rev : Nat) (s : State) : List (Bool × Err) :=
  match s.packages pkg with
  | none => [(false, .notFound)]
  | some p =>
    [(p.governance == rev, .policy), (p.members.all (fun m => (s.members (pkg, m)).isSome), .malformed),
     (c.validPackage { recovered p owners (isOwner s pkg) with governance := p.governance }, .malformed),
     (decide (p.governance + 1 ≤ u64Max), .arithmetic),
     (decide ((s.pending pkg).length ≤ c.maxPending), .malformed), (pendingOk c s pkg p.governance, .malformed),
     (decide (owners.length ≤ 255), .arithmetic)]

def after (pkg : Nat) (owners : List AccountId) (s : State) : State :=
  match s.packages pkg with
  | none => s
  | some p =>
    let m : Member := ⟨true, s.height, p.governance + 1⟩
    let row : (Nat × AccountId → Option Member) → Nat × AccountId → Option Member := fun old k =>
      if k.1 = pkg ∧ owners.contains k.2 then some m
      else if k.1 = pkg ∧ isOwner s pkg k.2 then none else old k
    let next : Nat → Option Invite → Option Invite := fun i v =>
      if (s.pending pkg).contains i then v.map (fun v => { v with
        revision := p.governance + 1, state := if v.expires < s.height then .expired else v.state }) else v
    let keep : Nat → Bool := fun i => (s.invites i).any (fun v => decide (s.height ≤ v.expires))
    { s with
      packages := put s.packages pkg (some (recovered p owners (isOwner s pkg)))
      members := row s.members
      accepted := row s.accepted
      invites := fun i => next i (s.invites i)
      pending := put s.pending pkg ((s.pending pkg).filter keep) }

def exec (c : Codec) (d : Decision) (pkg : Nat) (owners : List AccountId) (rev : Nat) : Prog State Unit :=
  governed c d (.recover pkg owners rev) (checks c pkg owners rev) (after pkg owners)

theorem ok_iff (c : Codec) (d : Decision) (pkg : Nat) (owners : List AccountId) (rev : Nat)
    (w w' : World State) : (exec c d pkg owners rev).run w = .ok ((), w') ↔
      Executed c d (.recover pkg owners rev) (checks c pkg owners rev) (after pkg owners) w w' :=
  governed_ok ..

theorem within (c : Codec) (d : Decision) (pkg : Nat) (owners : List AccountId) (rev : Nat) :
    (exec c d pkg owners rev).Within Effects.tables := governed_within _ _ _ _ _

theorem authority {c d pkg owners rev w w'} (h : (exec c d pkg owners rev).run w = .ok ((), w')) :
    Decided c d (.recover pkg owners rev) w.fam := governed_decided h

/-- The revision is compared and bumped, the owners become exactly the decided ones, and other
packages keep their record. -/
theorem exact {c d pkg owners rev w w'} (h : (exec c d pkg owners rev).run w = .ok ((), w')) :
    ∃ p p', w.fam.packages pkg = some p ∧ w'.fam.packages pkg = some p' ∧ p.governance = rev ∧
      p'.governance = rev + 1 ∧ p'.owners = owners ∧
      ∀ x, x ≠ pkg → w'.fam.packages x = w.fam.packages x := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have hk : ∀ g ∈ checks c pkg owners rev w.fam, g.1 = true := fun g hg => hc g (List.mem_append_right _ hg)
  cases hp : w.fam.packages pkg with
  | none => simp only [checks, hp] at hk; exact absurd (hk (false, .notFound) (by simp)) (by simp)
  | some p =>
    simp only [checks, hp] at hk
    have hr := hk (p.governance == rev, .policy) (by simp)
    have hr : p.governance = rev := by simpa using hr
    refine ⟨p, recovered p owners (isOwner w.fam pkg), rfl, ?_, hr, by simp [recovered, hr], rfl, fun x hx => ?_⟩
    · simp [consume, after, hp]
    · simp [consume, after, hp, put_ne _ _ hx]

isi "iroha.musubi.v1.parliament.package_recover" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RecoverMusubiPackageV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn verify_parliament_decision(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn consume_parliament_decision(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn plan_package_governance_advance("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [exact]

end RecoverPackage

namespace RetargetAlias

def checks (alias target rev : Nat) (s : State) : List (Bool × Err) :=
  let a := s.aliases alias
  [((s.packages target).isSome, .notFound), (a.isSome, .notFound),
   (a.all (fun a => a.revision == rev), .policy), (a.all (fun a => a.target != target), .policy),
   (a.all (fun a => decide (a.revision + 1 ≤ u64Max)), .arithmetic),
   (decide (s.index + 1 ≤ u64Max), .arithmetic)]

def after (d : Decision) (alias target : Nat) (s : State) : State :=
  match s.aliases alias with
  | none => s
  | some a => { s with
      aliases := put s.aliases alias (some { a with target := target, revision := a.revision + 1 })
      aliasHistory := put s.aliasHistory (alias, a.revision + 1) (some (a.target, target, d.digest))
      index := s.index + 1 }

def exec (c : Codec) (d : Decision) (alias target rev : Nat) : Prog State Unit :=
  governed c d (.retarget alias target rev) (checks alias target rev) (after d alias target)

theorem ok_iff (c : Codec) (d : Decision) (alias target rev : Nat) (w w' : World State) :
    (exec c d alias target rev).run w = .ok ((), w') ↔
      Executed c d (.retarget alias target rev) (checks alias target rev) (after d alias target) w w' :=
  governed_ok ..

theorem within (c : Codec) (d : Decision) (alias target rev : Nat) :
    (exec c d alias target rev).Within Effects.tables := governed_within _ _ _ _ _

theorem authority {c d alias target rev w w'} (h : (exec c d alias target rev).run w = .ok ((), w')) :
    Decided c d (.retarget alias target rev) w.fam := governed_decided h

/-- The alias moves once from the compared revision, to an existing package, with a history row. -/
theorem exact {c d alias target rev w w'} (h : (exec c d alias target rev).run w = .ok ((), w')) :
    ∃ a a', w.fam.aliases alias = some a ∧ w'.fam.aliases alias = some a' ∧ a.revision = rev ∧
      a'.revision = rev + 1 ∧ a'.target = target ∧ a.target ≠ target ∧
      w'.fam.aliasHistory (alias, rev + 1) = some (a.target, target, d.digest) ∧
      (w.fam.packages target).isSome = true ∧ w'.fam.index = w.fam.index + 1 := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have hk : ∀ g ∈ checks alias target rev w.fam, g.1 = true := fun g hg => hc g (List.mem_append_right _ hg)
  have h₀ := hk ((w.fam.packages target).isSome, .notFound) (by simp [checks])
  have h₁ := hk ((w.fam.aliases alias).isSome, .notFound) (by simp [checks])
  have h₂ := hk ((w.fam.aliases alias).all (fun a => a.revision == rev), .policy) (by simp [checks])
  have h₃ := hk ((w.fam.aliases alias).all (fun a => a.target != target), .policy) (by simp [checks])
  obtain ⟨a, ha⟩ := Option.isSome_iff_exists.1 h₁
  have hr : a.revision = rev := by simpa [ha] using h₂
  have ht : a.target ≠ target := by simpa [ha] using h₃
  refine ⟨a, { a with target := target, revision := a.revision + 1 }, ha, ?_, hr, by simp [hr], rfl, ht, ?_, h₀, ?_⟩
  · simp [consume, after, ha]
  · simp [consume, after, ha, hr]
  · simp [consume, after, ha]

isi "iroha.musubi.v1.parliament.alias_retarget" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RetargetMusubiAliasV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn verify_parliament_decision(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn bump_resolver_index_revision("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [exact]

end RetargetAlias
end Iroha.Isi.Governance.Musubi
