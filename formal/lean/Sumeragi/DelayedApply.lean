import Sumeragi.CertifiedApply
import Sumeragi.KuraAppend

/-! Delayed Core application after local CommitQC formation. The projection
ends at the flush in after_body, before any callbacks that may enter a new
round. Native identities denote the complete original header and configuration.
The opaque packet has passed availability authentication. Transport supplies
delivery and Core selects the live configuration independently of that packet. -/
namespace Sumeragi.DelayedApply

open CommitInstall CertifiedApply

/-- Only the height projection of each want affects body admission. Peer lists,
retry clocks and requests are external to this delivery proof. -/
abbrev Wants := Nat → Option UInt64

def maxWants : Nat := 5

def request (blocks : Store) (w : Wants) (occupied : Nat) (q : Want) : Wants :=
  if (blocks q.hash).isSome || (w q.hash).isSome || occupied ≥ maxWants then w
  else fun k => if k = q.hash then some q.height else w k

theorem requested {blocks w occupied q}
    (absent : blocks q.hash = none)
    (room : w q.hash = some q.height ∨ (w q.hash = none ∧ occupied < maxWants)) :
    request blocks w occupied q q.hash = some q.height := by
  rcases room with known | ⟨empty,free⟩
  · simp [request,known]
  · simp [request,absent,empty,Nat.not_le_of_gt free]

structure Round where
  awaiting : Bool
  proposal : Option Nat
  recorded : Option Nat
  lock : Option Nat
  highTC : Option Nat
  repropose : Bool

def needed (pending : List Entry) (round : Round) (keepTC : Bool) :=
  pending.map Entry.blockHash ++
    if round.awaiting then [] else
      round.proposal.toList ++ round.recorded.toList ++ round.lock.toList ++
        (if keepTC || round.repropose then round.highTC.toList else [])

structure Held where
  blocks : Store
  wants : Wants

def prune (pending : List Entry) (s : Held) (round : Round) : Held :=
  ⟨fun k => if k ∈ needed pending round true then s.blocks k else none,
   fun k => if k ∈ needed pending round false then s.wants k else none⟩

/-- Awaiting configuration and changes of proposal, lock or timeout certificate
cannot prune a pending hash. The original want and any body both survive. -/
theorem retained (pending : List Entry) (s : Held) (rounds : List Round)
    (e : Entry) (mem : e ∈ pending) :
    let last := rounds.foldl (prune pending) s
    last.blocks e.blockHash = s.blocks e.blockHash ∧
    last.wants e.blockHash = s.wants e.blockHash := by
  have keep (r : Round) (tc : Bool) : e.blockHash ∈ needed pending r tc :=
    List.mem_append_left _ (List.mem_map.mpr ⟨e,mem,rfl⟩)
  induction rounds generalizing s with
  | nil => exact ⟨rfl,rfl⟩
  | cons r rs ih =>
    obtain ⟨blocks,wants⟩ := ih (prune pending s r)
    exact ⟨blocks.trans (by simp [prune,keep]),wants.trans (by simp [prune,keep])⟩

theorem prunedCustody {auth : Body → Prop} (pending : List Entry) (s : Held)
    (rounds : List Round) (custody : Stored auth s.blocks) :
    Stored auth (rounds.foldl (prune pending) s).blocks := by
  induction rounds generalizing s with
  | nil => exact custody
  | cons r rs ih =>
    apply ih (prune pending s r)
    intro k b held
    simp only [prune] at held
    split at held
    · exact custody k b held
    · contradiction

structure Authority where
  instanceId : Nat
  pool : Nat
  config : UInt64 → Option KuraAppend.Config

def project (p : KuraAppend.Body) (parent : Value) : Body :=
  ⟨p.header.hash,p.header.id,p.id,p.header.height,parent⟩

def accepts (a : Authority) (w : Wants) (p : KuraAppend.Body) : Bool :=
  match w p.header.hash with
  | none => false
  | some height =>
    p.header.height == height && p.availabilityPool == some a.pool &&
    p.payloadPool == some a.pool && p.source.instanceId == a.instanceId &&
    a.config height == some p.source.config

theorem accepts_iff (a : Authority) (w : Wants) (p : KuraAppend.Body) :
    accepts a w p = true ↔ w p.header.hash = some p.header.height ∧
      p.availabilityPool = some a.pool ∧ p.payloadPool = some a.pool ∧
      p.source.instanceId = a.instanceId ∧ a.config p.header.height = some p.source.config := by
  unfold accepts
  cases found : w p.header.hash with
  | none => simp
  | some height =>
    by_cases same : p.header.height = height
    · simp [same,and_assoc]
    · simp [same,Ne.symm same]

