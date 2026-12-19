import Sumeragi.CertificateBitmap
import Sumeragi.VoteOrigin

/-! # Aggregate signature origin over an actual execution

`RouteCertificate.Original` attributes every aggregate the backend accepts to
original signings by every listed key. A real aggregate verifier accepts valid
aggregates that nobody computed or showed, including a single honest key's
aggregate over a Prepare it never signed. With `Recorded` and `HonestRules`
that premise is then inconsistent (`original_inconsistent`).

`HonestOrigin` asks less. `reached` holds of the aggregate verification events
`(keys, bytes, signature)` a receiver reached in the execution and of the
aggregates available to it. Only those events, only vote preimages of the
installed domain, and only the uncompromised committee keys of the list need
an original signing occurrence of that preimage, under any share signature.
Faulty keys may sign anything. As in `VoteOrigin`, the proofs apply it only to
the honest keys of a checked certificate at the aggregate verification the
receiver ran, and without the reach restriction it fails for a complete
aggregate verifier (`Witness.not_origin_unrestricted`). A checked
certificate is then known from its honest members (`Authenticated`), and
agreement follows from `honestAgreement`. A cache hit is sound when every
retained certificate was checked at a reached event or formed locally
(`CacheHistory`). `Witness` separates the two premises. -/
namespace Sumeragi.RouteOrigin

open VotePoolAgreement (Domain event)
open VoteAuthentication (project Log Recorded domain)
open VotePool (QC)
open RouteCertificate (Packet Aggregate keys selected verify Entry Binds hit Validator)

variable {c : Committee} {h : History c} {d : Domain}

/-! ## Premise -/

/-- Aggregate verification events reached by a receiver and aggregates
available to it, as key list, signed bytes and aggregate signature. -/
abbrev Reached := List Nat → List UInt8 → Nat → Prop

/-- An accepted, reached aggregate over a vote preimage of this domain has an
original signing occurrence for each uncompromised committee key it lists. -/
def HonestOrigin (c : Committee) (d : Domain) (agg : Aggregate) (log : Log) (reached : Reached) : Prop :=
  ∀ ks f sig, d.matches (project f) → reached ks (VotePreimage.encode f) sig →
    agg ks (VotePreimage.encode f) sig = true →
    ∀ key ∈ ks, key ∈ c.members → c.Honest key → ∃ t share, log key t = some (f,share)

/-- The idealised premise implies the new one for every set of reached events. -/
theorem honestOrigin_of_original {agg : Aggregate} {log : Log} (reached : Reached)
    (original : RouteCertificate.Original agg log) : HonestOrigin c d agg log reached := by
  intro ks f sig _ _ ok key member _ _
  obtain ⟨t,g,share,signed,bytes⟩ := original _ _ _ ok key member
  obtain rfl := VotePreimage.encode_eq_iff.mp bytes
  exact ⟨t,share,signed⟩

/-- An aggregate verifier accepting some aggregate for every key list and
message makes the idealised premise inconsistent with `Recorded` and
`HonestRules` at any representable domain with an honest key. -/
theorem original_inconsistent {agg : Aggregate} {log : Log}
    (complete : ∀ ks bytes, ∃ sig, agg ks bytes sig = true)
    {key : Nat} (honest : c.Honest key) (f : VotePreimage.Fields) (inDomain : d.matches (project f))
    (original : RouteCertificate.Original agg log) (recorded : Recorded h d log)
    (rules : HonestRules h) : False :=
  VoteOrigin.prepares_inconsistent rules honest recorded inDomain fun b => by
    obtain ⟨sig,ok⟩ := complete [key] (VotePreimage.encode (VoteOrigin.prepareWith f b))
    obtain ⟨t,g,share,signed,bytes⟩ := original _ _ _ ok key (List.mem_singleton_self key)
    rw [VotePreimage.encode_eq_iff.mp bytes] at signed
    exact ⟨t,share,signed⟩

/-! ## Checked certificates -/

