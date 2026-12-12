import Iroha.Isi.Finance.DefiState

/-! # Catalog proofs for metadata-backed DeFi operations -/

namespace Iroha.Isi.Finance.Defi

/-- Any authority can own an account in this ledger. All needed definitions and lots exist and
the account metadata table starts empty. The codec is arbitrary. -/
private def initialFor (codec : Codec) : World State :=
  ⟨⟨fun _ => some ⟨none⟩, fun _ => none, fun _ => 0, fun _ => true⟩,
   ⟨fun _ => [], fun _ => [], fun _ => none⟩,
   ⟨fun _ _ => none, fun _ => true, none, codec⟩⟩

private theorem write_initial (codec : Codec) (r : Write) : writable (initialFor codec) r :=
  ⟨Nat.le_of_lt_succ (codec.encodedBytes r.doc).isLt, rfl⟩

namespace SubmitIntent

def exec (a : AccountId) (p : SubmitIntent) : Prog State Unit := applyCommand a (.submitIntent p)

theorem characterization (a : AccountId) (p : SubmitIntent) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.submitIntent p) ∧
      w' = { w with fam := (writes a (.submitIntent p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : SubmitIntent) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem exec_permissionless (a : AccountId) (codec : Codec) :
    ∃ (p : SubmitIntent) (w w' : World State), (exec a p).run w = .ok ((), w') := by
  let p : SubmitIntent := ⟨"x", ⟨0⟩, ⟨0⟩, 1, 1, 0, 0, 0⟩
  refine ⟨p, initialFor codec, _, (characterization ..).2 ⟨⟨?_, fun r _ => write_initial codec r⟩, rfl⟩⟩
  simp only [checks, List.forall_mem_cons]
  simp [p, initialFor, positive, bps, definition, account, missing, validKey, Key.path] <;> decide

/-- Once reserved, an owner's nonce refuses every later submission using that nonce,
even after intervening DeFi instructions and even if the new intent ID differs. -/
theorem reserved_no_replay {a : AccountId} {p q : SubmitIntent} {w w₁ w₂ w₃ : World State}
    (first : (exec a p).run w = .ok ((), w₁)) (later : Reachable w₁ w₂) (same : q.nonce = p.nonce) :
    (exec a q).run w₂ ≠ .ok ((), w₃) := by
  have occupied : (w₁.fam.metadata a (.intentNonce p.nonce)).isSome := by
    obtain ⟨_, rfl⟩ := (characterization ..).1 first
    simp [writes, State.put]
  have keep := reachable_occupied later a (.intentNonce p.nonce) occupied
  intro ok
  have h := ((characterization ..).1 ok).1.1 (missing w₂ a (.intentNonce q.nonce))
    (by simp [checks])
  simp [missing, same, Option.isNone_iff_eq_none] at h
  simp [h] at keep

