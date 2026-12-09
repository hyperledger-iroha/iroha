import Iroha.Isi.Registry.PermissionPolicy

/-!
# Successful permission and role mutations

`guards` enumerates Initial admission before the ordered native guards. A grant of an existing
role in the reserved multisig namespace is refused; revocation of one stays open. The SoraFS service
guard is evaluated again when registration auto-grants the role. Unregister traverses a snapshot of
the same membership table it removes from. The inner removal therefore always finds its entry,
and its SoraFS guard reads the same role until the final deletion. The pointwise filter is the
effect of this traversal for every account, including one with no surviving membership.
Created, added, removed and deleted events are consensus-visible notifications and do not change these tables.
-/

namespace Iroha.Isi.Registry.Permissions
open Iroha.Isi.Registry.Metadata (Guards checks checks_ok checks_within)

inductive Cmd where
  | direct (give : Bool) (a : AccountId) (p : Perm)
  | membership (give : Bool) (a : AccountId) (r : RoleId)
  | content (give : Bool) (r : RoleId) (p : Perm)
  | register (r : RoleId) (grantTo : AccountId) (permissions : List Perm)
  | unregister (r : RoleId)

def Cmd.admission (c : Cmd) (who : AccountId) (w : World State) : Guards :=
  match c with
  | .direct give a p =>
    deploymentGuard w who p ++ entryGuard w who p ++ [(w.fam.special.contractMutation w.ledger who p,.unauthorized),
      (!((p.name == "CanPrepareAmx" || gatewayToken p) && w.fam.genesis),.unauthorized)] ++ delegationGuards w who p false ⟨exchange give,some a⟩
  | .membership give _ r =>
    let ps := w.fam.names.ordered ((w.authz.rolePerms r).getD [])
    ps.flatMap (deploymentGuard w who) ++ ps.flatMap (entryGuard w who) ++
    [(w.fam.special.contractContext.isNone,.unauthorized),
     (!(give && reservedRole w.fam r && (w.authz.rolePerms r).isSome),.unauthorized),
     (w.fam.genesis || member w.authz r who, .unauthorized),
     ((w.authz.rolePerms r).isSome,.unauthorized)] ++
    ps.flatMap (fun p => delegationGuards w who (Fee.normalizeRoleToken p) true ⟨exchange give,none⟩)
  | .content give r p =>
    deploymentGuard w who p ++ entryGuard w who p ++ [(w.fam.special.contractContext.isNone,.unauthorized), (roleKnown w.fam p,.unauthorized)] ++ scopePayload w.fam p ++
      [(!(w.fam.genesis && gatewayToken p),.unauthorized),
       (w.fam.genesis || member w.authz r who || ownerRevoke w give p,.unauthorized)] ++
    (if w.fam.genesis then [] else delegationGuards w who (Fee.normalizeRoleToken p) false ⟨exchange give,none⟩)
  | .register r _ ps =>
    let ps := w.fam.names.ordered ps
    ps.flatMap (deploymentGuard w who) ++ ps.flatMap (entryGuard w who) ++ [(w.fam.special.contractContext.isNone,.unauthorized),(!reservedRole w.fam r,.unauthorized)] ++
    ps.flatMap (fun p => delegationGuards w who (Fee.normalizeRoleToken p) true ⟨.register,none⟩) ++ managerGuard w who
  | .unregister r =>
    let ps := w.fam.names.ordered ((w.authz.rolePerms r).getD [])
    ps.flatMap (deploymentGuard w who) ++ ps.flatMap (entryGuard w who) ++ [(w.fam.special.contractContext.isNone,.unauthorized)] ++ managerGuard w who

/-- Scope of the fragment. It is checked separately from the Rust guard list. For role deletion,
the unrestricted member/epoch cascade below applies independently of token classification. -/
def coversPayload (p : Perm) : Prop := (classify p).isSome = true

/-- Role issuance normalizes transfer payloads to typed asset identities. The fee registry view contains
structurally restored Parliament attempts; its proposal, data model, status, exact certificate,
pipeline and terminal height are checked even when the payout is not yet effective. -/
def Cmd.covered (w : World State) : Cmd → Prop
  | .direct _ _ p | .content _ _ p => coversPayload p
  | .unregister _ => True
  | .membership _ _ r => ∀ p ∈ (w.authz.rolePerms r).getD [], coversPayload p
  | .register _ _ ps => ∀ p ∈ ps, coversPayload p

