import Sumeragi.VotePool

/-! Current-height inbound votes. Signature verification receives the
complete signing domain and both commitments. Keys, signatures, digests and
the complete epoch identity are represented by opaque identities. The peer
authenticated by the transport may be forwarding another validator's vote. -/
namespace Sumeragi.ReceiveVote

abbrev Packet := VotePool.Vote
abbrev Signed := VotePool.Fields
abbrev Kind := VotePool.Kind

structure Config where
  instanceId : Nat
  epoch : Nat
  committee : List Nat
  verify : Nat → Signed → Nat → Bool

/-- A view and the identity of the full cached PrepareQC used in a proxy reply. -/
structure PrepareQC where
  view : UInt64
  id : Nat
  deriving DecidableEq, Repr

structure Core where
  height : UInt64
  view : UInt64
  votes : VotePool.Pool
  myIndex : Option Nat
  proxy : UInt64 → Nat
  high : Option PrepareQC
  answered : UInt64 → Nat → Bool
  isLocal : Nat → Bool

private inductive DomainField where | instanceId | epoch
private def checks := [DomainField.instanceId, .epoch]
private def DomainField.eq (c : Config) (x : Packet) : DomainField → Bool
  | .instanceId => x.fields.instanceId == c.instanceId
  | .epoch => x.fields.epoch == c.epoch
private def DomainField.rust : DomainField → String
  | .instanceId => "reject_if(instance != self.instance, CertError::WrongInstance)?;"
  | .epoch => "reject_if(epoch != self.epoch, CertError::WrongEpoch)?;"

def key (c : Config) (x : Packet) : Option Nat :=
  if checks.all (DomainField.eq c x) then c.committee[x.signer]? else none

def verifyVote (c : Config) (x : Packet) :=
  (key c x).any (fun pk => c.verify pk x.fields x.sig)

def Valid (c : Config) (x : Packet) : Prop :=
  x.fields.instanceId = c.instanceId ∧ x.fields.epoch = c.epoch ∧
  ∃ pk, c.committee[x.signer]? = some pk ∧ c.verify pk x.fields x.sig = true

theorem verify_iff (c : Config) (x : Packet) : verifyVote c x = true ↔ Valid c x := by
  simp only [verifyVote, key, checks, List.all_cons, List.all_nil, DomainField.eq, Bool.and_true,
    Bool.and_eq_true, beq_iff_eq, Valid]
  split
  · rename_i eq
    cases member : c.committee[x.signer]? <;> simp [eq.1,eq.2]
  · rename_i ne
    constructor
    · simp
    · rintro ⟨i,e,_⟩; exact (ne ⟨i,e⟩).elim

private def successor (v : UInt64) := min (2^64-1) (v.toNat+1)
def near (current received : UInt64) :=
  decide (received.toNat ≤ successor current) && decide (successor received ≥ current.toNat)

/-- Rust's saturating interval is exactly the current view or an adjacent
representable view; this includes view zero and the top u64 value. -/
theorem near_iff (current received : UInt64) : near current received = true ↔
    received.toNat ≤ current.toNat+1 ∧ current.toNat ≤ received.toNat+1 := by
  have c := current.toNat_lt
  have r := received.toNat_lt
  simp only [near,successor,Bool.and_eq_true,decide_eq_true_eq]
  omega

def inWindow (c : Config) (s : Core) (x : Packet) :=
  x.fields.height == s.height && near s.view x.fields.view && decide (x.signer < c.committee.length)

def held (s : Core) (x : Packet) := s.votes x.fields.kind x.fields.view x.signer

/-- Exact state change to answered and the extant certificate, if sent. The
insert happens before member_key and Core::send's second local-key filter. -/
structure Reply where
  marked : Bool := false
  sent : Option (Nat × PrepareQC) := none
  deriving DecidableEq, Repr

def reply (c : Config) (s : Core) (x : Packet) : Reply :=
  if x.fields.kind = .prepare ∧ s.myIndex = some (s.proxy x.fields.view) ∧
      some x.signer ≠ s.myIndex then
    match s.high with
    | some qc =>
      if qc.view = x.fields.view ∧ s.answered x.fields.view x.signer = false then
        ⟨true, (c.committee[x.signer]?).bind fun pk => if s.isLocal pk then none else some (pk,qc)⟩
      else {}
    | none => {}
  else {}

