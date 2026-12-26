import Iroha.Isi.Asset.FiTypes

/-! Asset-owner FI eligibility, FI-authenticated references, and wallet-approved links.
Revocation retains the row and its revision. All three operations write a single canonical
smart-contract-state frame and leave every shared ledger entry and grant untouched. -/
namespace Iroha.Isi.Asset.Fi

def member (s : State) (k : OwnerKey) : Row Policy :=
  (value (s.binding k)).bind fun b => s.policy (k.1,b.uid)

def memberChecks (s : State) (k : OwnerKey) : Checks :=
  let br := s.binding k
  let pr := member s k
  [(validRow br (bindingValid k), .policy),
   (br.isSome, .policy),
   (validRow pr (fun p => policyShape p && p.asset == k.1 &&
     (value br).any (fun b => b.uid == p.uid)), .policy),
   ((value pr).any (fun p => p.accounts.contains k.2), .policy)]

def writeFi (v : Eligibility) (s : State) : State :=
  {s with fi := update s.fi v.key (some (writeRow s.fiSize v))}

/-- `ensure_staking_custody_stays_enabled`, which runs only for a row that disables its FI. A
malformed enrollment row refuses before the custody comparison. -/
def disableChecks (v : Eligibility) (s : State) : Checks :=
  let e := s.enrollment v.asset
  [(v.enabled || validRow e (enrollmentValid v.asset), .policy),
   (v.enabled || e.isNone || !(s.staking.accounts v.asset).contains v.fi, .policy)]

def fiChecks (a : AccountId) (v : Eligibility) (w : World State) : Checks :=
  let s := w.fam
  let old := s.fi v.key
  [((w.ledger.spec v.asset).isSome, .notFound),
   (s.owner v.asset == a && s.global v.asset, .policy),
   (w.ledger.account v.fi, .notFound),
   ((s.binding v.key).isNone, .policy),
   (!s.systemOccupied v.key, .policy),
   (!s.escrows.any (fun e => e.custody == v.fi), .policy),
   (validRow old (fiValid v.key), .policy),
   (nextRevision ((value old).map Eligibility.rev) v.rev, .policy)] ++ disableChecks v s ++
  [((s.fiSize v).isSome, .policy)]

def setFi (a : AccountId) (v : Eligibility) := install (fiChecks a v) (writeFi v)

theorem setFi_ok (a v) (w w' : World State) :
    (setFi a v).run w = .ok ((),w') ↔
      passed (fiChecks a v w) = true ∧ w' = {w with fam := writeFi v w.fam} :=
  install_ok _ _ _ _
theorem setFi_within (a v) : (setFi a v).Within Effects.tables := install_within _ _
theorem setFi_authority {a v w w'} (h : (setFi a v).run w = .ok ((),w')) :
    w.fam.owner v.asset = a ∧ w.fam.global v.asset = true := by
  have g := ((setFi_ok _ _ _ _).1 h).1
  simp [passed, fiChecks] at g
  exact g.2.1
theorem setFi_revision {a v w w'} (h : (setFi a v).run w = .ok ((),w')) :
    v.rev = ((value (w.fam.fi v.key)).map Eligibility.rev).getD 0 + 1 ∧
    value (w'.fam.fi v.key) = some v := by
  obtain ⟨g,rfl⟩ := (setFi_ok _ _ _ _).1 h
  simp [passed, fiChecks, nextRevision] at g
  exact ⟨g.2.2.2.2.2.2.2.1.1, by simp [writeFi,update,value,writeRow]⟩

/-- While enrollment governs the currency, no FI that a due slash debits or credits is disabled. -/
theorem setFi_staking {a v w w'} (h : (setFi a v).run w = .ok ((),w')) (off : v.enabled = false)
    (governed : (w.fam.enrollment v.asset).isSome) : v.fi ∉ w.fam.staking.accounts v.asset := by
  have g := ((setFi_ok _ _ _ _).1 h).1
  simp only [passed, fiChecks, List.all_append, Bool.and_eq_true] at g
  have d := g.1.2
  simp only [disableChecks, off, List.all_cons, List.all_nil, Bool.false_or, Bool.and_true,
    Bool.and_eq_true, Bool.or_eq_true] at d
  obtain ⟨_, n | n⟩ := d
  · rw [Option.isNone_iff_eq_none.1 n] at governed; cases governed
  · simpa using n

def writeAtt (v : Attestation) (s : State) : State :=
  {s with att := update s.att v.key (some (writeRow s.attSize v))}

def attChecks (a : AccountId) (v : Attestation) (w : World State) : Checks :=
  let s := w.fam
  let k := (v.asset,v.fi)
  let f := s.fi k
  let old := s.att v.key
  [(v.fi == a && v.wallet != v.fi && v.ref != 0, .policy),
   (validRow f (fiValid k), .policy), (f.isSome, .policy),
   (!v.enabled || (value f).any Eligibility.enabled, .policy),
   (w.ledger.account v.wallet, .notFound),
   (validRow old (attValid v.key), .policy),
   (nextRevision ((value old).map Attestation.rev) v.rev, .policy),
   ((s.attSize v).isSome, .policy)]

def setAtt (a : AccountId) (v : Attestation) := install (attChecks a v) (writeAtt v)

