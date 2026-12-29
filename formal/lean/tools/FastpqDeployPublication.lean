import FastpqDeployHandoff
import FastpqDeployWait

/-! A single cross-registry job in Core 32 and rayon-core 1.13.0.
The caller initializes +528 before injection. In the wait loop the
owning thread can modify that word at four compare-exchanges. The
executor can exchange once. A load may select any modification of
this latch, including a stale one. Its source is not assumed to be
the executor. Histories contain successful modifications newest first.

The visibility argument uses release/acquire synchronization and
coherent reads for a single, race-free result slot. It tracks byte
images, including unspecified bytes. It does not assign pointer
provenance or assert that all the padding is initialized.

TODO: derive these event and lifetime rules from the underlying Rust
and target semantics. In particular prove unique job ownership across
queueing and reuse, and that unrelated work cannot alias the slot. -/

-- Rust: crates/iroha_core/src/fastpq/lane.rs::impl FastpqProofEngine for RealProofEngine
-- Rayon Core 1.13.0 src/latch.rs::CoreLatch and src/registry.rs::WorkerThread::wait_until_cold
namespace Fastpq.Security.DeployPublication
open DeployResult (Image)
open DeployExecutor (Action Observation)
set_option maxHeartbeats 800000
set_option maxRecDepth 4096

/-- Register, required old value and desired new value, in Sleep::sleep. -/
def sites : List (Nat × Nat × Nat) := [(10,0,1),(42,1,2),(106,2,0),(125,2,0)]

def pins : Nat × Nat × Nat × Nat × Nat × Nat × Nat :=
  (528, 0, 15, 3, DeployExecutor.latchLayout.crossState,
   DeployExecutor.latchLayout.setValue, DeployExecutor.latchLayout.sleeping)

inductive Modification where
  | initial
  | owner (reg desired : Nat)
  | exchange

def word : Modification → Nat
  | .initial => 0
  | .owner _ v => v
  | .exchange => 3

/-- A failed compare-exchange makes no modification and leaves the
history unchanged. Only a signal action can reach the exchange. -/
inductive Trace (act : Action) : Modification → List Modification → Prop
  | init : Trace act .initial []
  | cas {last older reg v} :
      Trace act last older → (reg, word last, v) ∈ sites →
      Trace act (.owner reg v) (last :: older)
  | set {last older slot} (o : Observation) :
      Trace act last older → act = .signal slot →
      o.oldLatch = word last → word last ≠ 3 →
      .exchange 528 3 ∈ DeployExecutor.signal .cross 0 o →
      Trace act .exchange (last :: older)

theorem legalSite (r x y : Nat) (h : (r,x,y) ∈ sites) : x < 3 ∧ y < 3 := by
  simp [sites] at h
  rcases h with h | h | h | h <;> rcases h with ⟨rfl,rfl,rfl⟩ <;> decide

theorem stuck (reg v : Nat) :
    ¬ (reg, word .exchange, v) ∈ sites := by
  intro s
  exact Nat.lt_irrefl 3 (legalSite reg _ v s).1

theorem setEvent (act : Action) {last older slot} (o : Observation)
    (h : Trace act last older) (sender : act = .signal slot) (old : o.oldLatch = word last)
    (once : word last ≠ 3) (safe : o.retained = true → o.oldStrong < 2^63) :
    Trace act .exchange (last :: older) := by
  apply Trace.set o h sender old once
  rw [DeployExecutor.wake 0 o safe]
  simp

/-- All earlier modifications are nonterminal. This also excludes a
second successful exchange in the same history. -/
theorem exclusive {act last older} (h : Trace act last older) :
    (∀ m ∈ older, word m ≠ 3) ∧
    (word last = 3 → last = .exchange ∧ ∃ slot, act = .signal slot) := by
  induction h with
  | init => simp [word]
  | cas prev site ih =>
    obtain ⟨small, next⟩ := legalSite _ _ _ site
    exact ⟨List.forall_mem_cons.mpr ⟨Nat.ne_of_lt small,ih.1⟩,
      fun eq => False.elim (Nat.ne_of_lt next eq)⟩
  | set o prev action old once event ih =>
    exact ⟨List.forall_mem_cons.mpr ⟨once,ih.1⟩, fun _ => ⟨rfl,_,action⟩⟩