inductive Decision where
  | outside
  | duplicate
  | invalid
  | report (previous incoming : Packet)
  | pool (incoming : Packet)
  deriving DecidableEq, Repr

structure Outcome where
  answer : Reply
  decision : Decision
  deriving DecidableEq, Repr

private def sameValue (a b : Packet) := a.fields.value == b.fields.value

def afterWindow (c : Config) (s : Core) (x : Packet) : Decision :=
  let prior := held s x
  if prior.any (fun old => sameValue old x) then .duplicate
  else if !verifyVote c x then .invalid
  else match prior with | some old => .report old x | none => .pool x

def onVote (c : Config) (s : Core) (x : Packet) : Outcome :=
  if inWindow c s x then ⟨reply c s x, afterWindow c s x⟩ else ⟨{},.outside⟩

/-- The Vote branch of Core::on_current. Other variants can consume the peer
argument. The verifier selects the key by the index carried by the vote. -/
def receive (c : Config) (s : Core) (_from : Nat) (x : Packet) := onVote c s x

theorem peerIndependent (c : Config) (s : Core) (peer relay : Nat) (x : Packet) :
    receive c s peer x = receive c s relay x := rfl

private theorem select {c : Config} {s : Core} {x : Packet} (h : inWindow c s x = true) :
    (onVote c s x).decision = afterWindow c s x := by simp [onVote,h]

/-- An exact call to pool_insert, with all fields and signature intact. Role,
receipt of another peer's message, and proxy-answer state do not affect it. -/
theorem pooled_iff (c : Config) (s : Core) (x y : Packet) :
    (onVote c s x).decision = .pool y ↔ y = x ∧ x.fields.height = s.height ∧
      near s.view x.fields.view = true ∧ x.signer < c.committee.length ∧ held s x = none ∧ Valid c x := by
  simp only [onVote, inWindow, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq]
  split
  · rename_i gates
    rcases gates with ⟨⟨height,window⟩,member⟩
    cases p : held s x with
    | none =>
      cases v : verifyVote c x with
      | false =>
        have no : ¬Valid c x := fun h => by simpa [v] using (verify_iff c x).mpr h
        simp [afterWindow,p,v,no]
      | true =>
        have ok := (verify_iff c x).mp v
        simp [afterWindow,p,v,height,window,member,ok]
        exact eq_comm
    | some old =>
      cases d : sameValue old x <;> cases v : verifyVote c x <;> simp [afterWindow,p,d,v]
  · rename_i closed
    constructor
    · intro e; cases e
    · rintro ⟨_,height,window,member,_⟩
      exact (closed ⟨⟨height,window⟩,member⟩).elim

theorem stale (c : Config) (s : Core) (x : Packet) (h : inWindow c s x = false) :
    onVote c s x = ⟨{},.outside⟩ := by simp [onVote,h]

theorem duplicate (c : Config) (s : Core) (x old : Packet) (inRange : inWindow c s x = true)
    (present : held s x = some old) (equal : old.fields.value = x.fields.value) :
    (onVote c s x).decision = .duplicate := by
  simp [select inRange,afterWindow,present,sameValue,equal]

theorem invalid (c : Config) (s : Core) (x : Packet) (inRange : inWindow c s x = true)
    (unseen : ∀ old, held s x = some old → old.fields.value ≠ x.fields.value)
    (failed : ¬Valid c x) : (onVote c s x).decision = .invalid := by
  have v : verifyVote c x = false := by cases h : verifyVote c x <;> simp_all [verify_iff]
  cases h : held s x with
  | none => simp [select inRange,afterWindow,h,v]
  | some old => simp [select inRange,afterWindow,h,v,sameValue,unseen old h]

