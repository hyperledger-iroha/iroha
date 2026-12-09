import Iroha.Core.Witness
import Iroha.Isi.Finance.OracleFeeRegistry

/-! A governed validation-fee payout registry.

The registry holds one payout conversion (revision 1, no price tariff, no archived history) that
Parliament enacted at height 200: a constitutional attempt with the nine required bodies, each with
nine seats. Eight bodies carry a finding endorsed by the quorum of six seats, and the policy body a
sealed ballot with eight ayes and one nay, so no confirmation body is needed. Hash functions are
distinct concrete stand-ins for the opaque digests. `registry_active` is the reader's own answer. -/

namespace Iroha.Isi.Witness.FeeRegistry
open Iroha Iroha.Isi.Finance.Oracle Iroha.Isi.Finance.Oracle.Fee

def dig (n : Nat) : Digest := Fin.ofNat _ n

/-! ### The payout -/

def reward : AccountId := ⟨92⟩
def treasury : AccountId := ⟨93⟩
def vault : AccountId := ⟨94⟩
def operator : AccountId := ⟨95⟩
def xor : AssetDefId := ⟨1⟩
def feeAsset : AssetDefId := ⟨2⟩
def providers : List AccountId := [⟨101⟩, ⟨102⟩, ⟨103⟩, ⟨104⟩, ⟨105⟩]

def custody : Custody := ⟨⟨40, treasury⟩, treasury, feeAsset, xor, reward, 1⟩

def payout : Payout :=
  ⟨custody, 41, "autonomous_validation_fee_tick", ⟨42, vault⟩, 43, vault, "sbd/xor", 1, providers,
    10, 100, 60, 600, 500, 100⟩

def kind : Kind := .payout operator payout

/-! ### The certificate -/

def hashes : CertificateHashes where
  attemptId p seq := p + dig (1 + seq.toNat)
  requestId r := dig (1000 + r.role.rank)
  electionId a role seq := a + dig (2000 + 100 * seq.toNat + role.rank)
  bodyId e r := e + r + dig 10000
  ballotId b seq := b + dig (20000 + seq.toNat)
  tleId b k bc h := b + k + bc + dig (30000 + h.toNat)
  endorsementRoot a b r es := es.foldl (· + ·) (a + b + r + dig 40000)
  resultRoot a b x o t _ h := a + b + x + o + dig (50000 + t.aye.toNat + h.toNat)

def proposal : Digest := 70
def effect : Digest := 71
def subject : Digest := 72
def attempt : Digest := hashes.attemptId proposal 0

def roles : List Body :=
  [.rules, .agenda, .interest, .review, .coordination, .mpc, .fma, .oversight, .policy]

def election (r : Body) : Digest := hashes.electionId attempt r 0
def roster (r : Body) : Digest := dig (100 + r.rank)
def bodyId (r : Body) : Digest := hashes.bodyId (election r) (roster r)

def request (r : Body) : Request :=
  ⟨hashes.requestId ⟨0, 0, 0, r, 0, 0, 0, 0, 0, 0⟩, attempt, election r, r, dig (200 + r.rank), 12, 9,
    UInt64.ofNat (10 + 10 * r.rank), UInt64.ofNat (12 + 10 * r.rank), dig (300 + r.rank)⟩

def endorsements : List Digest := [1, 2, 3, 4, 5, 6]

/-- A body that decides by endorsed finding. -/
def findingBody (r : Body) : BodyBinding :=
  let result := dig (400 + r.rank)
  ⟨bodyId r, election r, 0, (request r).id, request r, r, 9, dig (300 + r.rank), dig (500 + r.rank),
    roster r, dig (600 + r.rank), result, UInt64.ofNat (15 + 10 * r.rank),
    some ⟨hashes.endorsementRoot attempt (bodyId r) result endorsements, 6, 6, endorsements⟩, none⟩

def tally : Tally := ⟨9, 9, 8, 1, 0⟩

