import Iroha.Core.Catalog

/-!
# Metadata-backed DeFi instructions

Payloads are taken after wire decoding. Names are canonical strings and quantity fields count
10⁻²⁸ units. Key construction adds two ASCII path components to an already valid name, so only
the 255-byte bound can newly fail. Each document constructor is the canonical version-1 JSON
object of the corresponding Rust macro invocation. It retains precisely the fields written.
Encoding size and decoding arbitrary pre-existing JSON are the codec boundary.

The account metadata table is shared by every variant. The account metadata insertion event
carries the same owner, key and value as the write and has no further table effect.
-/

namespace Iroha.Isi.Finance.Defi

structure SubmitIntent where
  intentId : String
  inputAsset : AssetDefId
  outputAsset : AssetDefId
  amountIn : Nat
  minOut : Nat
  solverFeeBps : UInt16
  deadlineSlot : UInt64
  nonce : UInt64
  deriving DecidableEq, Inhabited

structure SettleIntent where
  owner : AccountId
  intentId : String
  solver : AccountId
  amountOut : Nat
  fillSlot : UInt64
  status : String
  deriving DecidableEq, Inhabited

structure RegisterVault where
  vaultId : String
  underlyingAsset : AssetDefId
  shareAsset : AssetDefId
  strategy : String
  asyncRedeem : Bool
  deriving DecidableEq, Inhabited

structure VaultRequest where
  vaultId : String
  requestId : String
  account : AccountId
  amount : Nat
  claimSlot : UInt64
  requestKind : String
  deriving DecidableEq, Inhabited

structure RegisterOperator where
  operator : AccountId
  service : String
  bondAsset : AssetDefId
  minBond : Nat
  deriving DecidableEq, Inhabited

structure OperatorHeartbeat where
  operator : AccountId
  service : String
  slot : UInt64
  healthBps : UInt16
  feesAccrued : Nat
  deriving DecidableEq, Inhabited

structure ConfigureAmmHook where
  poolId : String
  hookId : String
  hookContract : AccountId
  phase : String
  maxFeePips : UInt32
  enabled : Bool
  deriving DecidableEq, Inhabited

structure HookExecution where
  poolId : String
  hookId : String
  orderId : String
  amountIn : Nat
  amountOut : Nat
  feePips : UInt32
  slot : UInt64
  deriving DecidableEq, Inhabited

structure RegisterMarginMarket where
  marketId : String
  product : String
  collateralAsset : AssetDefId
  riskWeightBps : UInt16
  liquidationThresholdBps : UInt16
  deriving DecidableEq, Inhabited

structure UpdateMarginAccount where
  account : AccountId
  marketId : String
  collateralDelta : Int
  exposureDelta : Int
  healthBps : UInt16
  status : String
  deriving DecidableEq, Inhabited

structure RegisterRwaMarket where
  marketId : String
  lotId : Nat
  shareAsset : AssetDefId
  controller : AccountId
  navAsset : AssetDefId
  deriving DecidableEq, Inhabited

structure ReportRwaNav where
  marketId : String
  navPerShare : Nat
  totalShares : Nat
  reportSlot : UInt64
  status : String
  deriving DecidableEq, Inhabited

inductive Command where
  | submitIntent (p : SubmitIntent)
  | settleIntent (p : SettleIntent)
  | registerVault (p : RegisterVault)
  | vaultRequest (p : VaultRequest)
  | registerOperator (p : RegisterOperator)
  | operatorHeartbeat (p : OperatorHeartbeat)
  | configureAmmHook (p : ConfigureAmmHook)
  | hookExecution (p : HookExecution)
  | registerMarginMarket (p : RegisterMarginMarket)
  | updateMarginAccount (p : UpdateMarginAccount)
  | registerRwaMarket (p : RegisterRwaMarket)
  | reportRwaNav (p : ReportRwaNav)

/-- The second component of a key can contain slashes. The fixed, distinct first components
still distinguish all key constructors. The numeric nonce is rendered in canonical decimal. -/
inductive Key where
  | intentNonce (nonce : UInt64)
  | intent (id : String)
  | vault (id : String)
  | vaultRequest (id : String)
  | operatorRegistration (id : String)
  | operatorHeartbeat (id : String)
  | ammHook (id : String)
  | ammHookExecution (id : String)
  | marginMarket (id : String)
  | marginAccount (id : String)
  | rwaMarket (id : String)
  | rwaNav (id : String)
  deriving DecidableEq