/-- The report call retains both original packets. The report helper applies
its separate evidence count and deduplication limits before publication. -/
theorem report_iff (c : Config) (s : Core) (x old other : Packet) :
    (onVote c s x).decision = .report old other ↔ inWindow c s x = true ∧
      held s x = some old ∧ old.fields.value ≠ x.fields.value ∧ Valid c x ∧ other = x := by
  cases gate : inWindow c s x with
  | false => simp [onVote,gate]
  | true =>
    cases h : held s x with
    | none => cases v : verifyVote c x <;> simp [onVote,gate,afterWindow,h,v]
    | some p =>
      by_cases dup : p.fields.value = x.fields.value
      · simp [onVote,gate,afterWindow,h,sameValue,dup]
        rintro rfl
        exact fun neq => (neq dup).elim
      · cases v : verifyVote c x with
        | false =>
          have no : ¬Valid c x := fun a => by simpa [v] using (verify_iff c x).mpr a
          simp [onVote,gate,afterWindow,h,sameValue,dup,v,no]
        | true =>
          have ok := (verify_iff c x).mp v
          simp only [onVote,gate,if_true,afterWindow,h,Option.any_some,sameValue,
            beq_eq_false_iff_ne.mpr dup,Bool.false_eq_true,if_false,v,Bool.not_true,
            Decision.report.injEq,Option.some.injEq,ok,true_and]
          constructor
          · rintro ⟨rfl,rfl⟩; exact ⟨rfl,dup,rfl⟩
          · rintro ⟨rfl,_,rfl⟩; exact ⟨rfl,rfl⟩

def Coherent (c : Config) (s : Core) : Prop :=
  ∀ k v j old, s.votes k v j = some old → old.fields.kind = k ∧ old.fields.view = v ∧
    old.signer = j ∧ old.fields.height = s.height ∧ Valid c old

theorem Coherent.custody {c : Config} {s : Core} (prior : Coherent c s) :
    VotePool.Custody c.committee.length s.votes (fun v => v.fields.height = s.height ∧ Valid c v) := by
  intro k w j v mem
  obtain ⟨kind,view,idx,height,valid⟩ := prior k w j v mem
  obtain ⟨pk,found,_⟩ := valid.2.2
  have inRange := (List.getElem?_eq_some_iff.mp found).1
  exact ⟨kind,view,idx,idx ▸ inRange,height,valid⟩

/-- Receipt discharges the custody premise of actual Pools::insert for this
packet. Reentrant stage changes after insertion are handled by VotePool. -/
theorem pooledCustody {c : Config} {s : Core} (prior : Coherent c s) {x y}
    (pooled : (onVote c s x).decision = .pool y) :
    VotePool.Custody c.committee.length (VotePool.put c.committee.length s.votes y)
      (fun v => v.fields.height = s.height ∧ Valid c v) := by
  obtain ⟨rfl,height,_,_,_,auth⟩ := (pooled_iff ..).mp pooled
  exact VotePool.putCustody prior.custody ⟨height,auth⟩

theorem authenticConflict {c : Config} {s : Core} (coherent : Coherent c s) {x a b}
    (reported : (onVote c s x).decision = .report a b) :
    a.fields.kind = b.fields.kind ∧ a.fields.view = b.fields.view ∧ a.signer = b.signer ∧
    a.fields.height = b.fields.height ∧ Valid c a ∧ Valid c b ∧ a.fields.value ≠ b.fields.value := by
  obtain ⟨inRange,had,ne,auth,rfl⟩ := (report_iff ..).mp reported
  obtain ⟨kind,view,idx,height,old⟩ := coherent _ _ _ _ had
  simp [inWindow] at inRange
  exact ⟨kind,view,idx,height.trans inRange.1.1.symm,old,auth,ne⟩

def keyRust := "fn key(&self, instance: &Hash32, epoch: &crate::types::EpochId, signer: ValidatorIndex,
  ) -> Result<&PublicKey, CertError> { " ++ String.intercalate " " (checks.map DomainField.rust) ++
  " self.committee.get(signer).ok_or(CertError::SignerOutOfRange) }"

def verifyVoteRust := "pub fn verify_vote(&self, vote: &Vote) -> Result<(), CertError> {
  let pk = self.key(&vote.instance, &vote.epoch, vote.signer)?;
  (self.crypto.verify(pk, &vote.preimage(), &vote.sig)).then_some(()).ok_or(CertError::BadSignature) }"

def sameValueRust := "fn same_value(a: &Vote, b: &Vote) -> bool { a.value() == b.value() }"

def contentPreimageRust := "pub fn preimage(&self) -> Vec<u8> {
  preimage::vote_preimage(self.kind, &self.instance, &self.epoch,
    self.height, self.view, &self.block_hash, &self.result) }"
