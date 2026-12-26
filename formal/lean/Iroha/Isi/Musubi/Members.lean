import Iroha.Isi.Musubi.Advance

/-! Package membership: invite, accept, revoke an invitation, change a role, remove a member. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

def Gov.putPackage (g : Gov) (i : PackageId) (p : Package) : Gov :=
  { g with packages := g.packages.put i p }

/-- The row is stored under the requested key; the directory key comes from the record. -/
def Gov.putMember (g : Gov) (i : PackageId) (a : AccountId) (m : Member) : Gov :=
  { g with
    members := g.members.put (i, a) m
    directory := g.directory.put (m.package, m.account, none) (.accepted m) }

def Gov.dropMember (g : Gov) (i : PackageId) (a : AccountId) : Gov :=
  { g with members := g.members.del (i, a), directory := g.directory.del (i, a, none) }

def Gov.putInvite (g : Gov) (i : Invitation) : Gov :=
  { g with
    invitations := g.invitations.put i.id i
    directory := g.directory.put (i.package, i.account, some i.id) (.pending i) }

/-- `active_pending_invitation_count`. -/
def Gov.activePending (g : Gov) (p : PackageId) (h : Nat) : Nat :=
  ((g.pendings p).filter (fun e => e.2.state == .pending && decide (h ≤ e.2.expires))).length

/-- Owner authority and the expected governance revision. -/
def ownerGuards (p : Package) (a : AccountId) (expected : Nat) : Guards :=
  [(p.owners.contains a, .unauthorized), (p.govRev == expected, .policy)]

/-! ## Invite -/

structure InviteMsg where
  package : PackageId
  id : Nat
  account : AccountId
  role : Role
  expected : Nat
  expires : Nat

def InviteMsg.invitation (m : InviteMsg) (a : AccountId) (rev : Nat) : Invitation :=
  ⟨m.id, m.package, a, m.account, m.role, rev, m.expires, .pending⟩

def Invite.guards (s : State) (a : AccountId) (m : InviteMsg) (p : Package) : Guards :=
  ownerGuards p a m.expected ++
  [(decide (s.height < m.expires), .malformed), (!p.members.contains m.account, .alreadyExists),
   ((s.gov.invitations.get m.id).isNone, .alreadyExists),
   (decide (s.gov.activePending m.package s.height < maxPending), .policy), (m.id != 0, .malformed)]

def Invite.after (s : State) (a : AccountId) (m : InviteMsg) (p : Package) (x : Plan) : State :=
  { s with gov := (((s.gov.putPackage m.package (p.at_ x)).applyUpdates x.updates).putInvite
      (m.invitation a x.rev)) }

def Invite.exec (a : AccountId) (m : InviteMsg) : Prog State Unit := do
  let w ← view
  require m.role.valid .malformed
  let p ← expect (w.fam.gov.packages.get m.package) .notFound
  checkAll (Invite.guards w.fam a m p)
  let x ← expect (w.fam.gov.plan p w.fam.height none) .policy
  setFam (Invite.after w.fam a m p x)