def insert (blocks : Store) (b : Body) : Store :=
  fun k => if k = b.hash then some b else blocks k

def removeWant (w : Wants) (key : Nat) : Wants :=
  fun k => if k = key then none else w k

structure Arrival where
  /-- Original StoreBody action preceding the flush, if one was emitted. -/
  stored : Option Body
  wants : Wants
  result : CommitInstall.Result

/-- The post-admission projection is also executable on native traces
whose authority and allocation checks are observed only in Rust. -/
def admitBody (s : Held) (pending : List Entry) (b : Body) : Arrival :=
  if (s.blocks b.hash).isSome then ⟨none,s.wants,flush s.blocks pending⟩
  else ⟨some b,removeWant s.wants b.hash,flush (insert s.blocks b) pending⟩

/-- A rejected event returns before mutation. Even a duplicate that passes
the guard calls after_body. Only the first held immutable owner can be flushed. -/
def onBody (a : Authority) (s : Held) (pending : List Entry) (p : KuraAppend.Body)
    (parent : Value) : Option Arrival :=
  if accepts a s.wants p then some (admitBody s pending (project p parent)) else none

theorem rejected (a s pending p parent) :
    onBody a s pending p parent = none ↔ accepts a s.wants p = false := by
  simp [onBody]

theorem duplicate {a s pending p parent old}
    (accepted : accepts a s.wants p = true) (held : s.blocks p.header.hash = some old) :
    onBody a s pending p parent = some ⟨none,s.wants,flush s.blocks pending⟩ := by
  simp [onBody,admitBody,accepted,project,held]

/-- Even with more entries queued, a mismatching parent halts before consuming
this body or a later one. The original StoreBody action still precedes halt. -/
theorem wrongParent {a s p parent e} (tail : List Entry)
    (accepted : accepts a s.wants p = true) (absent : s.blocks p.header.hash = none)
    (hash : p.header.hash = e.blockHash) (wrong : parent ≠ e.parent) :
    let b := project p parent
    onBody a s (e::tail) p parent =
      some ⟨some b,removeWant s.wants b.hash,⟨[],e::tail,insert s.blocks b,.inconsistent⟩⟩ := by
  have no : matchesHeader e (project p parent) ≠ true :=
    fun ok => wrong (matchesHeader_iff.mp ok).2
  have seen : insert s.blocks (project p parent) e.blockHash = some (project p parent) := by
    simp [insert,project,hash]
  have empty : s.blocks (project p parent).hash = none := absent
  simp [onBody,admitBody,accepted,empty,flush,seen,no]

private theorem consumeSub {k blocks pairs b}
    (held : consume blocks pairs k = some b) : blocks k = some b := by
  induction pairs generalizing blocks with
  | nil => exact held
  | cons pair rest ih =>
    have before := ih (blocks := erase blocks pair.1.blockHash) held
    unfold erase at before
    split at before
    · contradiction
    · exact before

private theorem missingAfter {blocks : Store} (pairs : List (Entry × Body)) (key : Nat)
    (no : blocks key = none) : consume blocks pairs key = none := by
  cases found : consume blocks pairs key with
  | none => rfl
  | some b =>
    have old := consumeSub found
    rw [no] at old
    contradiction

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
variable {f : VoteAuthentication.Formation h d} {s : Site f}

/-- Older queued bodies are ready at installation. The new body is absent.
A retained or freshly allocated want survives any number of body pruning calls.
No other intervening event changes the pending entry, want or held store.
The caller supplies the reached BodyAvailable event and its live authority. -/
structure Late (s : Site f) where
  native : KuraAppend.Body
  parent : Value
  older : List (Entry × Body)
  queue : s.state.pending = older.map Prod.fst
  ready : Ready s.state.blocks older
  missing : s.state.blocks f.qc.fields.value.blockHash = none
  wants : Wants
  occupied : Nat
  room : wants f.qc.fields.value.blockHash = some f.qc.fields.height ∨
    (wants f.qc.fields.value.blockHash = none ∧ occupied < maxWants)
  rounds : List Round
  authority : Authority
  hash : native.header.hash = f.qc.fields.value.blockHash
  height : native.header.height = f.qc.fields.height
  extendsTip : parent = s.state.tip.value
  frame : native.availabilityPool = some authority.pool
  payload : native.payloadPool = some authority.pool
  instanceId : native.source.instanceId = authority.instanceId
  selected : authority.config native.header.height = some native.source.config
  authenticated : Body → Prop
  custody : Stored authenticated s.state.blocks
  authenticatedBody : authenticated (project native parent)

