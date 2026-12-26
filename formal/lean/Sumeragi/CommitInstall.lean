import Sumeragi.VotePool

/-! The installation and pending-apply projection of Core. An AvailableBody
retains its full opaque body and header identities; the projected fields are
the ones the Core inspects. The store's hash and authenticated-custody relation
are interfaces to body admission. Body requests record the call to want. -/
namespace Sumeragi.CommitInstall
open VotePool (QC)

structure Body where
  hash : Nat
  headerId : Nat
  bodyId : Nat
  height : UInt64
  parent : Value
  deriving DecidableEq, Repr

structure Tip where
  height : UInt64
  value : Value
  commitQC : Option QC
  execOk : Bool
  execReq : Option UInt64
  prev : Option Value
  prevQC : Option QC
  deriving DecidableEq, Repr

inductive Execution where
  | valid (admittedResult : Nat)
  | pending (request : UInt64)
  | invalid | retry
  deriving DecidableEq, Repr

def execution (qc : QC) : Option Execution → Bool × Option UInt64
  | some (.valid result) => (result == qc.fields.value.result, none)
  | some (.pending req) => (false, some req)
  | _ => (false, none)

def Tip.fromQC (old : Tip) (qc : QC) (exec : Option Execution) : Tip :=
  let (ok,req) := execution qc exec
  ⟨qc.fields.height,qc.fields.value,some qc,ok,req,some old.value,old.commitQC⟩

structure Entry where
  height : UInt64
  blockHash : Nat
  qc : QC
  parent : Value
  deriving DecidableEq, Repr

def Entry.forQC (old : Tip) (qc : QC) : Entry :=
  ⟨qc.fields.height,qc.fields.value.blockHash,qc,old.value⟩

structure Applied where
  body : Body
  qc : QC
  deriving DecidableEq, Repr

abbrev Store := Nat → Option Body

def erase (store : Store) (hash : Nat) : Store := fun key => if key = hash then none else store key

private inductive Check where | height | parentHash | parentResult
private def checks : List Check := [.height,.parentHash,.parentResult]
private def Check.agrees (e : Entry) (b : Body) : Check → Bool
  | .height => b.height == e.height
  | .parentHash => b.parent.blockHash == e.parent.blockHash
  | .parentResult => b.parent.result == e.parent.result
private def Check.mismatch : Check → String
  | .height => "header.height != front.height"
  | .parentHash => "header.parent_hash != front.parent_hash"
  | .parentResult => "header.parent_result != front.parent_result"

def matchesHeader (e : Entry) (b : Body) := checks.all (Check.agrees e b)

theorem matchesHeader_iff {e b} : matchesHeader e b = true ↔ b.height = e.height ∧ b.parent = e.parent := by
  cases e with | mk height hash qc parent =>
    cases parent; cases b with | mk key header body h p =>
      cases p; simp [matchesHeader,checks,Check.agrees,Bool.and_eq_true]

inductive Stop where | drained | missing | inconsistent
  deriving DecidableEq, Repr

structure Result where
  emitted : List Applied
  pending : List Entry
  blocks : Store
  stop : Stop

/-- A parent mismatch calls halt. A halt action is emitted only on the first
halt; the reason of a previously halted instance is preserved. -/
def Result.newHalt (r : Result) (alreadyHalted : Bool) := r.stop == .inconsistent && !alreadyHalted

def flush (store : Store) : List Entry → Result
  | [] => ⟨[],[],store,.drained⟩
  | e::es =>
    match store e.blockHash with
    | none => ⟨[],e::es,store,.missing⟩
    | some b =>
      if matchesHeader e b then
        let next := flush (erase store e.blockHash) es
        {next with emitted := ⟨b,e.qc⟩ :: next.emitted}
      else ⟨[],e::es,store,.inconsistent⟩

def applyPair (p : Entry × Body) : Applied := ⟨p.2,p.1.qc⟩

/-- A source-authenticated, content-addressed store as supplied by body
admission. Hash equality is an intake invariant; flush checks the height and
both parent fields and removes the indexed body after checking them. -/
def Stored (auth : Body → Prop) (store : Store) :=
  ∀ hash b, store hash = some b → b.hash = hash ∧ auth b

private theorem erase_sub {s : Store} {hash k b} (h : erase s hash k = some b) : s k = some b := by
  by_cases eq : k = hash <;> simp_all [erase]