theorem Invite.ok_iff (a : AccountId) (m : InviteMsg) (w w' : W) :
    (Invite.exec a m).run w = .ok ((), w') ↔ m.role.valid = true ∧
      ∃ p, w.fam.gov.packages.get m.package = some p ∧ (Invite.guards w.fam a m p).hold ∧
      ∃ x, w.fam.gov.plan p w.fam.height none = some x ∧
        w' = { w with fam := Invite.after w.fam a m p x } := by
  isi_ok [Invite.exec, checkAll_ok]

theorem Invite.within (a : AccountId) (m : InviteMsg) :
    (Invite.exec a m).Within Effects.tables := by
  unfold Invite.exec; effects [checkAll_within]

/-! ## Accept -/

def Package.join (p : Package) (a : AccountId) (r : Role) : Package :=
  { p with
    owners := if r = .owner then insertId a p.owners else p.owners
    members := insertId a p.members }

def Accept.guards (p : Package) (a : AccountId) (i : Invitation) (expected : Nat) : Guards :=
  [(p.govRev == expected, .policy), (i.expected == expected, .policy),
   (!p.members.contains a, .alreadyExists), (decide (p.members.length < maxMembers), .policy),
   (i.role == .owner || decide (p.members.length - p.owners.length < maxMaintainers), .policy),
   (i.role != .owner || decide (p.owners.length < maxOwners), .policy),
   ((p.join a i.role).valid, .policy)]

def Accept.member (a : AccountId) (i : PackageId) (t : Invitation) (h rev : Nat) : Member :=
  ⟨i, a, t.role, h, rev⟩

def Accept.after (s : State) (a : AccountId) (i : PackageId) (q : Package) (x : Plan)
    (t : Invitation) : State :=
  { s with gov := (((s.gov.putPackage i (q.at_ x)).applyUpdates x.updates).putMember i a
      (member a i t s.height x.rev)) }

def Accept.exec (a : AccountId) (i : PackageId) (id expected : Nat) : Prog State Unit := do
  let w ← view
  let v ← expect (w.fam.gov.invitations.get id) .notFound
  require (v.package == i && v.account == a && v.state == .pending) .unauthorized
  require (decide (w.fam.height ≤ v.expires)) .policy
  let p ← expect (w.fam.gov.packages.get i) .notFound
  checkAll (Accept.guards p a v expected)
  let x ← expect (w.fam.gov.plan (p.join a v.role) w.fam.height (some (id, .accepted))) .policy
  let t ← expect x.terminal .policy
  setFam (Accept.after w.fam a i (p.join a v.role) x t)

theorem Accept.ok_iff (a : AccountId) (i : PackageId) (id expected : Nat) (w w' : W) :
    (Accept.exec a i id expected).run w = .ok ((), w') ↔
      ∃ v, w.fam.gov.invitations.get id = some v ∧ v.package = i ∧ v.account = a ∧
      v.state = .pending ∧ w.fam.height ≤ v.expires ∧
      ∃ p, w.fam.gov.packages.get i = some p ∧ (Accept.guards p a v expected).hold ∧
      ∃ x, w.fam.gov.plan (p.join a v.role) w.fam.height (some (id, .accepted)) = some x ∧
      ∃ t, x.terminal = some t ∧
        w' = { w with fam := Accept.after w.fam a i (p.join a v.role) x t } := by
  isi_ok [Accept.exec, checkAll_ok]

theorem Accept.within (a : AccountId) (i : PackageId) (id expected : Nat) :
    (Accept.exec a i id expected).Within Effects.tables := by
  unfold Accept.exec; effects [checkAll_within]

/-! ## Revoke an invitation -/

def RevokeInvite.guards (s : State) (i : PackageId) (v : Invitation) : Guards :=
  [(v.package == i && v.state == .pending, .policy), (decide (s.height ≤ v.expires), .policy)]

def RevokeInvite.after (s : State) (i : PackageId) (p : Package) (x : Plan) : State :=
  { s with gov := (s.gov.putPackage i (p.at_ x)).applyUpdates x.updates }

def RevokeInvite.exec (a : AccountId) (i : PackageId) (id expected : Nat) : Prog State Unit := do
  let w ← view
  let p ← expect (w.fam.gov.packages.get i) .notFound
  checkAll (ownerGuards p a expected)
  let v ← expect (w.fam.gov.invitations.get id) .notFound
  checkAll (RevokeInvite.guards w.fam i v)
  let x ← expect (w.fam.gov.plan p w.fam.height (some (id, .revoked))) .policy
  let _ ← expect x.terminal .policy
  setFam (RevokeInvite.after w.fam i p x)

theorem RevokeInvite.ok_iff (a : AccountId) (i : PackageId) (id expected : Nat) (w w' : W) :
    (RevokeInvite.exec a i id expected).run w = .ok ((), w') ↔
      ∃ p, w.fam.gov.packages.get i = some p ∧ (ownerGuards p a expected).hold ∧
      ∃ v, w.fam.gov.invitations.get id = some v ∧ (RevokeInvite.guards w.fam i v).hold ∧
      ∃ x, w.fam.gov.plan p w.fam.height (some (id, .revoked)) = some x ∧
      (∃ t, x.terminal = some t) ∧ w' = { w with fam := RevokeInvite.after w.fam i p x } := by
  isi_ok [RevokeInvite.exec, checkAll_ok]

theorem RevokeInvite.within (a : AccountId) (i : PackageId) (id expected : Nat) :
    (RevokeInvite.exec a i id expected).Within Effects.tables := by
  unfold RevokeInvite.exec; effects [checkAll_within]

/-! ## Set role -/

def Package.setRole (p : Package) (b : AccountId) (r : Role) : Package :=
  { p with owners := if r = .owner then insertId b (dropId b p.owners) else dropId b p.owners }

def SetRole.guards (p : Package) (m : Member) (b : AccountId) (r : Role) : Guards :=
  [(m.role != r, .policy), (!(m.role == .owner && r != .owner && p.owners.length == 1), .policy),
   (!(m.role != .owner && r == .owner && decide (maxOwners ≤ p.owners.length)), .policy),
   (!(m.role == .owner && r != .owner &&
      decide (maxMaintainers ≤ p.members.length - p.owners.length)), .policy),
   ((p.setRole b r).valid, .policy)]

def SetRole.after (s : State) (i : PackageId) (b : AccountId) (p : Package) (x : Plan) (m : Member)
    (r : Role) : State :=
  { s with gov := ((s.gov.putPackage i (p.at_ x)).putMember i b
      { m with role := r, revision := x.rev }).applyUpdates x.updates }

def SetRole.exec (a : AccountId) (i : PackageId) (b : AccountId) (r : Role) (expected : Nat) :
    Prog State Unit := do
  let w ← view
  require r.valid .malformed
  let p ← expect (w.fam.gov.packages.get i) .notFound
  checkAll (ownerGuards p a expected)
  let m ← expect (w.fam.gov.members.get (i, b)) .notFound
  checkAll (SetRole.guards p m b r)
  let x ← expect (w.fam.gov.plan (p.setRole b r) w.fam.height none) .policy
  setFam (SetRole.after w.fam i b (p.setRole b r) x m r)

theorem SetRole.ok_iff (a : AccountId) (i : PackageId) (b : AccountId) (r : Role) (expected : Nat)
    (w w' : W) : (SetRole.exec a i b r expected).run w = .ok ((), w') ↔ r.valid = true ∧
      ∃ p, w.fam.gov.packages.get i = some p ∧ (ownerGuards p a expected).hold ∧
      ∃ m, w.fam.gov.members.get (i, b) = some m ∧ (SetRole.guards p m b r).hold ∧
      ∃ x, w.fam.gov.plan (p.setRole b r) w.fam.height none = some x ∧
        w' = { w with fam := SetRole.after w.fam i b (p.setRole b r) x m r } := by
  isi_ok [SetRole.exec, checkAll_ok]

theorem SetRole.within (a : AccountId) (i : PackageId) (b : AccountId) (r : Role) (expected : Nat) :
    (SetRole.exec a i b r expected).Within Effects.tables := by
  unfold SetRole.exec; effects [checkAll_within]

/-! ## Remove -/

def Package.remove (p : Package) (b : AccountId) : Package :=
  { p with owners := dropId b p.owners, members := dropId b p.members }

def Remove.guards (p : Package) (m : Member) (b : AccountId) : Guards :=
  [(!(m.role == .owner && p.owners.length == 1), .policy), ((p.remove b).valid, .policy)]

def Remove.after (s : State) (i : PackageId) (b : AccountId) (p : Package) (x : Plan) : State :=
  { s with gov := ((s.gov.putPackage i (p.at_ x)).dropMember i b).applyUpdates x.updates }

def Remove.exec (a : AccountId) (i : PackageId) (b : AccountId) (expected : Nat) :
    Prog State Unit := do
  let w ← view
  let p ← expect (w.fam.gov.packages.get i) .notFound
  checkAll (ownerGuards p a expected)
  let m ← expect (w.fam.gov.members.get (i, b)) .notFound
  checkAll (Remove.guards p m b)
  let x ← expect (w.fam.gov.plan (p.remove b) w.fam.height none) .policy
  setFam (Remove.after w.fam i b (p.remove b) x)

theorem Remove.ok_iff (a : AccountId) (i : PackageId) (b : AccountId) (expected : Nat) (w w' : W) :
    (Remove.exec a i b expected).run w = .ok ((), w') ↔
      ∃ p, w.fam.gov.packages.get i = some p ∧ (ownerGuards p a expected).hold ∧
      ∃ m, w.fam.gov.members.get (i, b) = some m ∧ (Remove.guards p m b).hold ∧
      ∃ x, w.fam.gov.plan (p.remove b) w.fam.height none = some x ∧
        w' = { w with fam := Remove.after w.fam i b (p.remove b) x } := by
  isi_ok [Remove.exec, checkAll_ok]

theorem Remove.within (a : AccountId) (i : PackageId) (b : AccountId) (expected : Nat) :
    (Remove.exec a i b expected).Within Effects.tables := by
  unfold Remove.exec; effects [checkAll_within]

end Iroha.Isi.Musubi
