import Iroha.Isi.Governance.Ballots

/-!
# `SlashGovernanceLock`, `RestituteGovernanceLock` and the unlock sweep

A slash moves units from the bond escrow retained with the lock to the retained receiver; a
restitution moves recorded slashes back. Both re-check their one-shot movement capability against
the lock, which repeats conditions already checked here. `Slash.apply` is also the deferred
ballot penalty (`apply_deferred_governance_ballot_penalty_v1`); `Unlock` is one lock of the
block-start sweep.
-/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

def canSlash (r : RefId) : Perm := ⟨"CanSlashGovernanceLock", [r]⟩
def canRestitute (r : RefId) : Perm := ⟨"CanRestituteGovernanceLock", [r]⟩

/-- The plain policy satisfies `g`, or the referendum is not plain. -/
def plainAll (s : State P) (r : RefId) (g : Policy → Bool) : Bool :=
  (s.referenda r).any fun f => !f.plain || f.plainPolicy.any g

/-- `validate_plain_custody_quantity`, then `retained_governance_lock_custody` and its escrow
flag. -/
def custodyChecks (n : Names) (s : State P) (r : RefId) (k : Lock) (q : Nat) : List (Bool × Err) :=
  [((s.referenda r).isSome, .notFound), ((s.referenda r).all Referendum.valid, .malformed),
   (plainAll s r (fun p => (p.units q).isSome), .malformed),
   (typed n s r == some false, .policy), (plainAll s r (fun p => k.valid p), .malformed),
   (k.custody.escrowed, .policy)]

namespace Slash

def lockChecks (n : Names) (r : RefId) (o : AccountId) (q : Nat) (w : World (State P)) (k : Lock) :
    List (Bool × Err) :=
  let s := w.fam
  (decide (q ≤ k.amount), .policy) :: custodyChecks n s r k q ++
  specChecks w.ledger k.custody.asset q ++
  [((checkedSub k.amount q).isSome, .arithmetic), ((checkedAdd k.slashed q).isSome, .arithmetic),
   ((checkedAdd (((s.slashes (r, o)).map Slash.total).getD 0) q).isSome, .arithmetic)]

/-- The lock and the slash ledger after `q` units were slashed. -/
def slashed (r : RefId) (o : AccountId) (q reason : Nat) (k : Lock) (s : State P) : State P :=
  let e := (s.slashes (r, o)).getD ⟨0, 0, 0, 0⟩
  { s with
    locks := s.locks.set (r, o) { k with amount := k.amount - q, slashed := k.slashed + q }
    slashes := put s.slashes (r, o) (some ⟨e.total + q, e.restituted, reason, s.height⟩) }

/-- `governance_slash_absolute` for a nonzero amount. -/
def apply (K : Kernel P) (n : Names) (r : RefId) (o : AccountId) (q reason : Nat) :
    Prog (State P) Unit := do
  let w ← view
  let k ← expect (w.fam.locks.get (r, o)) .notFound
  checkAll (lockChecks n r o q w k)
  transfer K slot .governanceSlash o k.custody.escrow k.custody.receiver q
  modifyFam (slashed r o q reason k)

