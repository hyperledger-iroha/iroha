import Iroha.Isi.Musubi.Records

/-! Replication evidence of an archive: the order binding, provider attestations, and the providers
that currently back a location. These are read-only; a failed evidence check is one refusal. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

def Arc.archiveRefs (x : Arc) (i : Nat) : Option (List ReleaseId) := x.refs.get i

/-- `ensure_archive_manager`: the registrant before any release, afterwards the location capability
in every package that references the archive. -/
def State.manages (s : State) (a : Archive) (who : AccountId) (can : PackageId → Bool) : Bool :=
  match (s.arc.refs.get a.id).filter (fun r => !r.isEmpty) with
  | none => a.registeredBy == who
  | some rs => rs.all (fun r => can r.package)

/-- `MusubiReplicationOrderLocationReferenceV1::validate` (the encoded length bound is opaque). -/
def OrderRef.valid (C : Crypto) (o : OrderRef) : Bool :=
  o.commitment.valid C && o.order != 0 && o.commitment.id != 0 && match o.life with
    | .preLocation => true
    | .active k => k.1 == o.commitment.id && k.2 != 0
    | .retired k ps => k.1 == o.commitment.id && k.2 != 0 && !ps.isEmpty &&
        decide (ps.length ≤ maxProviders) && ps.all (· != 0) && ascendingNats ps

/-- `validate_replication_order_archive_binding`. -/
def Arc.binding (C : Crypto) (x : Arc) (a : Archive) (order : Nat) : Option OrderLife :=
  if !a.valid C then none else
  match x.byOrder.get order with
  | none => none
  | some o => if o.valid C && o.order == order && o.commitment == a.commitment then some o.life else none

def OrderLife.retiredB : OrderLife → Bool
  | .retired _ _ => true
  | _ => false

def hashAt (hashes : List Nat) (h : Nat) : Option Nat := if h = 0 then none else hashes[h - 1]?

def Order.completion (o : Order) (p : Nat) : Option Completion :=
  o.completions.find? (fun c => c.provider == p)

/-- `validate_provider_bundle_attestation`. -/
def State.attests (C : Crypto) (s : State) (a : Archive) (t : Attestation) : Bool :=
  C.attestationShape t && (s.arc.binding C a t.order).isSome &&
  match s.arc.orders t.order with
  | none => false
  | some o => match o.completion t.completion.provider, s.arc.providerOwners t.completion.provider with
    | some c, some owner =>
      t.network == s.network && o.id == t.order && o.root == a.commitment.root &&
      c.completedBy == c.signer && owner == c.owner && t.completion == c &&
      hashAt s.hashes c.anchorHeight == some c.anchorHash && t.archive == a.id &&
      t.bundle == a.commitment.bundle && t.descriptor == a.commitment.descriptor &&
      t.semantic == a.receipt.semantic && t.source == a.commitment.source && C.attestationOk t
    | _, _ => false

def AttRecord.valid (C : Crypto) (r : AttRecord) : Bool :=
  C.attestationShape r.attestation && r.digest == r.attestation.digest && r.registeredAt != 0

/-- Records of a complete provider set, in provider order. -/
def Arc.records (x : Arc) (archive order : Nat) (ps : List Nat) : Option (List AttRecord) :=
  ps.mapM (fun p => x.attestations.get (archive, order, p))

def sameLock : List AttRecord → Bool
  | a :: b :: t => a.attestation.lock == b.attestation.lock && sameLock (b :: t)
  | _ => true

def pairs (ps : List Nat) (rs : List AttRecord) : List (Nat × Nat) :=
  (ps.zip rs).map (fun e => (e.1, e.2.attestation.digest))

