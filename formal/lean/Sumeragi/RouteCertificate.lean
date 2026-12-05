import Sumeragi.CertifiedApply

/-! Committee authentication for a CommitQC received from another node. The
aggregate backend returns a result for the actual key list and signing bytes.
Its security interface supplies the original log entry of each selected key.
A cache hit uses the history of the original insertion and digest binding. -/
namespace Sumeragi.RouteCertificate

open VotePoolAgreement (Domain)
open VoteAuthentication (project Log Recorded)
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

def Original (agg : Aggregate) (log : Log) : Prop :=
  ∀ ks bytes sig, agg ks bytes sig = true → ∀ key ∈ ks,
    ∃ t f share, log key t = some (f,share) ∧ VotePreimage.encode f = bytes

variable {c : Committee} {h : History c} {d : Domain}

def Authenticated (h : History c) (d : Domain) (q : QC) : Prop :=
  d.matches q.fields ∧ Certified h (VotePoolAgreement.event q.fields)

theorem checked {agg log p} (original : Original agg log) (recorded : Recorded h d log)
    (height : p.qc.fields.height = d.height) (ok : verify c d agg p = true) :
    Authenticated h d p.qc := by
  simp only [verify,Bool.and_eq_true,beq_iff_eq] at ok
  obtain ⟨⟨⟨⟨⟨inst,epoch⟩,_⟩,_⟩,size⟩,valid⟩ := ok
  have domain : d.matches p.qc.fields := ⟨inst,epoch,height⟩
  refine ⟨domain,⟨selected c p,?_⟩,?_⟩
  · rw [List.countP_eq_length_filter]
    exact size
  · intro key member
    obtain ⟨t,f,share,signed,bytes⟩ := original _ _ _ valid key (List.mem_filter.mpr member)
    obtain rfl := VotePreimage.encode_eq_iff.mp bytes
    exact ⟨t,recorded key t _ share signed domain⟩

theorem formed (f : VoteAuthentication.Formation h d) : Authenticated h d f.qc := by
  obtain ⟨same,domain,cert⟩ := f.certified
  rw [← same] at domain cert
  exact ⟨domain,cert⟩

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

/-- The projection tracks certificates for one installed committee and epoch.
QC entries are retained under the height whose signing history is in scope.
Other heights and TC entries may coexist in the physical cache. -/
def Sound (h : History c) (d : Domain) (cache : List Entry) : Prop :=
  ∀ q digest, .qc q digest ∈ cache → q.fields.height = d.height → Authenticated h d q

theorem hitSound {cache} {p : Packet} (safe : Sound h d cache) (height : p.qc.fields.height = d.height)
    (binds : Binds cache p) (found : hit cache p = true) : Authenticated h d p.qc := by
  obtain ⟨entry,member,same⟩ := List.any_eq_true.mp found
  rw [binds entry member (beq_iff_eq.mp same)] at member
  exact safe p.qc p.digest member height

theorem empty : Sound h d [] := by simp [Sound]

/-- Reset, eviction and hit promotion retain only previously held entries. -/
theorem retain {before after} (safe : Sound h d before) (old : ∀ e ∈ after, e ∈ before) :
    Sound h d after := fun q digest member => safe q digest (old _ member)

theorem remember {cache q digest} (safe : Sound h d cache)
    (good : q.fields.height = d.height → Authenticated h d q) : Sound h d (.qc q digest :: cache) := by
  intro x digestX member height
  rcases List.mem_cons.mp member with same | old
  · cases same; exact good height
  · exact safe x digestX old height

theorem rememberTC {cache} (safe : Sound h d cache) (id : Nat) : Sound h d (.tc id :: cache) := by
  intro q digest m
  rcases List.mem_cons.mp m with bad | good
  · contradiction
  · exact safe q digest good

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

/-- Cache histories include TC digests, embedded verified high QCs, local
formation and foreign heights. Eviction can only remove entries, and a reset
can start a new empty history when its authority changes. -/
inductive CacheHistory (h : History c) (d : Domain) : List Entry → Prop where
  | start : CacheHistory h d []
  | checked {cache} (prior : CacheHistory h d cache) (p : Packet) (agg : Aggregate)
      (log : Log) (auth : Original agg log) (recorded : Recorded h d log)
      (ok : verify c d agg p = true) : CacheHistory h d (.qc p.qc p.digest :: cache)
  | formed {cache} (prior : CacheHistory h d cache) (f : VoteAuthentication.Formation h d) (digest : Nat) :
      CacheHistory h d (.qc f.qc digest :: cache)
  | outside {cache} (prior : CacheHistory h d cache) (q : QC) (digest : Nat) (other : q.fields.height ≠ d.height) :
      CacheHistory h d (.qc q digest :: cache)
  | timeout {cache} (prior : CacheHistory h d cache) (id : Nat) : CacheHistory h d (.tc id :: cache)
  | keep {cache next} (prior : CacheHistory h d cache) (subset : ∀ e ∈ next, e ∈ cache) :
      CacheHistory h d next

theorem CacheHistory.sound {cache} (r : CacheHistory h d cache) : Sound h d cache := by
  induction r with
  | start => exact empty
  | checked _ _ _ _ auth recorded ok ih => exact remember ih fun height => RouteCertificate.checked auth recorded height ok
  | formed _ f _ ih => exact remember ih fun _ => RouteCertificate.formed f
  | outside _ _ _ other ih => exact remember ih fun height => False.elim (other height)
  | timeout _ id ih => exact rememberTC ih id
  | keep _ old ih => exact retain ih old

structure Trust (v : Validator c d) (h : History c) : Prop where
  logOrigin : ∃ log, Original v.backend log ∧ Recorded h d log
  cache : CacheHistory h d v.cache

theorem Trust.accepted {v : Validator c d} (trust : Trust v h) {p : Packet}
    (binds : Binds v.cache p)
    (height : p.qc.fields.height = d.height) (ok : v.accept p = true) : Authenticated h d p.qc := by
  rcases Bool.or_eq_true_iff.mp ok with cached | direct
  · exact hitSound trust.cache.sound height binds cached
  · obtain ⟨log,source,records⟩ := trust.logOrigin
    exact checked source records height direct

theorem Trust.direct {v : Validator c d} (trust : Trust v h) {p : Packet}
    (height : p.qc.fields.height = d.height) (ok : verify c d v.backend p = true) : Authenticated h d p.qc := by
  obtain ⟨log,source,records⟩ := trust.logOrigin
  exact checked source records height ok

theorem Trust.fromCache {v : Validator c d} (trust : Trust v h) {active p}
    (binds : Binds v.cache p)
    (height : p.qc.fields.height = d.height) (ok : v.cached active p = true) : Authenticated h d p.qc :=
  trust.accepted binds height (Bool.and_eq_true_iff.mp ok).2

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
