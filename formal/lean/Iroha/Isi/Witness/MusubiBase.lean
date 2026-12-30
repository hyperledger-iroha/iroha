import Iroha.Core.Witness
import Iroha.Isi.Musubi.Catalog

/-! Base world of the Musubi success witnesses. Account 1 owns namespace `1` of data space 1 and
registers package `⟨1, none, 5⟩`; providers 1 to 3 (owned by accounts 61 to 63) have completed storage
order 5 for pin 8, whose commitment is the archive `1`. Every hash, signature, canonical-encoding and
proof check accepts (`Crypto` stand-ins), and the fee kernel charges nothing beyond the principal.
The instructions of the registry then chain: each step's world is the successor of the previous
instruction in the model, never a hand-built state, except where a witness says otherwise. -/

namespace Iroha.Isi.Witness.Musubi
open Iroha Iroha.Isi.Musubi Iroha.Isi.Nexus

/-- The program's successor world, or the start world when it refuses. -/
def after {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def me : AccountId := ⟨1⟩
def pkgId : PackageId := ⟨1, none, 5⟩
def nsName : Namespace := ⟨1, none⟩
def relId : ReleaseId := ⟨pkgId, 1⟩

def crypto : Crypto where
  aliasOk := fun _ => true
  aliasLength := fun _ => 5
  bindingDigest := fun _ => 1
  commitmentOk := fun _ => true
  receiptShape := fun _ => true
  receiptOk := fun _ => true
  attestationShape := fun _ => true
  attestationOk := fun _ => true
  setDigest := fun _ _ _ => some 99
  releaseDigest := fun _ => 777
  manifestOk := fun _ => true
  metadataOk := fun _ => true

def pubCrypto : PubCrypto := { crypto with publicationOk := fun _ => true, delegationOk := fun _ => true }

def commitment : Commitment := ⟨1, 2, 3, 4, 5, 1000, 6, 1000, 7, 8, 9, 1, 1⟩
def receipt : Receipt := ⟨1, me, 1, 6, 1000, 1, ⟨61⟩, 11, 500, 2000, 0⟩
def completion (p : Nat) : Completion := ⟨p, ⟨60 + p⟩, ⟨60 + p⟩, ⟨60 + p⟩, 0, 1, 1, 3, 13⟩
def attestation (p : Nat) : Attestation :=
  ⟨1, 1, 5, completion p, 7, 8, 11, 9, 21, 100 + p, 3⟩
def pin : Pin := ⟨true, 2, 3, 4, 5, 1000, 3, 500⟩
def order : Order := ⟨5, 8, 2, 400, true, [completion 1, completion 2, completion 3]⟩

def emptyArc : Arc where
  archives := []
  availability := []
  refs := []
  attestations := []
  locations := []
  byPin := []
  byOrder := [(5, ⟨5, commitment, .preLocation⟩)]
  byProvider := []
  shortfall := 0
  pins := fun p => if p = 8 then some pin else none
  orders := fun o => if o = 5 then some order else none
  providerOwners := fun p => if p = 1 ∨ p = 2 ∨ p = 3 then some ⟨60 + p⟩ else none

def policy : Policy := ⟨.open_, 1, [], ⟨1, 100, 50, 25, 10, 5⟩⟩

def state0 : State where
  height := 10
  timeMs := 1000
  network := 1
  blockHash := 20
  hashes := [11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26]
  aliasSpace := fun a => if a = 1 then some 1 else none
  nsOwner := fun n => if n = nsName then some (me, 1) else none
  accountSpaces := fun _ => none
  feeAsset := ⟨1⟩
  treasury := ⟨99⟩
  policy := policy
  namespaces := []
  gov := ⟨[], [], [], []⟩
  arc := emptyArc
  idx := ⟨[], [], 1, [(1, 5, 15)], [], []⟩
  aliases := []
  history := []
  assetTables := 0

def feeKernel : Fee.Kernel := ⟨fun _ _ n _ _ _ => some ([], n)⟩

/-- Account 1 holds 10 whole units of the fee asset; account 99 (the treasury) exists. -/
def mledger : Ledger :=
  ⟨fun d => if d = ⟨1⟩ then some ⟨none⟩ else none,
   fun k => if k = ⟨me, ⟨1⟩, .global⟩ then some (10 * 10 ^ 28) else none, fun _ => 10 * 10 ^ 28,
   fun a => decide (a = me ∨ a = ⟨99⟩ ∨ a.id = 2)⟩
def mauthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def w0 : World State := ⟨mledger, mauthz, state0⟩

/-- Time passes by one block. -/
def tick (w : World State) : World State :=
  { w with fam := { w.fam with height := w.fam.height + 1 } }

end Iroha.Isi.Witness.Musubi