isi "iroha.defi" / "SubmitIntent" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for SubmitDefiIntent {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key_u64(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_account_record_missing(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_bps(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_quantity_non_zero(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [exec_permissionless]
  invariant := [reserved_no_replay]

end SubmitIntent

namespace SettleIntent

def exec (a : AccountId) (p : SettleIntent) : Prog State Unit := applyCommand a (.settleIntent p)

theorem characterization (a : AccountId) (p : SettleIntent) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.settleIntent p) ∧
      w' = { w with fam := (writes a (.settleIntent p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : SettleIntent) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem authority {a : AccountId} {p : SettleIntent} {w w' : World State}
    (ok : (exec a p).run w = .ok ((), w')) : a = p.solver := by
  have g := ((characterization _ _ _ _).1 ok).1.1 (signer a p.solver) List.mem_cons_self
  exact beq_iff_eq.1 g

theorem terminal_on_success {a : AccountId} {p : SettleIntent} {w w' : World State}
    (ok : (exec a p).run w = .ok ((), w')) :
    terminal p.status = true ∧
      (w'.fam.metadata p.owner (.intent p.intentId)).bind (Doc.status w'.fam.codec) = some p.status := by
  obtain ⟨g, rfl⟩ := (characterization ..).1 ok
  exact ⟨g.1 (terminal p.status, .policy) (by simp [checks]), by simp [writes, State.put, Doc.status]⟩

/-- An owner recording its own fill can submit a record past the deadline and below the
minimum. Both calls succeed for every canonical JSON size codec. -/
theorem fill_terms_counterexample (a : AccountId) (codec : Codec) :
    ∃ (offer : SubmitIntent) (fill : SettleIntent) (w m v : World State),
      offer.intentId = fill.intentId ∧ a = fill.solver ∧ a = fill.owner ∧
      fill.status = "filled" ∧ fill.amountOut < offer.minOut ∧ offer.deadlineSlot < fill.fillSlot ∧
      (SubmitIntent.exec a offer).run w = .ok ((),m) ∧ (exec a fill).run m = .ok ((),v) := by
  let offer : SubmitIntent := ⟨"x",⟨0⟩,⟨1⟩,1,2,0,1,0⟩
  let fill : SettleIntent := ⟨a,"x",a,1,2,"filled"⟩
  let w := initialFor codec
  let m : World State := {w with fam := (writes a (.submitIntent offer)).foldl State.put w.fam}
  let v : World State := {m with fam := (writes a (.settleIntent fill)).foldl State.put m.fam}
  refine ⟨offer,fill,w,m,v,rfl,rfl,rfl,rfl,by change 1 < 2; decide,by change (1 : UInt64) < 2; decide,?_,?_⟩
  · apply (SubmitIntent.characterization ..).2
    refine ⟨⟨?_,fun r _ => write_initial codec r⟩,rfl⟩
    simp [offer,w,initialFor,checks,positive,bps,definition,account,missing,
      validKey,Key.path] <;> decide
  · apply (characterization ..).2
    refine ⟨⟨?_,fun r _ => ?_⟩,rfl⟩
    · simp [offer,fill,m,w,initialFor,checks,writes,positive,account,signer,terminal,validKey,
        Key.path,State.put,Doc.status,isOpen] <;> decide
    · exact write_initial codec r

isi "iroha.defi" / "SettleIntent" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for SettleDefiIntent {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_quantity_non_zero(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn record_status(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_open_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_terminal_status(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
  invariant := [terminal_on_success]
  property := [fill_terms_counterexample]

end SettleIntent

namespace RegisterVault

def exec (a : AccountId) (p : RegisterVault) : Prog State Unit := applyCommand a (.registerVault p)

theorem characterization (a : AccountId) (p : RegisterVault) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.registerVault p) ∧
      w' = { w with fam := (writes a (.registerVault p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : RegisterVault) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem exec_permissionless (a : AccountId) (codec : Codec) :
    ∃ (p : RegisterVault) (w w' : World State), (exec a p).run w = .ok ((), w') := by
  let p : RegisterVault := ⟨"x", ⟨0⟩, ⟨0⟩, "x", false⟩
  refine ⟨p, initialFor codec, _, (characterization ..).2 ⟨⟨?_, fun r _ => write_initial codec r⟩, rfl⟩⟩
  simp only [checks, List.forall_mem_cons]
  simp [p, initialFor, definition, account, missing, validKey, Key.path] <;> decide

isi "iroha.defi" / "RegisterVault" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for RegisterDefiVault {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_account_record_missing(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [exec_permissionless]

end RegisterVault

namespace VaultRequest

def exec (a : AccountId) (p : VaultRequest) : Prog State Unit := applyCommand a (.vaultRequest p)

theorem characterization (a : AccountId) (p : VaultRequest) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.vaultRequest p) ∧
      w' = { w with fam := (writes a (.vaultRequest p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : VaultRequest) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem authority {a : AccountId} {p : VaultRequest} {w w' : World State}
    (ok : (exec a p).run w = .ok ((), w')) : a = p.account := by
  have g := ((characterization _ _ _ _).1 ok).1.1 (signer a p.account) List.mem_cons_self
  exact beq_iff_eq.1 g

isi "iroha.defi" / "VaultRequest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for RecordDefiVaultRequest {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_account_record_missing(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_quantity_non_zero(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]

end VaultRequest

namespace RegisterOperator

def exec (a : AccountId) (p : RegisterOperator) : Prog State Unit := applyCommand a (.registerOperator p)

theorem characterization (a : AccountId) (p : RegisterOperator) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.registerOperator p) ∧
      w' = { w with fam := (writes a (.registerOperator p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : RegisterOperator) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem authority {a : AccountId} {p : RegisterOperator} {w w' : World State}
    (ok : (exec a p).run w = .ok ((), w')) : a = p.operator := by
  have g := ((characterization _ _ _ _).1 ok).1.1 (signer a p.operator) List.mem_cons_self
  exact beq_iff_eq.1 g

isi "iroha.defi" / "RegisterOperator" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for RegisterDefiOperator {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_account_record_missing(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_quantity_non_zero(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]

end RegisterOperator

namespace OperatorHeartbeat

def exec (a : AccountId) (p : OperatorHeartbeat) : Prog State Unit := applyCommand a (.operatorHeartbeat p)

theorem characterization (a : AccountId) (p : OperatorHeartbeat) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.operatorHeartbeat p) ∧
      w' = { w with fam := (writes a (.operatorHeartbeat p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : OperatorHeartbeat) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem authority {a : AccountId} {p : OperatorHeartbeat} {w w' : World State}
    (ok : (exec a p).run w = .ok ((), w')) : a = p.operator := by
  have g := ((characterization _ _ _ _).1 ok).1.1 (signer a p.operator) List.mem_cons_self
  exact beq_iff_eq.1 g

isi "iroha.defi" / "OperatorHeartbeat" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for RecordDefiOperatorHeartbeat {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_bps(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]

end OperatorHeartbeat

end Iroha.Isi.Finance.Defi