def contentValueRust := "pub fn value(&self) -> (Hash32, Hash32) { (self.block_hash, self.result) }"

def currentRust := "fn on_current(&mut self, from: &PublicKey, msg: WireMessage) { match msg {
  WireMessage::Proposal(p) => self.on_proposal(from, p.proposal, p.availability),
  WireMessage::Vote(vote) => self.on_vote(vote), WireMessage::Qc(qc) => self.on_qc(qc, PqcVia::Wire),
  WireMessage::Timeout(t) => self.on_timeout(*t), WireMessage::Tc(tc) => self.on_tc(from, *tc), _ => {} } }"

def onVoteRust := "pub(super) fn on_vote(&mut self, x: Vote) {
  let view = self.view;
  let in_window = x.view <= view.saturating_add(1) && x.view.saturating_add(1) >= view;
  if x.height != self.height || !in_window || usize_of(x.signer) >= self.n() { return; }
  #[cfg(not(sumeragi_mutation = \"ML5b\"))]
  if x.kind == VoteKind::Prepare && self.my_index() == Some(self.proxy_tail_of(x.view))
    && Some(x.signer) != self.my_index()
    && let Some(qc) = self.high_pqc.clone().filter(|qc| qc.view == x.view)
    && self.answered.insert((x.view, x.signer)) && let Some(to) = self.member_key(x.signer)
  { self.send(to, WireMessage::Qc(qc)); }
  let held = self.votes.get(x.kind, x.view, x.signer).copied();
  if held.as_ref().is_some_and(|old| same_value(old, &x)) { return; }
  #[cfg(not(sumeragi_mutation = \"MS38\"))]
  if self.verifier(&self.cfg).verify_vote(&x).is_err() { return; }
  if let Some(old) = held {
    self.report(EvKey::Vote(x.kind, x.view, x.signer), Evidence::VoteEquivocation(old, x),); return; }
  self.pool_insert(&x); }"

def rustRules := [("receiveOnVote",onVoteRust),("receiveVerifyVote",verifyVoteRust),
  ("receiveVerifyKey",keyRust),("receiveCurrent",currentRust),("receiveSameValue",sameValueRust),
  ("receiveContentPreimage",contentPreimageRust),
  ("receiveContentValue",contentValueRust)]

private def committee : List Nat := [10,11,12,13]
private def vote : Packet := ⟨⟨.prepare,8,17,4,3,⟨19,21⟩⟩,1,41⟩
private def commit : Packet := {vote with fields.kind := .commit, sig := 43}
private def conflict : Packet := {vote with fields.value.result := 44, sig := 46}
private def demo : Config := ⟨8,17,committee,fun pk f sig => pk == 11 &&
  ((f == vote.fields && sig == 41) || (f == commit.fields && sig == 43) ||
   (f == conflict.fields && sig == 46))⟩
private def site : Core := ⟨4,3,VotePool.empty,some 0,fun _ => 0,some ⟨3,67⟩,fun _ _ => false,(· == 10)⟩
private def seen : Core := {site with votes := VotePool.put committee.length site.votes vote}

/-- A relay outside the committee may deliver legitimate member votes in
either phase. A changed signature cannot authorize a new slot. Identical
values are dropped before verifying their signature; a verified changed
result yields the exact pair of evidence votes. The PrepareQC answer is
independent of all three outcomes. -/
theorem controls :
    receive demo site 83 vote = ⟨⟨true,some (11,⟨3,67⟩)⟩,.pool vote⟩ ∧
    receive demo site 83 commit = ⟨{},.pool commit⟩ ∧
    (onVote demo site {vote with sig := 87}).decision = .invalid ∧
    (onVote demo seen {vote with sig := 87}).decision = .duplicate ∧
    (onVote demo site {vote with sig := 87}).answer = ⟨true,some (11,⟨3,67⟩)⟩ ∧
    (onVote demo seen conflict).decision = .report vote conflict ∧
    (onVote demo site {vote with fields.view := 1}).decision = .outside ∧
    (onVote demo site {vote with signer := 4}).decision = .outside ∧
    (onVote demo {site with answered := fun _ _ => true} vote).answer = {} ∧
    near 0xffffffffffffffff 0xfffffffffffffffe = true ∧ near 0 0xffffffffffffffff = false := by
  decide +kernel

end Sumeragi.ReceiveVote
