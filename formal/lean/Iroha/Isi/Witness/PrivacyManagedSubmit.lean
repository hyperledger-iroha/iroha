import Iroha.Isi.Witness.PrivacySubmissionBase
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Witness.PrivacyManagedPools
import Iroha.Isi.Privacy.ManagedSubmissions

/-! Success witnesses of the three proof-managed transfers (FCMP++, IVM private note, PQ-MASP). Each pool
is at epoch 1 with one genesis leaf; the submission spends one fresh input and appends one output, with
an accepting verifier. The IVM transition is balanced (no public leg), so the bridge state is inert. -/

namespace Iroha.Isi.Witness.PrivacyManagedSubmit
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Managed Iroha.Isi.Privacy.Managed.Submit
open Iroha.Isi.Privacy.Managed.Snapshot Iroha.Isi.Witness.Privacy
open Iroha.Isi.Witness.PrivacyManagedPools (crypto reserve route)

def evidence : Evidence :=
  ⟨submissionCrypto, crypto, fun _ _ => some 5, fun _ => true, fun _ => some 61, fun _ => some 62,
    fun _ _ _ => true⟩

/-- Pool of one genesis leaf (payload `p`, digest 7, genesis height 9) at epoch 1. -/
def pool (p : Payload) (genesis : List Item) : Tables :=
  let g := p.group
  let acc := (build crypto p).getD default
  let root := acc.historyRoot crypto
  let cf : Snapshot.Config := ⟨⟨p, 7, root, acc, 1, 9⟩, g, 7⟩
  let latest : Root := ⟨⟨1, root⟩, 7, g.protocol, .bootstrap 9⟩
  ⟨fun x => if x = g then some cf else none,
    fun x => if x = g ∧ g.protocol ≠ .fcmp then genesis else [],
    fun x => if x = g ∧ g.protocol = .fcmp then genesis else [],
    fun x => if x = g then [latest] else [], fun x => if x = g then some ⟨latest, 1, none⟩ else none, 10⟩

def worldOf (t : Tables) : World Submit.State :=
  ⟨⟨fun d => if d = ⟨3⟩ then some ⟨none⟩ else none, fun _ => none, fun _ => 0, fun a => a == ⟨2⟩⟩, govAuthz,
    ⟨submissionState, t, fun _ _ => none,
      ⟨fillNumeric, ⟨fun _ => none⟩,
        ⟨none, none, fun _ => false, fun _ => none, fun _ => none, fun _ => none, fun _ => none⟩,
        fun _ _ => none, fun _ _ _ => none⟩, 10, 10⟩⟩

/-- Ciphertext bytes: the four-byte tag then ones. -/
def blob (tag : String) (size : Nat) : List UInt8 := tag.toUTF8.data.toList ++ List.replicate (size - 4) 1

/-! ## PQ-MASP -/

def maspBootstrap : Payload := .masp 1 ⟨3⟩ [11]
def maspPool : Tables := pool maspBootstrap [⟨11, none, 7, 0, .bootstrap 9⟩]
def maspRoot : Nat := ((build crypto maspBootstrap).getD default).historyRoot crypto

def maspStatement : Statement :=
  ⟨⟨3⟩, 1, 1, [⟨1, 61, 31, blob "PQE1" 1344⟩], .masp 4 62 ⟨maspRoot, [21], [31], 1⟩⟩

theorem masp_succeeds :
    (PqMaspTransition.exec evidence gov (envelope .masp maspStatement)).succeeds (worldOf maspPool) = true := by
  decide +kernel
witness "iroha.privacy.submit_proof.v1" / "PqMaspTransition" := masp_succeeds

/-! ## IVM private note -/

def ivmBootstrap : Payload := .ivm 1 4 reserve [11]
def ivmPool : Tables := pool ivmBootstrap [⟨11, none, 7, 0, .bootstrap 9⟩]
def ivmRoot : Nat := ((build crypto ivmBootstrap).getD default).historyRoot crypto

def ivmStatement : Statement :=
  ⟨⟨3⟩, 1, 1, [⟨1, 61, 31, blob "IPNE" 224⟩], .ivm 4 5 ⟨ivmRoot, [21], [31], 1⟩ ⟨.global, .balanced, 0⟩⟩

theorem ivm_succeeds :
    (IvmPrivateNoteTransition.exec evidence gov (envelope .ivm ivmStatement)).succeeds (worldOf ivmPool) = true := by
  decide +kernel
witness "iroha.privacy.submit_proof.v1" / "IvmPrivateNoteTransition" := ivm_succeeds

/-! ## FCMP++ -/

def tuple : Output := ⟨5, 6, 7⟩
def fcmpBootstrap : Payload := .fcmp 1 ⟨3⟩ [tuple]
def fcmpPool : Tables := pool fcmpBootstrap [⟨5, some tuple, 7, 0, .bootstrap 9⟩]

def fcmpStatement : Statement :=
  ⟨⟨3⟩, 1, 1, [⟨1, 61, 15, blob "IFCE" 280⟩],
    .fcmp 1 56 [⟨1, 2, 3, 4, 41⟩] [⟨15, 16, 17⟩]⟩

theorem fcmp_succeeds :
    (FcmpTransfer.exec evidence gov (envelope .fcmp fcmpStatement)).succeeds (worldOf fcmpPool) = true := by
  decide +kernel
witness "iroha.privacy.submit_proof.v1" / "FcmpTransfer" := fcmp_succeeds

end Iroha.Isi.Witness.PrivacyManagedSubmit
