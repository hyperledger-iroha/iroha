import Iroha.Isi.Musubi.Retire

/-! Publication evidence: the registry snapshot, the resolution proof, the archive attestations and
the authority to claim a package. All read-only. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

/-- `MusubiRegistrySnapshotV1`. -/
structure Snapshot where
  height : Nat
  hash : Nat
  index : Nat

/-- A dependency edge of a lock node: alias, package, requirement, kind, selected release. -/
structure Edge where
  alias : Nat
  package : PackageId
  requirement : Nat
  normal : Bool
  selected : ReleaseId

structure Node where
  release : ReleaseId
  digest : Nat
  archive : Nat
  source : Nat
  interface : Nat
  abi : Nat
  edges : List Edge

structure Delegation where
  binding : Nat
  owner : AccountId
  generation : Nat
  delegate : AccountId
  expires : Nat
  signature : Nat

structure PublishMsg where
  ns : Namespace
  manifest : Manifest
  snapshot : Snapshot
  nodes : List Node
  roots : List ReleaseId
  policyRev : Nat
  expected : Option Nat
  delegation : Option Delegation

structure PubCrypto extends Crypto where
  /-- Canonical shape of the namespace and of the complete publication. -/
  publicationOk : PublishMsg → Bool
  /-- `MusubiNamespaceDelegationV1::validate` and its signature by the owner. -/
  delegationOk : Delegation → Bool

/-! ## Snapshot -/

/-- `validate_publication_snapshot_anchor`. -/
def State.anchored (s : State) (x : Snapshot) : Bool :=
  x.hash != 0 && x.index != 0 && hashAt s.hashes x.height == some x.hash &&
  decide (x.height ≤ s.hashes.length) && decide (x.index ≤ s.idx.revision)

def State.checkpoint (s : State) (n : Nat) : Option Snapshot :=
  (s.idx.checkpoints.find? (fun e => e.1 == n)).map fun e => ⟨e.2.1, e.2.2, e.1⟩

def State.nextCheckpoint (s : State) (n : Nat) : Option Snapshot :=
  (s.idx.checkpoints.find? (fun e => decide (n < e.1))).map fun e => ⟨e.2.1, e.2.2, e.1⟩

/-- `validate_publication_snapshot_history`: the claimed revision was active at that height. -/
def State.snapshotOk (s : State) (x : Snapshot) : Bool :=
  s.anchored x &&
  (s.checkpoint x.index).any (fun c => s.anchored c && decide (c.height ≤ x.height)) &&
  (s.nextCheckpoint x.index).all (fun c => s.anchored c && decide (x.height < c.height))

/-! ## Resolution proof -/

def edgesMatch : List (Nat × PackageId × Nat) → List Edge → Bool
  | [], [] => true
  | d :: ds, e :: es => d.1 == e.alias && d.2.1 == e.package && d.2.2 == e.requirement && e.normal &&
      edgesMatch ds es
  | _, _ => false

/-- The resolver row of one node was finalized and fresh-selectable at the snapshot. -/
def State.nodeOk (s : State) (x : Snapshot) (n : Node) : Bool :=
  (s.idx.rows.get n.release).any fun r =>
    r.valid && decide (r.storage.index ≤ x.index ∧ r.index ≤ x.index ∧ r.storage.height ≤ x.height) &&
    (r.storage.height != x.height || r.storage.hash == x.hash) &&
    hashAt s.hashes r.storage.height == some r.storage.hash && decide (r.yank.height ≤ x.height) &&
    r.selectable && r.digest == n.digest && r.archive == n.archive && r.source == n.source &&
    r.interface == n.interface && r.abi == n.abi && edgesMatch r.dependencies n.edges

def Node.next (n : Node) : List ReleaseId := (n.edges.filter (·.normal)).map (·.selected)

/-- Releases reachable over normal edges; a missing node refuses. -/
def reach (ns : List Node) : Nat → List ReleaseId → List ReleaseId → Option (List ReleaseId)
  | 0, _, _ => none
  | _ + 1, [], seen => some seen
  | f + 1, r :: t, seen =>
    if seen.contains r then reach ns f t seen
    else match ns.find? (fun n => n.release == r) with
      | none => none
      | some n => reach ns f (n.next ++ t) (r :: seen)

