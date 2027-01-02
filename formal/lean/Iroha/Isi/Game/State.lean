import Iroha.Isi.Game.Types

/-! Family tables, block context and the numeric-movement kernel interface. The asset family owns
transfer controls, retail usage, UID and reserve tables; here they form one opaque value `A` whose
admission and successor functions are arbitrary but fixed. Balances, specifications, accounts and
the game-custody guards stay explicit. -/

namespace Iroha.Isi.Game

structure NftItem where
  owner : AccountId
  content : Nat
  deriving DecidableEq

inductive NftPurpose where
  | sale | gameWager | gameResource
  deriving DecidableEq

structure NftRecord where
  version : Nat
  network : Nat
  reservation : Nat
  purpose : NftPurpose
  nft : NftId
  custody : AccountId
  owner : AccountId
  metadata : Nat
  released : Option AccountId
  deriving DecidableEq

structure NftTables where
  items : NftId → Option NftItem
  byOwner : AccountId → NftId → Bool
  records : AccountId → Option NftRecord
  byNft : NftId → Option AccountId
  ownerRefs : AccountId → Nat
  domainRefs : Nat → Nat

structure State (A : Type) where
  /-- Logical rows of the selected storage definition. Staged copies are invisible to handlers. -/
  sessions : Nat → Option Session
  /-- `game_custody_by_account`. -/
  custodyOf : AccountId → Option Nat
  accountRefs : AccountId → Nat
  assetRefs : AssetDefId → Nat
  profiles : Nat → Option Profile
  verifications : Nat → Option Verification
  nft : NftTables
  /-- `AssetDefinition::balance_scope_policy() == Global`. -/
  globalScoped : AssetDefId → Bool
  /-- `backs_privacy_pool`: whether the account is the reserve of a private pool, which only that pool
  can debit. `none` if the retained reserves are unreadable. -/
  poolReserve : AccountId → Option Bool
  /-- Tables of the asset family that decide a numeric movement. -/
  asset : A

/-- `VerifiedGameMovementPurpose`. -/
inductive Purpose where
  | funding | settlement | claim (slot : Nat)
  deriving DecidableEq

/-- The shared numeric movement kernel below the game capability. -/
structure Kernel (A : Type) where
  /-- Lazy maintenance charges collected from the touched balances while legs are prepared, and
  the resulting tables. -/
  settle : A → Ledger → List Move → List Move × A
  /-- Transfer controls, holding limits, UID, usage, privacy and reserve policies. -/
  admit : Purpose → A → Ledger → List Move → Bool
  /-- Control, retail-usage and UID successor of an applied batch. -/
  apply : Purpose → A → List Move → A
  /-- A transaction identity or a typed transcript purpose exists for the batch. -/
  transcript : Purpose → A → List Move → Bool

/-- Fixed cryptographic functions and compiled execution adapters. -/
structure Crypto where
  manifestHash : Nat → Manifest → Nat
  rosterHash : Nat → Nat → Admission → Nat
  disputeRoot : Nat → Nat → Nat → Option Checkpoint → List Anchor → List Batch → Nat
  emptyHash : Nat
  initialTranscript : Nat → Nat
  checkpointHash : Nat → Checkpoint → Nat
  /-- Immutable identifier of the compiled Stock relation. -/
  stockProfile : Nat
  /-- Whether an account commits to a single ML-DSA-65 key. -/
  stockWallet : AccountId → Bool
  inputAccount : Key → AccountId
  /-- SHA3-384 on the network, manifest, original roster, checkpoint and input prefix. -/
  stockCheckpointHash : Nat → Manifest → Admission → Checkpoint → Bytes → Nat
  /-- Initial race image computed from the manifest and driver count. -/
  initialStockState : Manifest → Nat → Option Bytes
  /-- Reproduce a proposed checkpoint and return its canonical race image on success. -/
  acceptStockCheckpoint : Session → Checkpoint → Bytes → Option Bytes
  /-- Apply the newest resolved batch to the prior image. The adapter determines termination. -/
  advanceStockState : Session → Option (Bytes × Bool)
  /-- Norito length of the entire proof envelope, including its statement. -/
  stockEnvelopeBytes : Proof → Nat
  /-- Unique statement, source commitment and result reconstructed from retained state. -/
  stockFromState : Session → Option (Proof × Outcome)
  /-- Independent public derivation by replaying the signed prefix and forced history. -/
  stockFromReplay : Session → Option (Proof × Outcome)
  frontierHash : Nat → Nat → Nat → Nat → Nat → List Nat → Nat
  challengeHash : Nat → Nat → Nat → Nat → Nat
  inputHash : Nat → Nat → Nat → Nat → Nat → Nat → Nat
  /-- `game_input_commitment_v1` of network, session, epoch, tick, slot, payload and salt. -/
  commitment : Nat → Nat → Nat → Nat → Nat → Bytes → Nat → Nat
  invitationHash : Nat → Nat → AccountId → Key → Bytes → Nat
  outcomeHash : Nat → Outcome → Nat
  statementHash : Nat → Statement → Nat
  receiptHash : Nat → Nat → Nat → Nat
  proofHash : Proof → Nat
  verify : Key → Sig → Nat → Bool
  custody : Nat → Nat → AssetDefId → AccountId
  nftCustody : Nat → Nat → NftPurpose → NftId → AccountId
  metadataHash : Nat → Nat
  sizes : Sizes
  /-- `compiled_execution_profile_v1`. -/
  compiled : Nat → Option Profile
  validManifest : Manifest → Bool
  requirements : Manifest → Bytes → Option (List Clause)
  validInput : Manifest → Bytes → Bool
  initialRoot : Nat → Manifest → Nat → Option Nat
  verifyHistory : Proof → Manifest → Outcome → History → Bool
  verifyExecution : Proof → Bool

