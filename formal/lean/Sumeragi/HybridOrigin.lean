import Sumeragi.RouteOrigin

/-! # Hybrid signatures: the origin premise from either half

The post-quantum finality design (`specs/sumeragi_pq_finality.md`) carries
every consensus signature and certificate as two halves over the same signing
bytes: the BLS12-381 half and an ML-DSA-65 half. A receiver accepts only when
both halves verify. This module models that verifier over the existing opaque
backends. It shows that the signature origin premise the agreement theorems
use (`VoteOrigin.HonestOrigin` for individual signatures,
`RouteOrigin.HonestOrigin` for certificates) holds for the hybrid when it
holds for either half at the verification events that half saw. No premise is
added: the hybrid needs one half unforgeable, not both. Every certificate the
hybrid verifier accepts, the first half alone accepts (`hybridAgg_left`), so
the hybrid never accepts more than the current verifier.

`split` reads the two halves out of one signature value. `listAgg` models the
ML-DSA half of a certificate. It holds one individual signature per listed
key, checked in list order against that key. It meets the certificate
premise when the individual backend meets the vote premise
(`routeOrigin_of_list`). The model's keys are seats of a committee with
distinct members (`Committee.unique`), and each list position is checked
against its own seat. The Rust obligations behind that are: the roster's
ML-DSA keys are pairwise distinct and bound to their seats, and signature `i`
is verified against the key of the `i`-th signer in ascending seat order.

`Witness` reuses the four-key execution of `VoteOrigin.Witness`. Its BLS half
is a complete forger that accepts every aggregate, and the receiver reaches a
forged certificate of honest key 0 over Commit Y. The forger alone fails the
premise. With the original verifier as the ML-DSA half, two hybrid CommitQCs
are checked and agree. -/
namespace Sumeragi.HybridOrigin

open VoteAuthentication (Backend Log Recorded domain)
open VotePoolAgreement (Domain)
open RouteCertificate (Aggregate Packet keys verify)

variable {c : Committee} {h : History c} {d : Domain}

/-! ## Individual signatures -/

/-- Accept a hybrid signature when both halves verify over the same bytes. -/
def hybrid (split : Nat → Nat × Nat) (left right : Backend) : Backend :=
  fun key bytes sig => left key bytes (split sig).1 && right key bytes (split sig).2

/-- The verification events of the first half. -/
def leftReached (split : Nat → Nat × Nat) (reached : VoteOrigin.Reached) : VoteOrigin.Reached :=
  fun key bytes s => ∃ sig, reached key bytes sig ∧ (split sig).1 = s

/-- The verification events of the second half. -/
def rightReached (split : Nat → Nat × Nat) (reached : VoteOrigin.Reached) : VoteOrigin.Reached :=
  fun key bytes s => ∃ sig, reached key bytes sig ∧ (split sig).2 = s

theorem hybrid_left {split : Nat → Nat × Nat} {left right : Backend} {key : Nat}
    {bytes : List UInt8} {sig : Nat} (ok : hybrid split left right key bytes sig = true) :
    left key bytes (split sig).1 = true := by
  simp only [hybrid,Bool.and_eq_true] at ok
  exact ok.1

theorem hybrid_right {split : Nat → Nat × Nat} {left right : Backend} {key : Nat}
    {bytes : List UInt8} {sig : Nat} (ok : hybrid split left right key bytes sig = true) :
    right key bytes (split sig).2 = true := by
  simp only [hybrid,Bool.and_eq_true] at ok
  exact ok.2

/-- The hybrid meets the vote premise when its first half does. -/
theorem voteOrigin_of_left {split : Nat → Nat × Nat} {left right : Backend} {log : Log}
    {reached : VoteOrigin.Reached}
    (origin : VoteOrigin.HonestOrigin c d left log (leftReached split reached)) :
    VoteOrigin.HonestOrigin c d (hybrid split left right) log reached :=
  fun key f sig member honest inDomain seen ok =>
    origin key f (split sig).1 member honest inDomain ⟨sig,seen,rfl⟩ (hybrid_left ok)

/-- The hybrid meets the vote premise when its second half does. -/
theorem voteOrigin_of_right {split : Nat → Nat × Nat} {left right : Backend} {log : Log}
    {reached : VoteOrigin.Reached}
    (origin : VoteOrigin.HonestOrigin c d right log (rightReached split reached)) :
    VoteOrigin.HonestOrigin c d (hybrid split left right) log reached :=
  fun key f sig member honest inDomain seen ok =>
    origin key f (split sig).2 member honest inDomain ⟨sig,seen,rfl⟩ (hybrid_right ok)

/-! ## Certificates -/

/-- Accept a hybrid certificate when both halves verify for the same key list
and bytes. -/
def hybridAgg (split : Nat → Nat × Nat) (left right : Aggregate) : Aggregate :=
  fun ks bytes sig => left ks bytes (split sig).1 && right ks bytes (split sig).2

