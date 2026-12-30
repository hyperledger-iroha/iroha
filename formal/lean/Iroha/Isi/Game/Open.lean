import Iroha.Isi.Game.Nft

/-! `OpenGameSessionV1`, `RegisterExecutionProofProfileV1` and `VerifyExecutionProofV1`. -/

namespace Iroha.Isi.Game
variable {A : Type}

/-! ## Execution profiles -/

/-- `register_compiled_profile`. -/
def profileOk (ctx : Ctx A) (f : State A) (id : Nat) : Bool :=
  (id != ctx.crypto.stockProfile || ctx.policy.stock == .admitting) &&
  match ctx.crypto.compiled id with
  | none => false
  | some p => (f.profiles id).all (· == p)

/-- Registering an already registered profile writes the same value again. -/
def withProfile (ctx : Ctx A) (f : State A) (id : Nat) : State A :=
  { f with profiles := put f.profiles id (ctx.crypto.compiled id) }

def registerProfile (ctx : Ctx A) (id : Nat) : Prog (State A) Unit := do
  let w ← view
  require (profileOk ctx w.fam id) .policy
  setFam (withProfile ctx w.fam id)

theorem registerProfile_ok {ctx : Ctx A} {id : Nat} {w w' : World (State A)} {u : Unit} :
    (registerProfile ctx id).run w = .ok (u, w') ↔
      profileOk ctx w.fam id = true ∧ w' = { w with fam := withProfile ctx w.fam id } := by
  isi_ok [registerProfile]

theorem registerProfile_within {c : Effects} (hc : c.fam = true) (ctx : Ctx A) (id : Nat) :
    (registerProfile ctx id).Within c := by
  unfold registerProfile; effects [Prog.Within.setFam hc]

/-- A registered profile is immutable: it is always the compiled descriptor. -/
theorem registerProfile_immutable {ctx : Ctx A} {id j : Nat} {p : Profile}
    {w w' : World (State A)} (h : (registerProfile ctx id).run w = .ok ((), w'))
    (hp : w.fam.profiles j = some p) : w'.fam.profiles j = some p := by
  obtain ⟨hok, rfl⟩ := registerProfile_ok.1 h
  by_cases hj : j = id
  · subst hj
    simp only [profileOk, Bool.and_eq_true] at hok
    obtain ⟨_, hok⟩ := hok
    cases hc : ctx.crypto.compiled j with
    | none => simp [hc] at hok
    | some q => simp [hc, hp] at hok; simp [withProfile, hc, hok]
  · simpa [withProfile, put_other _ _ hj] using hp

/-- Anybody may register a compiled profile subject to its committed admission policy. -/
theorem registerProfile_permissionless (ctx : Ctx A) (id : Nat) (w : World (State A))
    (h : profileOk ctx w.fam id = true) :
    ∃ w', (registerProfile ctx id).run w = .ok ((), w') :=
  ⟨_, registerProfile_ok.2 ⟨h, rfl⟩⟩

