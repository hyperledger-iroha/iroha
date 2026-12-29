import Iroha.Isi.Finance.BondRecordPage
import Iroha.Isi.Asset.NumericFee

/-!
# Verified bond funding and payment

Both typed purposes require an existing receiver. Funding binds the source's usage policy
and ordinary debit controls. Release binds the holder's usage and incoming controls. Neither
purpose records an ordinary retail purchase. Maintenance settlements, transfer quota and UID
usage go through the shared Asset model. Its physical-allocation and prepared-delta alignment
domain applies here. The FASTPQ quantity witness is speculative export state.
-/
namespace Iroha.Isi.Finance.Bond
open Iroha.Isi.Asset

inductive Purpose where | funding | payment deriving DecidableEq

structure Full where
  book : State
  numeric : Numeric.State
  /-- Canonical encoding of (purpose, bond, index, source, destination, amount, funded, paid). -/
  binding : Purpose → AssetDefId → Nat → AssetKey → AssetKey → Nat → Nat → Nat → Option (List UInt8)
  /-- Typed direct-execution transcript hash and fallible frame encoding. -/
  directHash : Purpose → List UInt8 → AccountId → AssetKey → AssetKey → Nat → Option Nat

def bookLens : Lens Full State where
  get := Full.book
  put s b := {s with book := b}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def numericLens : Lens Full Numeric.State where
  get := Full.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

/-- The physical definition-to-holding index is shared with the record-date scanner.
Reconcile just the membership changes caused by this operation and preserve cursor order. -/
def reindex (before after : List AssetKey) (s : State) : State :=
  let removed := before.filter (fun k => !after.contains k)
  let index := fun d =>
    let added := after.filter (fun k => k.definition == d && !before.contains k)
    let keys := (s.assetIndex d).filter (fun k => !removed.contains k) ++ added
    keys.mergeSort (fun a b => decide (RecordCashflow.orderKey a ≤ RecordCashflow.orderKey b))
  {s with assetIndex := index}

def vaultAsset (s : State) (k : AssetKey) :=
  ((s.vaults k.account).bind s.load).any (fun r => r.terms.payment == k.definition)

def assetKeys (book : State) (purpose : Purpose) (src dst : AssetKey) (q : Nat) (w : Numeric.W) :
    Except Err (AssetKey × AssetKey) := do
  let (s,t) ← Routing.transferKeys w.fam.routing w.ledger src dst
  let spec ← lookup (w.ledger.spec s.definition)
  check (s.definition == t.definition)
  Uid.activeBeneficial w.fam.uid s
  Uid.activeBeneficial w.fam.uid t
  Numeric.noPrivate w s
  check (w.fam.custody.games t.account).isNone
  check (spec.admits q) .spec
  Numeric.noKagemusha w.fam.custody s
  if purpose == .funding then
    check (Numeric.transparent (w.fam.privacy s.definition) w.fam.maintenance.height)
    Numeric.usePolicy w s.definition [s] q
  else Numeric.usePolicy w s.definition [t] q
  let c := w.fam.custody
  Numeric.noSora c s
  check (!c.sccpRoutes.contains s.account)
  check (!c.sccpRoutes.contains t.account)
  Numeric.noFx c s
  Numeric.noFx c t
  if purpose == .funding then
    check (vaultAsset book t)
    check (!Numeric.nativeEscrow c s)
    check (book.vaults s.account).isNone
  else
    check (book.vaults t.account).isNone
    check (vaultAsset book s)
    check (!Numeric.nativeEscrow c s)
  return (s,t)

def paymentDelta (w : Numeric.W) (s t : AssetKey) (q : Nat) : Except Err Numeric.Delta := do
  check (s.definition == t.definition)
  if q != 0 then check ((← Numeric.activeRecord w.fam.maintenance w.ledger t).all Controls.Record.incoming)
  let sp ← lookup (w.ledger.spec s.definition)
  check (sp.admits q) .spec
  let source ← lookup (w.ledger.bal s)
  check (sp.admits source) .spec
  let debited ← lookup (checkedSub source q) .arithmetic
  check (w.ledger.account t.account) .notFound
  let base := if s == t then debited else w.ledger.amount t
  check (sp.admits base) .spec
  let credited ← lookup (checkedAdd base q) .arithmetic
  check (sp.admits credited) .spec
  Numeric.reserveFloor w.fam.custody w.ledger s (if s == t then credited else debited)
  Numeric.holding w.fam.maintenance w.ledger t credited
  return ⟨source,debited,base,credited⟩

def prepareLeg (book : State) (purpose : Purpose) (a : AccountId) (src dst : AssetKey) (q : Nat) :
    Prog Numeric.State Numeric.Plan := do
  let controls ← Numeric.read fun w => do
    check (book.load src.definition).isNone
    let canonical ← Routing.resolve w.fam.routing w.ledger src
    if purpose == .funding then check (Numeric.sourceAuthority w a canonical) .unauthorized
    check (q != 0)
    -- Neither typed purpose may move registered bond units, so the book-closure guard
    -- above the routing check has no registered record to inspect.
    Routing.authoritative w.fam.routing w.ledger src.definition
    let hint ← Routing.sourceHint w.fam.routing w.ledger src
    let k ← Routing.resolve w.fam.routing w.ledger src hint
    Numeric.noPrivate w k
    if purpose == .funding then
      check (Numeric.sourceAuthority w a k) .unauthorized
      let before ← Numeric.activeRecord w.fam.maintenance w.ledger src
      return (before, ← Numeric.outbound w.fam.maintenance.controls.now q before)
    return (none,none)
  Numeric.existing dst.account
  let (s,t) ← Numeric.read (assetKeys book purpose src dst q)
  Numeric.settle s
  Numeric.settle t
  Numeric.read fun w => do
    let usage ← RetailDay.prepareUsage w.ledger w.fam.retail s t q none
    let _ ← lookup (w.ledger.spec s.definition)
    let d ← if purpose == .funding then Numeric.delta w.fam.maintenance w.fam.custody w.ledger s t q
      else paymentDelta w s t q
    let _ ← Uid.prepareMovements w.fam.uid w.fam.activity w.ledger (Numeric.txTime w.fam) [⟨s,t,q,.payment⟩]
    Numeric.moderation w.fam.custody s (if s == t then d.afterDestination else d.afterSource)
    return ⟨s,t,q,d,controls.1,controls.2,usage,.payment,none⟩