/-- A terminal acquire cannot take its value from initialization or
any successful sleep transition, even if the read can be stale. -/
theorem readsFrom {act last older source} (h : Trace act last older)
    (rf : source ∈ last :: older) (seen : word source = 3) :
    source = .exchange ∧ last = .exchange ∧ ∃ slot, act = .signal slot := by
  rcases List.mem_cons.mp rf with eq | mem
  · subst source
    obtain ⟨eq, writer⟩ := (exclusive h).2 seen
    exact ⟨eq,eq,writer⟩
  · exact False.elim ((exclusive h).1 _ mem seen)

theorem cleanup {last older source} (slot : Image) (h : Trace (.cleanup slot) last older)
    (rf : source ∈ last :: older) : word source ≠ 3 := by
  intro seen
  obtain ⟨_,impossible⟩ := (readsFrom h rf seen).2.2
  contradiction

/-- Program order for each byte, the release/acquire rule and
transitivity. Events refer to a single nonoverlapping result object. -/
inductive Event where
  | start (i : Fin 472)
  | store (i : Fin 472)
  | release
  | acquire
  | load (i : Fin 472)

inductive Before (sync : Prop) : Event → Event → Prop
  | initialized (i) : Before sync (.start i) (.store i)
  | published (i) : Before sync (.store i) .release
  | synchronizes : sync → Before sync .release .acquire
  | retrieved (i) : Before sync .acquire (.load i)
  | trans {a b c} : Before sync a b → Before sync b c → Before sync a c

theorem ordered {act last older source} (h : Trace act last older)
    (rf : source ∈ last :: older) (seen : word source = 3) (i : Fin 472) :
    Before (source = .exchange) (.store i) (.load i) :=
  .trans (.published i) (.trans (.synchronizes (readsFrom h rf seen).1) (.retrieved i))

/-- Candidate writes to each result byte and the coherence rule. A
read cannot take its value from an earlier write when another write
to that byte lies strictly between the two events. -/
def writes (offset : Nat) (init final : Image) (i : Fin 472) (e : Event) (v : Option UInt8) : Prop :=
  (e = .start i ∧ v = init (offset+i.val)) ∨ (e = .store i ∧ v = final (offset+i.val))

def Coherent (offset : Nat) (sync : Prop) (init final actual : Image) : Prop :=
  ∀ i : Fin 472, ∃ e, writes offset init final i e (actual (offset+i.val)) ∧
    ∀ other v, writes offset init final i other v → Before sync e other → ¬ Before sync other (.load i)

theorem latest {offset : Nat} {sync : Prop} {init final actual : Image}
    (mem : Coherent offset sync init final actual) (i : Fin 472)
    (order : Before sync (.store i) (.load i)) : actual (offset+i.val) = final (offset+i.val) := by
  obtain ⟨e,first | second,coh⟩ := mem i
  · rcases first with ⟨rfl,_⟩
    exact False.elim (coh (.store i) _ (.inr ⟨rfl,rfl⟩) (.initialized i) order)
  · exact second.2

theorem visible {last older source} {init final actual : Image}
    (h : Trace (.signal final) last older) (rf : source ∈ last :: older)
    (seen : word source = 3) (mem : Coherent 48 (source = .exchange) init final actual)
    (i : Fin 472) : actual (48+i.val) = final (48+i.val) :=
  latest mem i (ordered h rf seen i)

/-- In the immediate case the source supplies register 15. On the
other path it supplies the latest probe of the nested Rayon wait.
These are the two predecessors of block 18 in Core 32. -/
inductive Resume (base : Nat) (source : Modification) : DeployCross.Sync → Prop where
  | direct (drop : Bool) (test : word source = 3) :
      Resume base source ⟨true,word source,false,drop⟩
  | waiting (first reg : Nat) (drop : Bool) (rest : List DeployWait.Sample)
      (miss : first ≠ 3)
      (path : DeployWait.Reach (base+528) 45 (⟨base+528,reg,word source⟩ :: rest)) :
      Resume base source ⟨true,first,true,drop⟩