/-- Every output is the exact body and complete QC from the corresponding
FIFO entry. A missing or inconsistent head and the entire later suffix stay
pending. Ordering follows the queue for arbitrary inputs. -/
theorem flushSafety (store : Store) (entries : List Entry) :
    ∃ pre : List (Entry × Body),
      entries = pre.map Prod.fst ++ (flush store entries).pending ∧
      (flush store entries).emitted = pre.map applyPair ∧
      ∀ e b, (e,b) ∈ pre → store e.blockHash = some b ∧ matchesHeader e b = true := by
  induction entries generalizing store with
  | nil => exact ⟨[],rfl,rfl,by simp⟩
  | cons e es ih =>
    cases found : store e.blockHash with
    | none => exact ⟨[],by simp [flush,found],by simp [flush,found],by simp⟩
    | some b =>
      by_cases ok : matchesHeader e b = true
      · obtain ⟨pre,queue,output,sound⟩ := ih (erase store e.blockHash)
        refine ⟨(e,b)::pre,?_,?_,?_⟩
        · simpa [flush,found,ok] using congrArg (e :: ·) queue
        · simp [flush,found,ok,output,applyPair]
        · intro x y mem
          rcases List.mem_cons.mp mem with same | later
          · cases same; exact ⟨found,ok⟩
          · obtain ⟨old,header⟩ := sound x y later
            exact ⟨erase_sub old,header⟩
      · exact ⟨[],by simp [flush,found,ok],by simp [flush,found,ok],by simp⟩

theorem emittedBody {auth store entries action} (custody : Stored auth store)
    (emitted : action ∈ (flush store entries).emitted) :
    ∃ e ∈ entries, action.qc = e.qc ∧ action.body.hash = e.blockHash ∧
      action.body.height = e.height ∧ action.body.parent = e.parent ∧ auth action.body := by
  obtain ⟨pre,queue,output,checked⟩ := flushSafety store entries
  rw [output,List.mem_map] at emitted
  obtain ⟨⟨e,b⟩,member,rfl⟩ := emitted
  obtain ⟨lookup,ok⟩ := checked e b member
  obtain ⟨hash,owned⟩ := custody _ _ lookup
  obtain ⟨height,parent⟩ := matchesHeader_iff.mp ok
  refine ⟨e,?_,rfl,hash,height,parent,owned⟩
  rw [queue]
  exact List.mem_append_left _ (List.mem_map.mpr ⟨(e,b),member,rfl⟩)

/-- The precise reason at the first unapplied entry, evaluated in the store
after earlier outputs have consumed their bodies. -/
theorem stoppedAt (store : Store) (entries : List Entry) :
    let r := flush store entries
    match r.pending with
    | [] => r.stop = .drained
    | e::_ => (r.stop = .missing ∧ r.blocks e.blockHash = none) ∨
        (r.stop = .inconsistent ∧ ∃ b, r.blocks e.blockHash = some b ∧ matchesHeader e b = false) := by
  induction entries generalizing store with
  | nil => rfl
  | cons e es ih =>
    cases found : store e.blockHash with
    | none => simp [flush,found]
    | some b =>
      cases ok : matchesHeader e b with
      | false => simp [flush,found,ok]
      | true => simpa [flush,found,ok] using ih (erase store e.blockHash)

/-- Height order follows the installed queue's order for every emitted body.
The full FIFO safety theorem also applies to arbitrary pre-existing queues. -/
theorem heightOrder (store : Store) (entries : List Entry)
    (ordered : entries.Pairwise (fun a b => a.height < b.height)) :
    (flush store entries).emitted.Pairwise (fun a b => a.body.height < b.body.height) := by
  obtain ⟨pre,queue,output,checked⟩ := flushSafety store entries
  rw [queue,List.pairwise_append] at ordered
  rw [output,List.pairwise_map]
  refine (List.pairwise_map.mp ordered.1).imp_of_mem ?_
  intro a b ha hb lt
  have left := (matchesHeader_iff.mp (checked a.1 a.2 ha).2).1
  have right := (matchesHeader_iff.mp (checked b.1 b.2 hb).2).1
  simpa [applyPair,left,right] using lt

def Ready (store : Store) (pairs : List (Entry × Body)) : Prop :=
  (pairs.map (fun p => p.1.blockHash)).Nodup ∧
    ∀ e b, (e,b) ∈ pairs → store e.blockHash = some b ∧ matchesHeader e b = true

