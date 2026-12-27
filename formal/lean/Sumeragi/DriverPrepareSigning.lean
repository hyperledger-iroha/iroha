import Sumeragi.PrepareReservation
import Sumeragi.DriverPersistence

/-! Prepare admission and recording at a fixed instance, installed epoch,
height and key. The inputs supply the Core's live observations and retained
execution owner. A first signature checks that owner at the signing call.
Cached signatures have already passed the exact-view, hash and result checks. -/
namespace Sumeragi.DriverPrepare
open PrepareReservation

structure Domain where
  instanceId : Nat
  epoch : Nat
  height : UInt64
  deriving DecidableEq, Repr

structure Snapshot (Sig : Type) where
  reservation : Vote
  signature : Option Sig
  deriving DecidableEq, Repr

structure Packet (Sig : Type) where
  domain : Domain
  signer : Nat
  reservation : Vote
  signature : Sig
  deriving DecidableEq, Repr

structure Request where
  domain : Domain
  reservation : Vote
  certified : Bool
  deriving DecidableEq

structure Config (Admission Sig : Type) where
  domain : Domain
  slot : Nat
  keyAt : Nat → Nat
  index : Nat
  result : Admission → Nat
  verify : Nat → Packet Sig → Bool
  encode : Nat → Snapshot Sig → Nat
  decode : Nat → Option (Snapshot Sig)
  roundTrip : ∀ x r, decode (encode x r) = some r
  packetId : Packet Sig → Nat
  readPacket : Nat → Option (Packet Sig)
  packetRoundTrip : ∀ r sig, readPacket (packetId ⟨domain,index,r,sig⟩) = some ⟨domain,index,r,sig⟩

variable {α σ : Type}

def Config.owner (c : Config α σ) : DriverPersistence.Key := ⟨c.domain.instanceId,c.keyAt c.slot⟩
def Config.packet (c : Config α σ) (v : Vote) (sig : σ) : Packet σ := ⟨c.domain,c.index,v,sig⟩
def Authentic (c : Config α σ) (v : Vote) (sig : σ) := c.verify (c.keyAt c.slot) (c.packet v sig) = true

/-- An application check and signing backend chosen for this invocation.
The authentic-signer contract and owner's admission policy are external. -/
structure Service (c : Config α σ) where
  check : α → Request → Bool
  sign : Nat → Domain → Vote → Option σ
  authentic : ∀ v sig, sign c.slot c.domain v = some sig → Authentic c v sig

structure Input (α : Type) where
  candidate : Vote
  signer : Bool
  mine : Bool
  timeoutView : Option Nat
  held : Option (UInt64 × Nat)
  body : Bool
  admission : Option α
  certified : List Nat
  inSetA : Bool

def candidateAllowed (c : Config α σ) (s : Option (Snapshot σ)) (i : Input α)
    (stage : UInt8) (a : α) :=
  i.signer && !i.mine && !SigningRefinement.voteFenced i.timeoutView i.candidate.view.toNat &&
  i.held == some (i.candidate.view,i.candidate.value.blockHash) && i.body &&
  c.result a == i.candidate.value.result && i.certified.all (· == i.candidate.value.result) &&
  (i.inSetA || stage ≥ 1) && permits (s.map Snapshot.reservation) i.candidate

def request (c : Config α σ) (i : Input α) : Request :=
  ⟨c.domain,i.candidate,i.certified.contains i.candidate.value.result⟩

private inductive SignedField where | view | block | result
private def retainedFields := [SignedField.view,.block,.result]
private def SignedField.agrees (a b : Vote) : SignedField → Bool
  | .view => a.view == b.view
  | .block => a.value.blockHash == b.value.blockHash
  | .result => a.value.result == b.value.result
private def SignedField.rust : SignedField → String
  | .view => "vote.view == self.view"
  | .block => "vote.block_hash == bh"
  | .result => "vote.result == result"

def cache (s : Option (Snapshot σ)) (v : Vote) : Option σ :=
  if retainedFields.all (SignedField.agrees (stored v) v) then
    nextCache (s.map Snapshot.reservation) v (s.bind Snapshot.signature)
  else none