theorem acquired {base source sync} (resumed : Resume base source sync) :
    word source = 3 ∧ DeployCross.ready sync := by
  cases resumed with
  | direct drop test => exact ⟨test,rfl,Or.inl test⟩
  | waiting first reg drop rest miss path =>
    obtain ⟨_,_,_,eq⟩ := DeployWait.returned path
    exact ⟨congrArg DeployWait.Sample.value (List.cons.inj eq).1,rfl,Or.inr rfl⟩

/-- Apply the acquire proof to the actual submitted executor and
caller. Only the callback's answer and a successful drop are fixed.
The observed job image is an independent argument constrained by the
coherence rule, not an alias of the value written by the executor. -/
theorem result (m : DeployPool.Load) (a : DeployPool.Inputs)
    (out worker dst base : Nat) (init slot inner actual old : Image)
    (verify : DeployPool.Inputs → Option Image) (cleanupPair : Option Image)
    (live : a.data ≠ 0) (present : worker ≠ 0)
    (normal : verify {a with expected := dst} = some ((DeployResult.run slot inner).2 0))
    (defined : DeployResult.defined inner) {last older source sync}
    (h : Trace (DeployExecutor.execute .cross (DeployWorker.enter m a out).fields
      worker dst init verify cleanupPair true) last older)
    (rf : source ∈ last :: older) (resumed : Resume base source sync)
    (mem : Coherent 48 (source = .exchange) init
      (DeployExecutor.write .cross init ((DeployResult.run slot inner).2 0)) actual) :
    source = .exchange ∧ ∃ ret, DeployCross.run actual old sync = some ret ∧
      ∀ i : Fin 472, ret i.val = (DeployResult.run slot inner).2 0 i.val := by
  rw [DeployExecutor.resultPath .cross m a out worker dst init _ verify cleanupPair
    live present normal] at h
  obtain ⟨seen,done⟩ := acquired resumed
  have good := (DeployResult.preserved slot inner).2.2.mpr defined
  obtain ⟨w,header,legal⟩ := DeployHandoff.valid _ good
  refine ⟨(readsFrom h rf seen).1,
    DeployCross.published actual old _ sync done ?_ w header (DeployHandoff.ordinary w legal)⟩
  intro i
  exact (visible h rf seen mem i).trans (DeployExecutor.returned .cross init _ i)

/-- Witness that the order and read constraints admit the ordinary
published image for any payload. -/
def rank : Event → Nat
  | .start _ => 0
  | .store _ => 1
  | .release => 2
  | .acquire => 3
  | .load _ => 4

theorem forward {src a b} (h : Before src a b) : rank a < rank b := by
  induction h with
  | initialized | published | synchronizes | retrieved => decide +revert
  | trans _ _ ab bc => exact Nat.lt_trans ab bc

theorem consistent (offset : Nat) (sync : Prop) (init final : Image) :
    Coherent offset sync init final final := by
  intro i
  refine ⟨.store i,.inr ⟨rfl,rfl⟩,?_⟩
  intro other v write prior
  have lt := forward prior
  rcases write with ⟨rfl,_⟩ | ⟨rfl,_⟩ <;> simp [rank] at lt

theorem immediate (init final : Image) :
    Trace (.signal final) .exchange [.initial] ∧
    (∀ base, Resume base .exchange ⟨true,3,false,false⟩) ∧
    Coherent 48 (Modification.exchange = .exchange) init final final := by
  refine ⟨?_, fun _ => .direct _ rfl, consistent _ _ init final⟩
  exact setEvent _ ⟨true,1,0,0,0,false,2,false⟩ .init rfl rfl (by decide) (by decide)

#print axioms legalSite
#print axioms stuck
#print axioms setEvent
#print axioms exclusive
#print axioms readsFrom
#print axioms cleanup
#print axioms ordered
#print axioms latest
#print axioms visible
#print axioms acquired
#print axioms result
#print axioms forward
#print axioms consistent
#print axioms immediate
end Fastpq.Security.DeployPublication
