import Iroha.Isi.Finance.OracleMoney

/-! Dispute funding, mandatory penalties and the retained escrow legs. Dispute and
reward/penalty events repeat these records and amounts. -/

namespace Iroha.Isi.Finance.Oracle.Money

private theorem exUnit (p : Unit → Prop) : (∃ u, p u) ↔ p () :=
  ⟨fun ⟨(), h⟩ => h, fun h => ⟨(), h⟩⟩

structure OpenArgs where
  feed : String
  slot : UInt64
  request : Digest
  target : AccountId
  evidence : List Digest
  reason : String
  bond : Option Nat

def disputeGuards (s : State) (f : Feed) (x : OpenArgs) : Bool :=
  !x.evidence.isEmpty && (retained s.toState ⟨f.id,f.version,x.slot,x.request⟩).any (fun r =>
    latest s.toState f.id - x.slot.toNat ≤ f.disputeWindow.val.toNat &&
    match r.outcome with
    | .success _ es => es.any (fun e => e.provider == x.target)
    | .error _ => true)

def newDispute (c : Codec) (s : State) (a : AccountId) (x : OpenArgs) : Dispute :=
  { id := c.disputeId x.feed x.slot x.request a x.target, feed := x.feed, slot := x.slot,
    request := x.request, challenger := a, target := x.target, bond := x.bond.getD s.economics.defaultBond,
    evidence := x.evidence, reason := x.reason }

def storeDispute (s : State) (d : Dispute) : State := {s with disputes := put s.disputes d.id (some d)}

def fund (c : Codec) (e : Economics) (d : Dispute) : Prog State Unit :=
  (moveLeg c (.bond d.id) d.challenger (key d.challenger e.bondAsset) (key e.receiver e.bondAsset) d.bond).lift numLens

def Open.exec (c : Codec) (a : AccountId) (x : OpenArgs) : Prog State Unit := do
  let w ← view
  let f ← expect (w.fam.feeds x.feed) .notFound
  require (f.providers.contains x.target) .policy
  require (disputeGuards w.fam f x) .policy
  let d := newDispute c w.fam a x
  expectNone (w.fam.disputes d.id) .alreadyExists
  fund c w.fam.economics d
  modifyFam fun s => storeDispute s d

theorem Open.ok_iff (c a x w w') : (Open.exec c a x).run w = .ok ((),w') ↔
    ∃ f, w.fam.feeds x.feed = some f ∧ f.providers.contains x.target ∧ disputeGuards w.fam f x ∧
    let d := newDispute c w.fam a x
    w.fam.disputes d.id = none ∧ ∃ mid, (fund c w.fam.economics d).run w = .ok ((),mid) ∧
      w' = {mid with fam := storeDispute mid.fam d} := by isi_ok [Open.exec, exUnit]

theorem Open.within (c a x) : (Open.exec c a x).Within Effects.transfers := by
  unfold Open.exec fund; effects [Prog.Within.lift numLens, moveLeg_within]

theorem Open.conservation {c a x w w'} (h : (Open.exec c a x).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (within ..).supply_eq rfl rfl rfl h

theorem Open.authority {c a x w w'} (h : (Open.exec c a x).run w = .ok ((),w')) :
    ∃ d, w'.fam.disputes (c.disputeId x.feed x.slot x.request a x.target) = some d ∧
      d.challenger = a ∧ d.bond = x.bond.getD w.fam.economics.defaultBond := by
  obtain ⟨_, _, _, _, _, mid, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨newDispute c w.fam a x, by simp [storeDispute, newDispute],rfl,rfl⟩

theorem Open.permissionless (c a x w f)
    (feed : w.fam.feeds x.feed = some f) (target : f.providers.contains x.target)
    (anchor : disputeGuards w.fam f x)
    (fresh : w.fam.disputes (newDispute c w.fam a x).id = none)
    (paid : ∃ mid, (fund c w.fam.economics (newDispute c w.fam a x)).run w = .ok ((),mid)) :
    ∃ w', (Open.exec c a x).run w = .ok ((),w') := by
  obtain ⟨mid, hm⟩ := paid
  exact ⟨_, (ok_iff ..).2 ⟨f,feed,target,anchor,fresh,mid,hm,rfl⟩⟩

