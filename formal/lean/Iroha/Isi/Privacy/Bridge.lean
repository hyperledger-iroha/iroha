import Iroha.Isi.Privacy.Reserve
import Iroha.Isi.Asset.NumericApply

/-! Numeric public legs of the Orchard and private-IVM bridges. Asset, maintenance, UID,
retail and transcript tables are projected by the existing numeric family; the privacy custody
rows use the same exact asset key as the corresponding transparent balance. -/
namespace Iroha.Isi.Privacy.Bridge
open Iroha.Isi.Asset
abbrev T := Reserve.Transfer

structure State where
  asset : Numeric.State
  reserve : Reserve.State
  route : Pools.Route
  /-- Canonical binding bytes, including owner, statement, both exact legs and amount. -/
  encode : Nat → T → Option (List UInt8)
  /-- Canonical hashing of protocol tag, binding, signer and transfer legs for the fallback id. -/
  identity : AccountId → T → List UInt8 → Option Nat

def assetLens : Lens State Numeric.State where
  get := State.asset
  put s v := {s with asset := v}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def reserveLens : Lens State Reserve.State where
  get := State.reserve
  put s v := {s with reserve := v}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def compose (l : Lens α β) (r : Lens β γ) : Lens α γ where
  get a := r.get (l.get a)
  put a c := l.put a (r.put (l.get a) c)
  get_put := by intros; simp [l.get_put,r.get_put]
  put_put := by intros; simp [l.get_put,l.put_put,r.put_put]
  put_get := by intros; simp [l.put_get,r.put_get]

def assetWorld (w : World State) : Numeric.W := ⟨w.ledger,w.authz,w.fam.asset⟩

def owner (s : Reserve.State) (hash : AssetKey → Option Nat) (k : AssetKey) : Except Err (Option Pools.Owner) := do
  let d ← lookup (hash k) .malformed
  let found :=  [Protocol.ironwood, .orchard, .ivm].filterMap fun p => (s.rows (p,d)).map (p,·)
  check (found.all fun (p,r) => Reserve.Owner.valid r.owner && r.asset == k && r.owner.group.protocol == p)
  match found with
  | [] => return none
  | [(_,r)] => return some r.owner
  | _ => throw .policy

def source (s : State) (hash : AssetKey → Option Nat) (t : T) : Except Err Unit := do
  let who ← owner s.reserve hash t.fromKey
  check (who == (if t.direction = .withdraw then some t.owner else none))

def setup (w : World State) (hash : AssetKey → Option Nat) (signer : AccountId) (digest : Nat)
    (t : T) : Except Err (List UInt8 × Option Controls.Record × Option Controls.Record) := do
  let s := w.fam.asset
  check ((← owner w.fam.reserve hash t.reserve) == some t.owner)
  check (w.fam.route.admits t.reserve)
  check (t.fromKey.definition == t.toKey.definition && t.fromKey.scope == t.toKey.scope &&
    t.fromKey.account != t.toKey.account && signer ==
      (if t.direction = .deposit then t.fromKey.account else t.toKey.account))
  let encoding ← lookup (w.fam.encode digest t) .malformed
  check (s.custody.bonds t.fromKey.definition).isNone
  let _ ← Routing.resolve s.routing w.ledger t.fromKey
  check (t.amount != 0)
  let hint := match t.fromKey.scope with | .global => none | .dataspace d => some d
  let _ ← Routing.resolve s.routing w.ledger t.fromKey hint
  source w.fam hash t
  let old ← Numeric.activeRecord s.maintenance w.ledger t.fromKey
  let next ← Numeric.outbound s.maintenance.controls.now t.amount old
  check (w.ledger.account t.toKey.account) .notFound
  check (w.fam.route.admits t.fromKey)
  let _ ← Routing.resolve s.routing w.ledger t.fromKey hint
  let _ ← Routing.resolve s.routing w.ledger t.toKey hint
  let spec ← lookup (w.ledger.spec t.fromKey.definition)
  Uid.activeBeneficial s.uid t.fromKey
  Uid.activeBeneficial s.uid t.toKey
  source w.fam hash t
  check (s.custody.games t.toKey.account).isNone
  check (spec.admits t.amount) .spec
  Numeric.noKagemusha s.custody t.fromKey
  check (Numeric.transparent (s.privacy t.fromKey.definition) s.maintenance.height)
  Numeric.usePolicy (assetWorld w) t.fromKey.definition [t.fromKey,t.toKey] t.amount
  Numeric.noSora s.custody t.fromKey
  check (!s.custody.sccpRoutes.contains t.fromKey.account && !s.custody.sccpRoutes.contains t.toKey.account)
  Numeric.noFx s.custody t.fromKey
  Numeric.noFx s.custody t.toKey
  check (!s.custody.vaults t.toKey.account)
  Numeric.noNative s.custody t.fromKey
  return (encoding,old,next)

def read (f : World State → Except Err α) : Prog State α := .view fun w => readResult (f w)

def prepare (hash : AssetKey → Option Nat) (a : AccountId) (d : Nat) (t : T) :
    Prog State (Numeric.Plan × Nat) := do
  let (b,controls) ← read fun w => setup w hash a d t
  (Numeric.settle t.fromKey).lift assetLens
  (Numeric.settle t.toKey).lift assetLens
  let p ← read fun w => Numeric.finishPrepare (assetWorld w) t.fromKey t.toKey t.amount controls .payment none
  let id ← read fun w => do
    check (!b.isEmpty)
    lookup (w.fam.asset.callHash.orElse fun _ => w.fam.identity a t b) .malformed
  return (p,id)