/-- The generic registrar cannot activate the Stock relation or bypass admission closure. -/
theorem registerProfile_stock_admission {ctx : Ctx A} {w w' : World (State A)}
    (h : (registerProfile ctx ctx.crypto.stockProfile).run w = .ok ((), w')) :
    ctx.policy.stock = .admitting := by
  obtain ⟨hok, _⟩ := registerProfile_ok.1 h
  simp only [profileOk, Bool.and_eq_true] at hok
  simpa using hok.1

isi "iroha.instruction.v1::game::RegisterExecutionProofProfileV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for RegisterExecutionProofProfileV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn stock_admission_open",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn register_compiled_profile"]
  model := registerProfile
  characterization := [registerProfile_ok]
  effects := [registerProfile_within]
  authority := [registerProfile_permissionless, registerProfile_stock_admission]
  invariant := [registerProfile_immutable]

/-- `retain_execution_verification`: one compact receipt per statement, never overwritten. -/
def receiptId (ctx : Ctx A) (p : Proof) : Nat :=
  ctx.crypto.receiptHash ctx.network p.profile (ctx.crypto.statementHash ctx.network p.statement)

def withReceipt (ctx : Ctx A) (f : State A) (p : Proof) : State A :=
  let id := receiptId ctx p
  if (f.verifications id).isSome then f
  else
    let v : Verification := ⟨p.profile, ctx.crypto.statementHash ctx.network p.statement,
      ctx.crypto.proofHash p, ctx.height⟩
    { f with verifications := put f.verifications id (some v) }

def verifyProof (ctx : Ctx A) (p : Proof) : Prog (State A) Unit := do
  require (p.statement.network == ctx.network) .policy
  require (ctx.crypto.verifyExecution p) .verification
  registerProfile ctx p.profile
  modifyFam fun f => withReceipt ctx f p

theorem verifyProof_ok {ctx : Ctx A} {p : Proof} {w w' : World (State A)} {u : Unit} :
    (verifyProof ctx p).run w = .ok (u, w') ↔
      p.statement.network = ctx.network ∧ ctx.crypto.verifyExecution p = true ∧
      profileOk ctx w.fam p.profile = true ∧
      w' = { w with fam := withReceipt ctx (withProfile ctx w.fam p.profile) p } := by
  isi_ok [verifyProof, registerProfile_ok]

theorem verifyProof_within (ctx : Ctx A) (p : Proof) :
    (verifyProof ctx p).Within Effects.tables := by
  unfold verifyProof; effects [registerProfile_within rfl ctx p.profile]

theorem withReceipt_immutable {ctx : Ctx A} {f : State A} {p : Proof} {j : Nat} {v : Verification}
    (h : f.verifications j = some v) : (withReceipt ctx f p).verifications j = some v := by
  unfold withReceipt
  dsimp only
  split
  · exact h
  · rename_i hn
    by_cases hj : j = receiptId ctx p
    · subst hj; simp [h] at hn
    · simpa [put_other _ _ hj] using h

/-- A receipt, once retained, keeps its proof hash and height. -/
theorem verifyProof_receipt_immutable {ctx : Ctx A} {p : Proof} {w w' : World (State A)} {j : Nat}
    {v : Verification} (h : (verifyProof ctx p).run w = .ok ((), w'))
    (hv : w.fam.verifications j = some v) : w'.fam.verifications j = some v := by
  obtain ⟨_, _, _, rfl⟩ := verifyProof_ok.1 h
  exact withReceipt_immutable (by exact hv)

/-- A receipt exists only for a proof that verified on this network. -/
theorem verifyProof_sound {ctx : Ctx A} {p : Proof} {w w' : World (State A)}
    (h : (verifyProof ctx p).run w = .ok ((), w')) :
    ctx.crypto.verifyExecution p = true ∧ p.statement.network = ctx.network ∧
      (w'.fam.verifications (receiptId ctx p)).isSome := by
  obtain ⟨hn, hv, _, rfl⟩ := verifyProof_ok.1 h
  refine ⟨hv, hn, ?_⟩
  unfold withReceipt
  dsimp only
  split
  · assumption
  · simp

theorem verifyProof_permissionless (ctx : Ctx A) (p : Proof) (w : World (State A))
    (hn : p.statement.network = ctx.network) (hv : ctx.crypto.verifyExecution p = true)
    (hp : profileOk ctx w.fam p.profile = true) :
    ∃ w', (verifyProof ctx p).run w = .ok ((), w') :=
  ⟨_, verifyProof_ok.2 ⟨hn, hv, hp, rfl⟩⟩

isi "iroha.instruction.v1::game::VerifyExecutionProofV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for VerifyExecutionProofV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn retain_execution_verification"]
  model := verifyProof
  characterization := [verifyProof_ok]
  effects := [verifyProof_within]
  authority := [verifyProof_permissionless]
  invariant := [verifyProof_receipt_immutable, verifyProof_sound]

end Iroha.Isi.Game