theorem apply_ok (K : Kernel P) (n : Names) (r : RefId) (o : AccountId) (q reason : Nat)
    (w w' : World (State P)) {u : Unit} :
    (apply K n r o q reason).run w = .ok (u, w') ↔
      ∃ k, w.fam.locks.get (r, o) = some k ∧ (∀ g ∈ lockChecks n r o q w k, g.1 = true) ∧
      ∃ pol l, Paid K w.authz .governanceSlash o k.custody.escrow k.custody.receiver q w.fam.pol
          w.ledger pol l ∧
        w' = ⟨l, w.authz, slashed r o q reason k { w.fam with pol := pol }⟩ := by
  unfold apply
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, expect_ok_iff, modifyFam_ok_iff, transfer_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, k, _, ⟨hk, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, ⟨pol, l, hp, rfl⟩, rfl⟩
    exact ⟨k, hk, hc, pol, l, hp, rfl⟩
  · rintro ⟨k, hk, hc, pol, l, hp, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, k, _, ⟨hk, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, ⟨pol, l, hp, rfl⟩, rfl⟩

theorem apply_within (K : Kernel P) (n : Names) (r : RefId) (o : AccountId) (q reason : Nat) :
    (apply K n r o q reason).Within Effects.transfers := by
  unfold apply
  effects [checkAll_within, transfer_within Effects.transfers rfl rfl]

end Slash

namespace Restitute

/-- `entry.total_slashed - entry.total_restituted` covers the amount. -/
def available (e : Slash) (q : Nat) : Bool :=
  (checkedSub e.total e.restituted).any (fun v => decide (q ≤ v))

def lockChecks (n : Names) (r : RefId) (o : AccountId) (q : Nat) (w : World (State P)) (k : Lock) :
    List (Bool × Err) :=
  let s := w.fam
  [(k.slashed != 0, .policy), (decide (q ≤ k.slashed), .policy)] ++ custodyChecks n s r k q ++
  [((checkedAdd k.amount q).isSome, .arithmetic), ((checkedSub k.slashed q).isSome, .arithmetic),
   (plainAll s r (fun p => (p.weight (k.amount + q) k.duration).any (fun v =>
      capacity p s r o k.direction v)), .arithmetic)] ++
  specChecks w.ledger k.custody.asset q ++
  [((s.slashes (r, o)).isSome, .notFound), ((s.slashes (r, o)).all (available · q), .policy),
   ((s.slashes (r, o)).all (fun e => (checkedAdd e.restituted q).isSome), .arithmetic)]

def restored (r : RefId) (o : AccountId) (q reason : Nat) (k : Lock) (s : State P) : State P :=
  { s with
    locks := s.locks.set (r, o) { k with amount := k.amount + q, slashed := k.slashed - q }
    slashes := put s.slashes (r, o) ((s.slashes (r, o)).map (fun e =>
      ⟨e.total, e.restituted + q, reason, s.height⟩)) }

/-- `governance_restitute_lock` for a nonzero amount. -/
def apply (K : Kernel P) (n : Names) (r : RefId) (o : AccountId) (q reason : Nat) :
    Prog (State P) Unit := do
  let w ← view
  let k ← expect (w.fam.locks.get (r, o)) .notFound
  checkAll (lockChecks n r o q w k)
  transfer K slot .governanceRestitution o k.custody.receiver k.custody.escrow q
  modifyFam (restored r o q reason k)

theorem apply_ok (K : Kernel P) (n : Names) (r : RefId) (o : AccountId) (q reason : Nat)
    (w w' : World (State P)) {u : Unit} :
    (apply K n r o q reason).run w = .ok (u, w') ↔
      ∃ k, w.fam.locks.get (r, o) = some k ∧ (∀ g ∈ lockChecks n r o q w k, g.1 = true) ∧
      ∃ pol l, Paid K w.authz .governanceRestitution o k.custody.receiver k.custody.escrow q
          w.fam.pol w.ledger pol l ∧
        w' = ⟨l, w.authz, restored r o q reason k { w.fam with pol := pol }⟩ := by
  unfold apply
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, expect_ok_iff, modifyFam_ok_iff, transfer_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, k, _, ⟨hk, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, ⟨pol, l, hp, rfl⟩, rfl⟩
    exact ⟨k, hk, hc, pol, l, hp, rfl⟩
  · rintro ⟨k, hk, hc, pol, l, hp, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, k, _, ⟨hk, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, ⟨pol, l, hp, rfl⟩, rfl⟩

theorem apply_within (K : Kernel P) (n : Names) (r : RefId) (o : AccountId) (q reason : Nat) :
    (apply K n r o q reason).Within Effects.transfers := by
  unfold apply
  effects [checkAll_within, transfer_within Effects.transfers rfl rfl]

end Restitute

namespace Unlock

def swept (r : RefId) (o : AccountId) (s : State P) : State P := { s with locks := s.locks.del (r, o) }

/-- `execute_verified_governance_unlock` and the removal that follows it. A zero or unescrowed
lock is removed without a movement. -/
def apply (K : Kernel P) (r : RefId) (o : AccountId) : Prog (State P) Unit := do
  let w ← view
  let k ← expect (w.fam.locks.get (r, o)) .notFound
  require (decide (k.expiry < w.fam.height)) .policy
  if k.custody.escrowed = false ∨ k.amount = 0 then modifyFam (swept r o) else do
    transfer K slot .governanceUnlock o k.custody.escrow ⟨o, k.custody.asset, .global⟩ k.amount
    modifyFam (swept r o)

theorem apply_ok (K : Kernel P) (r : RefId) (o : AccountId) (w w' : World (State P)) {u : Unit} :
    (apply K r o).run w = .ok (u, w') ↔
      ∃ k, w.fam.locks.get (r, o) = some k ∧ k.expiry < w.fam.height ∧
      (((k.custody.escrowed = false ∨ k.amount = 0) ∧
          w' = { w with fam := swept r o w.fam }) ∨
       (¬ (k.custody.escrowed = false ∨ k.amount = 0) ∧
        ∃ pol l, Paid K w.authz .governanceUnlock o k.custody.escrow
            ⟨o, k.custody.asset, .global⟩ k.amount w.fam.pol w.ledger pol l ∧
          w' = ⟨l, w.authz, swept r o { w.fam with pol := pol }⟩)) := by
  unfold apply
  simp only [bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, ite_ok_iff,
    modifyFam_ok_iff, transfer_ok, decide_eq_true_eq]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, k, _, ⟨hk, rfl⟩, _, _, ⟨he, rfl⟩, ⟨hz, rfl⟩ |
      ⟨hz, _, _, ⟨pol, l, hp, rfl⟩, rfl⟩⟩
    · exact ⟨k, hk, he, .inl ⟨hz, rfl⟩⟩
    · exact ⟨k, hk, he, .inr ⟨hz, pol, l, hp, rfl⟩⟩
  · rintro ⟨k, hk, he, ⟨hz, rfl⟩ | ⟨hz, pol, l, hp, rfl⟩⟩
    · exact ⟨_, _, ⟨rfl, rfl⟩, k, _, ⟨hk, rfl⟩, (), _, ⟨he, rfl⟩, .inl ⟨hz, rfl⟩⟩
    · exact ⟨_, _, ⟨rfl, rfl⟩, k, _, ⟨hk, rfl⟩, (), _, ⟨he, rfl⟩,
        .inr ⟨hz, (), _, ⟨pol, l, hp, rfl⟩, rfl⟩⟩

end Unlock
end Iroha.Isi.Governance.Public
