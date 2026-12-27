import Iroha.Isi.Asset.Checked

/-! Implicit receiving-account admission. The fee branch is an explicit program argument:
the Rust owner calls the embedded numeric transfer or checked burn kernel before creating
the account. This file proves the admission caller's contract for any such implementation.
Account and role events are omitted. Cache invalidation is represented as a dirty account.
The destination is admitted by its class alone and no controller record is read or written:
a multisig or protocol ID is never created implicitly, and a single-key ID needs the committed
policy to admit the algorithm assigned to its clear curve. -/
namespace Iroha.Isi.Asset.Admission

/-- `AccountId::class`; a single-key ID carries the algorithm assigned to its clear curve
(`none`: an unassigned curve). -/
inductive AccountClass where
  | singleKey (algorithm : Option Nat)
  | multisig
  | protocol
  deriving DecidableEq, Inhabited

structure Fee where
  definition : AssetDefId
  amount : Nat
  sink : Option AccountId

structure Policy where
  implicitReceive : Bool := true
  minimum : AssetDefId → Option Nat := fun _ => none
  txCap : UInt32 := 16
  blockCap : Option UInt32 := none
  fee : Option Fee := none
  role : Option RoleId := none

structure State where
  /-- Missing parameter selects the Rust default. Failed decoding is an error. -/
  policy : Except Err (Option Policy)
  createdTx : Nat
  createdBlock : Nat
  accountClass : AccountId → AccountClass
  allowedAlgorithms : Except Err (List Nat)
  complianceRole : RoleId
  /-- Outer absence means unsupported profile. Inner absence means unselected service. -/
  serviceClosure : Option (Option Nat)
  referenceClosure : Nat
  implicitMetadata : AccountId → Bool
  permissionCacheDirty : AccountId → Bool
  /-- `ensure_receiving_id_was_not_given_up`: the persisted rekey history names the ID as a predecessor.
  History that cannot be read is an error. Constant `false` until the root selects typed Kaigi calls. -/
  givenUp : AccountId → Except Err Bool := fun _ => .ok false

def prepare (s : State) (authz : Authz) (destination : AccountId)
    (hint : Option (AssetDefId × Nat)) : Except Err Policy := do
  check (!(← s.givenUp destination))
  let p := (← s.policy).getD {}
  check p.implicitReceive
  if let some (d,q) := hint then check ((p.minimum d).all (· ≤ q))
  check (s.createdTx < p.txCap.toNat)
  check (p.blockCap.all (fun b => min (2^32-1) (s.createdBlock + s.createdTx) < b.toNat))
  if let some r := p.role then
    let _ ← lookup (authz.rolePerms r)
  let allowed ← s.allowedAlgorithms
  match s.accountClass destination with
  | .multisig => throw .policy
  | .protocol => throw .policy
  | .singleKey key =>
    let algorithm ← lookup key .malformed
    check (allowed.contains algorithm)
  return p

/-- Nobody can register an ID that a rekey gave up by sending it something, once the root selects typed
Kaigi calls. -/
theorem given_up_refused {s : State} {z : Authz} {d : AccountId} {hint : Option (AssetDefId × Nat)}
    (h : s.givenUp d = .ok true) : prepare s z d hint = .error .policy := by
  simp [prepare, h, check, Bind.bind, Except.bind]

def protectedToken (p : Perm) : Bool :=
  ["CanCompleteSorafsReplicationOrder","CanSetSorafsReservePolicy",
    "CanUpsertSorafsProviderCredit"].contains p.name

def grantCheck (s : State) (a : Authz) (dest : AccountId) (role : Option RoleId) :
    Except Err Unit := do
  if let some r := role then
    if r == s.complianceRole || ((a.rolePerms r).getD []).any protectedToken then
      let selection ← lookup s.serviceClosure .policy
      if let some closure := selection then
        check (closure == s.referenceClosure)
        throw .unauthorized
    check (!(a.roles dest).contains r) .alreadyExists

def grant (a : Authz) (d : AccountId) (r : RoleId) : Authz :=
  {a with roles := replace a.roles d (r :: a.roles d)}

def created (s : State) (d : AccountId) (r : Option RoleId) : State :=
  {s with
    createdTx := s.createdTx + 1
    implicitMetadata := replace s.implicitMetadata d true
    permissionCacheDirty := if r.isSome then replace s.permissionCacheDirty d true
                            else s.permissionCacheDirty}

def create (L : Lens σ State) (d : AccountId) (role : Option RoleId) : Prog σ Unit := do
  let w ← view
  let _ ← readResult (grantCheck (L.get w.fam) w.authz d role)
  ledger (.account d true)
  if let some r := role then setAuthz (grant w.authz d r)
  modifyFam (fun f => L.put f (created (L.get f) d role))

