import Iroha.Core.Witness
import Iroha.Isi.Privacy.WalletRecords
import Iroha.Isi.Privacy.WalletCertificates
import Iroha.Isi.Privacy.WalletRequest

/-! Shared base of the KAGEMUSHA wallet witnesses: constant hash and verification functions, one
registered reserve bucket (scheme 5, asset 6, network 3), and one issuer certificate, wallet credential
and receiver request built on it. Every verification accepts; hashes are small constants chosen to be
mutually consistent (`certificate t` is the serial of `t`). -/

namespace Iroha.Isi.Witness.Wallet
open Iroha.Isi.Privacy.Wallet

def hashes : Hashes :=
  ⟨fun _ => 5, fun _ => 6, fun _ => true, fun _ => true, 9, fun t => t.serial, fun _ _ => true,
    fun _ _ => 31, fun _ _ _ _ => 41, fun _ _ _ => true, fun _ _ _ => true, fun _ => true, fun _ => true,
    fun _ => 51, fun _ _ => true, fun _ _ => true, fun _ => 61, fun _ => some 71, fun _ => 81,
    fun _ _ => true, fun _ _ => true, fun _ => true⟩

def scheme : Scheme := ⟨1, 3, 7, 8, 9⟩
/-- A definition identifier with the UUID version 4 and variant 2 bits. -/
def definition : AssetDefId := ⟨4 * 2 ^ 76 + 2 * 2 ^ 62⟩
def asset : Asset := ⟨1, definition, 3, 2⟩
def registration : Registration := ⟨scheme, asset, ⟨2⟩, .global⟩

def ledger : Ledger :=
  ⟨fun d => if d = definition then some ⟨some 2⟩ else none, fun _ => none, fun _ => 0, fun _ => true⟩

def authz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def state : State :=
  ⟨3, some 1, fun _ => false, fun _ => none, fun _ => none, fun _ => none, fun _ => some 3,
    fun k => if k = (5, 6) then some (some registration) else none, fun _ => none, fun _ => none,
    fun _ => none, fun _ => none⟩

def world : World State := ⟨ledger, authz, state⟩

def certificate : Certificate := ⟨1, 5, 0, 7, 21, 3⟩

def evidence : Evidence := ⟨1, 1, 45, 0, 0, 0⟩

def credential : Credential :=
  ⟨1, 5, 6, 41, 77, 8, 9, .tee, evidence, evidence, 1, 0, 0, 31, 1, 0, 0, 21, 3⟩

def request : Request :=
  ⟨1, 5, 6, 0, 0, 0, 41, 77, 51, 10, 0, 0, 0, 0, 1, 71, 1, credential, none, [certificate], 3⟩

/-- Run a program and keep the successor, or the input world if it refuses. -/
def run (p : Prog State Unit) (w : World State) : World State :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

end Iroha.Isi.Witness.Wallet