theorem cacheSame (snap : Snapshot σ) :
    cache (some snap) snap.reservation = snap.signature := by
  have eq : stored snap.reservation = snap.reservation := rfl
  simp only [cache,retainedFields,eq,List.all_cons,List.all_nil,SignedField.agrees,
    beq_self_eq_true,Bool.and_self,if_true,Option.map_some,Option.bind_some]
  change (if (snap.reservation.view != snap.reservation.view) then none else snap.signature) = snap.signature
  simp

inductive Mode (Sig : Type) where
  | blocked | refused | cached (sig : Sig) | fresh (sig : Sig)
  deriving DecidableEq, Repr

def prepare (c : Config α σ) (b : Service c) (s : Option (Snapshot σ)) (i : Input α) (stage : UInt8) : Mode σ :=
  match i.admission with
  | none => .blocked
  | some a =>
    if !candidateAllowed c s i stage a then .blocked
    else match cache s i.candidate with
      | some sig => .cached sig
      | none =>
        if b.check a (request c i) then
          match b.sign c.slot c.domain i.candidate with
          | some sig => .fresh sig
          | none => .refused
        else .refused

def Mode.signature : Mode σ → Option σ
  | .cached sig | .fresh sig => some sig
  | _ => none

def Mode.next (s : Option (Snapshot σ)) (v : Vote) : Mode σ → Option (Snapshot σ)
  | .blocked => s
  | .refused => some ⟨v,none⟩
  | .cached sig | .fresh sig => some ⟨v,some sig⟩

def Bound (c : Config α σ) (s : Option (Snapshot σ)) :=
  ∀ r, s = some r → ∀ sig, r.signature = some sig → Authentic c r.reservation sig

/-- Check the latest reservation in the admitted signing domain. The outer option rejects an
orphan or invalid signature; an empty initial record succeeds. -/
def load (c : Config α σ) : Option Vote → Option σ → Option (Option (Snapshot σ))
  | none, none => some none
  | none, some _ => none
  | some v, none => some (some ⟨v,none⟩)
  | some v, some sig =>
    if c.verify (c.keyAt c.slot) (c.packet v sig) then some (some ⟨v,some sig⟩) else none

theorem loadedBound {c : Config α σ} {v sig s} (valid : load c v sig = some s) : Bound c s := by
  cases v with
  | none =>
    cases sig with
    | none => obtain rfl : none = s := Option.some.inj valid; simp [Bound]
    | some _ => simp [load] at valid
  | some candidate =>
    cases sig with
    | none =>
      obtain rfl : some ⟨candidate,none⟩ = s := Option.some.inj valid
      simp [Bound]
    | some bytes =>
      cases checked : c.verify (c.keyAt c.slot) (c.packet candidate bytes) with
      | false => simp [load,checked] at valid
      | true =>
        obtain rfl : some ⟨candidate,some bytes⟩ = s := by simpa [load,checked] using valid
        simp [Bound,Authentic,checked]

/-- First-collector evidence is verified against the same key and domain.
It requires a strictly later reservation, even when that reservation has no
signature. The returned signing state always comes from the reservation. -/
def loadRecord (c : Config α σ) (v : Option Vote) (sig : Option σ)
    (earlier : Option (Vote × σ)) : Option (Option (Snapshot σ)) :=
  match earlier, v with
  | none, _ => load c v sig
  | some _, none => none
  | some (first, bytes), some last =>
    if first.view < last.view ∧ c.verify (c.keyAt c.slot) (c.packet first bytes) then
      load c v sig
    else none

theorem loadedRecordBound {c : Config α σ} {v sig earlier s}
    (valid : loadRecord c v sig earlier = some s) :
    load c v sig = some s ∧ Bound c s ∧
      ∀ first bytes, earlier = some (first, bytes) →
        Authentic c first bytes ∧ ∃ last, v = some last ∧ first.view < last.view := by
  cases earlier with
  | none => exact ⟨valid, loadedBound valid, by simp⟩
  | some pair =>
    obtain ⟨first, bytes⟩ := pair
    cases v with
    | none => simp [loadRecord] at valid
    | some last =>
      unfold loadRecord at valid
      dsimp only at valid
      split at valid
      · rename_i checked
        refine ⟨valid, loadedBound valid, ?_⟩
        intro candidate signature eq
        cases eq
        exact ⟨checked.2, last, rfl, checked.1⟩
      · contradiction