def escrow (c : Codec) (d : Dispute) (asset : AssetKey) (qty : Nat) : Prog State Unit := do
  let w ← view
  let live ← expect (w.fam.disputes d.id) .notFound
  require live.resolved.isNone .policy
  let e := w.fam.economics
  let src := key e.receiver e.bondAsset
  require ((asset == key live.challenger e.bondAsset && (qty == live.bond || qty == e.disputeReward))
    || (asset == key live.target e.bondAsset && qty == e.frivolous)) .policy
  (moveLeg c (.escrow d.id src asset qty) live.challenger src asset qty).lift numLens

def resolveLegs (c : Codec) (s : State) (f : Feed) (d : Dispute) (outcome : ResultKind) : Prog State Unit := do
  let e := s.economics
  let k : WindowKey := ⟨d.feed,f.version,d.slot,d.request⟩
  let challenger := key d.challenger e.bondAsset
  match outcome with
  | .upheld =>
    economicsLeg c k d.target .dispute e.outlier
    escrow c d challenger d.bond
    escrow c d challenger e.disputeReward
  | .reduced =>
    economicsLeg c k d.target .dispute e.error
    escrow c d challenger d.bond
  | .frivolous => escrow c d (key d.target e.bondAsset) e.frivolous

def resolvePerm : Perm := ⟨"CanResolveOracleDispute", []⟩

def Resolve.exec (outcome : ResultKind) (c : Codec) (a : AccountId) (id : UInt64) : Prog State Unit := do
  requirePerm a resolvePerm
  let w ← view
  let d ← expect (w.fam.disputes id) .notFound
  require d.resolved.isNone .policy
  let f ← expect (w.fam.feeds d.feed) .notFound
  resolveLegs c w.fam f d outcome
  modifyFam (fun s => storeDispute s {d with resolved := some outcome})

theorem Resolve.ok_iff (result c a id w w') : (Resolve.exec result c a id).run w = .ok ((),w') ↔
    w.authz.holds a resolvePerm ∧ ∃ d, w.fam.disputes id = some d ∧ d.resolved.isNone ∧
      ∃ f, w.fam.feeds d.feed = some f ∧ ∃ m, (resolveLegs c w.fam f d result).run w = .ok ((),m) ∧
        w' = {m with fam := storeDispute m.fam {d with resolved := some result}} := by isi_ok [Resolve.exec, exUnit]
theorem Resolve.within (result c a id) : (Resolve.exec result c a id).Within Effects.transfers := by
  have he (d t q) : (escrow c d t q).Within Effects.transfers := by
    unfold escrow; effects [Prog.Within.lift numLens, moveLeg_within]
  cases result <;> unfold Resolve.exec resolveLegs <;> effects [he, economicsLeg_within]
theorem Resolve.authority {r c a id w w'} (h : (Resolve.exec r c a id).run w = .ok ((),w')) :
    w.authz.holds a resolvePerm := ((ok_iff ..).1 h).1
theorem Resolve.conservation {r c a id w w'} (h : (Resolve.exec r c a id).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (within ..).supply_eq rfl rfl rfl h
theorem Resolve.once {r c a id w w'} (h : (Resolve.exec r c a id).run w = .ok ((),w'))
    (same : ∀ d, w.fam.disputes id = some d → d.id = id) (a' r' w'') :
    (Resolve.exec r' c a' id).run w' ≠ .ok ((),w'') := by
  obtain ⟨_, d, hd, _, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  intro h'
  obtain ⟨_, d', hrow, hp, _⟩ := (ok_iff ..).1 h'
  simp [storeDispute, put, same d hd] at hrow
  subst d'
  cases hp

/-- A nonzero reduced slash can meet the retained penalty amount check only when the two
configured prices agree. This is independent of balances and of the payer's availability. -/
theorem reduced_price_counterexample (c : Codec) (k : WindowKey) (a : AccountId) (w : World State)
    (positive : w.fam.economics.error ≠ 0)
    (different : w.fam.economics.error ≠ w.fam.economics.outlier) :
    (economicsLeg c k a .dispute w.fam.economics.error).run w = .error .policy := by
  simp [economicsLeg, positive, price, different]

