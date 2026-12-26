import Sumeragi.CertifiedApply

/-! Committee verification for a CommitQC received from another node. The
aggregate backend returns a result for the actual key list and signing bytes.
Its security premise is `RouteOrigin.HonestOrigin`: the uncompromised committee
keys listed in a reached aggregate verification signed those bytes. `Original`
is the idealised oracle premise, kept as a reference point. Authentication,
cache soundness and trust are in `RouteOrigin`. -/
namespace Sumeragi.RouteCertificate

open VotePoolAgreement (Domain)
open VoteAuthentication (project Log)
open VotePool (QC)

structure Packet where
  fields : VotePreimage.Fields
  signers : List Nat
  signature : Nat
  /-- Digest of the complete native QC, including the raw bitmap bytes. -/
  digest : Nat
  /-- Rust's bitmap length and unused high-bit check. -/
  wellFormed : Bool

def Packet.qc (p : Packet) : QC := ⟨project p.fields,p.signers,p.signature⟩

abbrev Aggregate := List Nat → List UInt8 → Nat → Bool

def selected (c : Committee) (p : Packet) (key : Nat) :=
  p.signers.contains (c.members.idxOf key)

/-- With unique committee keys this filter reads the bitmap in committee order. -/
def keys (c : Committee) (p : Packet) := c.members.filter (selected c p)

private theorem indexAt {ks : List Nat} (uniq : ks.Nodup) (i : Nat) (inside : i < ks.length) :
    ks.idxOf ks[i] = i := by
  induction ks generalizing i with
  | nil => simp at inside
  | cons key rest ih =>
    cases i with
    | zero => simp
    | succ i =>
      have after := (List.nodup_cons.mp uniq)
      have hi : i < rest.length := by simpa using inside
      have diff : key ≠ rest[i] := fun eq => after.1 (eq ▸ List.getElem_mem hi)
      simp [List.idxOf_cons,BEq.beq,diff,ih after.2 i hi]

theorem selectedAt (c : Committee) (p : Packet) (i : Nat) (inside : i < c.members.length) :
    selected c p c.members[i] = p.signers.contains i := by
  simp [selected,indexAt c.unique i inside]

/-- The keys consumed by the aggregate are exactly the results of Rust's
fallible committee lookups, in the bitmap iterator's original order. -/
theorem keysOf (c : Committee) (p : Packet)
    (canonical : p.signers = (List.range c.members.length).filter p.signers.contains) :
    p.signers.mapM (fun i => c.members[i]?) = some (keys c p) := by
  have portion (n : Nat) (fits : n ≤ c.members.length) :
      ((List.range n).filter p.signers.contains).mapM (fun i => c.members[i]?) =
        some ((c.members.take n).filter (selected c p)) := by
    induction n with
    | zero => simp
    | succ i ih =>
      have hi : i < c.members.length := fits
      rw [List.range_succ,List.take_succ_eq_append_getElem hi,List.filter_append,List.filter_append,
        List.mapM_append,ih (Nat.le_of_lt hi)]
      by_cases yes : i ∈ p.signers <;>
        simp [selectedAt c p i hi,yes,List.getElem?_eq_getElem hi]
  simpa [← canonical,keys] using portion c.members.length (Nat.le_refl _)

/-- The signer list represents bitmap.ones(). Its canonical shape rejects
out-of-range, duplicate and unordered indices. Height is enforced by the
route that selected this verifier. -/
def verify (c : Committee) (d : Domain) (agg : Aggregate) (p : Packet) :=
  p.qc.fields.instanceId == d.instanceId && p.qc.fields.epoch == d.epoch &&
  p.wellFormed && p.signers == (List.range c.members.length).filter p.signers.contains &&
  (keys c p).length == c.q && agg (keys c p) (VotePreimage.encode p.fields) p.signature

/-- The idealised oracle premise: every accepted aggregate is original for every
listed key. A complete verifier makes it inconsistent with `Recorded` and
`HonestRules` (`RouteOrigin.original_inconsistent`); it implies
`RouteOrigin.HonestOrigin`. -/
def Original (agg : Aggregate) (log : Log) : Prop :=
  ∀ ks bytes sig, agg ks bytes sig = true → ∀ key ∈ ks,
    ∃ t f share, log key t = some (f,share) ∧ VotePreimage.encode f = bytes

variable {c : Committee} {d : Domain}

/-- The shared cache holds both certificate kinds. A QC/TC digest match
must identify a QC. For an inserted QC, a hit must bind its complete contents. -/
inductive Entry where | qc (value : QC) (digest : Nat) | tc (digest : Nat)
  deriving DecidableEq

def Entry.hash : Entry → Nat
  | .qc _ digest | .tc digest => digest

/-- Digest binding is needed only between this lookup and retained entries. -/
def Binds (cache : List Entry) (p : Packet) :=
  ∀ entry ∈ cache, p.digest = entry.hash → entry = .qc p.qc p.digest

def hit (cache : List Entry) (p : Packet) :=
  cache.any fun e => p.digest == e.hash

structure Validator (c : Committee) (d : Domain) where
  backend : Aggregate
  covers : UInt64 → Bool
  cache : List Entry

def Validator.accept (v : Validator c d) (p : Packet) :=
  hit v.cache p || verify c d v.backend p

/-- config(qc.height) selected this committee, or the caller has no result.
The certificate epoch and interval are checked even on a cache hit. -/
def Validator.cached (v : Validator c d) (active : Bool) (p : Packet) :=
  active && p.qc.fields.epoch == d.epoch && v.covers p.qc.fields.height && v.accept p

def rustRules : List (String × String) := [
  ("routeVerifyQC", r#"pub fn verify_qc(&self, qc: &Qc) -> Result<(), CertError> {
        reject_if(&qc.instance != self.instance, CertError::WrongInstance)?;
        reject_if(&qc.epoch != self.epoch, CertError::WrongEpoch)?;
        let pks = self
            .committee
            .keys_of(&qc.signers)
            .ok_or(CertError::MalformedBitmap)?;
        #[cfg(not(sumeragi_mutation = "MS14"))]
        let needed = self.committee.q();
        #[cfg(sumeragi_mutation = "MS14")]
        let needed = self.committee.q().saturating_sub(1);
        reject_if(pks.len() < needed, CertError::TooFewSigners)?;
        reject_if(
            pks.len() > self.committee.q() && !cfg!(sumeragi_mutation = "MS39"),
            CertError::TooManySigners,
        )?;
        (self
            .crypto
            .verify_aggregate(&pks, &qc.preimage(), &qc.agg_sig))
        .then_some(())
        .ok_or(CertError::BadSignature)
    }"#),
  ("routeCachedQC", r#"fn verify_qc_cached(&mut self, qc: &Qc) -> bool {
        let Some(active) = self.config(qc.height) else {
            return false;
        };
        if qc.epoch != active.epoch.id || !active.epoch.contains(qc.height) {
            return false;
        }
        let digest = qc.digest(&*self.crypto);
        if self.cert_cache.hit(&digest) {
            return true;
        }
        #[cfg(not(sumeragi_mutation = "MS15"))]
        let config_height = qc.height;
        #[cfg(sumeragi_mutation = "MS15")]
        let config_height = self.tip.height;
        let Some(config) = self.config(config_height) else {
            return false;
        };
        let ok = self.verifier(config).verify_qc(qc).is_ok();
        if ok {
            self.cert_cache.insert(digest);
        }
        ok
    }"#)
]

end Sumeragi.RouteCertificate