theorem setAtt_ok (a v) (w w' : World State) :
    (setAtt a v).run w = .ok ((),w') ↔
      passed (attChecks a v w) = true ∧ w' = {w with fam := writeAtt v w.fam} :=
  install_ok _ _ _ _
theorem setAtt_within (a v) : (setAtt a v).Within Effects.tables := install_within _ _
theorem setAtt_authority {a v w w'} (h : (setAtt a v).run w = .ok ((),w')) : v.fi = a := by
  have g := ((setAtt_ok _ _ _ _).1 h).1
  simp [passed, attChecks] at g
  exact g.1.1.1
theorem setAtt_revision {a v w w'} (h : (setAtt a v).run w = .ok ((),w')) :
    v.rev = ((value (w.fam.att v.key)).map Attestation.rev).getD 0 + 1 ∧
    value (w'.fam.att v.key) = some v := by
  obtain ⟨g,rfl⟩ := (setAtt_ok _ _ _ _).1 h
  simp [passed, attChecks, nextRevision] at g
  exact ⟨g.2.2.2.2.2.2.1.1, by simp [writeAtt,update,value,writeRow]⟩

def writeLink (v : Link) (s : State) : State :=
  {s with links := update s.links v.key (some (writeRow s.linkSize v))}

def linkChecks (a : AccountId) (v : Link) (expected : Nat) (w : World State) : Checks :=
  let s := w.fam
  let old := s.links v.key
  let k := (v.asset,v.fi)
  let f := s.fi k
  let r := s.att v.toAttestation.key
  [(linkShape v,.policy), (v.wallet == a,.policy)] ++ memberChecks s v.key ++
    [((value (member s v.key)).any (fun p => p.rev == expected), .policy),
     (validRow old (fun x => linkShape x && x.key == v.key), .policy),
     (nextRevision ((value old).map (fun x => x.rev)) v.rev,.policy),
     (validRow f (fiValid k),.policy), (f.isSome,.policy),
     (validRow r (attValid v.toAttestation.key),.policy), (r.isSome,.policy),
     (!v.enabled || ((value f).any (fun x => x.enabled && x.rev == v.fiRev) &&
       (value r).any (fun x => x.enabled && x.rev == v.attRev)),.policy),
     (v.controller.all (fun c => (s.instanceHash c).isSome &&
        s.addressForSubject (s.subjectForAddress c) == some c),.policy),
     ((s.linkSize v).isSome,.policy)]

def setLink (a : AccountId) (v : Link) (expected : Nat) :=
  install (linkChecks a v expected) (writeLink v)

theorem setLink_ok (a v n) (w w' : World State) :
    (setLink a v n).run w = .ok ((),w') ↔
      passed (linkChecks a v n w) = true ∧ w' = {w with fam := writeLink v w.fam} :=
  install_ok _ _ _ _
theorem setLink_within (a v n) : (setLink a v n).Within Effects.tables := install_within _ _
theorem setLink_authority {a v n w w'} (h : (setLink a v n).run w = .ok ((),w')) : v.wallet = a := by
  have g := ((setLink_ok _ _ _ _ _).1 h).1
  simp [passed, linkChecks] at g
  grind
theorem setLink_revision {a v n w w'} (h : (setLink a v n).run w = .ok ((),w')) :
    v.rev = ((value (w.fam.links v.key)).map (fun x => x.rev)).getD 0 + 1 ∧
    value (w'.fam.links v.key) = some v := by
  obtain ⟨g,rfl⟩ := (setLink_ok _ _ _ _ _).1 h
  simp [passed, linkChecks, nextRevision] at g
  refine ⟨?_, by simp [writeLink,update,value,writeRow]⟩
  grind

isi "iroha.asset.fi.set.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_fi.rs::impl Execute for SetAssetFiV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi.rs::fn next_revision(",
    "crates/iroha_core/src/state/asset_fi.rs::fn fi_with_owner(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn binding(",
    "crates/iroha_core/src/state/asset_uid.rs::fn binding_with_owner(",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::fn system_with_owner(",
    "crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::pub(crate) fn ensure_staking_custody_stays_enabled(",
    "crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::fn staking_custody<",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::pub fn enrollment_with_owner(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn encode<"]
  model := setFi
  characterization := [setFi_ok]
  effects := [setFi_within]
  authority := [setFi_authority]
  invariant := [setFi_revision, setFi_staking]

isi "iroha.asset.fi.link.attestation.set.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_fi.rs::impl Execute for SetAssetFiLinkAttestationV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi.rs::fn next_revision(",
    "crates/iroha_core/src/state/asset_fi.rs::fn fi_with_owner(",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn attestation(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn encode<"]
  model := setAtt
  characterization := [setAtt_ok]
  effects := [setAtt_within]
  authority := [setAtt_authority]
  invariant := [setAtt_revision]

isi "iroha.asset.fi.link.set.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_fi.rs::impl Execute for SetAssetFiLinkV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi.rs::fn next_revision(",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn validate_link_shape(",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn link(",
    "crates/iroha_core/src/state/asset_fi.rs::fn fi_with_owner(",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn attestation(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn member_policy(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn binding(",
    "crates/iroha_core/src/state/asset_uid.rs::fn binding_with_owner(",
    "crates/iroha_core/src/state/asset_uid.rs::fn validate_binding(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn policy(",
    "crates/iroha_data_model/src/asset/uid.rs::fn validate_uid_shape(",
    "crates/iroha_data_model/src/asset/uid.rs::pub fn validate_shape(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn encode<"]
  model := setLink
  characterization := [setLink_ok]
  effects := [setLink_within]
  authority := [setLink_authority]
  invariant := [setLink_revision]

end Iroha.Isi.Asset.Fi