namespace Late

def body (l : Late s) : Body := project l.native l.parent

def requestFor (s : Site f) : Want :=
  ⟨f.qc.fields.value.blockHash,f.qc.fields.height,signerKeys s.env f.qc⟩

theorem waiting (l : Late s) :
    s.installed.want = some (requestFor s) ∧
    s.installed.result.emitted = l.older.map applyPair ∧
    s.installed.result.pending = [Entry.forQC s.state.tip f.qc] ∧
    s.installed.result.blocks = consume s.state.blocks l.older ∧
    s.installed.result.stop = .missing := by
  have first := flushProgress s.state.blocks l.older [Entry.forQC s.state.tip f.qc] l.ready
  have no := missingAfter l.older _ l.missing
  refine ⟨missingWant l.missing,?_⟩
  simp only [Site.installed,install,l.queue,first]
  simp [flush,Entry.forQC,no]

def held (l : Late s) : Held :=
  l.rounds.foldl (prune s.installed.result.pending)
    ⟨s.installed.result.blocks,request s.state.blocks l.wants l.occupied (requestFor s)⟩

theorem stillWanted (l : Late s) :
    l.held.blocks l.native.header.hash = none ∧
    l.held.wants l.native.header.hash = some l.native.header.height := by
  obtain ⟨_,_,pending,blocks,_⟩ := l.waiting
  have keep := retained s.installed.result.pending
    ⟨s.installed.result.blocks,request s.state.blocks l.wants l.occupied (requestFor s)⟩
    l.rounds (Entry.forQC s.state.tip f.qc) (by simp [pending])
  rw [l.hash,l.height]
  exact ⟨keep.1.trans (blocks ▸ missingAfter l.older _ l.missing),
    keep.2.trans (requested (q := requestFor s) l.missing l.room)⟩

def receive (l : Late s) : Option Arrival :=
  onBody l.authority l.held s.installed.result.pending l.native l.parent

/-- Reuse the existing immediate-application interface by presenting the
same pre-install tip, the now empty older queue and the inserted store.
The original Core performs exactly one installation. -/
def resumed (l : Late s) : Site f :=
  {s with state := {s.state with pending := [],blocks := insert l.held.blocks l.body}}

def available (l : Late s) : Available l.resumed where
  body := l.body
  older := []
  queue := rfl
  ready := by
    refine ⟨by simp,?_⟩
    intro e b mem
    simp at mem
    obtain ⟨rfl,rfl⟩ := mem
    refine ⟨?_,matchesHeader_iff.mpr ⟨l.height,l.extendsTip⟩⟩
    change insert l.held.blocks l.body f.qc.fields.value.blockHash = _
    simp [insert,body,project,l.hash]
  authenticated := l.authenticated
  custody := by
    have owned : Stored l.authenticated s.installed.result.blocks := by
      rw [l.waiting.2.2.2.1]
      exact fun k b found => l.custody k b (consumeSub found)
    have kept : Stored l.authenticated l.held.blocks := prunedCustody s.installed.result.pending
      ⟨s.installed.result.blocks,request s.state.blocks l.wants l.occupied (requestFor s)⟩ l.rounds owned
    intro k b found
    change insert l.held.blocks l.body k = some b at found
    unfold insert at found
    split at found
    · rename_i key
      cases found
      exact ⟨key.symm,l.authenticatedBody⟩
    · exact kept k b found

theorem job (l : Late s) : l.native.head f.qc = head l.available.item := rfl

theorem released (l : Late s) :
    Certified h (.commit f.qc.fields.view.toNat s.installed.tip.value) ∧
    s.installed.tip.commitQC = some f.qc ∧
    s.installed.result.emitted = l.older.map applyPair ∧
    l.resumed.installed.tip = s.installed.tip ∧
    l.receive = some ⟨some l.body,removeWant l.held.wants l.body.hash,l.resumed.installed.result⟩ := by
  have accepted := (accepts_iff ..).mpr
    ⟨l.stillWanted.2,l.frame,l.payload,l.instanceId,l.selected⟩
  refine ⟨s.installation.2.2.2,s.installation.2.2.1,l.waiting.2.1,rfl,?_⟩
  have empty : l.held.blocks l.body.hash = none := l.stillWanted.1
  unfold receive onBody
  rw [if_pos accepted,admitBody,l.waiting.2.2.1]
  rw [← show l.body = project l.native l.parent from rfl,empty]
  rfl