def feeProg (charge : Fee → Prog σ Unit) : Option Fee → Prog σ Unit
  | none => pure ()
  | some fee => charge fee

def exec (L : Lens σ State) (_authority destination : AccountId) (hint : Option (AssetDefId × Nat))
    (charge : Fee → Prog σ Unit) : Prog σ Unit := .view fun w =>
  if w.ledger.account destination then pure () else do
    let p ← readResult (prepare (L.get w.fam) w.authz destination hint)
    feeProg charge p.fee
    create L destination p.role

def successor (L : Lens σ State) (w : World σ) (d : AccountId) (role : Option RoleId) : World σ :=
  {ledger := {w.ledger with account := fun a => if a = d then true else w.ledger.account a},
   authz := role.elim w.authz (grant w.authz d),
   fam := L.put w.fam (created (L.get w.fam) d role)}

theorem create_ok (L : Lens σ State) (d : AccountId) (r : Option RoleId) (w w' : World σ) :
    (create L d r).run w = .ok ((),w') ↔
    grantCheck (L.get w.fam) w.authz d r = .ok () ∧ w' = successor L w d r := by
  cases r <;> isi_ok [create, readResult_ok, LedgerEvent.apply, successor] <;> simp [Subsingleton.elim (α := Unit) _ ()]

def feeResult (charge : Fee → Prog σ Unit) (fee : Option Fee) (w m : World σ) : Prop :=
  match fee with
  | none => m = w
  | some f => (charge f).run w = .ok ((),m)

theorem exec_ok_iff (L : Lens σ State) (a d : AccountId) (hint : Option (AssetDefId × Nat))
    (charge : Fee → Prog σ Unit) (w w' : World σ) :
    (exec L a d hint charge).run w = .ok ((),w') ↔
    if w.ledger.account d then w' = w else
      ∃ p m, prepare (L.get w.fam) w.authz d hint = .ok p ∧ feeResult charge p.fee w m ∧
        grantCheck (L.get m.fam) m.authz d p.role = .ok () ∧ w' = successor L m d p.role := by
  unfold exec
  simp only [Prog.run]
  cases he : w.ledger.account d with
  | true => simp [eq_comm]
  | false =>
    simp only [Bool.false_eq_true, if_false]
    have hf (f : Option Fee) (x y : World σ) :
        (feeProg charge f).run x = .ok ((),y) ↔ feeResult charge f x y := by
      cases f <;> simp [feeProg, feeResult, eq_comm]
    constructor
    · intro h
      obtain ⟨p,m,hp,hr⟩ := bind_ok_iff.mp h
      obtain ⟨hp,rfl⟩ := readResult_ok.mp hp
      obtain ⟨_,m,hf',hc⟩ := bind_ok_iff.mp hr
      exact ⟨p,m,hp,(hf ..).mp hf',(create_ok ..).mp hc⟩
    · rintro ⟨p,m,hp,hf',hc⟩
      exact bind_ok_iff.mpr ⟨p,w,readResult_ok.mpr ⟨hp,rfl⟩,bind_ok_iff.mpr
        ⟨(),m,(hf ..).mpr hf',(create_ok ..).mpr hc⟩⟩

def effectClass : Effects := {fam := true, authz := true, registers := true, moves := true, burns := true}

theorem exec_within (L : Lens σ State) (a d : AccountId) (h : Option (AssetDefId × Nat))
    (charge : Fee → Prog σ Unit) (c : Effects) (hf : c.fam = true) (ha : c.authz = true)
    (hr : c.registers = true) (hc : ∀ f, (charge f).Within c) :
    (exec L a d h charge).Within c := by
  intro w
  dsimp only
  split
  · exact Prog.Within.pure _
  · refine Prog.Within.bind (readResult_within _ _) (fun p => Prog.Within.bind ?_ (fun _ => ?_))
    · cases h : p.fee with
      | none => exact Prog.Within.pure _
      | some f => exact hc f
    · unfold create
      refine Prog.Within.bind Prog.Within.view (fun v => Prog.Within.bind
        (readResult_within _ _) (fun _ => Prog.Within.bind
          (Prog.Within.ledger _ hr) (fun _ => ?_)))
      cases p.role <;> first
        | exact Prog.Within.bind (Prog.Within.pure _) (fun _ => Prog.Within.modifyFam hf _)
        | exact Prog.Within.bind (Prog.Within.setAuthz ha _) (fun _ => Prog.Within.modifyFam hf _)

end Iroha.Isi.Asset.Admission