def Key.path : Key → String
  | .intentNonce n => "defi/intent_nonce/" ++ toString n
  | .intent id => "defi/intent/" ++ id
  | .vault id => "defi/vault/" ++ id
  | .vaultRequest id => "defi/vault_request/" ++ id
  | .operatorRegistration id => "defi/operator_registration/" ++ id
  | .operatorHeartbeat id => "defi/operator_heartbeat/" ++ id
  | .ammHook id => "defi/amm_hook/" ++ id
  | .ammHookExecution id => "defi/amm_hook_execution/" ++ id
  | .marginMarket id => "defi/margin_market/" ++ id
  | .marginAccount id => "defi/margin_account/" ++ id
  | .rwaMarket id => "defi/rwa_market/" ++ id
  | .rwaNav id => "defi/rwa_nav/" ++ id


inductive Doc where
  | external (json : String)
  | nonceReservation (owner : AccountId) (id : String) (nonce : UInt64)
  | submitted (owner : AccountId) (p : SubmitIntent)
  | settled (id : String) (solver : AccountId) (amountOut : Nat) (fillSlot : UInt64) (status : String)
  | registerVault (p : RegisterVault)
  | vaultRequest (vaultId requestId : String) (amount : Nat) (claimSlot : UInt64) (requestKind : String)
  | registerOperator (p : RegisterOperator)
  | operatorHeartbeat (p : OperatorHeartbeat)
  | configureAmmHook (p : ConfigureAmmHook)
  | hookExecution (p : HookExecution)
  | registerMarginMarket (p : RegisterMarginMarket)
  | updateMarginAccount (p : UpdateMarginAccount)
  | registerRwaMarket (p : RegisterRwaMarket)
  | reportRwaNav (p : ReportRwaNav)

structure Codec where
  /-- Length of an already constructed primitive Json. Its representation enforces MAX_JSON_BYTES. -/
  encodedBytes : Doc → Fin 1048577
  /-- Missing/non-string status, invalid JSON and non-object roots have no decoded status. -/
  externalStatus : String → Option String

def Doc.status (c : Codec) : Doc → Option String
  | .external s => c.externalStatus s
  | .nonceReservation .. => some "reserved"
  | .submitted .. => some "open"
  | .settled _ _ _ _ s => some s
  | .registerVault .. => some ("active")
  | .vaultRequest .. => some ("pending")
  | .registerOperator .. => some ("active")
  | .operatorHeartbeat .. => some ("alive")
  | .configureAmmHook p => some (if p.enabled then "enabled" else "disabled")
  | .hookExecution .. => some ("executed")
  | .registerMarginMarket .. => some ("active")
  | .updateMarginAccount p => some (p.status)
  | .registerRwaMarket .. => some ("active")
  | .reportRwaNav p => some (p.status)

structure State where
  metadata : AccountId → Key → Option Doc
  lots : Nat → Bool
  /-- Decoded u64 custom parameter. Absent or malformed entries select the Rust default. -/
  maxValueBytes : Option UInt64
  codec : Codec

structure Write where
  owner : AccountId
  key : Key
  doc : Doc

def State.put (s : State) (r : Write) : State :=
  { s with metadata := fun a k =>
      if a = r.owner ∧ k = r.key then some r.doc else s.metadata a k }

abbrev Check := Bool × Err

def positive (n : Nat) : Check := (n != 0, .policy)
def bps (n : UInt16) : Check := (n ≤ 10000, .policy)
def definition (w : World State) (d : AssetDefId) : Check := ((w.ledger.spec d).isSome, .notFound)
def account (w : World State) (a : AccountId) : Check := (w.ledger.account a, .notFound)
def signer (a expected : AccountId) : Check := (a == expected, .unauthorized)
def missing (w : World State) (a : AccountId) (k : Key) : Check :=
  ((w.fam.metadata a k).isNone, .alreadyExists)
def validKey (k : Key) : Check := (k.path.utf8ByteSize ≤ 255, .malformed)
def terminal (s : String) : Bool := ["filled", "cancelled", "settled"].contains s
def isOpen (s : Option String) : Bool := s == some "open" || s == some "submitted"