/-- The certificate is in the domain and every honest member of an exact
quorum has its event. -/
def Authenticated (h : History c) (d : Domain) (q : QC) : Prop :=
  d.matches q.fields ∧ HonestCertified h (event q.fields)

/-- A checked received certificate. The receiver reached the
aggregate verification of the selected keys. -/
theorem checked {agg : Aggregate} {log : Log} {reached : Reached} {p : Packet}
    (origin : HonestOrigin c d agg log reached) (recorded : Recorded h d log)
    (height : p.qc.fields.height = d.height)
    (seen : reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (ok : verify c d agg p = true) : Authenticated h d p.qc := by
  simp only [verify,Bool.and_eq_true,beq_iff_eq] at ok
  obtain ⟨⟨⟨⟨⟨inst,epoch⟩,_⟩,_⟩,size⟩,valid⟩ := ok
  have domain : d.matches p.qc.fields := ⟨inst,epoch,height⟩
  refine ⟨domain,⟨selected c p,?_⟩,?_⟩
  · rw [List.countP_eq_length_filter]
    exact size
  · intro key member honest
    obtain ⟨t,share,signed⟩ := origin (keys c p) p.fields p.signature domain seen valid key
      (List.mem_filter.mpr member) member.1 honest
    exact ⟨t,recorded key t _ share signed domain⟩

/-- A locally formed certificate. -/
theorem formed (f : VoteOrigin.Formation h d) : Authenticated h d f.qc := by
  obtain ⟨same,domain,cert⟩ := f.certified
  rw [← same] at domain cert
  exact ⟨domain,cert⟩

/-- A certificate checked through the native bitmap. The receiver reached the
aggregate verification of the key list returned by the native bitmap lookup. -/
theorem bitmapChecked {fields : VotePreimage.Fields} {bs : CertificateBitmap.Bytes} {sig digest : Nat}
    {agg : Aggregate} {log : Log} {reached : Reached}
    (bound : c.members.length ≤ 1024) (origin : HonestOrigin c d agg log reached) (recorded : Recorded h d log)
    (height : fields.height = d.height)
    (seen : ∀ ks, CertificateBitmap.lookup c bs = some ks → reached ks (VotePreimage.encode fields) sig)
    (ok : CertificateBitmap.verify c d agg fields bs sig = true) :
    Authenticated h d (CertificateBitmap.packet c fields bs sig digest).qc := by
  have direct : verify c d agg (CertificateBitmap.packet c fields bs sig digest) = true :=
    (CertificateBitmap.refines c bound d agg fields bs sig digest).symm ▸ ok
  have shaped : CertificateBitmap.wellFormed c.members.length bs = true := by
    simp only [verify,Bool.and_eq_true] at direct
    exact direct.1.1.1.2
  have keysSeen := seen (keys c (CertificateBitmap.packet c fields bs sig digest)) (by
    rw [CertificateBitmap.lookup_eq c bound fields bs sig digest,shaped]
    rfl)
  exact checked origin recorded height keysSeen direct

/-! ## Certificate cache -/

/-- Every retained certificate at this height is authenticated. The projection
tracks certificates for one installed committee and epoch. QC entries are
retained under the height whose signing history is in scope. Other heights and
TC entries may coexist in the physical cache. -/
def Sound (h : History c) (d : Domain) (cache : List Entry) : Prop :=
  ∀ q digest, .qc q digest ∈ cache → q.fields.height = d.height → Authenticated h d q

theorem hitSound {cache : List Entry} {p : Packet} (safe : Sound h d cache)
    (height : p.qc.fields.height = d.height) (binds : Binds cache p) (found : hit cache p = true) :
    Authenticated h d p.qc := by
  obtain ⟨entry,member,same⟩ := List.any_eq_true.mp found
  rw [binds entry member (beq_iff_eq.mp same)] at member
  exact safe p.qc p.digest member height

theorem empty : Sound h d [] := by simp [Sound]

/-- Reset, eviction and hit promotion retain only previously held entries. -/
theorem retain {before after : List Entry} (safe : Sound h d before) (old : ∀ e ∈ after, e ∈ before) :
    Sound h d after := fun q digest member => safe q digest (old _ member)

theorem remember {cache : List Entry} {q : QC} {digest : Nat} (safe : Sound h d cache)
    (good : q.fields.height = d.height → Authenticated h d q) : Sound h d (.qc q digest :: cache) := by
  intro x digestX member height
  rcases List.mem_cons.mp member with same | old
  · cases same; exact good height
  · exact safe x digestX old height

theorem rememberTC {cache : List Entry} (safe : Sound h d cache) (id : Nat) : Sound h d (.tc id :: cache) := by
  intro q digest m
  rcases List.mem_cons.mp m with bad | good
  · contradiction
  · exact safe q digest good

/-- How the certificate cache was filled: TC digests, local formation, foreign
heights and checked insertions. Eviction can only remove entries, and a reset
can start a new empty history when its authority changes. A checked insertion carries
its own reached events and backend premise. -/
inductive CacheHistory (h : History c) (d : Domain) : List Entry → Prop where
  | start : CacheHistory h d []
  | checked {cache} (prior : CacheHistory h d cache) (p : Packet) (agg : Aggregate) (log : Log)
      (reached : Reached) (origin : HonestOrigin c d agg log reached) (recorded : Recorded h d log)
      (seen : reached (keys c p) (VotePreimage.encode p.fields) p.signature)
      (ok : verify c d agg p = true) : CacheHistory h d (.qc p.qc p.digest :: cache)
  | formed {cache} (prior : CacheHistory h d cache) (f : VoteOrigin.Formation h d) (digest : Nat) :
      CacheHistory h d (.qc f.qc digest :: cache)
  | outside {cache} (prior : CacheHistory h d cache) (q : QC) (digest : Nat) (other : q.fields.height ≠ d.height) :
      CacheHistory h d (.qc q digest :: cache)
  | timeout {cache} (prior : CacheHistory h d cache) (id : Nat) : CacheHistory h d (.tc id :: cache)
  | keep {cache next} (prior : CacheHistory h d cache) (subset : ∀ e ∈ next, e ∈ cache) :
      CacheHistory h d next

theorem CacheHistory.sound {cache : List Entry} (r : CacheHistory h d cache) : Sound h d cache := by
  induction r with
  | start => exact empty
  | checked _ _ _ _ _ origin recorded seen ok ih =>
    exact remember ih fun height => RouteOrigin.checked origin recorded height seen ok
  | formed _ f _ ih => exact remember ih fun _ => RouteOrigin.formed f
  | outside _ _ _ other ih => exact remember ih fun height => False.elim (other height)
  | timeout _ id ih => exact rememberTC ih id
  | keep _ old ih => exact retain ih old

/-- The validator's backend premise and cache history, for the aggregate
events the receiver reaches. -/
structure Trust (v : Validator c d) (h : History c) (reached : Reached) : Prop where
  logOrigin : ∃ log, HonestOrigin c d v.backend log reached ∧ Recorded h d log
  cache : CacheHistory h d v.cache

theorem Trust.direct {v : Validator c d} {reached : Reached} (trust : Trust v h reached) {p : Packet}
    (height : p.qc.fields.height = d.height)
    (seen : reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (ok : verify c d v.backend p = true) : Authenticated h d p.qc := by
  obtain ⟨log,source,records⟩ := trust.logOrigin
  exact checked source records height seen ok

/-- A miss runs the aggregate verification, which is then a reached event. -/
theorem Trust.accepted {v : Validator c d} {reached : Reached} (trust : Trust v h reached) {p : Packet}
    (binds : Binds v.cache p) (height : p.qc.fields.height = d.height)
    (seen : hit v.cache p = false → reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (ok : v.accept p = true) : Authenticated h d p.qc := by
  cases found : hit v.cache p with
  | true => exact hitSound trust.cache.sound height binds found
  | false =>
    have direct : verify c d v.backend p = true := by
      simpa [RouteCertificate.Validator.accept,found] using ok
    exact trust.direct height (seen found) direct

theorem Trust.fromCache {v : Validator c d} {reached : Reached} (trust : Trust v h reached) {active : Bool}
    {p : Packet} (binds : Binds v.cache p) (height : p.qc.fields.height = d.height)
    (seen : hit v.cache p = false → reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (ok : v.cached active p = true) : Authenticated h d p.qc :=
  trust.accepted binds height seen (Bool.and_eq_true_iff.mp ok).2

/-! ## Witness

The execution of `VoteOrigin.Witness`. The aggregate backend accepts every
valid aggregate on every key list and byte string, including honest key 0's
single-key aggregate over Commit Y and faulty key 3's single-key aggregate
over Commit Y. One certificate over keys 0, 1, 2 is checked and cached; one
over keys 1, 2 and faulty key 3 is checked directly. -/
namespace Witness
open VoteOrigin.Witness (fx fy committee history log rules recorded receiver)

/-- The unique valid aggregate of a key list on a byte string. -/
def aggSign (ks : List Nat) (bytes : List UInt8) : Nat :=
  VoteAuthentication.byteIdentity bytes * 16 + ks.foldl (fun acc k => acc + 2 ^ k) 0

/-- Accepts every valid aggregate, computed or not. -/
def backend : Aggregate := fun ks bytes sig => sig == aggSign ks bytes

theorem complete : ∀ ks bytes, ∃ sig, backend ks bytes sig = true :=
  fun ks bytes => ⟨aggSign ks bytes, by simp [backend]⟩

/-- The aggregate events of this execution: aggregates over Commit X, and
faulty key 3's single-key aggregate over Commit Y. -/
def reached : Reached := fun ks bytes sig =>
  sig = aggSign ks bytes ∧ (bytes = VotePreimage.encode fx ∨ ks = [3])

theorem origin : HonestOrigin committee (domain receiver) backend log reached := by
  intro ks f sig _ seen _ key inKeys member honest
  have k := VoteOrigin.Witness.honest_ne honest
  have small : key < 3 := by
    simp only [committee,List.mem_cons,List.mem_nil_iff,or_false] at member
    omega
  obtain ⟨_,which⟩ := seen
  rcases which with same | single
  · obtain rfl := VotePreimage.encode_eq_iff.mp same
    exact ⟨2,VoteOrigin.Witness.sign key (VotePreimage.encode fx),by simp [log,k,small]⟩
  · subst single
    exact absurd (List.mem_singleton.mp inKeys) k

theorem not_original : ¬ RouteCertificate.Original backend log := by
  intro original
  obtain ⟨t,f,share,logged,bytes⟩ := original [0] (VotePreimage.encode fy) (aggSign [0] (VotePreimage.encode fy))
    (by simp [backend]) 0 (List.mem_singleton_self 0)
  obtain rfl := VotePreimage.encode_eq_iff.mp bytes
  exact VoteOrigin.Witness.unreleased.2 t share logged

theorem no_original_log :
    ¬ ∃ log' : Log, RouteCertificate.Original backend log' ∧ Recorded history (domain receiver) log' :=
  fun ⟨_,original,records⟩ => original_inconsistent complete (show committee.Honest 0 from rfl) fx
    ⟨rfl,rfl,rfl⟩ original records rules

/-- Counting every event as reached would make the new premise false here. -/
theorem not_origin_unrestricted :
    ¬ HonestOrigin committee (domain receiver) backend log (fun _ _ _ => True) := by
  intro origin
  obtain ⟨t,share,logged⟩ := origin [0] fy (aggSign [0] (VotePreimage.encode fy)) ⟨rfl,rfl,rfl⟩ trivial
    (by simp [backend]) 0 (List.mem_singleton_self 0) (by simp [committee]) rfl
  exact VoteOrigin.Witness.unreleased.2 t share logged

def packetA : Packet := ⟨fx, [0,1,2], aggSign [0,1,2] (VotePreimage.encode fx), 0, true⟩
def packetB : Packet := ⟨fx, [1,2,3], aggSign [1,2,3] (VotePreimage.encode fx), 1, true⟩

theorem keysA : keys committee packetA = [0,1,2] := by decide
theorem keysB : keys committee packetB = [1,2,3] := by decide

theorem verifyA : verify committee (domain receiver) backend packetA = true := by
  have agg : backend (keys committee packetA) (VotePreimage.encode packetA.fields) packetA.signature = true := by
    rw [keysA]
    simp [backend,packetA]
  simp only [verify,agg,Bool.and_true]
  decide

theorem verifyB : verify committee (domain receiver) backend packetB = true := by
  have agg : backend (keys committee packetB) (VotePreimage.encode packetB.fields) packetB.signature = true := by
    rw [keysB]
    simp [backend,packetB]
  simp only [verify,agg,Bool.and_true]
  decide

theorem seenA : reached (keys committee packetA) (VotePreimage.encode packetA.fields) packetA.signature := by
  rw [keysA]
  simp only [packetA]
  exact ⟨rfl,.inl rfl⟩

theorem seenB : reached (keys committee packetB) (VotePreimage.encode packetB.fields) packetB.signature := by
  rw [keysB]
  simp only [packetB]
  exact ⟨rfl,.inl rfl⟩

noncomputable def validator : Validator committee (domain receiver) :=
  ⟨backend, fun _ => true, [.qc packetA.qc packetA.digest]⟩

theorem trust : Trust validator history reached :=
  ⟨⟨log,origin,recorded⟩,.checked .start packetA backend log reached origin recorded seenA verifyA⟩

/-- Certificate A is accepted from the cache. -/
theorem cachedA : Authenticated history (domain receiver) packetA.qc :=
  trust.accepted (fun _ m _ => List.mem_singleton.mp m) rfl (fun miss => absurd miss (by decide)) (by decide)

/-- Certificate B, including faulty key 3, is verified directly. -/
theorem directB : Authenticated history (domain receiver) packetB.qc :=
  trust.direct rfl seenB verifyB

theorem agrees : packetA.qc.fields.value = packetB.qc.fields.value :=
  honestAgreement rules.honestMember cachedA.2 directB.2

/-- The separating instance for aggregates. The backend accepts honest key 0's
uncomputed aggregate over Commit Y and faulty key 3's aggregate over Commit Y,
which was reached; key 3 also signs certificate B over Commit X. The
idealised premise fails for this log and for every recorded log, the new
premise holds, both certificates are authenticated and they agree. -/
theorem separates :
    backend [0] (VotePreimage.encode fy) (aggSign [0] (VotePreimage.encode fy)) = true ∧
    (∀ t share, log 0 t ≠ some (fy,share)) ∧
    backend [3] (VotePreimage.encode fy) (aggSign [3] (VotePreimage.encode fy)) = true ∧
    reached [3] (VotePreimage.encode fy) (aggSign [3] (VotePreimage.encode fy)) ∧
    keys committee packetB = [1,2,3] ∧
    ¬ RouteCertificate.Original backend log ∧
    (¬ ∃ log' : Log, RouteCertificate.Original backend log' ∧ Recorded history (domain receiver) log') ∧
    HonestOrigin committee (domain receiver) backend log reached ∧
    Authenticated history (domain receiver) packetA.qc ∧ Authenticated history (domain receiver) packetB.qc ∧
    packetA.qc.fields.value = packetB.qc.fields.value :=
  ⟨by simp [backend],VoteOrigin.Witness.unreleased.2,by simp [backend],⟨rfl,.inr rfl⟩,keysB,not_original,
    no_original_log,origin,cachedA,directB,agrees⟩

end Witness

end Sumeragi.RouteOrigin