def localChecks (w : World State) (p : Numeric.Plan) : Except Err (List Uid.Usage) := do
  let s := w.fam.asset
  Uid.activeBeneficial s.uid p.source
  Uid.activeBeneficial s.uid p.destination
  let rows ← Uid.prepareMovements s.uid s.activity w.ledger s.maintenance.now
    [⟨p.source,p.destination,p.amount,p.activity⟩]
  Numeric.reserveFloor s.custody w.ledger p.source p.delta.afterSource
  Numeric.assignable w.ledger p.source p.delta.afterSource
  Numeric.assignable w.ledger p.destination p.delta.afterDestination
  return rows

def persist (p : Numeric.Plan) : Prog Numeric.State Unit := Numeric.persistPlan p

def observePayment (t : T) (p : Numeric.Plan) : Prog State Unit :=
  if t.direction == .deposit then (Numeric.recordPayment p).lift assetLens else pure ()

def consume (hash : AssetKey → Option Nat) (t : T) (p : Numeric.Plan) : Prog State Unit := do
  let _ ← read (fun w => Numeric.current (assetWorld w) p)
  observePayment t p
  (Numeric.settle p.source).lift assetLens
  (Numeric.settle p.destination).lift assetLens
  let _ ← read (fun w => source w.fam hash t)
  let w ← view
  require (Numeric.aligned w.ledger p) .policy
  checkAll (Reserve.checks hash t ⟨w.ledger,w.authz,w.fam.reserve⟩)
  let rows ← read (fun v => localChecks v p)
  move p.source p.destination p.amount
  modifyFam fun s => {s with asset := Numeric.applyIndices w.ledger p rows s.asset,
                             reserve := Reserve.after hash t s.reserve}
  (Numeric.observe p.source).lift assetLens
  (Numeric.observe p.destination).lift assetLens
  (persist p).lift assetLens

def body (hash : AssetKey → Option Nat) (a : AccountId) (t : T) (p : Numeric.Plan) (id : Nat) :=
  Transcript.wrap (compose assetLens Numeric.transcriptLens) (compose assetLens Numeric.maintenanceLens)
    a id [p.toTranscript] (consume hash t p)

def exec (hash : AssetKey → Option Nat) (a : AccountId) (d : Nat) (t : T) : Prog State Unit := do
  let (p,id) ← prepare hash a d t
  body hash a t p id

theorem success (hash a d t) (w w' : World State) : (exec hash a d t).run w = .ok ((),w') ↔
    ∃ p id mid, (prepare hash a d t).run w = .ok ((p,id),mid) ∧
    Transcript.Wrapped (compose assetLens Numeric.transcriptLens) (compose assetLens Numeric.maintenanceLens)
      a id [p.toTranscript] (consume hash t p) mid () w' := by
  unfold exec
  rw [bind_ok_iff]
  constructor
  · rintro ⟨⟨p,id⟩,mid,h₁,h₂⟩
    exact ⟨p,id,mid,h₁,(Transcript.wrap_ok ..).mp h₂⟩
  · rintro ⟨p,id,mid,h₁,h₂⟩
    exact ⟨(p,id),mid,h₁,(Transcript.wrap_ok ..).mpr h₂⟩

theorem withinRead (f : World State → Except Err α) : (read f).Within Effects.transfers :=
  fun _ => readResult_within _ _

theorem withinSettle (k : AssetKey) : ((Numeric.settle k).lift assetLens).Within Effects.transfers :=
  .lift _ (Numeric.settle_within _ rfl rfl k)

theorem withinPersist (p : Numeric.Plan) : ((persist p).lift assetLens).Within Effects.transfers := by
  apply Prog.Within.lift
  unfold persist Numeric.persistPlan
  cases p.controlAfter <;> cases p.retail <;>
    first | exact Prog.Within.bind (Prog.Within.pure _) (fun _ => Prog.Within.pure _)
          | exact Prog.Within.bind (Prog.Within.pure _) (fun _ => Numeric.mutate_within _ rfl _)
          | exact Prog.Within.bind (Numeric.updateControl_within _ rfl rfl _ _) (fun _ => Prog.Within.pure _)
          | exact Prog.Within.bind (Numeric.updateControl_within _ rfl rfl _ _) (fun _ => Numeric.mutate_within _ rfl _)

theorem withinPrepare (hash a d t) : (prepare hash a d t).Within Effects.transfers := by
  unfold prepare
  effects [withinRead,withinSettle]

theorem withinConsume (hash t p) : (consume hash t p).Within Effects.transfers := by
  have payment : ((Numeric.recordPayment p).lift assetLens).Within Effects.transfers :=
    .lift _ (Numeric.mutate_within _ rfl _)
  have obs (k : AssetKey) : ((Numeric.observe k).lift assetLens).Within Effects.transfers :=
    .lift _ (Numeric.observe_within _ rfl k)
  have conditional : (observePayment t p).Within Effects.transfers := by
    unfold observePayment
    split <;> first | exact payment | exact Prog.Within.pure _
  unfold consume
  effects [withinRead,withinSettle,conditional,obs,withinPersist,checkAll_within]

theorem effects_bounded (hash a d t) : (exec hash a d t).Within Effects.transfers := by
  unfold exec body
  exact Prog.Within.bind (withinPrepare hash a d t) fun ⟨p,_⟩ =>
    Transcript.wrap_within _ _ _ _ _ _ _ rfl (withinConsume hash t p)

theorem conservation {hash : AssetKey → Option Nat} (h : (exec hash a d t).run w = .ok ((),w')) : w'.ledger.supply = w.ledger.supply :=
  (effects_bounded hash a d t).supply_eq rfl rfl rfl h

end Iroha.Isi.Privacy.Bridge