/-- Ordered pre-write checks for each Rust match arm. -/
def checks (w : World State) (a : AccountId) : Command → List Check
  | .submitIntent p =>
    [positive p.amountIn,
     positive p.minOut,
     bps p.solverFeeBps,
     definition w p.inputAsset,
     definition w p.outputAsset,
     validKey (.intent p.intentId),
     validKey (.intentNonce p.nonce),
     account w a,
     missing w a (.intent p.intentId),
     account w a,
     missing w a (.intentNonce p.nonce)]
  | .settleIntent p =>
    let row := w.fam.metadata p.owner (.intent p.intentId)
    [signer a p.solver,
     positive p.amountOut,
     account w p.owner,
     account w p.solver,
     (terminal p.status, .policy),
     validKey (.intent p.intentId),
     account w p.owner,
     (row.isSome, .notFound),
     (row.bind (Doc.status w.fam.codec) |>.isSome, .malformed),
     (isOpen (row.bind (Doc.status w.fam.codec)), .policy)]
  | .registerVault p =>
    [definition w p.underlyingAsset,
     definition w p.shareAsset,
     validKey (.vault p.vaultId),
     account w a,
     missing w a (.vault p.vaultId)]
  | .vaultRequest p =>
    [signer a p.account,
     positive p.amount,
     account w p.account,
     validKey (.vaultRequest p.requestId),
     account w p.account,
     missing w p.account (.vaultRequest p.requestId)]
  | .registerOperator p =>
    [signer a p.operator,
     positive p.minBond,
     definition w p.bondAsset,
     validKey (.operatorRegistration p.service),
     account w p.operator,
     missing w p.operator (.operatorRegistration p.service)]
  | .operatorHeartbeat p =>
    [signer a p.operator,
     bps p.healthBps,
     validKey (.operatorHeartbeat p.service)]
  | .configureAmmHook p =>
    [account w p.hookContract,
     validKey (.ammHook p.hookId)]
  | .hookExecution p =>
    [positive p.amountIn,
     positive p.amountOut,
     validKey (.ammHookExecution p.orderId),
     account w a,
     missing w a (.ammHookExecution p.orderId)]
  | .registerMarginMarket p =>
    [bps p.riskWeightBps,
     bps p.liquidationThresholdBps,
     definition w p.collateralAsset,
     validKey (.marginMarket p.marketId),
     account w a,
     missing w a (.marginMarket p.marketId)]
  | .updateMarginAccount p =>
    [signer a p.account,
     bps p.healthBps,
     validKey (.marginAccount p.marketId)]
  | .registerRwaMarket p =>
    [(w.fam.lots p.lotId, .notFound),
     definition w p.shareAsset,
     account w p.controller,
     definition w p.navAsset,
     validKey (.rwaMarket p.marketId),
     account w a,
     missing w a (.rwaMarket p.marketId)]
  | .reportRwaNav p =>
    [positive p.navPerShare,
     validKey (.rwaNav p.marketId)]

/-- Writes in execution order. Settlement drops the former submission fields. -/
def writes (a : AccountId) : Command → List Write
  | .submitIntent p =>
    [⟨a, .intent p.intentId, .submitted a p⟩,
     ⟨a, .intentNonce p.nonce, .nonceReservation a p.intentId p.nonce⟩]
  | .settleIntent p =>
    [⟨p.owner, .intent p.intentId, .settled p.intentId p.solver p.amountOut p.fillSlot p.status⟩]
  | .registerVault p =>
    [⟨a, .vault p.vaultId, .registerVault p⟩]
  | .vaultRequest p =>
    [⟨p.account, .vaultRequest p.requestId, .vaultRequest p.vaultId p.requestId p.amount p.claimSlot p.requestKind⟩]
  | .registerOperator p =>
    [⟨p.operator, .operatorRegistration p.service, .registerOperator p⟩]
  | .operatorHeartbeat p =>
    [⟨p.operator, .operatorHeartbeat p.service, .operatorHeartbeat p⟩]
  | .configureAmmHook p =>
    [⟨a, .ammHook p.hookId, .configureAmmHook p⟩]
  | .hookExecution p =>
    [⟨a, .ammHookExecution p.orderId, .hookExecution p⟩]
  | .registerMarginMarket p =>
    [⟨a, .marginMarket p.marketId, .registerMarginMarket p⟩]
  | .updateMarginAccount p =>
    [⟨p.account, .marginAccount p.marketId, .updateMarginAccount p⟩]
  | .registerRwaMarket p =>
    [⟨a, .rwaMarket p.marketId, .registerRwaMarket p⟩]
  | .reportRwaNav p =>
    [⟨a, .rwaNav p.marketId, .reportRwaNav p⟩]

