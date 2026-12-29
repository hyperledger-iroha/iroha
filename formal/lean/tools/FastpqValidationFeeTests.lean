import Fastpq.Security.ValidationFee

/-! Kernel checks for stateful fee admission after transaction authentication.
These synthetic inputs exercise the typed fee interface. The payload length
and decoded assessment deadline are fixtures. The signed-wire replay tests
exercise the codecs and cryptographic checks separately. -/

namespace Fastpq.Security.ValidationFee.Tests
set_option maxHeartbeats 1200000
set_option maxRecDepth 4096
set_option exponentiation.threshold 512

/-- All four rates are one unit of 10⁻²⁸. A three-byte payload bills
93 bytes. With one transfer and an existing controller, the Nexus fee
is 1 + 93 + 1 + 180 = 275. Two reserves leave exactly 305 − 10 − 20. -/
def ledger : Context where
  network := Vector.replicate 32 1
  height := 3
  timeMs := 100
  route := some 9
  captured := some ⟨1,1,1,1,10,20,[]⟩
  livePolicyPresent := true
  root := .ok none
  exemptionScopeRead := true
  quoteScopeRead := true
  privateSponsorship := false
  info := fun _ => none
  pinnedXor := .ok (some 10)
  acceptedGasAssets := []
  rates := []
  hasController := fun _ => true
  carrierCatalogOK := true
  recordCatalogOK := true
  meterOK := true
  balance := fun _ => some 305
  reservedFee := fun _ => .ok 10
  stake := fun _ => some 20
  claimString := fun _ => .ok none
  recipient := fun _ => .ok none
  resolveClaimXor := fun _ => .ok none
  registry := none
  validateXor := fun _ => .rejected
  contract := fun _ => .ok none
  assessmentExpiry := fun _ => .ok 60100
  boundAssessment := false
  recordRegistry := .ok none

def tx : TransactionAuth.Signed :=
  ⟨⟨some ledger.network,Vector.replicate 50 1,0,[.transfer ⟨⟨2,3,none⟩,4,1⟩],
    some 1200,none,[⟨0,10,275⟩],none,[("validation_fee_assessment",[])],none⟩,
    [0,0,0],.ed25519 (List.replicate 32 0),[],none⟩

def short : Context := { ledger with balance := fun _ => some 304 }
def unavailable : Context := { ledger with reservedFee := fun _ => .deferred }

-- The upper deadline is inclusive. One unit less in the wallet is insufficient.
example : admit ledger tx = .accepted := by decide
example : admit short tx = .rejected := by decide
example : admit unavailable tx = .deferred := by decide

-- An identifier mismatch takes precedence over a deferred registry decode.
example : admit { ledger with registry := some (true,.deferred) } tx = .deferred := by decide
example : admit { ledger with registry := some (false,.deferred) } tx = .rejected := by decide

-- Only one assessment can bind, and its lifetime is in (now, now + 60 s].
example : admit { ledger with boundAssessment := true } tx = .rejected := by decide
example : admit { ledger with assessmentExpiry := fun _ => .ok 60101 } tx = .rejected := by decide
example : admit { ledger with assessmentExpiry := fun _ => .ok 100 } tx = .rejected := by decide
example : admit { ledger with assessmentExpiry := fun _ => .ok 101 } tx = .accepted := by decide

-- A first controller adds 143 gas and exceeds the signed cap.
example : admit { ledger with hasController := fun _ => false } tx = .rejected := by decide

-- The sign bit is reserved. A whole quantity can shed all 28 decimal places.
example : ¬ fits (2^511) := by decide
example : fits ((2^511-1) * 10^28) := by decide

def fixed : Policy := ⟨275,0,0,0,10,20,[]⟩
def debit : Debit := nexus tx fixed none 275

-- Borrowing the fixed base still checks the unsigned byte count.
example : quote fixed (2^64-1) 180 = some 275 := by
  rw [fixed_schedule fixed _ _ (by decide) rfl rfl rfl]
  decide

example : quote fixed (2^64) 180 = none := by
  rw [fixed_schedule fixed _ _ (by decide) rfl rfl rfl]
  decide

-- The specialized one-charge path preserves every outcome.
example : checkFunds ledger tx debit none = .accepted := by
  rw [direct_component ledger tx debit (by decide)]
  decide

example : checkFunds short tx debit none = .rejected := by
  rw [direct_component short tx debit (by decide)]
  decide

example : checkFunds unavailable tx debit none = .deferred := by
  rw [direct_component unavailable tx debit (by decide)]
  decide

end Fastpq.Security.ValidationFee.Tests