/-- Projection of the root's committed replay binding and its effective admission restrictions. -/
inductive StockAccess where
  | dormant
  | admitting
  | restricted
  deriving DecidableEq

/-- Entry terms can change between blocks without rewriting an admitted session. -/
structure EntryPolicy where
  /-- The original committed root policy's fee asset. Absence precludes a paid Stock entry. -/
  asset : Option AssetDefId
  stock : StockAccess

/-- Block context. -/
structure Ctx (A : Type) where
  height : Nat
  /-- Creation time of the block in Unix milliseconds. -/
  time : Nat
  network : Nat
  crypto : Crypto
  kernel : Kernel A
  /-- Authenticated submitter for permissionless transitions. -/
  relayer : AccountId
  policy : EntryPolicy

/-- The custody balance key: V1 game stakes are globally scoped. -/
def custodyKey (s : Session) : AssetKey := ⟨s.custody, s.asset, .global⟩
def walletKey (a : AccountId) (s : Session) : AssetKey := ⟨a, s.asset, .global⟩

def Crypto.suite (c : Crypto) (profile : Nat) : GameSuite :=
  if profile = c.stockProfile then .mlDsa65 else .ed25519

def Crypto.authority (c : Crypto) (profile : Nat) (who : AccountId) : Bool :=
  profile != c.stockProfile || c.stockWallet who

def Ctx.mayRelay {A : Type} (ctx : Ctx A) (s : Session) : Bool :=
  s.profile == s.manifest.profile && ctx.crypto.authority s.profile ctx.relayer

def Crypto.accessOk (c : Crypto) (m : Manifest) : Bool :=
  match m.access with
  | .anyone => true
  | .invite k => k.suite == c.suite m.profile

/-- The immutable admission projection is validated at entry, start, closure and restore. -/
def Crypto.admitted (c : Crypto) (s : Session) : Bool :=
  s.profile == s.manifest.profile && c.accessOk s.manifest && s.admission.valid c.sizes &&
  (s.profile != c.stockProfile || (s.items.isEmpty && s.resources.isEmpty)) &&
  s.players.all fun p =>
    p.key.suite == c.suite s.profile && c.authority s.profile p.account &&
    (s.profile != c.stockProfile || s.players.all fun q => q.account != c.inputAccount p.key)

/-- `verify_signature`. The execution profile selects exactly one algorithm and length. -/
def Crypto.signed (c : Crypto) (profile : Nat) (k : Key) (s : Sig) (h : Nat) : Bool :=
  k.suite == c.suite profile &&
  decide (s.length = if profile = c.stockProfile then 3309 else 64) &&
  c.verify k s h

theorem Crypto.stock_signature (c : Crypto) (k : Key) (s : Sig) (h : Nat) :
    c.signed c.stockProfile k s h = true ↔
      k.suite = .mlDsa65 ∧ s.length = 3309 ∧ c.verify k s h = true := by
  simp [Crypto.signed, Crypto.suite, Bool.and_eq_true, and_assoc]