def permissionBytes (s : State) (ps : List Perm) : Nat :=
  (ps.map fun p => p.name.utf8ByteSize + s.payloadBytes p).sum

def roleUnits (s : State) (ps : List Perm) : Nat :=
  64 * ps.length + 2 * permissionBytes s ps

/-- A role rewrite fits one projection group. Compact framing takes at most
45 bytes per token pair and 324 bytes for the bounded identifier and headers. -/
theorem role_buffers (s : State) (ps : List Perm) (h : roleUnits s ps ≤ 65536) :
    ps.length ≤ 1024 ∧ 72 * ps.length ≤ 73728 ∧
    324 + 45 * ps.length + 2 * permissionBytes s ps ≤ 66560 := by
  unfold roleUnits at h
  omega

/-- A cold summary visits at most 4 Mi units of inherited role contents. -/
theorem inherited_work (s : State) (rs : List (List Perm))
    (count : rs.length ≤ 64) (bounded : ∀ ps ∈ rs, roleUnits s ps ≤ 65536) :
    (rs.map (roleUnits s)).sum ≤ 4194304 := by
  suffices (rs.map (roleUnits s)).sum ≤ rs.length * 65536 by omega
  clear count
  induction rs with
  | nil => simp
  | cons ps rest ih =>
    have head := bounded ps (by simp)
    have tail := ih (fun p hp => bounded p (by simp [hp]))
    simp only [List.map_cons, List.sum_cons, List.length_cons]
    omega

def slot (w : World State) (a : AccountId) : Bool :=
  decide ((w.authz.roles a).length < 64)

def fits (s : State) (ps : List Perm) : Bool := decide (roleUnits s ps ≤ 65536)

def Cmd.native (c : Cmd) (w : World State) (who : AccountId) : Guards :=
  match c with
  | .direct give a p =>
    serviceGuard w.fam (protectedName p) ++ w.fam.reads.directGuard w.fam.special w.authz who p give ++ (if give then [(w.fam.names.activeBinding w.fam.special.directory w.ledger p,.policy)] else []) ++ payoutGuards w give (some a) p ++ [(w.ledger.account a,.notFound)] ++
    (if give then [(!((w.authz.direct a).contains p) || aliasIdempotent p,.alreadyExists)]
     else [((w.authz.direct a).contains p,.notFound)])
  | .membership give a r =>
    roleGuard w r ++
    (if give then [((w.authz.rolePerms r).isSome,.notFound),(w.ledger.account a,.notFound),
                   (!member w.authz r a,.alreadyExists), (slot w a,.policy)]
     else [(member w.authz r a,.notFound)])
  | .content give r p =>
    (if give then w.fam.reads.noRole w.fam.special p else []) ++ roleGuard w r ++ serviceGuard w.fam (protectedName p) ++ (if give then [(w.fam.names.activeBinding w.fam.special.directory w.ledger p,.policy)] ++ payoutGuards w true none p else []) ++
    [((w.authz.rolePerms r).isSome,.notFound)] ++
    (if give then [(!((w.authz.rolePerms r).getD []).contains p,.alreadyExists),
                   (fits w.fam (p :: (w.authz.rolePerms r).getD []),.policy)]
     else [(((w.authz.rolePerms r).getD []).contains p,.notFound)])
  | .register r a ps =>
    let ps := w.fam.names.ordered (ps.map Fee.normalizeRoleToken).eraseDups
    let row := setContents w.authz r ps
    roleGuard w r ++ ps.flatMap (fun p => w.fam.reads.noRole w.fam.special p ++ serviceGuard w.fam (protectedName p)) ++ [(ps.all (w.fam.names.activeBinding w.fam.special.directory w.ledger),.policy)] ++ ps.flatMap (payoutGuards w true none) ++
    [((w.authz.rolePerms r).isNone,.alreadyExists), (w.ledger.account a,.notFound),
     (fits w.fam ps,.policy), (slot w a,.policy)] ++ roleGuard {w with authz := row} r ++
    [((row.rolePerms r).isSome,.notFound), (w.ledger.account a,.notFound),
     (!member row r a,.alreadyExists)]
  | .unregister r => roleGuard w r ++ [((w.authz.rolePerms r).isSome,.notFound)]