def fuel (m : PublishMsg) : Nat := m.roots.length + (m.nodes.map (fun n => n.edges.length)).sum + 1

def distinctCount (l : List ReleaseId) : Nat := l.eraseDups.length

/-- `validate_resolution_proof`. -/
def State.proofOk (s : State) (m : PublishMsg) : Bool :=
  m.nodes.all (s.nodeOk m.snapshot) &&
  (reach m.nodes (fuel m) m.roots []).any (fun l => l.length == distinctCount (m.nodes.map (·.release)))

/-! ## Archive evidence -/

/-- One location's records all attest this release. -/
def recordsMatch (m : Manifest) (a : Archive) (rs : List AttRecord) : Bool :=
  rs.all fun r => r.attestation.semantic == m.semantic && r.attestation.lock == m.lock &&
    r.attestation.bundle == a.commitment.bundle && r.attestation.descriptor == a.commitment.descriptor &&
    r.attestation.source == a.commitment.source

/-- Providers with a matching attestation, over all locations of the archive. -/
def State.attested (C : Crypto) (s : State) (m : Manifest) (a : Archive) : List Nat → List Nat → Option (List Nat)
  | [], acc => some acc
  | l :: t, acc =>
    match (s.arc.locations.get (a.id, l)).bind (s.arc.locationRecords C a) with
    | none => none
    | some rs => if recordsMatch m a rs then
        s.attested C m a t (union acc (rs.map (fun r => r.attestation.completion.provider))) else none

/-- `validate_publication_archive_evidence`. -/
def State.evidenceOk (C : Crypto) (s : State) (m : Manifest) (a : Archive) (who : AccountId) : Bool :=
  a.receipt.publisher == who && a.receipt.semantic == m.semantic &&
  (s.attested C m a a.locations []).any (fun ps => decide (minReplicas ≤ ps.length))

/-! ## Claiming a package -/

def delegated (C : PubCrypto) (b : Binding) (o : AccountId) (g h : Nat) (a : AccountId) (d : Delegation) : Bool :=
  d.binding == C.bindingDigest b && d.owner == o && d.generation == g && d.delegate == a &&
  decide (h ≤ d.expires) && C.delegationOk d

/-- `namespace_binding_for_package` and `ensure_namespace_claim_authority`. -/
def State.claim (C : PubCrypto) (s : State) (a : AccountId) (m : PublishMsg) : Option Binding :=
  match s.namespaces.get m.ns with
  | none => none
  | some b =>
    match s.nsAuthority b with
    | none => none
    | some (o, g) =>
      if b.home == m.manifest.release.package.ds && b.scope == m.manifest.release.package.scope && b.valid &&
          g != 0 && (o == a || m.delegation.any (delegated C b o g s.height a)) then some b else none

theorem claim_authority {C : PubCrypto} {s : State} {a : AccountId} {m : PublishMsg} {b : Binding}
    (h : s.claim C a m = some b) : s.namespaces.get m.ns = some b ∧ ∃ o g, s.nsAuthority b = some (o, g) ∧
      (o = a ∨ ∃ d, m.delegation = some d ∧ d.owner = o ∧ d.delegate = a ∧ s.height ≤ d.expires ∧
        C.delegationOk d = true) := by
  unfold State.claim at h
  split at h
  · cases h
  · rename_i b' hb
    split at h
    · cases h
    · rename_i o g ho
      split at h
      · rename_i hc
        cases h
        refine ⟨hb, o, g, ho, ?_⟩
        simp only [Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq] at hc
        rcases hc.2 with h1 | h1
        · exact Or.inl h1
        · cases hd : m.delegation with
          | none => rw [hd] at h1; cases h1
          | some d =>
            rw [hd] at h1
            simp only [Option.any_some, delegated, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at h1
            exact Or.inr ⟨d, rfl, h1.1.1.1.1.2, h1.1.1.2, h1.1.2, h1.2⟩
      · cases h

end Iroha.Isi.Musubi
