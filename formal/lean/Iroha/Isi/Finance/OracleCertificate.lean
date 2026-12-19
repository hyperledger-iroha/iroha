import Iroha.Isi.Finance.OracleCertificateTypes

/-! Context-free GovernanceCertificateV1.validate. Each digest function consumes the
typed preimage. Sortition admission here has no last-consumed pulse, as in the Rust call. -/
namespace Iroha.Isi.Finance.Oracle.Fee

def headValid (subject : Digest) (head : Option (UInt64 × Digest)) :=
  subject != 0 && head.all fun (rev,root) => rev != 0 && root != 0

def seatQuorum (seats : UInt32) : Nat := (2 * seats.toNat + 2) / 3

def Tally.approved (t : Tally) :=
  t.aye.toNat + t.nay.toNat + t.abstain.toNat == t.accepted.toNat &&
  t.accepted ≤ t.seats && 3 ≤ t.accepted && seatQuorum t.seats ≤ t.accepted.toNat && t.nay < t.aye

def Tally.confirmation (t : Tally) :=
  t.approved && (t.aye.toNat-t.nay.toNat)*100 < (t.aye.toNat+t.nay.toNat)*5

def Request.valid (h : CertificateHashes) (r : Request) :=
  [r.id,r.attempt,r.election,r.candidates,r.beacon].all (· != 0) && r.id == h.requestId r &&
  0 < r.count && r.count ≤ 65536 && 0 < r.seats && r.seats ≤ 1000 &&
  0 < r.height && r.height < r.pulse

def BodyBinding.identity (h : CertificateHashes) (c : Cert) (b : BodyBinding) :=
  let r := b.request
  [b.id,b.election,b.requestId,b.beacon,b.pulse,b.roster,b.assignments,b.result].all (· != 0) &&
  b.seats != 0 && r.valid h && r.id == b.requestId && r.attempt == c.attempt &&
  r.election == b.election && r.role == b.role && r.beacon == b.beacon &&
  b.seats ≤ r.seats && b.seats ≤ r.count && b.seq ≤ 16 &&
  b.election == h.electionId c.attempt b.role b.seq && b.id == h.bodyId b.election b.roster &&
  r.pulse < b.height && b.height ≤ c.certifiedAt

def digestOrder (d : Digest) : Nat :=
  (List.range 32).foldl (fun n i => n*256 + (d.val / 256^i % 256)) 0

def Finding.valid (h : CertificateHashes) (attempt : Digest) (b : BodyBinding) (f : Finding) :=
  f.root != 0 && f.quorum.toNat == seatQuorum b.seats && f.count == f.quorum &&
  f.endorsements.length == f.count.toNat && f.endorsements.all (· != 0) &&
  decide (f.endorsements.Pairwise (fun a b => digestOrder a < digestOrder b)) &&
  f.root == h.endorsementRoot attempt b.id b.result f.endorsements

def Ballot.valid (h : CertificateHashes) (c : Cert) (b : BodyBinding) (x : Ballot) :=
  [x.id,x.tle,x.tleKey,x.registration,x.dropout,x.survivors,x.corpus,x.noRecovery,
    x.commitments,x.beacon,x.pulse,x.opening].all (· != 0) &&
  x.id == h.ballotId b.id x.seq && x.tle == h.tleId x.id x.tleKey x.beacon x.release &&
  x.registeredAt != 0 && b.request.pulse < x.registeredAt && x.registeredAt < x.registrationClose &&
  x.registrationClose < x.freeze && x.freeze < x.commitmentClose && x.commitmentClose < x.release &&
  x.release < x.deadline && x.closedAt == x.registrationClose && x.frozenAt == x.freeze &&
  x.freeze < x.commitmentsClosed && x.commitmentsClosed ≤ x.commitmentClose &&
  x.entries.toNat+1 ≤ x.registrationClose.toNat-x.registeredAt.toNat &&
  x.entries.toNat ≤ x.freeze.toNat-x.registrationClose.toNat &&
  (x.entries.toNat+31)/32 ≤ x.commitmentClose.toNat-x.freeze.toNat &&
  x.retries ≤ 16 && x.seq ≤ x.retries && 1 ≤ x.entries && x.entries ≤ 1000 &&
  b.seats ≤ x.entries && x.tally.accepted ≤ x.entries && x.tally.seats == b.seats &&
  x.release ≤ x.openingAt && x.openingAt ≤ x.deadline && x.openingAt ≤ b.height &&
  b.height ≤ x.deadline && x.tally.approved && x.outcome == .approved &&
  b.result == h.resultRoot c.attempt b.id x.id x.opening x.tally x.outcome b.height &&
  (c.risk != .emergency || b.role != .policy || seatQuorum b.seats ≤ x.tally.aye.toNat)

def BodyBinding.valid (h : CertificateHashes) (c : Cert) (b : BodyBinding) :=
  b.identity h c && if b.role == .policy || b.role == .confirmation then
    b.finding.isNone && b.ballot.any (Ballot.valid h c b)
  else b.ballot.isNone && b.finding.any (Finding.valid h c.attempt b)

def Cert.valid (h : CertificateHashes) (c : Cert) : Bool := Id.run do
  if c.proposal == 0 || c.attempt == 0 || c.effect == 0 || c.attempt != h.attemptId c.proposal c.seq ||
      c.seq > 16 || c.bodies.isEmpty || c.version != 1 || c.certifiedAt == 0 ||
      c.certifiedAt != (c.bodies.map BodyBinding.height).foldl max 0 ||
      c.height ≤ c.certifiedAt || !headValid c.subject c.head then return false
  let bs := c.bodies
  if !decide (bs.Pairwise (fun x y => x.role.rank < y.role.rank)) || !bs.all (BodyBinding.valid h c) ||
      !decide (bs.map BodyBinding.id).Nodup || !decide (bs.map BodyBinding.election).Nodup ||
      !decide (bs.map BodyBinding.requestId).Nodup then return false
  let votes := bs.filterMap BodyBinding.ballot
  if !decide (votes.map Ballot.id).Nodup || !decide (votes.map Ballot.tle).Nodup ||
      !decide (votes.map Ballot.pulse).Nodup || !decide (votes.map fun v => (v.beacon,v.release)).Nodup ||
      !bs.all (fun b => !(votes.map Ballot.pulse).contains b.pulse) then return false
  let some p := bs.find? (·.role == .policy) | return false
  let some x := p.ballot | return false
  let conf := bs.find? (·.role == .confirmation)
  if !x.tally.confirmation then return conf.isNone
  let some k := conf | return false
  return k.pulse != p.pulse && (if k.seq == 0 then k.request.height == p.height else k.request.height > p.height)

end Iroha.Isi.Finance.Oracle.Fee
