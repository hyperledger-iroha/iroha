import Iroha.Isi.Game.Closed

/-! Counterexample. `StakeGameItemV1` refuses an item while an earlier free-lobby wallet no longer
exists; `JoinGameSessionV1` has no such check for equipment. With a compiled adapter that requires
equipment, a join in a free lobby retains a reference to a removed wallet. The restore routine
`rebuild_game_session_indexes` then refuses the state. The shipped adapters require no
equipment, so the state is not reachable with the shipped catalog. -/

namespace Iroha.Isi.Game.JoinGap

def gone : AccountId := ⟨1⟩
def host : AccountId := ⟨2⟩
def key (i : Nat) : Key := ⟨i, .ed25519⟩
def nft : NftId := ⟨7, 7⟩
def clause : Clause := ⟨nft, 5, 1⟩

def sizes : Sizes := ⟨fun _ => true, fun _ => true, fun _ => true, fun _ => true, fun _ => true⟩

def crypto : Crypto where
  manifestHash _ _ := 9
  rosterHash _ _ _ := 0
  disputeRoot _ _ _ _ _ _ := 0
  emptyHash := 0
  initialTranscript _ := 0
  checkpointHash _ _ := 0
  stockProfile := 1
  stockWallet _ := false
  inputAccount _ := gone
  stockCheckpointHash _ _ _ _ _ := 0
  initialStockState _ _ := none
  acceptStockCheckpoint _ _ _ := none
  advanceStockState _ := none
  stockEnvelopeBytes _ := 0
  stockFromState _ := none
  stockFromReplay _ := none
  frontierHash _ _ _ _ _ _ := 0
  challengeHash _ _ _ _ := 0
  inputHash _ _ _ _ _ _ := 0
  commitment _ _ _ _ _ _ _ := 0
  invitationHash _ _ _ _ _ := 0
  outcomeHash _ _ := 0
  statementHash _ _ := 0
  receiptHash _ _ _ := 0
  proofHash _ := 0
  verify _ _ _ := true
  custody _ i _ := ⟨1000 + i⟩
  nftCustody _ i _ n := ⟨2000 + i + n.name⟩
  metadataHash x := x
  sizes := sizes
  compiled _ := some ⟨0, true⟩
  validManifest _ := true
  requirements _ _ := some [clause]
  validInput _ _ := true
  initialRoot _ _ _ := some 0
  verifyHistory _ _ _ _ := true
  verifyExecution _ := true

def kernel : Kernel Unit := ⟨fun _ _ _ => ([], ()), fun _ _ _ _ => true, fun _ _ _ => (),
  fun _ _ _ => true⟩
def ctx : Ctx Unit := ⟨10, 0, 0, crypto, kernel, host, ⟨none, .dormant⟩⟩

def manifest : Manifest :=
  ⟨1, 0, 0, [], 2, 4, 1, 1, 1, 1, .anyone, .noPayout⟩

/-- A free lobby whose only participant has since unregistered. -/
def lobby : Session where
  id := 3
  network := 0
  manifest := manifest
  profile := 0
  manifestHash := 9
  asset := ⟨0⟩
  stake := 0
  payoutScale := 0
  custody := ⟨1003⟩
  liability := 0
  claims := []
  items := []
  resources := []
  players := [⟨gone, key 1, [0], none⟩]
  rosterHash := 0
  phase := .lobby
  revision := 1
  epoch := 0
  deadline := ⟨20, 0⟩
  checkpoint := none
  simulation := []
  pending := none
  nextTick := 0
  commitments := []
  reveals := []
  anchors := []
  batches := []
  disputeRoot := 0
  verification := none
  terminalAt := none
  result := none

def fam : State Unit where
  sessions i := if i = 3 then some lobby else none
  custodyOf a := if a = ⟨1003⟩ then some 3 else none
  accountRefs _ := 0
  assetRefs _ := 0
  profiles _ := none
  verifications _ := none
  nft := ⟨fun n => if n = nft then some ⟨host, 5⟩ else none, fun _ _ => false, fun _ => none,
    fun _ => none, fun _ => 0, fun _ => 0⟩
  globalScoped _ := true
  poolReserve _ := some false
  asset := ()

def world : World (State Unit) :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun a => a == host || a == ⟨1003⟩⟩,
    ⟨fun _ => [], fun _ => [], fun _ => none⟩, fam⟩

def args : JoinArgs := ⟨3, 9, ⟨0⟩, 0, key 2, [0], none, [clause]⟩

theorem guards_pass : Passed (joinGuards ctx fam world.ledger lobby host args) := by
  unfold joinGuards
  rw [List.append_assoc, passed_append, passed_append]
  refine ⟨by unfold Passed; decide, by unfold Passed; decide, ?_⟩
  simp only [passed_cons]
  refine ⟨by decide, by decide, by decide, by decide, ?_, passed_nil⟩
  exact representable_zero

theorem savable : Savable ctx (equipped ctx lobby host args world).fam (joined ctx lobby host args) :=
  ⟨by decide, by unfold Passed; decide⟩

/-- The join succeeds, retains a reference to the removed wallet, and that wallet does not exist. -/
theorem join_absent_wallet_counterexample :
    ∃ w', (joinSession ctx host args).run world = .ok ((), w') ∧
      w'.fam.accountRefs gone = 1 ∧ w'.ledger.account gone = false ∧
      ∃ s, w'.fam.sessions 3 = some s ∧ gone ∈ wallets s := by
  refine ⟨_, joinSession_ok.2 ⟨lobby, world, rfl, guards_pass, .inl ⟨rfl, rfl⟩, savable, rfl⟩,
    ?_, ?_, sealed ctx (joined ctx lobby host args), ?_, ?_⟩
  · decide
  · decide
  · rfl
  · decide

end Iroha.Isi.Game.JoinGap
