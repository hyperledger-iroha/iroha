import Iroha.Isi.Finance.StakingUnbond

/-! Exact staking movements reuse the asset family's admitted transfer kernel. A retained
withdrawal skips the user's outbound control, while a slash skips both availability controls.
Both still check the additive reserve floor, retail usage, UID and transfer transcript. -/
namespace Iroha.Isi.Finance.Staking
open Iroha.Isi.Asset

def numericLens : Lens State Numeric.State where
  get := State.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

inductive Leg where | deposit | withdrawal | slash deriving DecidableEq, Inhabited

def Leg.tag : Leg → Nat | .deposit => 0 | .withdrawal => 1 | .slash => 2

def protocolKeys (w : Numeric.W) (src dst : AssetKey) (q : Nat) : Except Err (AssetKey × AssetKey) := do
  let (s,t) ← Routing.transferKeys w.fam.routing w.ledger src dst
  let sp ← get (w.ledger.spec s.definition)
  check (s.definition == t.definition)
  Uid.activeBeneficial w.fam.uid s
  Uid.activeBeneficial w.fam.uid t
  Numeric.noPrivate w s
  check (w.fam.custody.games t.account).isNone
  check (sp.admits q) .spec
  Numeric.noKagemusha w.fam.custody s
  return (s,t)

