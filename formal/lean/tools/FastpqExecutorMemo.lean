import FastpqExecutorEntry

/-! A per-object interpretation of SignedTransaction's intent memo.
Each slot represents a call or a retained prepared identity borrowing this
immutable transaction. Other callers can run between get, serialization
and publication. Clone copies the current value and no borrowed handles.
The model uses the linearizable get, get_or_init and set contracts of
OnceLock. It treats serializer availability as an input, and computes the
external V1 bytes for the singleton transfer inside ExecutorEntry.
TODO: refine atomic publication, borrow lifetimes and serializer resource
outcomes from the compiled Rust implementations. -/
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn prepare_entrypoint_identity(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn install(self) {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl Clone for EntrypointHashMemo {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn with_authority(
namespace Fastpq.Security.ExecutorMemo
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open ExecutorEntry (entry)
set_option maxHeartbeats 90000
set_option maxRecDepth 2048

/-- The fixed scratch space is an optimization. Its own refusal or a
longer intent invokes the streaming writer. Preserve the writer's error. -/
structure Attempt where
  scratch : Bool
  splitAt : Nat
  writer : Except Nat Unit

def fits (b : Bytes) (a : Attempt) :=
  a.scratch && decide ((TransactionAuth.external b).length ≤ 2048)

def compute (b : Bytes) (a : Attempt) : Except Nat Hash :=
  let raw := TransactionAuth.external b
  if fits b a then .ok (HashWriter.new PaymentDigest.payment (raw.take 2048))
  else HashWriter.newFromWriter PaymentDigest.payment
    (HashWriter.externalChunks [b.take a.splitAt,b.drop a.splitAt]) a.writer

theorem computed (b : Bytes) (a : Attempt) :
    compute b a = if fits b a then .ok (entry b) else a.writer.map (fun _ => entry b) := by
  unfold compute
  dsimp only
  split
  · rename_i fast
    rw [List.take_of_length_le (of_decide_eq_true ((Bool.and_eq_true ..).mp fast).2)]
    rfl
  · cases h : a.writer with
    | error err => rfl
    | ok u =>
      cases u
      rw [HashWriter.writer_success,HashWriter.external_bytes]
      simp only [List.flatten_cons,List.flatten_nil,List.append_nil,List.take_append_drop]
      rfl

theorem returned {b a h} (ok : compute b a = .ok h) : h = entry b := by
  rw [computed] at ok
  split at ok
  · exact (Except.ok.inj ok).symm
  · cases w : a.writer with
    | error err => rw [w] at ok; cases ok
    | ok u =>
      rw [w] at ok
      change Except.ok (ε := Nat) (entry b) = .ok h at ok
      exact (Except.ok.inj ok).symm

theorem refusal {b a e} : compute b a = .error e ↔
    fits b a = false ∧ a.writer = .error e := by
  rw [computed]
  cases fits b a <;> cases a.writer <;> simp [Except.map]

inductive Method where
  | get
  | prepare

inductive Call where
  | idle
  | encoding (method : Method)
  | computed (h : Hash)
  | prepared (h : Hash)

inductive Action where
  | begin (method : Method)
  | encode (a : Attempt)
  | publish
  | install
  | release

inductive Reply where
  | wait
  | hash (value : Hash)
  | prepared (value : Hash)
  | failed (code : Nat)
  | done

structure Change where
  memo : Option Hash
  call : Call
  reply : Reply

/-- A hit reuses the existing value. A cold get must use whichever
initialization wins the race. A prepared identity may be installed
repeatedly by its owner until release since it implements Copy. -/
def localStep (b : Bytes) (m : Option Hash) : Call → Action → Option Change
  | .idle,.begin mode =>
    match m with
    | none => some ⟨none,.encoding mode,.wait⟩
    | some h =>
      match mode with
      | .get => some ⟨m,.idle,.hash h⟩
      | .prepare => some ⟨m,.prepared h,.prepared h⟩
  | .encoding mode,.encode a =>
    match compute b a with
    | .error code => some ⟨m,.idle,.failed code⟩
    | .ok h =>
      match mode with
      | .get => some ⟨m,.computed h,.wait⟩
      | .prepare => some ⟨m,.prepared h,.prepared h⟩
  | .computed h,.publish =>
    let value := m.getD h
    some ⟨some value,.idle,.hash value⟩
  | .prepared h,.install => some ⟨some (m.getD h),.prepared h,.done⟩
  | .prepared _,.release => some ⟨m,.idle,.done⟩
  | _,_ => none

def Accurate (expected : Hash) (value : Option Hash) :=
  ∀ y, value = some y → y = expected

def Call.valid (h : Hash) : Call → Prop
  | .computed x | .prepared x => x = h
  | _ => True

def Reply.valid (h : Hash) : Reply → Prop
  | .hash x | .prepared x => x = h
  | _ => True

structure Sound (h : Hash) (old : Option Hash) (r : Change) : Prop where
  memo : Accurate h r.memo
  slot : r.call.valid h
  result : r.reply.valid h
  stable : old ≠ none → r.memo = old

theorem sound {b m c op r}
    (cache : Accurate (entry b) m) (slot : c.valid (entry b))
    (ok : localStep b m c op = some r) : Sound (entry b) m r := by
  cases c <;> cases op <;> simp only [localStep] at ok <;> try contradiction
  · rename_i method
    cases m with
    | none =>
      cases ok
      exact ⟨cache,trivial,trivial,fun ne => (ne rfl).elim⟩
    | some h =>
      have eq := cache h rfl
      cases method <;> cases ok
      · exact ⟨cache,trivial,eq,fun _ => rfl⟩
      · exact ⟨cache,eq,eq,fun _ => rfl⟩
  · rename_i method a
    cases result : compute b a with
    | error err =>
      rw [result] at ok; cases ok
      exact ⟨cache,trivial,trivial,fun _ => rfl⟩
    | ok h =>
      have eq := returned result
      rw [result] at ok
      cases method <;> cases ok
      · exact ⟨cache,eq,trivial,fun _ => rfl⟩
      · exact ⟨cache,eq,eq,fun _ => rfl⟩
  · cases ok
    cases m with
    | none =>
      refine ⟨?_,trivial,slot,fun ne => (ne rfl).elim⟩
      intro y eq; cases eq; exact slot
    | some h => exact ⟨cache,trivial,cache h rfl,fun _ => rfl⟩
  · cases ok
    cases m with
    | none =>
      refine ⟨?_,slot,trivial,fun ne => (ne rfl).elim⟩
      intro y eq; cases eq; exact slot
    | some h => exact ⟨cache,slot,trivial,fun _ => rfl⟩
  · cases ok
    exact ⟨cache,trivial,trivial,fun _ => rfl⟩

structure State where
  memo : Option Hash
  slots : Nat → Call

def cold : State := ⟨none,fun _ => .idle⟩

def clone (s : State) : State := {cold with memo := s.memo}

def update (s : State) (i : Nat) (r : Change) : State :=
  ⟨r.memo,fun j => if j = i then r.call else s.slots j⟩

def step (b : Bytes) (s : State) (i : Nat) (op : Action) : Option (State × Reply) :=
  (localStep b s.memo (s.slots i) op).map fun r => (update s i r,r.reply)

structure Valid (b : Bytes) (s : State) : Prop where
  cached : Accurate (entry b) s.memo
  worker : ∀ j, (s.slots j).valid (entry b)

theorem next {b s i op t out} (valid : Valid b s)
    (ok : step b s i op = some (t,out)) :
    Valid b t ∧ out.valid (entry b) ∧ (s.memo ≠ none → t.memo = s.memo) ∧
    ∀ j, j ≠ i → t.slots j = s.slots j := by
  obtain ⟨r,h,eq⟩ := Option.map_eq_some_iff.mp ok
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj eq
  have a := sound valid.cached (valid.worker i) h
  refine ⟨⟨a.memo,?_⟩,a.result,a.stable,?_⟩
  · intro j
    by_cases same : j = i
    · simpa only [update,same,↓reduceIte] using a.slot
    · simpa only [update,same,↓reduceIte] using valid.worker j
  · intro j ne; simp only [update,ne,↓reduceIte]

/-- Any sequence of interleavings for one transaction, including
starting from a clone. A payload replacement starts cold. -/
inductive Reached (b : Bytes) : State → Prop
  | start : Reached b cold
  | copy {s} : Reached b s → Reached b (clone s)
  | run {s i op t out} : Reached b s → step b s i op = some (t,out) → Reached b t

theorem reached {b s} (r : Reached b s) : Valid b s := by
  induction r with
  | start => exact ⟨(fun _ eq => nomatch eq),fun _ => trivial⟩
  | copy _ ih => exact ⟨ih.cached,fun _ => trivial⟩
  | run _ ok ih => exact (next ih ok).1

/-- A successful cold computation stages a separate value without
publishing it. This remains true even if the memo warmed meanwhile. -/
theorem deferred (b : Bytes) (m : Option Hash) (a : Attempt)
    (success : fits b a = true ∨ a.writer = .ok ()) :
    localStep b m (.encoding .prepare) (.encode a) =
      some ⟨m,.prepared (entry b),.prepared (entry b)⟩ := by
  have result : compute b a = .ok (entry b) := by
    rw [computed]
    split
    · rfl
    · rename_i no
      rw [success.resolve_left no]
      rfl
  rw [localStep,result]

theorem refused (b : Bytes) (m : Option Hash) (k : Method) (a : Attempt) (err : Nat)
    (noScratch : fits b a = false) (bad : a.writer = .error err) :
    localStep b m (.encoding k) (.encode a) = some ⟨m,.idle,.failed err⟩ := by
  rw [localStep,refusal.mpr ⟨noScratch,bad⟩]

/-- After the first publication all readers observe that value. Deferred
installation keeps the borrowed prepared identity, so the same identity
may install again even after an intervening call. -/
theorem wins (b : Bytes) (h other : Hash) :
    localStep b (some h) (.computed other) .publish = some ⟨some h,.idle,.hash h⟩ ∧
    localStep b (some h) (.prepared other) .install = some ⟨some h,.prepared other,.done⟩ ∧
    localStep b (some h) .idle (.begin .get) = some ⟨some h,.idle,.hash h⟩ :=
  ⟨rfl,rfl,rfl⟩

theorem independent (b : Bytes) (s : State) (i : Nat) :
    (clone s).memo = s.memo ∧ step b (clone s) i .install = none :=
  ⟨rfl,rfl⟩

/-- From an empty memo, every successful serialization can actually
reach a publication and enable a subsequent hot read. -/
theorem warmed (b : Bytes) (i : Nat) (a : Attempt)
    (success : fits b a = true ∨ a.writer = .ok ()) :
    ∃ s, Reached b s ∧ s.memo = some (entry b) ∧
      step b s i (.begin .get) = some (s,.hash (entry b)) := by
  have result : compute b a = .ok (entry b) := by
    rw [computed]
    split
    · rfl
    · rename_i no
      rw [success.resolve_left no]
      rfl
  let m := update cold i ⟨none,.encoding .get,.wait⟩
  let n := update m i ⟨none,.computed (entry b),.wait⟩
  let ready := update n i ⟨some (entry b),.idle,.hash (entry b)⟩
  have first : step b cold i (.begin .get) = some (m,.wait) := rfl
  have second : step b m i (.encode a) = some (n,.wait) := by
    simp only [step,m,update,cold,↓reduceIte,localStep,result,Option.map_some]
    rfl
  have third : step b n i .publish = some (ready,.hash (entry b)) := by
    simp only [step,n,update,↓reduceIte,localStep,Option.getD_none,Option.map_some]
    rfl
  refine ⟨ready,.run (.run (.run .start first) second) third,rfl,?_⟩
  have idle : ready.slots i = .idle := by simp only [ready,update,↓reduceIte]
  unfold step
  rw [idle]
  change some (update ready i ⟨some (entry b),.idle,.hash (entry b)⟩,Reply.hash (entry b)) = _
  have stable : update ready i ⟨some (entry b),.idle,.hash (entry b)⟩ = ready := by
    unfold update
    have eq : (fun j => if j = i then Call.idle else ready.slots j) = ready.slots := by
      funext j
      split
      · next same => rw [same,idle]
      · rfl
    rw [eq]
    rfl
  rw [stable]

def Agrees (b : Bytes) (h : Hash) :=
  ∀ s, Reached b s → Accurate h s.memo ∧ ∀ i op t out,
    step b s i op = some (t,out) → out.valid h ∧ Accurate h t.memo ∧
      (s.memo ≠ none → t.memo = s.memo)

theorem bound {w raw r d h} (ok : ExecutorEntry.Bound w raw r d h) :
    Agrees d.tx.payloadBytes h := by
  rw [← ok.digest]
  intro s hist
  have valid := reached hist
  refine ⟨valid.cached,?_⟩
  intro i op t result yes
  have taken := next valid yes
  exact ⟨taken.2.1,taken.1.cached,taken.2.2.1⟩

end Fastpq.Security.ExecutorMemo