private theorem cacheBound {c : Config α σ} {s : Option (Snapshot σ)} (bound : Bound c s)
    {v sig} (admitted : permits (s.map Snapshot.reservation) v = true)
    (kept : cache s v = some sig) : Authentic c v sig := by
  have matchFields : retainedFields.all (SignedField.agrees (stored v) v) = true := by
    have eq : stored v = v := rfl
    simp [retainedFields, SignedField.agrees, eq]
  apply survivingSignature (fun x a => Authentic c a x) ?_ admitted (by simpa [cache,matchFields] using kept)
  intro x h
  cases hs : s with
  | none => simp [hs] at h
  | some r =>
    have got : r.signature = some x := by simpa [hs] using h
    exact ⟨r.reservation, rfl, bound r hs x got⟩

/-- Per-call cause of each output. A fresh signature supplies the application
owner, a verified admission for this request, its exact backend result and
the configured key's signature. The cached case traces to a bound old cache. -/
def Provenance (c : Config α σ) (b : Service c) (s : Option (Snapshot σ)) (i : Input α) (stage : UInt8) :
    Mode σ → Prop
  | .blocked => True
  | .refused => permits (s.map Snapshot.reservation) i.candidate = true
  | .cached sig => permits (s.map Snapshot.reservation) i.candidate = true ∧
      cache s i.candidate = some sig ∧ Authentic c i.candidate sig
  | .fresh sig => permits (s.map Snapshot.reservation) i.candidate = true ∧
      ∃ a, i.admission = some a ∧ candidateAllowed c s i stage a = true ∧
        b.check a (request c i) = true ∧ b.sign c.slot c.domain i.candidate = some sig ∧ Authentic c i.candidate sig

theorem cause (c : Config α σ) (b : Service c) {s} (bound : Bound c s) (i : Input α) (stage : UInt8) :
    Provenance c b s i stage (prepare c b s i stage) := by
  cases ha : i.admission with
  | none => simp [prepare, ha, Provenance]
  | some a =>
    by_cases allowed : candidateAllowed c s i stage a = true
    · have admit : permits (s.map Snapshot.reservation) i.candidate = true :=
        (Bool.and_eq_true_iff.mp allowed).2
      cases hc : cache s i.candidate with
      | some sig =>
        simpa [prepare, ha, allowed, hc, Provenance, admit] using cacheBound bound admit hc
      | none =>
        cases ck : b.check a (request c i) with
        | false => simpa [prepare, ha, allowed, hc, ck, Provenance] using admit
        | true =>
          cases hs : b.sign c.slot c.domain i.candidate with
          | none => simpa [prepare, ha, allowed, hc, ck, hs, Provenance] using admit
          | some sig =>
            simp only [prepare, ha, allowed, Bool.not_true, Bool.false_eq_true, if_false, hc, ck, if_true, hs, Provenance]
            exact ⟨admit,a,rfl,allowed,ck,True.intro,b.authentic _ _ hs⟩
    · simp [prepare, ha, allowed, Provenance]

theorem boundedNext {c : Config α σ} {b : Service c} {s i stage}
    (bound : Bound c s) : Bound c ((prepare c b s i stage).next s i.candidate) := by
  have proof := cause c b bound i stage
  cases h : prepare c b s i stage with
  | blocked => exact bound
  | refused => simp [Mode.next, Bound]
  | cached sig =>
    rw [h] at proof
    simp [Mode.next, Bound, proof.2.2]
  | fresh sig =>
    rw [h] at proof
    obtain ⟨_,_,_,_,_,_,valid⟩ := proof
    simp [Mode.next, Bound, valid]

theorem admits {c : Config α σ} {b : Service c} {s i stage} (bound : Bound c s)
    (made : prepare c b s i stage ≠ .blocked) : permits (s.map Snapshot.reservation) i.candidate = true := by
  have proof := cause c b bound i stage
  cases h : prepare c b s i stage <;> rw [h] at proof
  · exact (made h).elim
  · exact proof
  · exact proof.1
  · exact proof.1

