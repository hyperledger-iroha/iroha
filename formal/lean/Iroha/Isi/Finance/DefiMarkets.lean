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

namespace ConfigureAmmHook

def exec (a : AccountId) (p : ConfigureAmmHook) : Prog State Unit := applyCommand a (.configureAmmHook p)

theorem characterization (a : AccountId) (p : ConfigureAmmHook) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.configureAmmHook p) ∧
      w' = { w with fam := (writes a (.configureAmmHook p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : ConfigureAmmHook) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem exec_permissionless (a : AccountId) (codec : Codec) :
    ∃ (p : ConfigureAmmHook) (w w' : World State), (exec a p).run w = .ok ((), w') := by
  let p : ConfigureAmmHook := ⟨"x", "x", a, "x", 0, false⟩
  refine ⟨p, initialFor codec, _, (characterization ..).2 ⟨⟨?_, fun r _ => write_initial codec r⟩, rfl⟩⟩
  simp only [checks, List.forall_mem_cons]
  simp [p, initialFor, account, validKey, Key.path] <;> decide

isi "iroha.defi" / "ConfigureAmmHook" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for ConfigureDefiAmmHook {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [exec_permissionless]

end ConfigureAmmHook

namespace HookExecution

def exec (a : AccountId) (p : HookExecution) : Prog State Unit := applyCommand a (.hookExecution p)

theorem characterization (a : AccountId) (p : HookExecution) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.hookExecution p) ∧
      w' = { w with fam := (writes a (.hookExecution p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : HookExecution) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem exec_permissionless (a : AccountId) (codec : Codec) :
    ∃ (p : HookExecution) (w w' : World State), (exec a p).run w = .ok ((), w') := by
  let p : HookExecution := ⟨"x", "x", "x", 1, 1, 0, 0⟩
  refine ⟨p, initialFor codec, _, (characterization ..).2 ⟨⟨?_, fun r _ => write_initial codec r⟩, rfl⟩⟩
  simp only [checks, List.forall_mem_cons]
  simp [p, initialFor, positive, account, missing, validKey, Key.path] <;> decide

isi "iroha.defi" / "HookExecution" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for RecordDefiHookExecution {",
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
  authority := [exec_permissionless]

end HookExecution

namespace RegisterMarginMarket

def exec (a : AccountId) (p : RegisterMarginMarket) : Prog State Unit := applyCommand a (.registerMarginMarket p)

theorem characterization (a : AccountId) (p : RegisterMarginMarket) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.registerMarginMarket p) ∧
      w' = { w with fam := (writes a (.registerMarginMarket p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : RegisterMarginMarket) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem exec_permissionless (a : AccountId) (codec : Codec) :
    ∃ (p : RegisterMarginMarket) (w w' : World State), (exec a p).run w = .ok ((), w') := by
  let p : RegisterMarginMarket := ⟨"x", "x", ⟨0⟩, 0, 0⟩
  refine ⟨p, initialFor codec, _, (characterization ..).2 ⟨⟨?_, fun r _ => write_initial codec r⟩, rfl⟩⟩
  simp only [checks, List.forall_mem_cons]
  simp [p, initialFor, bps, definition, account, missing, validKey, Key.path] <;> decide

isi "iroha.defi" / "RegisterMarginMarket" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for RegisterDefiMarginMarket {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_account_record_missing(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_bps(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [exec_permissionless]

end RegisterMarginMarket

namespace UpdateMarginAccount

def exec (a : AccountId) (p : UpdateMarginAccount) : Prog State Unit := applyCommand a (.updateMarginAccount p)

theorem characterization (a : AccountId) (p : UpdateMarginAccount) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.updateMarginAccount p) ∧
      w' = { w with fam := (writes a (.updateMarginAccount p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : UpdateMarginAccount) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem authority {a : AccountId} {p : UpdateMarginAccount} {w w' : World State}
    (ok : (exec a p).run w = .ok ((), w')) : a = p.account := by
  have g := ((characterization _ _ _ _).1 ok).1.1 (signer a p.account) List.mem_cons_self
  exact beq_iff_eq.1 g

isi "iroha.defi" / "UpdateMarginAccount" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for UpdateDefiMarginAccount {",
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

end UpdateMarginAccount

namespace RegisterRwaMarket

def exec (a : AccountId) (p : RegisterRwaMarket) : Prog State Unit := applyCommand a (.registerRwaMarket p)

theorem characterization (a : AccountId) (p : RegisterRwaMarket) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.registerRwaMarket p) ∧
      w' = { w with fam := (writes a (.registerRwaMarket p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : RegisterRwaMarket) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem exec_permissionless (a : AccountId) (codec : Codec) :
    ∃ (p : RegisterRwaMarket) (w w' : World State), (exec a p).run w = .ok ((), w') := by
  let p : RegisterRwaMarket := ⟨"x", 1, ⟨0⟩, a, ⟨0⟩⟩
  refine ⟨p, initialFor codec, _, (characterization ..).2 ⟨⟨?_, fun r _ => write_initial codec r⟩, rfl⟩⟩
  simp only [checks, List.forall_mem_cons]
  simp [p, initialFor, definition, account, missing, validKey, Key.path] <;> decide

isi "iroha.defi" / "RegisterRwaMarket" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for RegisterDefiRwaMarket {",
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

end RegisterRwaMarket

namespace ReportRwaNav

def exec (a : AccountId) (p : ReportRwaNav) : Prog State Unit := applyCommand a (.reportRwaNav p)

theorem characterization (a : AccountId) (p : ReportRwaNav) (w w' : World State) :
    (exec a p).run w = .ok ((), w') ↔ Guards w a (.reportRwaNav p) ∧
      w' = { w with fam := (writes a (.reportRwaNav p)).foldl State.put w.fam } :=
  apply_ok _ _ _ _

theorem within (a : AccountId) (p : ReportRwaNav) : (exec a p).Within Effects.tables :=
  apply_within _ _

theorem exec_permissionless (a : AccountId) (codec : Codec) :
    ∃ (p : ReportRwaNav) (w w' : World State), (exec a p).run w = .ok ((), w') := by
  let p : ReportRwaNav := ⟨"x", 1, 1, 0, "x"⟩
  refine ⟨p, initialFor codec, _, (characterization ..).2 ⟨⟨?_, fun r _ => write_initial codec r⟩, rfl⟩⟩
  simp only [checks, List.forall_mem_cons]
  simp [p, positive, validKey, Key.path] <;> decide

isi "iroha.defi" / "ReportRwaNav" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for ReportDefiRwaNav {",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::impl Execute for DeFiInstructionBox",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn metadata_key(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn write_account_record(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::fn ensure_quantity_non_zero(",
           "crates/iroha_core/src/smartcontracts/isi/defi.rs::macro_rules! record_json",
           "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
           "crates/iroha_model_base/src/name.rs::fn validate_str(candidate:"]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [exec_permissionless]

end ReportRwaNav

end Iroha.Isi.Finance.Defi