theorem Ctx.stock_relayer {A : Type} (ctx : Ctx A) (s : Session)
    (hp : s.profile = ctx.crypto.stockProfile) (hm : s.profile = s.manifest.profile) :
    ctx.mayRelay s = true ↔ ctx.crypto.stockWallet ctx.relayer = true := by
  simp [Ctx.mayRelay, Crypto.authority, ← hm, hp]

/-- `verify_joint`: every original participant signs, in slot order. -/
def Crypto.joint (c : Crypto) (profile : Nat) (players : List Participant) (sigs : List SlotSig) (h : Nat) : Bool :=
  decide (sigs.length = players.length) && decide (0 < players.length) &&
  (List.range players.length).all fun i =>
    match sigs[i]?, players[i]? with
    | some g, some p => decide (g.slot = i) && c.signed profile p.key g.sig h
    | _, _ => false

/-- `next_deadline`: a phase that ends by height alone. -/
def Ctx.deadline {A : Type} (ctx : Ctx A) (blocks : Nat) : Option Deadline :=
  if ctx.height + blocks ≤ u64Max then some ⟨ctx.height + blocks, 0⟩ else none

theorem Ctx.deadline_eq {A : Type} {ctx : Ctx A} {blocks : Nat} {d : Deadline} :
    ctx.deadline blocks = some d ↔
      ctx.height + blocks ≤ u64Max ∧ d = ⟨ctx.height + blocks, 0⟩ := by
  unfold Ctx.deadline; split <;> simp [*, eq_comm]

/-- `open_window`: a dispute phase. It has a minimum time once the Stock release is selected. The
original session row has no field for one. -/
def Ctx.window {A : Type} (ctx : Ctx A) (blocks ms : Nat) : Option Deadline :=
  if ctx.policy.stock = .dormant then ctx.deadline blocks
  else if ctx.height + blocks ≤ u64Max ∧ ctx.time + ms ≤ u64Max then
    some ⟨ctx.height + blocks, ctx.time + ms⟩
  else none

/-- `input_window`. -/
def Ctx.inputWindow {A : Type} (ctx : Ctx A) : Option Deadline := ctx.window 15 90000
/-- `checkpoint_window`. -/
def Ctx.checkpointWindow {A : Type} (ctx : Ctx A) : Option Deadline := ctx.window 30 180000

/-- `deadline_passed`: the height and any minimum time have both passed. -/
def Ctx.passed {A : Type} (ctx : Ctx A) (d : Deadline) : Bool :=
  decide (d.height < ctx.height) && (d.time == 0 || decide (d.time < ctx.time))

theorem Ctx.passed_iff {A : Type} {ctx : Ctx A} {d : Deadline} :
    ctx.passed d = true ↔ d.height < ctx.height ∧ (d.time = 0 ∨ d.time < ctx.time) := by
  simp [Ctx.passed]

/-- Blocks alone never end a dispute phase. A later block passes the window only when at least the
minimum time and the block count separate it from the block that opened the phase. -/
theorem Ctx.window_minimum {A B : Type} {ctx : Ctx A} {later : Ctx B} {blocks ms : Nat}
    {d : Deadline} (selected : ctx.policy.stock ≠ .dormant) (positive : 0 < ms)
    (opened : ctx.window blocks ms = some d) (passed : later.passed d = true) :
    ctx.height + blocks < later.height ∧ ctx.time + ms < later.time := by
  unfold Ctx.window at opened
  rw [if_neg selected] at opened
  split at opened
  · cases opened
    have h := Ctx.passed_iff.1 passed
    simp only at h
    omega
  · cases opened

/-- Program of this family. -/
abbrev P (A : Type) (α : Type) := Prog (State A) α

/-- `get`. -/
def load {A : Type} (id : Nat) : P A Session := do
  let w ← view
  expect (w.fam.sessions id) .notFound

theorem load_ok {A : Type} {id : Nat} {w w' : World (State A)} {s : Session} :
    (load id).run w = .ok (s, w') ↔ w.fam.sessions id = some s ∧ w' = w := by
  isi_ok [load]

theorem load_within {A : Type} {c : Effects} (id : Nat) : (load (A := A) id).Within c := by
  unfold load; effects

attribute [irreducible] load

end Iroha.Isi.Game
