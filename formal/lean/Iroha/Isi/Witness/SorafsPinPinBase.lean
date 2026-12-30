import Iroha.Isi.Witness.SorafsPinPricing
import Iroha.Isi.SorafsPin.PinDefects

/-! Shared base data of the pin-registry witnesses: one-signer council, one provider declaration
with room for the automatic replication order, a funded fee payer and a priced schedule. -/

namespace Iroha.Isi.Witness.SorafsPin.PinBase
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Pin Iroha.Isi.SorafsPin.Pricing

/-- Epoch 1000 (`nowMs / 1000`). -/
def nowMs : Nat := 1000000

def author : AccountId := ⟨1⟩
def treasury : AccountId := ⟨9⟩
def feeAsset : AssetDefId := ⟨1⟩

def signer : Signer := ⟨1, true, 11, true, 0, none⟩

def cfg : Config where
  minReplicas := 1
  maxReplicas := none
  maxRetention := none
  classes := none
  maxManifests := 10
  maxBytes := 1000000000000
  maxManifestsPer := 5
  maxBytesPer := 1000000000000
  maxDepth := 3
  maxFanout := 3
  requireCouncil := false
  quorum := 1
  roster := [signer]
  feeAsset := feeAsset
  treasury := treasury

/-- Storage priced at one XOR per GiB-month so that a pin fee is a positive amount. -/
def schedule : Schedule := { Iroha.Isi.Witness.SorafsPin.Pricing.sched with tiers := [⟨.hot, 10 ^ 28, 10 ^ 27⟩, ⟨.warm, 10 ^ 28, 1⟩, ⟨.cold, 10 ^ 28, 1⟩] }

def provider : Nat := 5

def capacity : Capacity :=
  ⟨provider, 100, 0, 1000000000, some .hot, [(7, 50)], true⟩

/-- No pin, order, alias or usage yet; one provider that can host the automatic order. -/
def emptyState : Pin.State where
  cfg := cfg
  nowMs := nowMs
  height := 10
  blockHashes := fun h => if h = 4 then some 77 else none
  schedule := schedule
  pins := []
  aliases := []
  orders := []
  capacity := [(provider, capacity)]
  owners := fun p => if p = provider then some ⟨20⟩ else none
  completion := fun p => if p = provider then some ⟨⟨20⟩, true⟩ else none
  globalUsage := none
  usage := fun _ => none
  lineage := fun _ => none
  expiry := fun _ _ => false
  marker := fun _ _ => none
  musubiByPin := fun _ => none
  musubi := 0

def env : Env := ⟨fun _ _ => true, fun s _ => some s.musubi, fun _ _ _ => true⟩

/-- The author holds a funded fee balance; the treasury account exists. -/
def ledger : Ledger where
  spec := fun d => if d = feeAsset then some ⟨none⟩ else none
  bal := fun k => if k = ⟨author, feeAsset, .global⟩ then some (10 ^ 29) else none
  supply := fun d => if d = feeAsset then 10 ^ 29 else 0
  account := fun a => a = author || a = treasury

def aliasPermission : Perm := unitPerm "CanBindSorafsAlias"

def authz : Authz := ⟨fun a => if a = author then [aliasPermission] else [], fun _ => [], fun _ => none⟩

def world : World Pin.State := ⟨ledger, authz, emptyState⟩

end Iroha.Isi.Witness.SorafsPin.PinBase