def consume (store : Store) : List (Entry × Body) → Store
  | [] => store
  | (e,_) :: rest => consume (erase store e.blockHash) rest

/-- A finite available prefix is emitted in one flush, even with more entries
behind it. Uniqueness prevents removal of one body's hash from blocking the
next entry. Subsequent work sees the store with exactly this prefix removed. -/
theorem flushProgress (store : Store) (pairs : List (Entry × Body)) (tail : List Entry)
    (ready : Ready store pairs) :
    flush store (pairs.map Prod.fst ++ tail) =
      let rest := flush (consume store pairs) tail
      {rest with emitted := pairs.map applyPair ++ rest.emitted} := by
  induction pairs generalizing store with
  | nil => simp [consume]
  | cons item xs ih =>
    obtain ⟨e,b⟩ := item
    obtain ⟨notMem,nd⟩ := List.nodup_cons.mp ready.1
    obtain ⟨found,ok⟩ := ready.2 e b (by simp)
    have later : Ready (erase store e.blockHash) xs := by
      refine ⟨nd,?_⟩
      intro x y mem
      have diff : x.blockHash ≠ e.blockHash := fun eq =>
        notMem (List.mem_map.mpr ⟨(x,y),mem,eq⟩)
      simpa [erase,diff] using ready.2 x y (List.mem_cons_of_mem _ mem)
    simp [flush,found,ok,consume,ih _ later,applyPair]

structure Env where
  exec : Nat → Option Execution
  committee : UInt64 → Option (List Nat)
  /-- Raw bitmap width and padding are checked before iterating its set bits. -/
  bitmapOk : Nat → QC → Bool

def signerKeys (env : Env) (qc : QC) : List Nat := (do
  let members ← env.committee qc.fields.height
  guard (env.bitmapOk members.length qc)
  qc.signers.mapM (fun i => members[i]?)).getD []

structure Want where
  hash : Nat
  height : UInt64
  sources : List Nat
  deriving DecidableEq, Repr

structure State where
  tip : Tip
  pending : List Entry
  blocks : Store

structure Installed where
  tip : Tip
  want : Option Want
  result : Result

def install (env : Env) (s : State) (qc : QC) : Installed :=
  let bh := qc.fields.value.blockHash
  ⟨s.tip.fromQC qc (env.exec bh),
   if (s.blocks bh).isNone then some ⟨bh,qc.fields.height,signerKeys env qc⟩ else none,
   flush s.blocks (s.pending ++ [Entry.forQC s.tip qc])⟩

inductive Via where | formed | qc | parentQC | status | sync
  deriving DecidableEq, Repr

def Via.trusted : Via → Bool | .formed | .sync => true | _ => false

/-- Install interface of commit_height. Proxy broadcast, metrics, and entry
into the next round are outside this projection. The Rust guard uses Core's
current height, not a computed successor of the tip. -/
def commitHeight (env : Env) (s : State) (awaiting : Bool) (height : UInt64)
    (via : Via) (verified : Bool) (qc : QC) : Option Installed :=
  if !awaiting && qc.fields.kind == .commit && qc.fields.height == height && (via.trusted || verified)
    then some (install env s qc) else none

theorem commits_iff {env s awaiting height via verified qc result} :
    commitHeight env s awaiting height via verified qc = some result ↔
      awaiting = false ∧ qc.fields.kind = .commit ∧ qc.fields.height = height ∧
      (via.trusted = true ∨ verified = true) ∧ result = install env s qc := by
  unfold commitHeight
  split <;> rename_i guard
  · simp_all [Bool.and_eq_true,Bool.or_eq_true,and_assoc,eq_comm (a := result)]
  · simp_all [Bool.and_eq_true,Bool.or_eq_true,and_assoc]

/-- The installed tip retains the exact certificate and the immediately
preceding value and certificate, independently of when its body becomes ready. -/
theorem installedTip (env : Env) (s : State) (qc : QC) :
    let t := (install env s qc).tip
    t.height = qc.fields.height ∧ t.value = qc.fields.value ∧ t.commitQC = some qc ∧
      t.prev = some s.tip.value ∧ t.prevQC = s.tip.commitQC ∧
      (t.execOk,t.execReq) = execution qc (env.exec qc.fields.value.blockHash) := by simp [install,Tip.fromQC]

