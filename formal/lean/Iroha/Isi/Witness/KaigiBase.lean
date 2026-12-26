import Iroha.Core.Witness
import Iroha.Isi.Kaigi.Health

/-! Base world of the Kaigi success witnesses: accounts 1 (host), 2 (guest), 11 to 13 (relays) exist
in domain 1, every account is its own active lineage, the proof checks are all accepting, and one
public call (domain 1, name 1) hosted by account 1 is stored. -/

namespace Iroha.Isi.Witness.Kaigi
open Iroha Iroha.Isi.Kaigi

def host : AccountId := ⟨1⟩
def guest : AccountId := ⟨2⟩
def relay1 : AccountId := ⟨11⟩
def relay2 : AccountId := ⟨12⟩
def relay3 : AccountId := ⟨13⟩
def callId : CallId := ⟨1, 1⟩
def newId : CallId := ⟨1, 2⟩

def pureOps : Pure where
  rosterRoot := fun _ => 0
  size := fun _ => 600
  literalBytes := fun _ => 60
  relaySize := fun _ _ => 10
  feedbackSize := fun _ _ => 10
  keyOk := fun _ => true
  participantRoot := fun _ _ _ _ _ _ => 0
  verifyAuth := fun _ _ _ _ => true
  verifyUsage := fun _ _ _ _ _ _ _ _ _ => true

def ctx : Ctx := ⟨1, 10, 100, pureOps, fun _ _ => true⟩

def lineage : Lineage where
  graphOk := fun _ => true
  component := fun a => [a]
  terminal := fun a => a
  live := fun a => some (some a)
  home := fun _ => some 1
  aliasActive := fun _ => true

/-- An active public call hosted by `host`, nobody joined. -/
def callRec : Record where
  id := callId
  host := host
  billing := none
  limit := none
  isPrivate := false
  manifest := none
  hostCommitment := none
  root := 0
  roster := []
  seats := []
  nullifiers := []
  usage := []
  ended := false
  createdAt := 50
  endedAt := none
  duration := 0
  gas := 0
  segments := 0
  participants := []
  noted := []
  rest := 0
  authenticated := false
  admission := []
  hostOtherEntries := 0
  rate := 36000

def relayRec : Relay := ⟨7, 5, relayLeaseMs⟩

def kstate : State where
  domains := fun d => d == 1
  calls := fun id => if id = callId then some callRec else none
  relays := fun d a => if d = 1 && (a = relay1 || a = relay2 || a = relay3) then some relayRec else none
  feedback := fun _ _ => none
  registry := [(relay1, 1), (relay2, 1), (relay3, 1)]
  allow := fun _ => none
  deps := fun a => if a = host then [.call callId] else []
  lineage := lineage
  authVerifier := some ⟨true, fun _ => true, true, 1000⟩
  usageVerifier := some ⟨true, fun _ => true, true, 1000⟩
  proofs := []
  metadataLimit := 1000000

def kledger : Ledger :=
  ⟨fun _ => none, fun _ => none, fun _ => 0, fun a => decide (a.id ≤ 100)⟩
def kauthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def base : World State := ⟨kledger, kauthz, kstate⟩

/-- The world in which `r` is the stored call and the dependency index lists exactly its dependents. -/
def withCall (r : Record) : World State :=
  { base with fam := { kstate with
      calls := fun id => if id = callId then some r else none
      deps := fun a => if r.dependents.contains a then [.call callId] else [] } }

def noArtifacts : Artifacts := ⟨none, none, none, none⟩

/-- A route over the three registered relays that expires after `ctx.now`. -/
def route : Manifest := ⟨[⟨relay1, 7, 1⟩, ⟨relay2, 7, 1⟩, ⟨relay3, 7, 1⟩], 200⟩

end Iroha.Isi.Witness.Kaigi
