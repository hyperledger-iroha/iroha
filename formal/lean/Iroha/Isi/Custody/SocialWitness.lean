import Iroha.Isi.Custody.SocialAssetHandlers

/-! An ordinary transaction claims a positive follow reward for the bound recipient. The
submitter is arbitrary. The initial ledger has one funded pool, a global-scope asset and
the recipient account. The transaction has reserved its ordinary transcript journal slot. -/
namespace Iroha.Isi.Custody.Social.Full.Witness
open Iroha.Isi.Asset

def pool : AccountId := ⟨1⟩
def receiver : AccountId := ⟨2⟩
def definition : AssetDefId := ⟨3⟩
def key : Key := ⟨"pepper",4⟩
def poolKey : AssetKey := ⟨pool,definition,.global⟩
def receiverKey : AssetKey := ⟨receiver,definition,.global⟩
def txHash : Nat := 7

def ledger : Ledger where
  spec d := if d = definition then some ⟨none⟩ else none
  bal k := if k = poolKey then some 5 else none
  supply d := if d = definition then 5 else 0
  account a := a == pool || a == receiver

def localState : Social.State where
  bindings d := if d = key.digest then some ⟨6,true,10⟩ else none
  accountFor u := if u = 6 then some receiver else none
  daily := fun _ => none
  claims := fun _ => none
  rewardBudget := (0,0)
  campaign := 0
  escrows := fun _ => none
  paidBonus := fun _ => none

def context : Context where
  now := 1
  cfg := ⟨pool,⟨8⟩,definition,2,1,1,1,3,3,false,[],[],none,none⟩
  -- Only the concrete Numeric adapter is called by Full.claim.
  kernel := ⟨fun _ _ _ => none,fun _ _ _ _ => false⟩
  encodeSend := fun _ => false
  encodePayout := fun _ _ _ _ => false

def encoding : AssetMovement.Encoding where
  binding := fun _ => some [1]
  codec := ⟨fun _ _ _ _ => none,fun _ _ _ _ _ _ => none,fun _ => none,fun _ => none,
    fun _ => 0,0,none⟩

def limits : Transcript.Usage := ⟨16,16,16,4096,4096,4096⟩

def journal : Transcript.State where
  codec := ⟨AccountId.id,fun _ h => h,fun _ => some 96,fun _ _ => some 128⟩
  call := some txHash
  original := none
  lane := none
  space := none
  laneIncarnation := fun _ => none
  network := 1
  height := 1
  fragments := 0
  quota := {
    pools := fun k => if k = .ordinary then some
      ⟨[⟨txHash,1,none,{entries := 1},false⟩],limits,limits,limits,2⟩ else none
    failed := false, nativePurpose := none, retailBatch := false, retailReceipt := none, governance := false }
  committed := fun _ => []
  pending := []
  sources := .healthy false (fun _ => none)

def custody : Numeric.Custody :=
  ⟨fun _ => none,fun _ => false,fun _ => none,fun _ => none,none,[],[],[],.ok [],.ok none,
    fun _ => .ok none,fun _ => .ok none,fun _ => none,.ok none,[],fun _ => 0,fun _ => .ok none⟩

def indices : Maintenance.Indices :=
  ⟨[poolKey],fun da => da == (definition,pool),fun da => da == (definition,pool),
    fun k => k == poolKey,fun d => (d == definition).toNat,fun _ => none,
    fun _ => false,fun _ => none,0⟩

/-- Fields of the numeric tables unused by this claim can take arbitrary values. -/
def numericState (other : Numeric.State) : Numeric.State := {other with
  custody, callHash := some txHash, transcript := journal
  routing := {selectorHash := fun _ => 0, deriveSpace := fun _ => none, canonicalName := some}
  maintenance := {other.maintenance with
    -- A global payment outside AMX has no reserved incoming or refund credit.
    amx := {other.maintenance.amx with participant := none}
    now := 1, height := 1, wallets := fun _ => .ok none, reserve := fun _ _ => .ok none
    registry := .ok none, indices, credits := [], transcripts := []
    controls := {other.maintenance.controls with raw := fun _ => .ok none, now := 1}}
  issuerUsage := {other.issuerUsage with policy := fun _ => none}
  uid := {other.uid with bindings := fun _ => .absent, enrollments := fun _ => .absent, escrows := []}
  retail := {other.retail with rows := fun _ => .absent, rowKeys := [], nowMs := 1}
  privacy := fun _ => ⟨.transparent,none⟩}

def start (other : Numeric.State) : World Tables := ⟨ledger,⟨fun _ => [],fun _ => [],fun _ => none⟩,
  ⟨localState,numericState other⟩⟩

/-- These checks inspect the concrete successor, including its principal and transcript. -/
def paid (v : World Tables) : Bool :=
  v.ledger.amount poolKey == 3 && v.ledger.amount receiverKey == 2 &&
  v.ledger.supply definition == 5 && v.fam.localTables.claims key.digest == some 1 &&
  v.fam.localTables.daily 6 == some (0,1) && v.fam.localTables.rewardBudget == (0,2) &&
  v.fam.localTables.campaign == 2 && (v.fam.localTables.escrows key.digest).isNone &&
  v.fam.numeric.transcript.pending.length == 1

def delivered : Except Err (Unit × World Tables) → Bool
  | .ok (_,v) => paid v
  | .error _ => false

set_option exponentiation.threshold 1024 in
set_option maxRecDepth 16384 in
theorem claim_delivers (other : Numeric.State) (caller : AccountId) :
    delivered ((Full.claim encoding context caller key).run (start other)) = true := by rfl'

theorem positive_claim_permissionless (other : Numeric.State) (caller : AccountId) :
    ∃ v, (Full.claim encoding context caller key).run (start other) = .ok ((),v) ∧ paid v = true := by
  have h := claim_delivers other caller
  cases hr : (Full.claim encoding context caller key).run (start other) with
  | error e => rw [hr] at h; contradiction
  | ok result => obtain ⟨⟨⟩,v⟩ := result; exact ⟨v,rfl,by rwa [hr] at h⟩

/-- Supply closed values for the fields ignored by the witness. All read tables are selected
by `numericState`; `claim_delivers` above is independent of these choices. -/
private def unusedTables : Numeric.State := by
  repeat' first
    | exact none
    | exact []
    | exact .absent
    | exact .ok none
    | exact .ok []
    | exact default
    | intro _
    | constructor

def concreteStart := start unusedTables

theorem concrete_delivers (caller : AccountId) :
    ∃ v, (Full.claim encoding context caller key).run concreteStart = .ok ((),v) ∧ paid v = true :=
  positive_claim_permissionless unusedTables caller

/-- One concrete initial world supports every submitter, including an account other than
the bound recipient. Positive pool debit and beneficiary credit are checked by `paid`. -/
theorem concrete_permissionless :
    ∃ w : World Tables, w.ledger.amount poolKey = 5 ∧ w.ledger.amount receiverKey = 0 ∧
    w.fam.localTables.escrows key.digest = none ∧
    ∀ caller, ∃ v, (Full.claim encoding context caller key).run w = .ok ((),v) ∧ paid v = true :=
  ⟨start unusedTables,rfl,rfl,rfl,positive_claim_permissionless unusedTables⟩

end Iroha.Isi.Custody.Social.Full.Witness
