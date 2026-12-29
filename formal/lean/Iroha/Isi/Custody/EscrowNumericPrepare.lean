import Iroha.Isi.Asset.NumericApply

/-! Typed escrow movement preparation on the shared numeric tables. Native funding,
retained payout, payer return and custody partition each select their own enrollment
rules. A payer return bypasses only the ordinary receiver closure and holding cap. -/
namespace Iroha.Isi.Custody.EscrowNumeric
open Iroha.Isi.Asset
open Iroha.Isi.Asset.Numeric

inductive Mode where
  | funding | custody | payerReturn | partition
  deriving DecidableEq

def Mode.activity : Mode → Uid.Activity
  | .funding => .payment
  | _ => .retainedCustody

def oneSource (w : W) (s : AssetKey) : Except Err Uid.Escrow := do
  let rows := w.fam.uid.escrows.filter (fun r =>
    r.definition == s.definition && r.custody == s.account && r.remaining != 0)
  let [r] := rows | throw .policy
  check (← Uid.beneficial w.fam.uid s.definition s.account).isNone
  check (← Uid.beneficial w.fam.uid s.definition r.seller).isSome
  return r

def newDestination (w : W) (t : AssetKey) : Except Err Unit := do
  check (← Uid.beneficial w.fam.uid t.definition t.account).isNone
  check (!w.fam.uid.escrows.any (fun r => r.custody == t.account))
  check (w.ledger.amount t == 0)

def enrollment (w : W) (m : Mode) (s t : AssetKey) : Except Err Unit := do
  if (← Uid.enrollment w.fam.uid s.definition).isNone then
    if (← Uid.enrollment w.fam.uid t.definition).isNone then return
  check (s.definition == t.definition && s.scope == .global && t.scope == .global)
  match m with
  | .funding => Uid.activeBeneficial w.fam.uid s; newDestination w t
  | .partition => let _ ← oneSource w s; newDestination w t
  | .payerReturn => let r ← oneSource w s; check (t.account == r.seller)
  | .custody => let _ ← oneSource w s; Uid.activeBeneficial w.fam.uid t

def pre (w : W) (m : Mode) (a : AccountId) (s t : AssetKey) (q : Nat) :
    Except Err (Option Controls.Record × Option Controls.Record) := do
  -- Both escrow tags are on the registered-bond allowlist.
  let resolved ← Routing.resolve w.fam.routing w.ledger s
  if m == .funding then check (sourceAuthority w a resolved) .unauthorized
  check (q != 0)
  if let some b := w.fam.custody.bonds s.definition then
    check (!b.flows.any Prod.fst)
    if b.frozen || (b.servicing && (b.flows.findSome? Prod.snd).any (· ≤ txTime w.fam)) then
      check (m != .funding && (w.fam.activity.indexedEscrows t.account).any
        (fun row => row.any (fun r => r.definition == s.definition && r.custody == s.account)))
  Routing.authoritative w.fam.routing w.ledger s.definition
  let hint ← Routing.sourceHint w.fam.routing w.ledger s
  let canonical ← Routing.resolve w.fam.routing w.ledger s hint
  noPrivate w canonical
  if m == .funding then check (sourceAuthority w a canonical) .unauthorized
  let before ← activeRecord w.fam.maintenance w.ledger s
  let after ← outbound w.fam.maintenance.controls.now q before
  return (before,after)

def keys (w : W) (m : Mode) (src dst : AssetKey) (q : Nat) : Except Err (AssetKey × AssetKey) := do
  check (w.ledger.account dst.account) .notFound
  let (s,t) ← Routing.transferKeys w.fam.routing w.ledger src dst
  let spec ← lookup (w.ledger.spec s.definition)
  check (s.definition == t.definition)
  enrollment w m s t
  noPrivate w s
  let c := w.fam.custody
  check (c.games t.account).isNone
  check (spec.admits q) .spec
  noKagemusha c s
  check (transparent (w.fam.privacy s.definition) w.fam.maintenance.height)
  usePolicy w s.definition [s,t] q
  noSora c s
  check (!c.sccpRoutes.contains s.account)
  check (!c.sccpRoutes.contains t.account)
  noFx c s
  noFx c t
  check (!c.vaults t.account)
  -- is_native_escrow_custody_asset resolves a global key once more on the WSV route.
  let source ← if s.scope == .global then Routing.resolve w.fam.routing w.ledger s else pure s
  if m == .funding then noNative c source else check (nativeEscrow c source)
  return (s,t)

def returnDelta (w : W) (s t : AssetKey) (q : Nat) : Except Err Delta := do
  check (s.definition == t.definition)
  if q != 0 then check ((← activeRecord w.fam.maintenance w.ledger s).all Controls.Record.outgoing)
  let sp ← lookup (w.ledger.spec s.definition)
  check (sp.admits q) .spec
  let before ← lookup (w.ledger.bal s)
  check (sp.admits before) .spec
  let after ← lookup (checkedSub before q) .arithmetic
  check (w.ledger.account t.account) .notFound
  let toBefore := if s == t then after else w.ledger.amount t
  check (sp.admits toBefore) .spec
  let toAfter ← lookup (checkedAdd toBefore q) .arithmetic
  check (sp.admits toAfter) .spec
  reserveFloor w.fam.custody w.ledger s (if s == t then toAfter else after)
  return ⟨before,after,toBefore,toAfter⟩

def plan (w : W) (mode : Mode) (s t : AssetKey) (q : Nat)
    (controls : Option Controls.Record × Option Controls.Record) : Except Err Plan := do
  let retail ← RetailDay.prepareUsage w.ledger w.fam.retail s t q none
  let _ ← lookup (w.ledger.spec s.definition)
  let d ← if mode == .payerReturn then returnDelta w s t q else
    delta w.fam.maintenance w.fam.custody w.ledger s t q
  let _ ← Uid.prepareMovements w.fam.uid w.fam.activity w.ledger (txTime w.fam) [⟨s,t,q,mode.activity⟩]
  moderation w.fam.custody s (if s == t then d.afterDestination else d.afterSource)
  return ⟨s,t,q,d,controls.1,controls.2,retail,mode.activity,none⟩

def prepare (m : Mode) (a : AccountId) (s t : AssetKey) (q : Nat) : Prog Numeric.State Plan := do
  let controls ← read (fun w => pre w m a s t q)
  let route ← read (fun w => keys w m s t q)
  settle route.1
  settle route.2
  read (fun w => plan w m route.1 route.2 q controls)

def Prepared (m : Mode) (a : AccountId) (s t : AssetKey) (q : Nat) (w v : W) (p : Plan) : Prop :=
  ∃ controls route n, pre w m a s t q = .ok controls ∧ keys w m s t q = .ok route ∧
    (settle route.1).run w = .ok ((),n) ∧ (settle route.2).run n = .ok ((),v) ∧
    plan v m route.1 route.2 q controls = .ok p

theorem prepare_ok {m a s t q w v p} :
    (prepare m a s t q).run w = .ok (p,v) ↔ Prepared m a s t q w v p := by
  isi_ok [prepare,Prepared,read_ok]
  grind

theorem prepare_within (m a s t q) : (prepare m a s t q).Within Effects.transfers := by
  unfold prepare; effects [read_within,settle_within Effects.transfers rfl rfl]

end Iroha.Isi.Custody.EscrowNumeric