def ballot : Ballot :=
  let id := hashes.ballotId (bodyId .policy) 0
  ⟨id, 0, hashes.tleId id 81 82 160, 81, 83, 84, 85, 86, 87, 88, 82, 100, 120, 140, 150, 120, 140, 150,
    0, 9, 160, 180, 89, 165, 90, tally, .approved⟩

def policyBody : BodyBinding :=
  ⟨bodyId .policy, election .policy, 0, (request .policy).id, request .policy, .policy, 9, 308, 508,
    roster .policy, 608,
    hashes.resultRoot attempt (bodyId .policy) ballot.id ballot.opening tally .approved 170, 170, none,
    some ballot⟩

def bodyOf (r : Body) : BodyBinding := if r = .policy then policyBody else findingBody r

def cert : Cert :=
  ⟨proposal, effect, subject, none, attempt, 0, .constitutional, 1, 170, 200, roles.map bodyOf⟩

theorem cert_valid : cert.valid hashes = true := by decide +kernel

def auth : Authorization := ⟨operator, proposal, 73, cert, 200⟩

def attemptRow : Attempt where
  frameSize := some 4096
  id := attempt
  seq := 0
  proposal := proposal
  effect := effect
  subject := subject
  version := 1
  risk := .constitutional
  head := none
  pulseDelay := 2
  pulseEpoch := 3
  before := 0
  electionSlots := roles.map fun r => (election r, (request r).height)
  capacitySlots := []
  ballotSequences := [0]
  candidateSnapshots := [[⟨201⟩, ⟨202⟩, ⟨203⟩]]
  riskLocked := true
  electionRoles := roles
  failedSortitions := []
  bindings := roles.map fun r => (r, bodyOf r)
  pipeline := requiredPipeline
  enactmentStage := true
  supersedingHead := none
  executionFailure := none
  enacted := true
  terminal := some 200
  certificate := some cert

/-! ### The registry and its reader -/

def conversion : Conversion := ⟨1, proposal, 74, payout, auth⟩
def registry : Registry := ⟨none, [], [conversion]⟩

def networkPolicy : NetworkPolicy := ⟨xor, 1, 4, 1, 1, 1, 10, 1, 1, ⟨10, by decide⟩⟩

def codec : Codec where
  decodeRegistry bs := if bs = [1] then some registry else none
  registryLen _ := some 4096
  singleKey a := some [UInt8.ofNat a.id]
  identityLength _ := some 40
  certHashes := hashes
  snapshotBytes xs := some (32 * xs.length)
  certificateHash _ := 73
  lifecycleSeal p := some (dig (73 + p.version.toNat))
  policyHash _ := none
  fingerprint k := if k = kind then proposal else 75
  effect k := if k = kind then effect else 76
  subject k := if k = kind then some subject else none
  decodeNetworkPolicy bs := if bs = [2] then some networkPolicy else none
  recordBytes _ _ _ := none
  rewardKey _ _ := none

def registryKey : String := "iroha:validation_fee_policy_registry_v1"

def state : Fee.State where
  parameters k :=
    if k = registryKey then some (registryKey, [1])
    else if k = "sumeragi_npos_parameters" then some ("sumeragi_npos_parameters", [2])
    else none
  proposals d := if d = proposal then some ⟨kind, operator, true⟩ else none
  attempts d := if d = attempt then some attemptRow else none
  smartContracts _ := none

def ledger : Ledger := ⟨fun _ => some ⟨some 9⟩, fun _ => none, fun _ => 0, fun _ => true⟩

/-- After height 200 the registry reader returns exactly the enacted payout. -/
theorem registry_active : active codec state ledger (fun _ => false) 1000 = .ok (some payout) := by
  have h : (match active codec state ledger (fun _ => false) 1000 with
    | .ok (some p) => decide (p = payout) | _ => false) = true := by decide +kernel
  revert h
  split
  · rename_i p hp; intro h; rw [hp, of_decide_eq_true h]
  · intro h; cases h

end Iroha.Isi.Witness.FeeRegistry