isi "iroha.instruction.v1::oracle::OpenOracleDispute" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for OpenOracleDispute",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_provider_allowed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_dispute_anchors_to_history(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn retained_history_event<'world>(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn latest_retained_slot(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn derive_dispute_id(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_oracle_dispute_bond_transfer(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_numeric_asset_movement(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn canonical_numeric_movement_binding",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl NumericAssetMovementAuthorization {"]
  model := Open.exec
  characterization := [Open.ok_iff]
  effects := [Open.within]
  authority := [Open.authority, Open.permissionless]
  conservation := [Open.conservation]

def ResolveUpheld.exec := Resolve.exec .upheld
theorem ResolveUpheld.ok_iff (c a id w w') : (ResolveUpheld.exec c a id).run w = .ok ((),w') ↔
    w.authz.holds a resolvePerm ∧ ∃ d, w.fam.disputes id = some d ∧ d.resolved.isNone ∧
      ∃ f, w.fam.feeds d.feed = some f ∧ ∃ m, (resolveLegs c w.fam f d .upheld).run w = .ok ((),m) ∧
        w' = {m with fam := storeDispute m.fam {d with resolved := some .upheld}} := Resolve.ok_iff ..
theorem ResolveUpheld.within (c a id) : (ResolveUpheld.exec c a id).Within Effects.transfers := Resolve.within .upheld c a id
theorem ResolveUpheld.authority {c a id w w'} (h : (ResolveUpheld.exec c a id).run w = .ok ((),w')) :
    w.authz.holds a resolvePerm := Resolve.authority h
theorem ResolveUpheld.conservation {c a id w w'} (h : (ResolveUpheld.exec c a id).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := Resolve.conservation h
theorem ResolveUpheld.once {c a id w w'} (h : (ResolveUpheld.exec c a id).run w = .ok ((),w'))
    (same : ∀ d, w.fam.disputes id = some d → d.id = id) (a' r' w'') :
    (Resolve.exec r' c a' id).run w' ≠ .ok ((),w'') := Resolve.once h same a' r' w''