/-- The certificate verification events of the first half. -/
def leftReachedAgg (split : Nat → Nat × Nat) (reached : RouteOrigin.Reached) : RouteOrigin.Reached :=
  fun ks bytes s => ∃ sig, reached ks bytes sig ∧ (split sig).1 = s

/-- The certificate verification events of the second half. -/
def rightReachedAgg (split : Nat → Nat × Nat) (reached : RouteOrigin.Reached) : RouteOrigin.Reached :=
  fun ks bytes s => ∃ sig, reached ks bytes sig ∧ (split sig).2 = s

/-- Hybrid acceptance implies first-half acceptance: the hybrid verifier
accepts no certificate that the BLS verifier rejects. -/
theorem hybridAgg_left {split : Nat → Nat × Nat} {left right : Aggregate} {ks : List Nat}
    {bytes : List UInt8} {sig : Nat} (ok : hybridAgg split left right ks bytes sig = true) :
    left ks bytes (split sig).1 = true := by
  simp only [hybridAgg,Bool.and_eq_true] at ok
  exact ok.1

theorem hybridAgg_right {split : Nat → Nat × Nat} {left right : Aggregate} {ks : List Nat}
    {bytes : List UInt8} {sig : Nat} (ok : hybridAgg split left right ks bytes sig = true) :
    right ks bytes (split sig).2 = true := by
  simp only [hybridAgg,Bool.and_eq_true] at ok
  exact ok.2

/-- The hybrid meets the certificate premise when its first half does. -/
theorem routeOrigin_of_left {split : Nat → Nat × Nat} {left right : Aggregate} {log : Log}
    {reached : RouteOrigin.Reached}
    (origin : RouteOrigin.HonestOrigin c d left log (leftReachedAgg split reached)) :
    RouteOrigin.HonestOrigin c d (hybridAgg split left right) log reached :=
  fun ks f sig inDomain seen ok =>
    origin ks f (split sig).1 inDomain ⟨sig,seen,rfl⟩ (hybridAgg_left ok)

/-- The hybrid meets the certificate premise when its second half does. -/
theorem routeOrigin_of_right {split : Nat → Nat × Nat} {left right : Aggregate} {log : Log}
    {reached : RouteOrigin.Reached}
    (origin : RouteOrigin.HonestOrigin c d right log (rightReachedAgg split reached)) :
    RouteOrigin.HonestOrigin c d (hybridAgg split left right) log reached :=
  fun ks f sig inDomain seen ok =>
    origin ks f (split sig).2 inDomain ⟨sig,seen,rfl⟩ (hybridAgg_right ok)

/-! ## Concatenated individual signatures -/

/-- One individual signature per listed key, in list order. `decode` reads the
ordered list from the certificate's ML-DSA half. -/
def listAgg (decode : Nat → List Nat) (backend : Backend) : Aggregate :=
  fun ks bytes sig => (decode sig).length == ks.length &&
    (ks.zip (decode sig)).all fun entry => backend entry.1 bytes entry.2

/-- The individual verification events inside reached list certificates: the
key at a position and the signature at the same position. -/
def listReached (decode : Nat → List Nat) (reached : RouteOrigin.Reached) : VoteOrigin.Reached :=
  fun key bytes s => ∃ ks sig, reached ks bytes sig ∧ (key,s) ∈ ks.zip (decode sig)

/-- With equal lengths, every listed key has a signature at its position. -/
theorem zip_mem_of_mem {ks sigs : List Nat} (same : sigs.length = ks.length) {key : Nat}
    (listed : key ∈ ks) : ∃ s, (key,s) ∈ ks.zip sigs := by
  induction ks generalizing sigs with
  | nil => cases listed
  | cons k rest ih =>
    cases sigs with
    | nil => simp at same
    | cons s more =>
      have tail : more.length = rest.length := by simpa using same
      rcases List.mem_cons.mp listed with rfl | inner
      · exact ⟨s,by simp⟩
      · obtain ⟨t,mem⟩ := ih tail inner
        exact ⟨t,by rw [List.zip_cons_cons]; exact List.mem_cons_of_mem _ mem⟩

/-- A list certificate meets the certificate premise when its individual
backend meets the vote premise at the positions it checked. -/
theorem routeOrigin_of_list {decode : Nat → List Nat} {backend : Backend} {log : Log}
    {reached : RouteOrigin.Reached}
    (origin : VoteOrigin.HonestOrigin c d backend log (listReached decode reached)) :
    RouteOrigin.HonestOrigin c d (listAgg decode backend) log reached := by
  intro ks f sig inDomain seen ok key listed member honest
  simp only [listAgg,Bool.and_eq_true,beq_iff_eq,List.all_eq_true] at ok
  obtain ⟨same,all⟩ := ok
  obtain ⟨s,pair⟩ := zip_mem_of_mem same listed
  exact origin key f s member honest inDomain ⟨ks,sig,seen,pair⟩ (all _ pair)

