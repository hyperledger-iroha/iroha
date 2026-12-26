import Iroha.Isi.Asset.FiRegistry

/-! One-use initialization of an asset escrow completeness anchor. The instruction's scan
callback always succeeds. Every native record is counted in the scan bound, including terminal
records and records for other definitions. -/
namespace Iroha.Isi.Asset.Fi

def anchorFor (k : ScopeKey) (s : State) : Anchor :=
  ⟨k.1,k.2,1,(s.escrows.filter (fun e => e.asset == k.1)).length⟩

def anchorWrite (k : ScopeKey) (s : State) : State :=
  {s with anchors := update s.anchors k (some (writeRow s.anchorSize (anchorFor k s)))}

def anchorChecks (a : AccountId) (k : ScopeKey) (rev : Nat) (w : World State) : Checks :=
  let s := w.fam
  let old := s.anchors k
  [((w.ledger.spec k.1).isSome,.notFound),
   (s.owner k.1 == a,.policy),
   (s.incarnation k.1 == some k.2,.policy), (rev == 0,.policy),
   (s.scopeKeyEncodes k,.policy),
   (validRow old (fun r => r.asset == k.1 && r.incarnation == k.2 && r.rev != 0),.policy),
   (old.isNone,.policy), (s.escrows.length ≤ 65536,.policy),
   (s.escrows.all (fun e => e.id == e.key),.policy),
   ((s.anchorSize (anchorFor k s)).isSome,.policy)]

/-- Once the scan limit holds, the native checked 64-bit row count cannot overflow. -/
theorem anchor_count_fits {s : State} (k) (h : s.escrows.length ≤ 65536) :
    (anchorFor k s).count < 2^64 := by
  have := List.length_filter_le (fun (e : Escrow) => e.asset == k.1) s.escrows
  change (s.escrows.filter _).length < 2^64
  omega

def initializeScope (a : AccountId) (k : ScopeKey) (rev : Nat) :=
  install (anchorChecks a k rev) (anchorWrite k)

theorem initialize_ok (a k n) (w w' : World State) :
    (initializeScope a k n).run w = .ok ((),w') ↔
      passed (anchorChecks a k n w) = true ∧ w' = {w with fam := anchorWrite k w.fam} :=
  install_ok _ _ _ _

theorem initialize_within (a k n) : (initializeScope a k n).Within Effects.tables := install_within _ _

theorem initialize_authority {a k n w w'} (h : (initializeScope a k n).run w = .ok ((),w')) :
    w.fam.owner k.1 = a := by
  have g := ((initialize_ok _ _ _ _ _).1 h).1
  simp [passed, anchorChecks] at g
  exact g.2.1

theorem initialize_count {a k n w w'} (h : (initializeScope a k n).run w = .ok ((),w')) :
    value (w'.fam.anchors k) = some ⟨k.1,k.2,1,(w.fam.escrows.filter (fun e => e.asset == k.1)).length⟩ := by
  obtain ⟨_,rfl⟩ := (initialize_ok _ _ _ _ _).1 h
  simp [anchorWrite, update, writeRow, value, anchorFor]

theorem initialize_once {a k n w w'} (h : (initializeScope a k n).run w = .ok ((),w')) (b m w'') :
    (initializeScope b k m).run w' ≠ .ok ((),w'') := by
  obtain ⟨_,rfl⟩ := (initialize_ok _ _ _ _ _).1 h
  rw [Ne, initialize_ok]
  simp [passed, anchorChecks, anchorWrite, update]

isi "iroha.asset.escrow.read_scope.initialize.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_escrow_scope.rs::impl Execute for InitializeAssetEscrowReadScopeV1",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn initialize(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::fn read_scope(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::fn incarnation(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::fn require_owner(",
    "crates/iroha_data_model/src/escrow/scoped.rs::pub fn scope_key("]
  model := initializeScope
  characterization := [initialize_ok]
  effects := [initialize_within]
  authority := [initialize_authority]
  invariant := [initialize_count, initialize_once]

/-- The registry and escrow-anchor writers. Assertions are identities on these tables. -/
inductive RegistryStep : World State → World State → Prop where
  | fi (a v) (h : (setFi a v).run w = .ok ((),w')) : RegistryStep w w'
  | att (a v) (h : (setAtt a v).run w = .ok ((),w')) : RegistryStep w w'
  | link (a v n) (h : (setLink a v n).run w = .ok ((),w')) : RegistryStep w w'
  | anchor (a k n) (h : (initializeScope a k n).run w = .ok ((),w')) : RegistryStep w w'
  | read (w) : RegistryStep w w

inductive RegistryReachable (initial : World State) : World State → Prop where
  | start : RegistryReachable initial initial
  | step : RegistryReachable initial w → RegistryStep w w' → RegistryReachable initial w'

/-- Once initialized, no sequence of FI registry commands can replace a recorded count. -/
theorem reachable_anchor {w w' : World State} {k frame} (h : RegistryReachable w w')
    (initial : w.fam.anchors k = some frame) : w'.fam.anchors k = some frame := by
  induction h with
  | start => exact initial
  | step prior cmd ih =>
    cases cmd with
    | fi a v h => obtain ⟨_,rfl⟩ := (setFi_ok _ _ _ _).1 h; exact ih
    | att a v h => obtain ⟨_,rfl⟩ := (setAtt_ok _ _ _ _).1 h; exact ih
    | link a v n h => obtain ⟨_,rfl⟩ := (setLink_ok _ _ _ _ _).1 h; exact ih
    | anchor a key n h =>
      obtain ⟨g,rfl⟩ := (initialize_ok _ _ _ _ _).1 h
      by_cases eq : k = key
      · subst key
        simp [passed, anchorChecks, ih] at g
      · simpa [anchorWrite,update,eq] using ih
    | read => exact ih

end Iroha.Isi.Asset.Fi