def Cmd.guards (c : Cmd) (who : AccountId) (w : World State) :=
  let selected := match c with
    | .unregister r => (w.fam.names.ordered ((w.authz.rolePerms r).getD [])).flatMap (selectedReadGuard w who .unregister)
    | .membership give _ r => (w.fam.names.ordered ((w.authz.rolePerms r).getD [])).flatMap (selectedReadGuard w who (exchange give))
    | .direct give _ p | .content give _ p => selectedReadGuard w who (exchange give) p
    | .register .. => []
  c.admission who w ++ (selected ++ c.native w who)

/-- Direct grants of an already present alias token return before cache invalidation and writes. -/
def Cmd.after (c : Cmd) (w : World State) : World State :=
  let update (z : Authz) (t : Tables) := {w with authz := z, fam := {w.fam with toTables := t}}
  match c with
  | .direct give a p =>
    if give && (w.authz.direct a).contains p then w else
    let z := setDirect w.authz a p give
    update z (w.fam.directChanged a (z.direct a))
  | .membership give a r =>
    update (setMember w.authz a r give) (w.fam.dirty (· == a))
  | .content give r p =>
    let old := (w.authz.rolePerms r).getD []
    let ps := if give then p :: old else old.filter (· != p)
    update (setContents w.authz r ps)
      ((w.fam.dirty (member w.authz r)).setEpoch r (rebuiltEpoch w.fam.toTables r old p give w.fam.height))
  | .register r a ps =>
    let ps := (ps.map Fee.normalizeRoleToken).eraseDups
    update (setMember (setContents w.authz r ps) a r true)
      ((w.fam.dirty (· == a)).setEpoch r (fun p => if ps.contains p then some w.fam.height else none))
  | .unregister r =>
    update (deleteRole w.authz r) ((w.fam.dirty (member w.authz r)).setEpoch r (fun _ => none))

def changed (c : Cmd) (w : World State) : Bool :=
  match c with
  | .direct true a p => !(w.authz.direct a).contains p
  | _ => true

def Cmd.exec (c : Cmd) (who : AccountId) : Prog State Unit := do
  let w ← view
  checks (c.guards who w)
  if changed c w then
    let next := c.after w
    setAuthz next.authz
    setFam next.fam

def bounds : Effects := {authz := true, fam := true}

theorem after_ledger (c : Cmd) (w : World State) : (c.after w).ledger = w.ledger := by
  cases c <;> simp only [Cmd.after] <;> first | rfl | split <;> rfl

theorem exec_ok (c : Cmd) (a : AccountId) (w w' : World State) :
    (c.exec a).run w = .ok ((),w') ↔ (∀ g ∈ c.guards a w, g.1 = true) ∧ w' = c.after w := by
  by_cases h : changed c w = true
  · have he : { w with authz := (c.after w).authz, fam := (c.after w).fam } = c.after w := by
      rw [← after_ledger c w]
    isi_ok [Cmd.exec, checks_ok, h, if_true, he]
  · have he : c.after w = w := by
      cases c <;> simp [changed] at h
      rename_i give a p
      cases give <;> simp_all [Cmd.after]
    isi_ok [Cmd.exec, checks_ok, h, Bool.false_eq_true, if_false, he]

theorem exec_within (c : Cmd) (a : AccountId) : (c.exec a).Within bounds := by
  unfold Cmd.exec
  effects [checks_within]

theorem admission_of_ok {c : Cmd} {a : AccountId} {w w' : World State}
    (h : (c.exec a).run w = .ok ((),w')) : ∀ g ∈ c.admission a w, g.1 = true :=
  fun g mem => ((exec_ok ..).1 h).1 g (List.mem_append_left _ mem)

theorem native_of_ok {c : Cmd} {a : AccountId} {w w' : World State}
    (h : (c.exec a).run w = .ok ((),w')) : ∀ g ∈ c.native w a, g.1 = true :=
  fun g mem => ((exec_ok ..).1 h).1 g (List.mem_append_right _ (List.mem_append_right _ mem))

end Iroha.Isi.Registry.Permissions