def applyLeg (purpose : Purpose) (p : Numeric.Plan) : Prog Numeric.State Unit := do
  let _ ← Numeric.read fun w => do
    let b ← lookup (w.ledger.bal p.source)
    check (b == p.delta.beforeSource)
    if p.source != p.destination then check (w.ledger.amount p.destination == p.delta.beforeDestination)
    if purpose == .funding then
      check ((← Numeric.activeRecord w.fam.maintenance w.ledger p.source) == p.controlBefore)
    check ((← RetailDay.prepareUsage w.ledger w.fam.retail p.source p.destination p.amount none) == p.retail)
  Numeric.settle p.source
  Numeric.settle p.destination
  Numeric.principal p
  Numeric.persistPlan p

def movement (book : State) (codec : Full) (purpose : Purpose) (a : AccountId)
    (d : AssetDefId) (i : Nat) (src dst : AssetKey) (q funded paid : Nat) :
    Prog Numeric.State Unit := do
  let bytes ← expect (codec.binding purpose d i src dst q funded paid) .malformed
  let p ← prepareLeg book purpose a src dst q
  require (!bytes.isEmpty) .malformed
  let w ← view
  let hash ← expect (w.fam.callHash.orElse fun _ => codec.directHash purpose bytes a p.source p.destination q) .malformed
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a hash [p.toTranscript] (applyLeg purpose p)

/-- The successful intermediate ledger includes all principal and maintenance movements. -/
def MovementResult (book : State) (codec : Full) (purpose : Purpose) (a : AccountId) (d : AssetDefId) (i : Nat) (src dst : AssetKey) (q funded paid : Nat)
    (w w' : Numeric.W) : Prop :=
  ∃ bytes p v hash, codec.binding purpose d i src dst q funded paid = some bytes ∧
    (prepareLeg book purpose a src dst q).run w = .ok (p,v) ∧ bytes.isEmpty = false ∧
    (v.fam.callHash.orElse fun _ => codec.directHash purpose bytes a p.source p.destination q) = some hash ∧
    Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a hash [p.toTranscript]
      (applyLeg purpose p) v () w'

theorem movement_ok (book codec purpose a d i src dst q funded paid w w') :
    (movement book codec purpose a d i src dst q funded paid).run w = .ok ((),w') ↔
      MovementResult book codec purpose a d i src dst q funded paid w w' := by
  isi_ok [movement,MovementResult,Transcript.wrap_ok] <;> grind

theorem prepareLeg_within (book purpose a src dst q) :
    (prepareLeg book purpose a src dst q).Within Effects.transfers := by
  unfold prepareLeg Numeric.existing
  effects [Numeric.read_within,Numeric.settle_within Effects.transfers rfl rfl]

theorem applyLeg_within (purpose p) : (applyLeg purpose p).Within Effects.transfers := by
  have persist : (Numeric.persistPlan p).Within Effects.transfers := by
    unfold Numeric.persistPlan
    cases p.controlAfter <;> cases p.retail <;>
      effects [Numeric.updateControl_within Effects.transfers rfl rfl,
        Numeric.mutate_within Effects.transfers rfl]
  unfold applyLeg
  effects [Numeric.read_within, Numeric.settle_within Effects.transfers rfl rfl,
    Numeric.principal_within Effects.transfers rfl rfl,persist]

theorem movement_within (book codec purpose a d i src dst q funded paid) :
    (movement book codec purpose a d i src dst q funded paid).Within Effects.transfers := by
  unfold movement
  effects [prepareLeg_within,Transcript.wrap_within _ _ _ _ _ _ Effects.transfers rfl,applyLeg_within]

def numericWorld (w : World Full) : Numeric.W := ⟨w.ledger,w.authz,w.fam.numeric⟩

def liftResult (w : World Full) (v : Numeric.W) : World Full :=
  ⟨v.ledger,v.authz,{w.fam with numeric := v.fam}⟩

theorem numeric_lift_ok (p : Prog Numeric.State α) (w w' : World Full) (a : α) :
    (p.lift numericLens).run w = .ok (a,w') ↔
      ∃ v, p.run (numericWorld w) = .ok (a,v) ∧ w' = liftResult w v := by
  rw [Prog.run_lift]
  cases h : p.run (numericWorld w) with
  | error e => simp [numericWorld] at h; simp [numericLens,h]
  | ok pair =>
    rcases pair with ⟨x,v⟩
    simp [numericWorld] at h
    simp [numericLens,h,liftResult,eq_comm]
    grind

end Iroha.Isi.Finance.Bond