/-- `load_location_provider_attestations`. -/
def Arc.locationRecords (C : Crypto) (x : Arc) (a : Archive) (l : Location) : Option (List AttRecord) :=
  if !(a.valid C && l.valid && l.archive == a.id) then none else
  match x.records a.id l.order l.providers with
  | none => none
  | some rs =>
    if (l.providers.zip rs).all (fun e =>
        e.2.valid C && e.2.attestation.key == (a.id, l.order, e.1) &&
        decide (a.registeredAt ≤ e.2.registeredAt ∧ e.2.registeredAt < l.height) &&
        e.2.attestation.network == a.receipt.network && e.2.attestation.bundle == a.commitment.bundle &&
        e.2.attestation.descriptor == a.commitment.descriptor &&
        e.2.attestation.semantic == a.receipt.semantic && e.2.attestation.source == a.commitment.source &&
        C.attestationOk e.2.attestation) && sameLock rs &&
        C.setDigest a.id l.order (pairs l.providers rs) == some l.setDigest then some rs else none

/-- The pin manifest of a location still matches its archive. -/
def Pin.backs (p : Pin) (a : Archive) (expires : Nat) : Bool :=
  p.active && p.root == a.commitment.root && p.chunker == a.commitment.chunker &&
  p.chunkPlan == a.commitment.chunkPlan && p.porRoot == a.commitment.porRoot &&
  p.length == a.commitment.length && p.retention == expires

/-- Insertion sort of provider identifiers. -/
def insertNat (n : Nat) : List Nat → List Nat
  | [] => [n]
  | m :: t => if n ≤ m then n :: m :: t else m :: insertNat n t

def sortNats : List Nat → List Nat
  | [] => []
  | n :: t => insertNat n (sortNats t)

def Order.providers (o : Order) : List Nat := sortNats (o.completions.map (·.provider))

/-- One provider still owns its completion and repeats it exactly. -/
def State.backsProvider (s : State) (l : Location) (o : Order) (p : Nat) : Bool :=
  (s.arc.byProvider.get (p, l.key)).isSome &&
  match s.arc.providerOwners p, o.completion p, s.arc.attestations.get (l.archive, l.order, p) with
  | some owner, some c, some r =>
    c.completedBy == c.signer && c.owner == owner && r.attestation.completion == c
  | _, _, _ => false

/-- `current_location_providers`. -/
def State.currentProviders (C : Crypto) (s : State) (l : Location) : Option (List Nat) :=
  if l.state == .retired || !l.valid then none else
  match s.arc.byPin.get l.pin, s.arc.archives.get l.archive, s.arc.pins l.pin, s.arc.orders l.order with
  | some r, some a, some p, some o =>
    if r.active && r.location == l.key && a.valid C && s.arc.binding C a l.order == some (.active l.key) &&
        p.backs a l.expires && o.manifest == l.pin && o.root == a.commitment.root &&
        o.completed && o.providers == l.providers &&
        (s.arc.locationRecords C a l).isSome then
      some (l.providers.filter (s.backsProvider l o))
    else none
  | _, _, _, _ => none

/-- `validate_sorafs_location`: the complete, sorted provider set of a finalized order. -/
def State.locationProviders (C : Crypto) (s : State) (a : Archive) (pin order setDigest expires : Nat) :
    Option (List Nat) :=
  match s.arc.binding C a order, s.arc.pins pin, s.arc.orders order with
  | some life, some p, some o =>
    if !life.retiredB && p.backs a expires && decide (minReplicas ≤ p.minReplicas) &&
        o.manifest == pin && o.root == a.commitment.root && decide (o.deadline ≤ expires) && o.completed &&
        !o.providers.isEmpty && decide (o.providers.length ≤ maxProviders) && ascendingNats o.providers then
      match s.arc.records a.id order o.providers with
      | none => none
      | some rs =>
        if (o.providers.zip rs).all (fun e => e.2.valid C && e.2.attestation.key == (a.id, order, e.1) &&
            decide (e.2.registeredAt < s.height) && s.attests C a e.2.attestation) && sameLock rs &&
            C.setDigest a.id order (pairs o.providers rs) == some setDigest then some o.providers
        else none
    else none
  | _, _, _ => none

end Iroha.Isi.Musubi
