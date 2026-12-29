import Iroha.Isi.Asset.NumericState

/-! Ordered preparation of one ambient transfer. For a user debit, `a` is the debit
principal. A typed caller first checks the current-scope key outside the plan. A direct
batch leg first checks it inside. This model evaluates pure predicates, so it can repeat
an already successful lookup. It checks the hinted key before admission and the final
key in the world produced by admission. Rust reuses a successful check on an unchanged
key in a read-only phase. The model abstracts those cached reads and their cost. -/
namespace Iroha.Isi.Asset.Numeric

def preAdmission (w : W) (a : AccountId) (src : AssetKey) (q : Nat) (user : Bool) :
    Except Err (Option Controls.Record × Option Controls.Record) := do
  check (q != 0)
  check (bondMovable (w.fam.custody.bonds src.definition) (txTime w.fam))
  Routing.authoritative w.fam.routing w.ledger src.definition
  if user then
    let source ← Routing.resolve w.fam.routing w.ledger src
    check (sourceAuthority w a source) .unauthorized
  let hint ← Routing.sourceHint w.fam.routing w.ledger src
  let canonical ← Routing.resolve w.fam.routing w.ledger src hint
  noPrivate w canonical
  if user then check (sourceAuthority w a canonical) .unauthorized
  let before ← activeRecord w.fam.maintenance w.ledger src
  let after ← outbound w.fam.maintenance.controls.now q before
  return (before,after)

def checkMovement (w : W) (src dst : AssetKey) (q : Nat) : Except Err (AssetKey × AssetKey) := do
  let (s,t) ← Routing.transferKeys w.fam.routing w.ledger src dst
  let sp ← lookup (w.ledger.spec s.definition)
  check (s.definition == t.definition)
  Uid.activeBeneficial w.fam.uid s
  Uid.activeBeneficial w.fam.uid t
  noPrivate w s
  let c := w.fam.custody
  check (c.games t.account).isNone
  check (sp.admits q) .spec
  noKagemusha c s
  check (transparent (w.fam.privacy s.definition) w.fam.maintenance.height)
  usePolicy w s.definition [s,t] q
  noSora c s
  check (!c.sccpRoutes.contains s.account)
  check (!c.sccpRoutes.contains t.account)
  noFx c s
  noFx c t
  check (!c.vaults t.account)
  noNative c s
  return (s,t)

/-- The post-admission checks must authorize the very key passed to settlement.
Protocol callers retain their own authority checks. -/
def routedMovement (w : W) (a : AccountId) (src dst : AssetKey) (q : Nat) (user : Bool) :
    Except Err (AssetKey × AssetKey) := do
  let keys ← checkMovement w src dst q
  if user then check (sourceAuthority w a keys.1) .unauthorized
  return keys

theorem routedMovement_ok (w a src dst q user keys) :
    routedMovement w a src dst q user = .ok keys ↔
      checkMovement w src dst q = .ok keys ∧ (user = true → sourceAuthority w a keys.1 = true) := by
  cases h : checkMovement w src dst q with
  | error e => simp [routedMovement,h,Bind.bind,Except.bind]
  | ok pair =>
    cases user <;> cases ha : sourceAuthority w a pair.1 <;>
      simp [routedMovement,h,ha,check,Bind.bind,Except.bind,Pure.pure,Except.pure] <;> grind

def finishPrepare (w : W) (s t : AssetKey) (amount : Nat)
    (controls : Option Controls.Record × Option Controls.Record)
    (activity : Uid.Activity) (purpose : Option RetailDay.Purpose) : Except Err Plan := do
  let usage ← RetailDay.prepareUsage w.ledger w.fam.retail s t amount purpose
  let _ ← lookup (w.ledger.spec s.definition)
  let d ← delta w.fam.maintenance w.fam.custody w.ledger s t amount
  let _ ← Uid.prepareMovements w.fam.uid w.fam.activity w.ledger (txTime w.fam) [⟨s,t,amount,activity⟩]
  moderation w.fam.custody s (if s == t then d.afterDestination else d.afterSource)
  return ⟨s,t,amount,d,controls.1,controls.2,usage,activity,purpose⟩

def prepare (a : AccountId) (src dst : AssetKey) (q : Nat) (user : Bool)
    (receive : Prog State Unit) (act : Uid.Activity) (purpose : Option RetailDay.Purpose) :
    Prog State Plan := do
  let control ← read (fun w => preAdmission w a src q user)
  receive
  let keys ← read (fun w => routedMovement w a src dst q user)
  settle keys.1
  settle keys.2
  read (fun w => finishPrepare w keys.1 keys.2 q control act purpose)

def existing (a : AccountId) : Prog State Unit := read fun w => check (w.ledger.account a) .notFound

def resolvedOwner (w : W) (a : AccountId) (k : AssetKey) : Except Err AssetKey := do
  let s ← Routing.resolve w.fam.routing w.ledger k
  check (sourceAuthority w a s) .unauthorized
  return s

theorem prepare_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true)
    (a s t q b receive act purpose) (hr : receive.Within c) :
    (prepare a s t q b receive act purpose).Within c := by
  unfold prepare
  effects [read_within, hr, settle_within c hf hm]

/-- The successor of preparation includes admission and both maintenance settlements. -/
def Prepared (a : AccountId) (s t : AssetKey) (q : Nat) (b : Bool) (receive : Prog State Unit)
    (act : Uid.Activity) (purpose : Option RetailDay.Purpose) (w : W) (p : Plan) (v : W) : Prop :=
  ∃ controls m keys n, preAdmission w a s q b = .ok controls ∧ receive.run w = .ok ((),m) ∧
    routedMovement m a s t q b = .ok keys ∧ (settle keys.1).run m = .ok ((),n) ∧
    (settle keys.2).run n = .ok ((),v) ∧ finishPrepare v keys.1 keys.2 q controls act purpose = .ok p

theorem prepare_ok (a s t q b receive act purpose w p v) :
    (prepare a s t q b receive act purpose).run w = .ok (p,v) ↔
    Prepared a s t q b receive act purpose w p v := by
  isi_ok [prepare, read_ok, Prepared]
  grind

end Iroha.Isi.Asset.Numeric