theorem output (l : Late s) :
    ∃ r, l.receive = some r ∧ r.stored = some l.body ∧ r.result.emitted = [l.available.item] ∧
      r.result.pending = [] ∧ r.result.stop = .drained ∧ r.wants l.body.hash = none := by
  obtain ⟨_,emitted,pending,drained⟩ := commitProgress l.resumed.env l.resumed.state _
    false f.qc l.body [] rfl s.kind rfl l.available.ready
  exact ⟨_,l.released.2.2.2.2,rfl,emitted,pending,drained,by simp [removeWant]⟩

/-- Installing further certificates behind the blocked head cannot overtake
it. On delivery, flush checks the original parent and sends the original QC
before considering the suffix. Any later halt preserves this first output. -/
theorem withSuffix (l : Late s) (tail : List Entry) :
    let pending := s.installed.result.pending ++ tail
    let blocked := flush l.held.blocks pending
    let rest := flush (erase (insert l.held.blocks l.body) l.body.hash) tail
    blocked.emitted = [] ∧ blocked.pending = pending ∧ blocked.stop = .missing ∧
    onBody l.authority l.held pending l.native l.parent =
      some ⟨some l.body,removeWant l.held.wants l.body.hash,
        {rest with emitted := l.available.item :: rest.emitted}⟩ := by
  have accepted := (accepts_iff ..).mpr
    ⟨l.stillWanted.2,l.frame,l.payload,l.instanceId,l.selected⟩
  have empty : l.held.blocks l.body.hash = none := l.stillWanted.1
  have key : (Entry.forQC s.state.tip f.qc).blockHash = l.body.hash := l.hash.symm
  have checked : matchesHeader (Entry.forQC s.state.tip f.qc) l.body = true :=
    matchesHeader_iff.mpr ⟨l.height,l.extendsTip⟩
  have seen : insert l.held.blocks l.body l.body.hash = some l.body := by simp [insert]
  have released : flush (insert l.held.blocks l.body) (Entry.forQC s.state.tip f.qc :: tail) =
      let rest := flush (erase (insert l.held.blocks l.body) l.body.hash) tail
      {rest with emitted := l.available.item :: rest.emitted} := by
    simp only [flush,key,seen,checked,↓reduceIte]
    rfl
  simp only [l.waiting.2.2.1,List.cons_append,List.nil_append]
  have no : flush l.held.blocks (Entry.forQC s.state.tip f.qc :: tail) =
      ⟨[],Entry.forQC s.state.tip f.qc :: tail,l.held.blocks,.missing⟩ := by
    simp [flush,key,empty]
  simp only [no]
  refine ⟨trivial,trivial,trivial,?_⟩
  unfold onBody
  rw [if_pos accepted,admitBody,← show l.body = project l.native l.parent from rfl,empty]
  simp only [Option.isSome_none,Bool.false_eq_true,↓reduceIte,released]

/-- With the returned want table, a second delivery at this hash cannot
enqueue another action. A new request would be a separate event. -/
theorem once (l : Late s) {r} (event : l.receive = some r)
    (a : Authority) (packet : KuraAppend.Body) (parent : Value)
    (same : packet.header.hash = l.body.hash) :
    onBody a ⟨r.result.blocks,r.wants⟩ r.result.pending packet parent = none := by
  obtain ⟨actual,received,_,_,_,_,removed⟩ := l.output
  have eq := Option.some.inj (event.symm.trans received)
  subst r
  apply (rejected ..).mpr
  simp [accepts,same,removed]

end Late

private def controls : Prop :=
  let cfg : KuraAppend.Config := ⟨19,4,1,10,[1,2,3,4]⟩
  let a : Authority := ⟨2,3,fun _ => some cfg⟩
  let p : KuraAppend.Body := ⟨⟨⟨2,6,17,cfg⟩,⟨21,17,2,4,6⟩,[4],[3]⟩,10,some 3,some 3⟩
  let parent : Value := ⟨13,14⟩
  let q : VotePool.QC := ⟨⟨.commit,2,4,6,1,⟨17,42⟩⟩,[0,1,3],99⟩
  let e : Entry := ⟨6,17,q,parent⟩
  let empty : Store := fun _ => none
  let w := request empty (fun _ => none) 4 ⟨17,6,[1,2,4]⟩
  let s := prune [e] ⟨empty,w⟩ ⟨true,none,none,none,none,false⟩
  let received := onBody a s [e] p parent
  let duplicate := onBody a ⟨insert empty (project p parent),w⟩ [e] {p with id := 11} parent
  request empty (fun _ => none) 5 ⟨17,6,[]⟩ 17 = none ∧
  request empty w 5 ⟨17,7,[]⟩ 17 = some 6 ∧
  received.map Arrival.stored = some (some (project p parent)) ∧
  received.map (fun r => r.result.emitted) = some [⟨project p parent,q⟩] ∧
  received.map (fun r => r.wants 17) = some none ∧
  duplicate.map Arrival.stored = some none ∧
  duplicate.map (fun r => r.result.emitted) = some [⟨project p parent,q⟩] ∧
  (onBody a s [e] p ⟨13,15⟩).map (fun r => r.result.stop) = some .inconsistent ∧
  (onBody a s [e] {p with availabilityPool := some 4} parent).isNone = true ∧
  (onBody a s [e] {p with payloadPool := none} parent).isNone = true ∧
  (onBody {a with instanceId := 7} s [e] p parent).isNone = true ∧
  (onBody {a with config := fun _ => some {cfg with members := [2,1,3,4]}} s [e] p parent).isNone = true ∧
  (onBody {a with config := fun _ => none} s [e] p parent).isNone = true ∧
  (onBody a s [e] {p with header := {p.header with height := 7}} parent).isNone = true