/-- A retained signature wins before either the admission or backend call,
even if the backend would now refuse or return different bytes. -/
theorem exactCacheWins {c : Config α σ} (b : Service c) {r : Snapshot σ} {sig}
    (has : r.signature = some sig) {i : Input α} (eq : i.candidate = r.reservation) (stage : UInt8)
    (granted : prepare c b (some r) i stage ≠ .blocked) : prepare c b (some r) i stage = .cached sig := by
  cases ha : i.admission with
  | none => simp [prepare,ha] at granted
  | some a =>
    by_cases ready : candidateAllowed c (some r) i stage a = true
    · simp only [prepare,ha,ready,Bool.not_true,Bool.false_eq_true,if_false,eq,cacheSame,has]
    · simp [prepare,ha,ready] at granted

def retainedRust := "let sig = if kind == VoteKind::Prepare {
  let retained = self.safety.as_ref().filter(|record| {
    record.prepare.is_some_and(|vote| { " ++ String.intercalate " && " (retainedFields.map SignedField.rust) ++ " })
  }).and_then(|record| record.prepare_signature.clone());
  if let Some(signature) = retained { signature } else {
    let super::ExecState::Valid { admission } = self.exec.get(&bh)?.clone() else { return None; };
    if admission.result() != result { return None; }
    let request = crate::prepare_admission::PrepareSigningRequest {
      instance: self.instance, epoch: self.cfg.epoch.id, height: self.height, view: self.view, block_hash: bh,
      result, certified: self.certified_results(bh).contains(&result)
        || (cfg!(sumeragi_mutation = \"MS67\") && self.safety.as_ref().and_then(|record| record.prepare).is_some()), };
    let signer = self.keys.get(me.slot)?.signer.as_ref()?;
    let signature = match signer.sign_prepare(&request, &admission) {
      Ok(signature) => signature, Err(error) => {
        self.local_fault(crate::api::LocalFault::SigningFailed {
          kind: signing_kind, height: self.height, view: self.view, error, });
        #[cfg(sumeragi_mutation = \"MS54\")] { crate::types::Signature([0; crate::types::SIGNATURE_LEN]) }
        #[cfg(not(sumeragi_mutation = \"MS54\"))] return None; } };
    self.safety.as_mut()?.prepare_signature = Some(signature.clone());
    #[cfg(not(sumeragi_mutation = \"MS23\"))] self.persist(); signature } }"

def defaultSignerRust := "fn sign_prepare(&self,
  request: &crate::prepare_admission::PrepareSigningRequest,
  admission: &crate::prepare_admission::ExecutionAdmission,
  ) -> Result<Signature, SigningError> {
    #[cfg(sumeragi_mutation = \"MS71\")] let _ = admission;
    #[cfg(not(sumeragi_mutation = \"MS71\"))] admission.check(request)?;
    self.sign(&crate::preimage::vote_preimage(VoteKind::Prepare, &request.instance(), &request.epoch(),
      request.height(), request.view(), &request.block_hash(), &request.result(), )) }"

def prepareRules := [
  ("prepareArm", retainedRust),
  ("prepareSigner", defaultSignerRust),
  ("admissionCheck", "pub fn check(&self, request: &PrepareSigningRequest) -> Result<(), SigningError> {
    self.0.check(request) }"),
  ("verifyPrepareSignature", r#"pub fn prepare_signature_verifies(&self, crypto: &dyn Crypto) -> bool {
    if cfg!(sumeragi_mutation = "MS73") {
        return true;
    }
    if !cfg!(sumeragi_mutation = "MS86")
        && let Some((first, signature)) = self.first_prepare.as_ref()
        && (self.prepare.is_none_or(|last| first.view >= last.view)
            || !self.verifies_prepare(crypto, *first, signature))
    {
        return false;
    }
    match (self.prepare, self.prepare_signature.as_ref()) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(vote), Some(signature)) => self.verifies_prepare(crypto, vote, signature),
    }
}"#),
  ("verifyPrepareVote", r#"fn verifies_prepare(
    &self,
    crypto: &dyn Crypto,
    vote: RecordedVote,
    signature: &Signature,
) -> bool {
    crypto.verify(
        &self.key,
        &crate::preimage::vote_preimage(
            VoteKind::Prepare,
            &self.instance,
            &self.epoch,
            self.height,
            vote.view,
            &vote.block_hash,
            &vote.result,
        ),
        signature,
    )
}"#)]

end Sumeragi.DriverPrepare