def checkAll : List Check → Prog State Unit
  | [] => pure ()
  | (b, e) :: rest => do require b e; checkAll rest

def storeAll : List Write → Prog State Unit
  | [] => pure ()
  | r :: rest => do
    let w ← view
    require ((w.fam.codec.encodedBytes r.doc).val ≤ (w.fam.maxValueBytes.map UInt64.toNat).getD 1048576) .policy
    require (w.ledger.account r.owner) .notFound
    setFam (w.fam.put r)
    storeAll rest

def applyCommand (a : AccountId) (cmd : Command) : Prog State Unit := do
  let w ← view
  checkAll (checks w a cmd)
  storeAll (writes a cmd)

def writable (w : World State) (r : Write) : Prop :=
  (w.fam.codec.encodedBytes r.doc).val ≤ (w.fam.maxValueBytes.map UInt64.toNat).getD 1048576 ∧
  w.ledger.account r.owner = true

def Guards (w : World State) (a : AccountId) (cmd : Command) : Prop :=
  (∀ c ∈ checks w a cmd, c.1 = true) ∧ ∀ r ∈ writes a cmd, writable w r

theorem checkAll_ok (cs : List Check) (w w' : World State) {u : Unit} :
    (checkAll cs).run w = .ok (u, w') ↔ (∀ c ∈ cs, c.1 = true) ∧ w' = w := by
  cases u
  induction cs generalizing w with
  | nil => simp only [checkAll, pure_ok_iff, List.not_mem_nil, false_implies, implies_true, true_and]
  | cons head rest ih =>
    obtain ⟨b,e⟩ := head
    cases b <;> simp [checkAll, ih]

theorem storeAll_ok (rs : List Write) (w w' : World State) :
    (storeAll rs).run w = .ok ((), w') ↔
      (∀ r ∈ rs, writable w r) ∧ w' = { w with fam := rs.foldl State.put w.fam } := by
  induction rs generalizing w with
  | nil => simp [storeAll, eq_comm]
  | cons r rs ih =>
    simp only [storeAll, bind_ok_iff, view_ok_iff, require_ok_iff, setFam_ok_iff, ih,
      List.forall_mem_cons, List.foldl_cons, writable, State.put]
    simp [and_assoc]

theorem apply_ok (w w' : World State) (a : AccountId) (c : Command) :
    (applyCommand a c).run w = .ok ((), w') ↔ Guards w a c ∧
      w' = { w with fam := (writes a c).foldl State.put w.fam } := by
  isi_ok [applyCommand, Guards, checkAll_ok, storeAll_ok]

theorem checkAll_within (cs : List Check) : (checkAll cs).Within Effects.tables := by
  induction cs with
  | nil => exact Prog.Within.pure _
  | cons head rest ih => obtain ⟨_,_⟩ := head; unfold checkAll; effects [ih]

theorem storeAll_within (rs : List Write) : (storeAll rs).Within Effects.tables := by
  induction rs with
  | nil => exact Prog.Within.pure _
  | cons head rest ih => unfold storeAll; effects [ih]

theorem apply_within (a : AccountId) (c : Command) : (applyCommand a c).Within Effects.tables := by
  unfold applyCommand; effects [checkAll_within, storeAll_within]

inductive Step (w w' : World State) : Prop where
  | execute (a : AccountId) (c : Command) (ok : (applyCommand a c).run w = .ok ((), w'))

inductive Reachable (start : World State) : World State → Prop where
  | initial : Reachable start start
  | next : Reachable start w → Step w w' → Reachable start w'

/-- Every previously occupied metadata key stays occupied across any sequence of DeFi operations. -/
theorem reachable_occupied {w w' : World State} (h : Reachable w w') (a : AccountId) (k : Key)
    (occupied : (w.fam.metadata a k).isSome) : (w'.fam.metadata a k).isSome := by
  induction h with
  | initial => exact occupied
  | next prev step ih =>
    obtain ⟨who, cmd, ok⟩ := step
    obtain ⟨_, rfl⟩ := (apply_ok _ _ _ _).1 ok
    generalize writes who cmd = rs
    have keep (s : State) (rs : List Write) (h : (s.metadata a k).isSome) :
        ((rs.foldl State.put s).metadata a k).isSome := by
      induction rs generalizing s with
      | nil => exact h
      | cons r rest ih =>
        apply ih
        by_cases hk : a = r.owner ∧ k = r.key <;> simp [State.put, hk, h]
    exact keep _ _ ih

end Iroha.Isi.Finance.Defi