example : controls := by unfold controls; decide +kernel

def rustRules : List (String × String) := [
  ("delayedDispatch","Event::BodyAvailable { block } => self.on_body(block),"),
  ("wantedBodyHash",r#"pub fn wanted_body_hash(&self, block: &AvailableBody) -> Option<Hash32> {
        let bh = block.hash(&*self.crypto);
        let want = self.wants.get(&bh)?;
        if block.header().height != want.height
            || !block.admitted_to(&self.body_budget)
            || block.source().instance() != self.instance
            || self
                .config(want.height)
                .is_none_or(|config| block.source().config() != config)
        {
            return None;
        }
        Some(bh)
    }"#),
  ("bodyReceived",r#"pub(super) fn on_body(&mut self, block: AvailableBody) {
        let Some(bh) = self.wanted_body_hash(&block) else {
            return;
        };
        self.put_body(bh, block);
        self.after_body(bh);
    }"#),
  ("putBody",r#"pub(super) fn put_body(&mut self, bh: Hash32, block: AvailableBody) {
        if self.blocks.contains_key(&bh) {
            return;
        }
        #[cfg(not(sumeragi_mutation = "ML10"))]
        self.out.push(Action::StoreBody {
            block: block.clone(),
        });
        self.wants.remove(&bh);
        self.blocks.insert(bh, block);
    }"#),
  ("delayedWant",r#"pub(super) fn want(&mut self, bh: Hash32, height: u64, sources: Vec<PublicKey>) {
        if self.blocks.contains_key(&bh) {
            return;
        }
        let limit = self.n().saturating_add(8);
        if let Some(want) = self.wants.get_mut(&bh) {
            for key in sources {
                if !want.sources.contains(&key) && want.sources.len() < limit {
                    want.sources.push(key);
                }
            }
            return;
        }
        if self.wants.len() >= MAX_WANTS {
            return;
        }
        let mut unique: Vec<PublicKey> = Vec::new();
        for key in sources.into_iter().chain(self.status_reporters(&bh)) {
            if !unique.contains(&key) && !self.is_local_key(&key) && unique.len() < limit {
                unique.push(key);
            }
        }
        self.wants.insert(
            bh,
            Want {
                height,
                sources: unique,
                sync_responder: None,
                cursor: 0,
                attempt: 0,
                next_retry: self.now,
            },
        );
        self.fetch(bh);
    }"#),
  ("delayedNeeded",r#"fn needed_bodies(&self, keep_tc_block: bool) -> Vec<Hash32> {
        let mut keep: Vec<Hash32> = self.pending_apply.iter().map(|p| p.block_hash).collect();
        if !self.awaiting {
            keep.extend(self.proposal.as_ref().map(|held| held.bh));
            keep.extend(self.resend_recorded);
            keep.extend(self.high_pqc.as_ref().map(|qc| qc.block_hash));
            if keep_tc_block || self.repropose {
                keep.extend(
                    self.high_tc
                        .as_ref()
                        .and_then(|tc| tc.high_pqc.as_ref())
                        .map(|qc| qc.block_hash),
                );
            }
        }
        keep
    }"#),
  ("delayedPrune",r#"fn prune_bodies(&mut self) {
        let keep = self.needed_bodies(true);
        self.blocks.retain(|bh, _| keep.contains(bh));
        let wanted = self.needed_bodies(false);
        self.wants.retain(|bh, _| wanted.contains(bh));
    }"#)
]

end Sumeragi.DelayedApply
