import Iroha.Isi.Witness.PrivacyBase
import Iroha.Isi.Privacy.X509TrustAnchor
import Iroha.Isi.Privacy.X509CertificatePolicy
import Iroha.Isi.Privacy.X509Crl

/-! Success witnesses of the X.509 governance instructions (trust anchors, certificate policies and
CRLs: register, rotate, revoke). Every record carries the digest 99 under the constant record hash;
the worlds after the first registrations are computed by running the registered models. -/

namespace Iroha.Isi.Witness.PrivacyX509
open Iroha.Isi.Privacy Iroha.Isi.Privacy.X509 Iroha.Isi.Witness.Privacy

def crypto : Crypto := ⟨fun _ _ => 99, fun _ _ _ => some 5, fun _ _ _ => some 100⟩

def start : World State :=
  ⟨emptyLedger, govAuthz, ⟨ctx, 1000000, policy, budget, [], fun _ => none, fun _ => []⟩⟩

/-- Run a program and keep the successor, or the input world if it refuses. -/
def run (p : Prog State Unit) (w : World State) : World State :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def hdr (epoch : Nat) (previous : Option Nat) (active : Bool) : Header := ⟨1, epoch, previous, active, 99⟩

def anchor (store root epoch : Nat) : Anchor := ⟨store, root, epoch⟩
def certPolicy (digest : Nat) : CertPolicy := ⟨1, digest, ⟨1, by decide⟩, [0], [1]⟩
def crl (number der thisUpdate : Nat) : Crl := ⟨1, number, der, 6, thisUpdate, 2000⟩

/-! ## Trust anchors -/

theorem anchor_register :
    (TrustAnchorInstructions.register crypto gov (hdr 1 none true) (anchor 4 5 1)).succeeds start = true := by
  decide +kernel
witness "iroha.privacy.register_zk_x509_trust_anchor.v1" := anchor_register

/-- The same state in a later transaction: the per-transaction action counters are reset. -/
def later (w : World State) : World State := { w with fam := { w.fam with budget := budget } }

def withAnchor : World State :=
  later (run (TrustAnchorInstructions.register crypto gov (hdr 1 none true) (anchor 4 5 1)) start)

theorem anchor_rotate :
    (TrustAnchorInstructions.rotate crypto gov (hdr 2 (some 99) true) (anchor 6 7 2) 99).succeeds withAnchor = true := by
  decide +kernel
witness "iroha.privacy.rotate_zk_x509_trust_anchor.v1" := anchor_rotate

theorem anchor_revoke :
    (TrustAnchorInstructions.revoke crypto gov (hdr 2 (some 99) false) (anchor 4 5 1) 99).succeeds withAnchor = true := by
  decide +kernel
witness "iroha.privacy.revoke_zk_x509_trust_anchor.v1" := anchor_revoke


/-! ## Certificate policies -/

section Policies
open CertificatePolicyInstructions

theorem policy_register :
    (register crypto gov (hdr 1 none true) (certPolicy 3)).succeeds withAnchor = true := by decide +kernel
witness "iroha.privacy.register_zk_x509_certificate_policy.v1" := policy_register

def withPolicy : World State := later (run (register crypto gov (hdr 1 none true) (certPolicy 3)) withAnchor)

theorem policy_rotate :
    (rotate crypto gov (hdr 2 (some 99) true) (certPolicy 4) 99).succeeds withPolicy = true := by decide +kernel
witness "iroha.privacy.rotate_zk_x509_certificate_policy.v1" := policy_rotate

theorem policy_revoke :
    (revoke crypto gov (hdr 2 (some 99) false) (certPolicy 3) 99).succeeds withPolicy = true := by decide +kernel
witness "iroha.privacy.revoke_zk_x509_certificate_policy.v1" := policy_revoke

end Policies

/-! ## Revocation lists -/

def policyWorld : World State := withPolicy

section Lists
open CrlInstructions

theorem crl_register :
    (register crypto gov (hdr 1 none true) (crl 1 5 900)).succeeds (policyWorld) = true := by decide +kernel
witness "iroha.privacy.register_zk_x509_crl.v1" := crl_register

def withCrl : World State := later (run (register crypto gov (hdr 1 none true) (crl 1 5 900)) policyWorld)

theorem crl_rotate :
    (rotate crypto gov (hdr 2 (some 99) true) (crl 2 7 950) 99).succeeds withCrl = true := by decide +kernel
witness "iroha.privacy.rotate_zk_x509_crl.v1" := crl_rotate

theorem crl_revoke :
    (revoke crypto gov (hdr 2 (some 99) false) (crl 1 5 900) 99).succeeds withCrl = true := by decide +kernel
witness "iroha.privacy.revoke_zk_x509_crl.v1" := crl_revoke

end Lists

end Iroha.Isi.Witness.PrivacyX509