theorem missingWant {env s qc} (missing : s.blocks qc.fields.value.blockHash = none) :
    (install env s qc).want = some ⟨qc.fields.value.blockHash,qc.fields.height,signerKeys env qc⟩ := by
  simp [install,missing]

/-- With all earlier pending entries ready, the installed, locally formed
CommitQC occurs in the exact final CommitBlock slot with the original body.
Actual state application and BlockApplied feedback are separate interfaces. -/
theorem commitProgress (env : Env) (s : State) (height : UInt64) (verified : Bool) (qc : QC)
    (b : Body) (pre : List (Entry × Body)) (pending : s.pending = pre.map Prod.fst)
    (kind : qc.fields.kind = .commit) (current : qc.fields.height = height)
    (ready : Ready s.blocks (pre ++ [(Entry.forQC s.tip qc,b)])) :
    let installed := install env s qc
    commitHeight env s false height .formed verified qc = some installed ∧
      installed.result.emitted = pre.map applyPair ++ [⟨b,qc⟩] ∧
      installed.result.pending = [] ∧ installed.result.stop = .drained := by
  have outputs := flushProgress s.blocks (pre ++ [(Entry.forQC s.tip qc,b)]) [] ready
  simp only [List.append_nil,List.map_append,List.map_cons,List.map_nil] at outputs
  refine ⟨commits_iff.mpr ⟨rfl,kind,current,Or.inl rfl,rfl⟩,?_⟩
  simp only [install,pending,outputs]
  simp [flush,applyPair,Entry.forQC]

/-- The Rust restart caller has selected the R5 record, verified its round
certificates, and found the next committee and epoch. check_recommit then
authenticates the stored full QC and requires a nonoverflowing next height. -/
def recommit (env : Env) (s : State) (parent : Option QC)
    (epochContains : UInt64 → Bool) (verifyNext : QC → Bool) : Option Installed :=
  parent.bind fun qc =>
    if qc.fields.kind = .commit ∧ qc.fields.height.toNat = s.tip.height.toNat + 1 ∧
        epochContains qc.fields.height = true ∧ verifyNext qc = true
      then some (install env s qc) else none

theorem recommit_iff {env s parent epochContains verifyNext applied} :
    recommit env s parent epochContains verifyNext = some applied ↔
      ∃ qc, parent = some qc ∧ qc.fields.kind = .commit ∧
        qc.fields.height.toNat = s.tip.height.toNat + 1 ∧ epochContains qc.fields.height = true ∧
        verifyNext qc = true ∧ applied = install env s qc := by
  cases parent with
  | none => simp [recommit]
  | some qc =>
    by_cases accepted : qc.fields.kind = .commit ∧ qc.fields.height.toNat = s.tip.height.toNat + 1 ∧
        epochContains qc.fields.height = true ∧ verifyNext qc = true
    · obtain ⟨a,b,c,d⟩ := accepted
      simp [recommit,a,b,c,d,eq_comm (a := applied)]
    · simp only [recommit,Option.bind_some,if_neg accepted,reduceCtorEq,Option.some.injEq]
      grind

private def sampleQC (h : UInt64) (bh r : Nat) : QC :=
  ⟨⟨.commit,1,3,h,2,⟨bh,r⟩⟩,[0,2,3],67⟩