/-- The design's certificate: a BLS aggregate and an ordered ML-DSA list. It
meets the certificate premise from the ML-DSA vote premise alone, whatever
the BLS half accepts. -/
theorem routeOrigin_of_pq {split : Nat → Nat × Nat} {bls : Aggregate} {decode : Nat → List Nat}
    {pq : Backend} {log : Log} {reached : RouteOrigin.Reached}
    (origin : VoteOrigin.HonestOrigin c d pq log (listReached decode (rightReachedAgg split reached))) :
    RouteOrigin.HonestOrigin c d (hybridAgg split bls (listAgg decode pq)) log reached :=
  routeOrigin_of_right (routeOrigin_of_list origin)

/-- A hybrid certificate checked by a receiver is authenticated from the
ML-DSA vote premise alone. -/
theorem checked_of_pq {split : Nat → Nat × Nat} {bls : Aggregate} {decode : Nat → List Nat}
    {pq : Backend} {log : Log} {reached : RouteOrigin.Reached} {p : Packet}
    (origin : VoteOrigin.HonestOrigin c d pq log (listReached decode (rightReachedAgg split reached)))
    (recorded : Recorded h d log) (height : p.qc.fields.height = d.height)
    (seen : reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (ok : verify c d (hybridAgg split bls (listAgg decode pq)) p = true) :
    RouteOrigin.Authenticated h d p.qc :=
  RouteOrigin.checked (routeOrigin_of_pq origin) recorded height seen ok

/-- A hybrid certificate checked by a receiver is authenticated from the BLS
certificate premise alone, as today. -/
theorem checked_of_bls {split : Nat → Nat × Nat} {bls right : Aggregate} {log : Log}
    {reached : RouteOrigin.Reached} {p : Packet}
    (origin : RouteOrigin.HonestOrigin c d bls log (leftReachedAgg split reached))
    (recorded : Recorded h d log) (height : p.qc.fields.height = d.height)
    (seen : reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (ok : verify c d (hybridAgg split bls right) p = true) :
    RouteOrigin.Authenticated h d p.qc :=
  RouteOrigin.checked (routeOrigin_of_left origin) recorded height seen ok

/-! ## Witness

The execution of `VoteOrigin.Witness`: four keys, key 3 faulty, honest keys
signed only Commit X. The BLS half accepts every aggregate. The ML-DSA half is
`VoteOrigin.Witness.backend`, which accepts every valid individual signature.
The receiver reaches two hybrid CommitQCs over Commit X (keys 0, 1, 2 and keys
1, 2, 3) and a forged certificate of honest key 0 over Commit Y whose ML-DSA
signature is invalid. -/
namespace Witness
open VoteOrigin.Witness (fx fy committee history log rules recorded receiver sign)

/-- A BLS half that accepts every aggregate on every key list and byte string. -/
def forger : Aggregate := fun _ _ _ => true

/-- The packet's signature value is its ML-DSA half; the forged BLS half carries
nothing. -/
def split (sig : Nat) : Nat × Nat := (0,sig)

/-- An invalid ML-DSA signature of honest key 0 on Commit Y. -/
def junk : Nat := sign 0 (VotePreimage.encode fy) + 1

theorem junk_ne : junk ≠ sign 0 (VotePreimage.encode fy) := by
  unfold junk
  omega

/-- The ordered ML-DSA lists of the three reached certificates. -/
def decode (sig : Nat) : List Nat :=
  if sig = 1 then [0,1,2].map fun k => sign k (VotePreimage.encode fx)
  else if sig = 2 then [1,2,3].map fun k => sign k (VotePreimage.encode fx)
  else if sig = 3 then [junk]
  else []

/-- The certificate verification events of this execution. -/
def reached : RouteOrigin.Reached := fun ks bytes sig =>
  (ks = [0,1,2] ∧ bytes = VotePreimage.encode fx ∧ sig = 1) ∨
  (ks = [1,2,3] ∧ bytes = VotePreimage.encode fx ∧ sig = 2) ∨
  (ks = [0] ∧ bytes = VotePreimage.encode fy ∧ sig = 3)

/-- The hybrid certificate verifier of the design over these halves. -/
def verifier : Aggregate := hybridAgg split forger (listAgg decode VoteOrigin.Witness.backend)

/-- The forger alone fails the certificate premise at the forged certificate. -/
theorem forger_fails :
    ¬ RouteOrigin.HonestOrigin committee (domain receiver) forger log (leftReachedAgg split reached) := by
  intro origin
  obtain ⟨t,share,logged⟩ := origin [0] fy 0 ⟨rfl,rfl,rfl⟩ ⟨3,Or.inr (Or.inr ⟨rfl,rfl,rfl⟩),rfl⟩ rfl 0
    (List.mem_singleton_self 0) (by simp [committee]) rfl
  exact VoteOrigin.Witness.unreleased.2 t share logged

/-- The ML-DSA half meets the vote premise at every position it checked. -/
theorem pqOrigin : VoteOrigin.HonestOrigin committee (domain receiver) VoteOrigin.Witness.backend log
    (listReached decode (rightReachedAgg split reached)) := by
  intro key f s member honest _ seen ok
  have k := VoteOrigin.Witness.honest_ne honest
  have small : key < 3 := by
    simp only [committee,List.mem_cons,List.mem_nil_iff,or_false] at member
    omega
  have signedX : ∃ t signed, log key t = some (fx,signed) :=
    ⟨2,sign key (VotePreimage.encode fx),by simp [log,k,small]⟩
  obtain ⟨ks,sig,⟨sig',event,half⟩,pair⟩ := seen
  rcases event with ⟨_,same,_⟩ | ⟨_,same,_⟩ | ⟨rfl,same,rfl⟩
  · obtain rfl := VotePreimage.encode_eq_iff.mp same
    exact signedX
  · obtain rfl := VotePreimage.encode_eq_iff.mp same
    exact signedX
  · obtain rfl := VotePreimage.encode_eq_iff.mp same
    subst half
    have at0 : key = 0 ∧ s = junk := by simpa [decode,split] using pair
    have valid : s = sign key (VotePreimage.encode fy) := by
      simp only [VoteOrigin.Witness.backend,beq_iff_eq] at ok
      exact ok
    have forged : junk = sign 0 (VotePreimage.encode fy) :=
      at0.2.symm.trans (valid.trans (congrArg (fun k => sign k (VotePreimage.encode fy)) at0.1))
    exact absurd forged junk_ne

def packetA : Packet := ⟨fx, [0,1,2], 1, 0, true⟩
def packetB : Packet := ⟨fx, [1,2,3], 2, 1, true⟩

theorem keysA : keys committee packetA = [0,1,2] := by decide
theorem keysB : keys committee packetB = [1,2,3] := by decide

theorem verifyA : verify committee (domain receiver) verifier packetA = true := by
  have agg : verifier (keys committee packetA) (VotePreimage.encode packetA.fields) packetA.signature = true := by
    rw [keysA]
    simp [verifier,hybridAgg,forger,listAgg,decode,split,VoteOrigin.Witness.backend,packetA]
  simp only [verify,agg,Bool.and_true]
  decide

theorem verifyB : verify committee (domain receiver) verifier packetB = true := by
  have agg : verifier (keys committee packetB) (VotePreimage.encode packetB.fields) packetB.signature = true := by
    rw [keysB]
    simp [verifier,hybridAgg,forger,listAgg,decode,split,VoteOrigin.Witness.backend,packetB]
  simp only [verify,agg,Bool.and_true]
  decide

theorem seenA : reached (keys committee packetA) (VotePreimage.encode packetA.fields) packetA.signature := by
  rw [keysA]
  exact Or.inl ⟨rfl,rfl,rfl⟩

theorem seenB : reached (keys committee packetB) (VotePreimage.encode packetB.fields) packetB.signature := by
  rw [keysB]
  exact Or.inr (Or.inl ⟨rfl,rfl,rfl⟩)

theorem directA : RouteOrigin.Authenticated history (domain receiver) packetA.qc :=
  checked_of_pq pqOrigin recorded rfl seenA verifyA

theorem directB : RouteOrigin.Authenticated history (domain receiver) packetB.qc :=
  checked_of_pq pqOrigin recorded rfl seenB verifyB

/-- Under a complete BLS forger, the BLS premise fails, the ML-DSA premise
holds, both hybrid certificates are authenticated and they agree. -/
theorem separates :
    (∀ ks bytes sig, forger ks bytes sig = true) ∧
    ¬ RouteOrigin.HonestOrigin committee (domain receiver) forger log (leftReachedAgg split reached) ∧
    VoteOrigin.HonestOrigin committee (domain receiver) VoteOrigin.Witness.backend log
      (listReached decode (rightReachedAgg split reached)) ∧
    RouteOrigin.Authenticated history (domain receiver) packetA.qc ∧
    RouteOrigin.Authenticated history (domain receiver) packetB.qc ∧
    packetA.qc.fields.value = packetB.qc.fields.value :=
  ⟨fun _ _ _ => rfl,forger_fails,pqOrigin,directA,directB,
    honestAgreement rules.honestMember directA.2 directB.2⟩

end Witness

end Sumeragi.HybridOrigin