def retainedDelta (w : Numeric.W) (leg : Leg) (s t : AssetKey) (q : Nat) :
    Except Err Numeric.Delta := do
  check (s.definition == t.definition)
  if q != 0 && leg != .slash then
    check ((← Numeric.activeRecord w.fam.maintenance w.ledger t).all Controls.Record.incoming)
  let spec ← get (w.ledger.spec s.definition)
  check (spec.admits q) .spec
  let b ← get (w.ledger.bal s)
  check (spec.admits b) .spec
  let b' ← subQuantity b q
  check (w.ledger.account t.account) .notFound
  let c := if s == t then b' else w.ledger.amount t
  check (spec.admits c) .spec
  let c' ← addQuantity c q
  check (spec.admits c') .spec
  Numeric.reserveFloor w.fam.custody w.ledger s (if s == t then c' else b')
  if leg != .slash then Numeric.holding w.fam.maintenance w.ledger t c'
  return ⟨b,b',c,c'⟩

def prepareRetained (leg : Leg) (src dst : AssetKey) (q : Nat) : Prog Numeric.State Numeric.Plan := do
  let _ ← Numeric.read fun w => do
    check (q > 0)
    check (Numeric.bondMovable (w.fam.custody.bonds src.definition) (Numeric.txTime w.fam))
    Routing.authoritative w.fam.routing w.ledger src.definition
    let hint ← Routing.sourceHint w.fam.routing w.ledger src
    let k ← Routing.resolve w.fam.routing w.ledger src hint
    Numeric.noPrivate w k
  Numeric.existing dst.account
  let (s,t) ← Numeric.read fun w => if leg == .slash then protocolKeys w src dst q
    else Numeric.checkMovement w src dst q
  Numeric.settle s
  Numeric.settle t
  Numeric.read fun w => do
    let usage ← RetailDay.prepareUsage w.ledger w.fam.retail s t q none
    let _ ← get (w.ledger.spec s.definition)
    let d ← retainedDelta w leg s t q
    let _ ← Uid.prepareMovements w.fam.uid w.fam.activity w.ledger (Numeric.txTime w.fam) [⟨s,t,q,.payment⟩]
    Numeric.moderation w.fam.custody s (if s == t then d.afterDestination else d.afterSource)
    return ⟨s,t,q,d,none,none,usage,.payment,none⟩

def applyRetained (p : Numeric.Plan) : Prog Numeric.State Unit := do
  let _ ← Numeric.read fun w => do
    let b ← get (w.ledger.bal p.source)
    check (b == p.delta.beforeSource)
    if p.source != p.destination then check (w.ledger.amount p.destination == p.delta.beforeDestination)
    check ((← RetailDay.prepareUsage w.ledger w.fam.retail p.source p.destination p.amount none) == p.retail)
  Numeric.settle p.source
  Numeric.settle p.destination
  Numeric.principal p
  if let some u := p.retail then Numeric.putRetail u

def measure (p : Numeric.Plan) (a : AccountId) (call : Nat) (leg : Leg) :=
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a call [p.toTranscript]
    (if leg == .deposit then Numeric.applyPlan p false else applyRetained p)

def prepare (leg : Leg) (_a : AccountId) (src dst : AssetKey) (q : Nat) (genesis : Bool) :
    Prog State Numeric.Plan := do
  let w ← view
  let n := w.fam.numeric
  require (n.custody.bonds src.definition).isNone .policy
  let k ← readResult (Routing.resolve n.routing w.ledger src)
  if leg == .deposit then
    if genesis then require (w.fam.genesis && w.fam.emptyBlockHashes && src.account == k.account) .unauthorized
    else require (Numeric.sourceAuthority ⟨w.ledger,w.authz,n⟩ src.account k) .unauthorized
  (if leg == .deposit then
    -- The source owner carries the debit. The transcript can have a different signer.
    Numeric.prepare src.account src dst q (!genesis) (Numeric.existing dst.account) .payment none
   else prepareRetained leg src dst q).lift numericLens

def heldChange (s : State) (key : VKey) (asset : AssetKey) (q : Nat) (credit : Bool) :
    Except Err (Nat × Nat) := do
  check (q != 0)
  let prev := s.custody key
  check (prev.all (·.1 == asset))
  let reserve := s.numeric.custody.stake asset
  let held := (prev.map Prod.snd).getD 0
  let r := reserve.getD 0
  check (r >= held && prev.all (·.2 != 0) && reserve.all (· != 0) && (credit || prev.isSome))
  let op := if credit then addQuantity else subQuantity
  return (← op held q, ← op r q)

def setHeld (s : State) (key : VKey) (asset : AssetKey) (held reserved : Nat) : State :=
  let c := s.numeric.custody
  let c := {c with stake := replace c.stake asset (if reserved == 0 then none else some reserved)}
  {s with custody := replace s.custody key (if held == 0 then none else some (asset,held))
          numeric := {s.numeric with custody := c}}

def takeMovement (leg : Leg) (a : AccountId) (binding : List UInt8) (p : Numeric.Plan) : Prog State Unit := do
  let w ← view
  require (!binding.isEmpty) .malformed
  let call ← expect (w.fam.numeric.callHash.orElse fun _ =>
    w.fam.directTransferHash leg.tag binding a p.source p.destination p.amount) .malformed
  (measure p a call leg).lift numericLens

/-- Recheck the capability against the retained source, destination and request just before moving. -/
def authorizeMovement (s : State) (l : Ledger) (leg : Leg) (a : AccountId) (key : VKey)
    (src dst : AssetKey) (q : Nat) (details : List Nat) : Except Err Unit := do
  match leg, details with
  | .deposit, [staker] => check (src.account.id == staker)
  | .withdrawal, [staker,id] =>
    check (a.id == staker || operatorRefund s a (key.1,key.2,⟨staker⟩))
    let pinned ← retained s l key
    check (src == pinned && dst == {pinned with account := ⟨staker⟩})
    let sh ← get (s.shares.lookup (key.1,key.2,⟨staker⟩))
    let u ← get (sh.pending.lookup id)
    check (u.amount == q && u.releaseAt <= s.nowMs)
  | .slash, [_,exposed] =>
    let _ ← get (s.validators.lookup key)
    check (q <= exposed)
    let (pinned,n) ← get (s.custody key)
    check (n > 0)
    let m ← s.monetary.read
    check (src == pinned && dst == {pinned with account := m.sink})
  | _,_ => throw .malformed

/-- Framed tuple fields retain the placement of the staker, request or slash id. -/
def movementPayload (leg : Leg) (key : VKey) (src dst : AssetKey) (q : Nat) (details : List Nat) :=
  let assets := Numeric.tokenKey src ++ Numeric.tokenKey dst ++ [q]
  [key.1,key.2.id] ++ (match leg,details with
    | .slash,[id,exposed] => id::(assets ++ [exposed])
    | _,xs => xs ++ assets)

def transfer (leg : Leg) (a : AccountId) (key : VKey) (src dst : AssetKey) (q : Nat)
    (details : List Nat) (genesis := false) : Prog State Unit := do
  let w ← view
  let _ ← readResult (authorizeMovement w.fam w.ledger leg a key src dst q details)
  let binding ← expect (w.fam.transferBinding leg.tag (movementPayload leg key src dst q details)) .malformed
  if leg == .deposit then
    let p ← prepare leg a src dst q genesis
    let m ← view
    let (held,r) ← readResult (heldChange m.fam key p.destination q true)
    let changed := setHeld m.fam key p.destination held r
    let _ ← readResult (Numeric.reserveFloor changed.numeric.custody m.ledger p.destination p.delta.afterDestination)
    takeMovement leg a binding p
    modifyFam fun s => setHeld s key p.destination held r
  else
    let (held,r) ← readResult (heldChange w.fam key src q false)
    setFam (setHeld w.fam key src held r)
    let p ← prepare leg a src dst q false
    takeMovement leg a binding p

theorem prepareRetained_within (leg s t q) : (prepareRetained leg s t q).Within Effects.transfers := by
  unfold prepareRetained Numeric.existing
  effects [Numeric.read_within, Numeric.settle_within Effects.transfers rfl rfl]

theorem applyRetained_within (p) : (applyRetained p).Within Effects.transfers := by
  unfold applyRetained Numeric.putRetail
  effects [Numeric.read_within, Numeric.settle_within Effects.transfers rfl rfl,
    Numeric.principal_within Effects.transfers rfl rfl, Numeric.mutate_within Effects.transfers rfl]

theorem prepare_within (leg a s t q g) : (prepare leg a s t q g).Within Effects.transfers := by
  have hd : (Numeric.prepare s.account s t q (!g) (Numeric.existing t.account) .payment none).Within Effects.transfers :=
    Numeric.prepare_within _ rfl rfl _ _ _ _ _ _ _ _ (Numeric.read_within _ _)
  unfold prepare
  effects [readResult_within, Prog.Within.lift numericLens, hd, prepareRetained_within]

theorem take_within (leg a b p) : (takeMovement leg a b p).Within Effects.transfers := by
  unfold takeMovement measure
  effects [Prog.Within.lift numericLens, Transcript.wrap_within _ _ _ _ _ _ Effects.transfers rfl,
    Numeric.effects_apply Effects.transfers rfl rfl, applyRetained_within]

theorem transfer_within (leg a k s t q ds g) :
    (transfer leg a k s t q ds g).Within Effects.transfers := by
  unfold transfer
  effects [readResult_within, prepare_within, take_within]

end Iroha.Isi.Finance.Staking