private def controls : Prop :=
  let env : Env := ⟨fun _ => some (.pending 13),fun _ => some [5,7,11,17],fun _ _ => true⟩
  let older := sampleQC 4 100 81
  let qc := sampleQC 5 101 82
  let tip : Tip := ⟨4,older.fields.value,some older,false,none,none,none⟩
  let entry := Entry.forQC tip qc
  let b : Body := ⟨101,201,301,5,older.fields.value⟩
  let store : Store := fun k => if k = 101 then some b else none
  let s : State := ⟨tip,[],store⟩
  let done := install env s qc
  done.tip.prevQC = some older ∧ done.tip.execReq = some 13 ∧
    done.result.emitted = [⟨b,qc⟩] ∧ done.result.blocks 101 = none ∧
    (flush store [entry,entry]).stop = .missing ∧
    (flush store [entry,entry]).pending = [entry] ∧
    (install env {s with blocks := fun _ => none} qc).want = some ⟨101,5,[5,11,17]⟩ ∧
    (flush store [{entry with height := 6},entry]).emitted = [] ∧
    (flush store [{entry with parent := ⟨98,81⟩}]).stop = .inconsistent ∧
    (flush store [{entry with parent := ⟨100,99⟩}]).newHalt false = true ∧
    (flush store [{entry with parent := ⟨100,99⟩}]).newHalt true = false ∧
    (commitHeight env s false 5 .status false qc).isNone = true ∧
    (commitHeight env s false 5 .qc false qc).isNone = true ∧
    (commitHeight env s false 5 .qc true qc).isSome = true ∧
    (commitHeight env s false 5 .formed false qc).isSome = true ∧
    (commitHeight env s true 5 .formed true qc).isNone = true ∧
    (commitHeight env s false 6 .formed true qc).isNone = true ∧
    (recommit env s (some qc) (fun _ => true) (fun _ => true)).isSome = true ∧
    (recommit env {s with tip := {tip with height := (2^64 - 1 : UInt64)}} (some (sampleQC 0 101 82))
      (fun _ => true) (fun _ => true)).isNone = true ∧
    execution qc (some (.valid 82)) = (true,none) ∧ execution qc (some (.valid 83)) = (false,none)

example : controls := by unfold controls; decide +kernel

def rustRules : List (String × String) := [
  ("commitInstallGuard", "if self.awaiting || c.kind != VoteKind::Commit || c.height != self.height { return; }"),
  ("commitInstallVerify", "if !via.trusted() && !self.verify_qc_cached(&c) { return; }"),
  ("commitInstallCall", "self.install_commit(c);"),
  ("commitInstallTrusted", "fn trusted(self) -> bool { matches!(self, Self::Formed | Self::Sync)
      || (cfg!(sumeragi_mutation = \"MS21\") && matches!(self, Self::Status | Self::ParentQc))
      || (cfg!(sumeragi_mutation = \"MS21b\") && self == Self::Qc) }"),
  ("commitInstallSources", "fn signer_keys(&self, qc: &Qc) -> Vec<PublicKey> { self.config(qc.height)
      .and_then(|config| config.committee.keys_of(&qc.signers))
      .map(|keys| keys.into_iter().cloned().collect()).unwrap_or_default() }"),
  ("commitInstallKeys", "pub fn keys_of(&self, bitmap: &Bitmap) -> Option<Vec<&PublicKey>> {
      if !bitmap.is_well_formed(self.n()) { return None; }
      bitmap.ones().map(|index| self.get(index)).collect() }"),
  ("commitInstallBody", "pub(super) fn install_commit(&mut self, c: Qc) {
      let bh = c.block_hash; let (exec_ok, exec_req) = match self.exec.get(&bh) {
        Some(ExecState::Valid { admission }) => (admission.result() == c.result, None),
        #[cfg(not(sumeragi_mutation = \"ML23\"))] Some(ExecState::Pending { req, .. }) => (false, Some(*req)),
        _ => (false, None), };
      let sources = self.signer_keys(&c); let old = std::mem::replace(&mut self.tip, Tip {
        height: c.height, block_hash: bh, result: c.result, commit_qc: Some(c.clone()),
        exec_ok, exec_req, prev: None, prev_qc: None, },);
      self.tip.prev = Some((old.block_hash, old.result)); self.tip.prev_qc = old.commit_qc;
      self.pending_apply.push_back(PendingApply { height: c.height, block_hash: bh, qc: c,
        parent_hash: old.block_hash, parent_result: old.result, });
      if !self.blocks.contains_key(&bh) { self.want(bh, self.tip.height, sources); }
      self.flush_pending_apply(); }"),
  ("commitFlushPending", "pub(super) fn flush_pending_apply(&mut self) { while let Some(front) = self.pending_apply.front() {
      let Some(block) = self.blocks.get(&front.block_hash) else { return; };
      #[cfg(not(sumeragi_mutation = \"MS32c\"))] let header = &block.header();
      #[cfg(not(sumeragi_mutation = \"MS32c\"))] if " ++ String.intercalate " || " (checks.map Check.mismatch) ++ " {
        return self.halt(HaltReason::SafetyRecordInconsistent); }
      let Some(entry) = self.pending_apply.pop_front() else { return; };
      let Some(block) = self.blocks.remove(&entry.block_hash) else { return; };
      self.out.push(Action::CommitBlock { block, commit_qc: entry.qc, }); } }")
]

end Sumeragi.CommitInstall