isi "iroha.instruction.v1::oracle::ResolveOracleDispute" / "Upheld" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for ResolveOracleDispute",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn resolve_upheld_dispute(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn move_from_escrow(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl DisputeAssets {",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl DisputeEconomics {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_oracle_numeric_movement(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn slash_provider(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn with_provider_stats_mut",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_numeric_asset_movement(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn canonical_numeric_movement_binding",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl NumericAssetMovementAuthorization {"]
  model := ResolveUpheld.exec
  characterization := [ResolveUpheld.ok_iff]
  effects := [ResolveUpheld.within]
  authority := [ResolveUpheld.authority]
  conservation := [ResolveUpheld.conservation]
  invariant := [ResolveUpheld.once]

def ResolveReduced.exec := Resolve.exec .reduced
theorem ResolveReduced.ok_iff (c a id w w') : (ResolveReduced.exec c a id).run w = .ok ((),w') ↔
    w.authz.holds a resolvePerm ∧ ∃ d, w.fam.disputes id = some d ∧ d.resolved.isNone ∧
      ∃ f, w.fam.feeds d.feed = some f ∧ ∃ m, (resolveLegs c w.fam f d .reduced).run w = .ok ((),m) ∧
        w' = {m with fam := storeDispute m.fam {d with resolved := some .reduced}} := Resolve.ok_iff ..
theorem ResolveReduced.within (c a id) : (ResolveReduced.exec c a id).Within Effects.transfers := Resolve.within .reduced c a id
theorem ResolveReduced.authority {c a id w w'} (h : (ResolveReduced.exec c a id).run w = .ok ((),w')) :
    w.authz.holds a resolvePerm := Resolve.authority h
theorem ResolveReduced.conservation {c a id w w'} (h : (ResolveReduced.exec c a id).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := Resolve.conservation h
theorem ResolveReduced.once {c a id w w'} (h : (ResolveReduced.exec c a id).run w = .ok ((),w'))
    (same : ∀ d, w.fam.disputes id = some d → d.id = id) (a' r' w'') :
    (Resolve.exec r' c a' id).run w' ≠ .ok ((),w'') := Resolve.once h same a' r' w''

/-- The complete reduced instruction has no successful successor when the separately
configured nonzero error penalty cannot pass the retained Dispute amount check. -/
theorem ResolveReduced.cannot_resolve_counterexample (c a id w w')
    (positive : w.fam.economics.error ≠ 0)
    (different : w.fam.economics.error ≠ w.fam.economics.outlier) :
    (ResolveReduced.exec c a id).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_,d,_,_,f,_,m,hm,_⟩ := (ok_iff ..).1 h
  unfold resolveLegs at hm
  obtain ⟨u, mid, hleg, _⟩ := bind_ok_iff.mp hm
  rw [reduced_price_counterexample c _ d.target w positive different] at hleg
  cases hleg

isi "iroha.instruction.v1::oracle::ResolveOracleDispute" / "Reduced" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for ResolveOracleDispute",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn resolve_reduced_dispute(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn move_from_escrow(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl DisputeAssets {",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl DisputeEconomics {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_oracle_numeric_movement(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn slash_provider(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn with_provider_stats_mut",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_numeric_asset_movement(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn canonical_numeric_movement_binding",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl NumericAssetMovementAuthorization {"]
  model := ResolveReduced.exec
  characterization := [ResolveReduced.ok_iff]
  effects := [ResolveReduced.within]
  authority := [ResolveReduced.authority]
  conservation := [ResolveReduced.conservation]
  invariant := [ResolveReduced.once]
  property := [ResolveReduced.cannot_resolve_counterexample]

def ResolveFrivolous.exec := Resolve.exec .frivolous
theorem ResolveFrivolous.ok_iff (c a id w w') : (ResolveFrivolous.exec c a id).run w = .ok ((),w') ↔
    w.authz.holds a resolvePerm ∧ ∃ d, w.fam.disputes id = some d ∧ d.resolved.isNone ∧
      ∃ f, w.fam.feeds d.feed = some f ∧ ∃ m, (resolveLegs c w.fam f d .frivolous).run w = .ok ((),m) ∧
        w' = {m with fam := storeDispute m.fam {d with resolved := some .frivolous}} := Resolve.ok_iff ..
theorem ResolveFrivolous.within (c a id) : (ResolveFrivolous.exec c a id).Within Effects.transfers := Resolve.within .frivolous c a id
theorem ResolveFrivolous.authority {c a id w w'} (h : (ResolveFrivolous.exec c a id).run w = .ok ((),w')) :
    w.authz.holds a resolvePerm := Resolve.authority h
theorem ResolveFrivolous.conservation {c a id w w'} (h : (ResolveFrivolous.exec c a id).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := Resolve.conservation h
theorem ResolveFrivolous.once {c a id w w'} (h : (ResolveFrivolous.exec c a id).run w = .ok ((),w'))
    (same : ∀ d, w.fam.disputes id = some d → d.id = id) (a' r' w'') :
    (Resolve.exec r' c a' id).run w' ≠ .ok ((),w'') := Resolve.once h same a' r' w''

isi "iroha.instruction.v1::oracle::ResolveOracleDispute" / "Frivolous" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for ResolveOracleDispute",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn resolve_frivolous_dispute(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn move_from_escrow(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl DisputeAssets {",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl DisputeEconomics {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_oracle_numeric_movement(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_numeric_asset_movement(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn canonical_numeric_movement_binding",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl NumericAssetMovementAuthorization {"]
  model := ResolveFrivolous.exec
  characterization := [ResolveFrivolous.ok_iff]
  effects := [ResolveFrivolous.within]
  authority := [ResolveFrivolous.authority]
  conservation := [ResolveFrivolous.conservation]
  invariant := [ResolveFrivolous.once]

end Iroha.Isi.Finance.Oracle.Money
