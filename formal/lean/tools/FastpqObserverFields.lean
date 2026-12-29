import FastpqReportObserver

/-! Track the nine successful work words from the returned Result through
the erased argument and the Event passed to a registered observer. The
observer pointer is taken after the registry has run. A missing registration
still constructs the event and skips the dynamic call. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn notify_registered(
namespace Fastpq.Security.ObserverFields
open ReportObserver (Environment Inputs Effects Handle base actions applyAction applyEffects
  identity physical dispatch)
open BodyArguments (boundSP wrapperSP entrySP resultSlot)
open ReportExit (Context Ready Drop Clean)
open ReturnBytes (Memory Has load readResult)
open DecoderRefinement (bytesOf writeLE)
open VerifierReport (Work)
set_option maxRecDepth 24576
set_option maxHeartbeats 3000000

def argument := wrapperSP + 0xc0
def event := base + 176
def counts (w : Work) := bytesOf (Codegen.counters w)

theorem counts_size (w : Work) : (counts w).length = 72 := by
  rw [counts,ReturnBytes.width]
  rfl

private theorem size_of_load {m : Memory} {p n : Nat} {bs : List UInt8}
    (h : load m p n = some bs) : bs.length = n := by
  induction n generalizing p bs with
  | zero => cases h; rfl
  | succ n ih =>
    rw [load] at h
    obtain ⟨_,_,tail⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨xs,read,eq⟩ := Option.bind_eq_some_iff.mp tail
    cases eq
    exact congrArg Nat.succ (ih read)

private theorem suffix_load {m : Memory} {p a b : Nat} {xs ys : List UInt8}
    (h : Has m p (xs ++ ys)) (start : xs.length = a) (size : ys.length = b) :
    load m (p+a) b = some ys := by
  rw [← size,ReturnBytes.load_has]
  intro i byte hi
  rw [Nat.add_assoc]
  apply h
  rw [List.getElem?_append_right (by omega),start,Nat.add_sub_cancel_left]
  exact hi

private theorem unpack_suffix {ws : List Nat} {root : Nat} {w : Work}
    (ok : Codegen.unpack ws = some (root,w)) :
    ∃ head : List Nat, head.length = 5 ∧ ws = head ++ Codegen.counters w := by
  unfold Codegen.unpack at ok
  split at ok
  · cases ok
    exact ⟨[0,_,_,_,_],rfl,rfl⟩
  · cases ok

/-- Invert a successful load of the Result, including its tag and four
root words. This works for arbitrary initial memory at either result slot. -/
theorem result_work {m : Memory} {p root : Nat} {w : Work}
    (ok : readResult m p = some (root,w)) :
    load m (p+40) 72 = some (counts w) := by
  obtain ⟨bs,read,decoded⟩ := Option.bind_eq_some_iff.mp ok
  have size := size_of_load read
  have has : Has m p bs := (ReturnBytes.load_has _ _ _).mp (by rwa [size])
  have encoded := (DecoderRefinement.from_bytes (n := 14) size).2
  obtain ⟨head,len,words⟩ := unpack_suffix decoded
  rw [words,bytesOf,List.flatMap_append] at encoded
  rw [← encoded] at has
  exact suffix_load has (by change (bytesOf head).length = 40; rw [ReturnBytes.width,len])
    (counts_size w)

/-- The same expressions appear in ReportObserver.physical. None of
the erased argument, identity, event, or callback memory is a premise. -/
def staged (t : Memory) :=
  ReportMemory.overlay t argument (bytesOf (ReportObserver.erased (readResult t resultSlot)))

def inputs (k : Context) (env : Environment) (t : Memory) : Inputs :=
  ⟨env,argument,identity k.r env k.relation.toNat (staged t)⟩

def assembled (k : Context) (env : Environment) (t : Memory) :=
  ((actions false).take 19).foldl (applyAction (inputs k env t)) (staged t)

def delivered (k : Context) (env : Environment) (t : Memory) :=
  let b := assembled k env t
  applyEffects (env.registry b).2 b

theorem stage_load {t : Memory} {root : Nat} {w : Work}
    (ok : readResult t resultSlot = some (root,w)) :
    load (staged t) (argument+8) 72 = some (counts w) := by
  have has : Has (staged t) argument (writeLE 8 0 ++ counts w) := by
    unfold staged
    rw [ok]
    exact ReportMemory.placed _ _ _
  exact suffix_load has rfl (counts_size w)

theorem notify_eq (k : Context) (env : Environment) (t : Memory) :
    (actions false).foldl (applyAction (inputs k env t)) (staged t) =
      dispatch env event (assembled k env t) := by rfl

theorem physical_eq (k : Context) (env : Environment) {t : Memory} {root : Nat} {w : Work}
    (ok : readResult t resultSlot = some (root,w)) :
    physical k.r env k.relation.toNat argument t = dispatch env event (assembled k env t) := by
  rw [← notify_eq]
  simp only [physical,inputs,staged,ok,ReportObserver.layout]
  rfl

/-- A registered Arc receives the assembled event after registry effects.
A caught panic selects the warning path before release. -/
theorem invoked (k : Context) (env : Environment) {t : Memory} {root : Nat} {w : Work}
    (ok : readResult t resultSlot = some (root,w)) (arc : Handle)
    (registered : (env.registry (assembled k env t)).1 = some arc) :
    physical k.r env k.relation.toNat argument t =
      let (panic,writes) := env.observe arc event (delivered k env t)
      let m := applyEffects writes (delivered k env t)
      let m := if panic then applyEffects (env.warning m) m else m
      applyEffects (env.release arc m) m := by
  rw [physical_eq k env ok]
  simp only [delivered,dispatch,registered] <;> rfl

theorem unregistered (k : Context) (env : Environment) {t : Memory} {root : Nat} {w : Work}
    (ok : readResult t resultSlot = some (root,w))
    (absent : (env.registry (assembled k env t)).1 = none) :
    physical k.r env k.relation.toNat argument t = delivered k env t := by
  rw [physical_eq k env ok]
  simp only [delivered,dispatch,absent]

private theorem delivered_load (k : Context) (env : Environment) (t : Memory)
    (p n : Nat) (inside : base ≤ p ∧ p+n ≤ entrySP) :
    load (delivered k env t) p n = load (assembled k env t) p n := by
  apply ReturnCleanup.load_eq
  intro i hi
  exact ReportObserver.effects_frame _ _ (by omega)

theorem payload (k : Context) (env : Environment) (t : Memory) :
    load (delivered k env t) (event+8) 72 = load (staged t) (argument+8) 72 := by
  rw [delivered_load _ _ _ _ _ (by decide)]
  have same : load (assembled k env t) (event+8) 72 =
      load (dispatch env event (assembled k env t)) (event+8) 72 := by
    apply ReturnCleanup.load_eq
    intro i hi
    have bounds : base ≤ event+8 ∧ event+8+72 ≤ entrySP := by decide
    exact (ReportObserver.dispatch_frame _ _ _ (by omega)).symm
  rw [same,← notify_eq]
  have left := ReportObserver.work_copy (inputs k env t) (staged t) rfl
  have slot : (inputs k env t).arg = argument := rfl
  rw [slot] at left
  have sameAt {m n : Memory} {p q len : Nat}
      (h : ∀ i, i < len → m (p+i) = n (q+i)) :
      load m p len = load n q len := by
    induction len generalizing p q with
    | zero => rfl
    | succ j ih =>
      rw [load,load,show m p = n q from h 0 (Nat.zero_lt_succ _),ih (p := p+1) (q := q+1)]
      intro i hi
      rw [Nat.add_assoc,Nat.add_assoc]
      exact h _ (by omega)
  apply sameAt
  intro i hi
  rw [Nat.add_assoc]
  exact left i hi

private theorem tag_written (x : Inputs) (m : Memory) :
    let q := ReportObserver.store m (base+280) 8 (some 2)
    let a := ReportObserver.store q (base+32) 8 (some (base+176))
    let c := ReportObserver.store a (base+272) 1 (some 3)
    let d := ReportObserver.store c (base+256) 8 x.id.1
    let b := ReportObserver.store d (base+264) 8 x.id.2
    load (ReturnBytes.copy b (base+280) event 80) event 8 = some (writeLE 8 2) := by
  rfl

theorem event_tag (k : Context) (env : Environment) (t : Memory) :
    load (delivered k env t) event 8 = some (writeLE 8 2) ∧
    delivered k env t (event+96) = some 3 := by
  constructor
  · rw [delivered_load _ _ _ _ _ (by decide)]
    have tail : (actions false).take 19 = (actions false).take 13 ++
        [.put 280 (.imm 2) 8,.put 32 (.frame 176) 8,.put 272 (.imm 3) 1,
         .put 256 .ident 8,.put 264 .len 8,.move (.frame 280) 176 80] := by
      decide +kernel
    rw [assembled,tail,List.foldl_append]
    generalize inputs k env t = x
    generalize ((actions false).take 13).foldl (applyAction x) (staged t) = m
    simp only [List.foldl_cons,List.foldl_nil,applyAction,ReportObserver.value,Option.getD_some]
    exact tag_written x m
  · rw [delivered,ReportObserver.effects_frame _ _ (by decide)]
    rfl

theorem event_identity (k : Context) (env : Environment) (t : Memory) :
    (load (delivered k env t) (event+80) 8,load (delivered k env t) (event+88) 8) =
      ((inputs k env t).id.1.map (writeLE 8),(inputs k env t).id.2.map (writeLE 8)) := by
  rw [delivered_load _ _ _ _ _ (by decide),delivered_load _ _ _ _ _ (by decide)]
  unfold assembled
  generalize inputs k env t = x
  obtain ⟨e,p,a,b⟩ := x
  cases a <;> cases b <;> rfl


/-- The transfer relation stores its schema slice at byte offsets
344 and 352. This separation only concerns the new argument overlay.
The source is the relation in post-cleanup memory t. -/
theorem transfer_schema (k : Context) (env : Environment) (t : Memory)
    (transfer : k.r = .transfer)
    (sep : ReturnBytes.Apart argument 80 (k.relation.toNat+344) 16) :
    (load (delivered k env t) (event+80) 8,load (delivered k env t) (event+88) 8) =
      ((ReportDrop.word t (k.relation.toNat+344)).map (writeLE 8),
       (ReportDrop.word t (k.relation.toNat+352)).map (writeLE 8)) := by
  have bound : (ReportObserver.erased (readResult t resultSlot)).length ≤ 10 := by
    cases readResult t resultSlot with
    | none => decide
    | some x => cases x; exact Nat.le_refl _
  have same (off : Nat) (field : off = 344 ∨ off = 352) :
      ReportDrop.word (staged t) (k.relation.toNat+off) =
        ReportDrop.word t (k.relation.toNat+off) := by
    unfold ReportDrop.word
    congr 1
    apply ReturnCleanup.load_eq
    intro i hi
    unfold staged ReportMemory.overlay
    rw [ReturnBytes.width]
    unfold ReturnBytes.Apart at sep
    split
    · omega
    · rfl
  rw [event_identity]
  simp only [inputs,transfer,identity,same 344 (.inl rfl),same 352 (.inr rfl)]

theorem effect_schema (k : Context) (env : Environment) (t : Memory)
    (effect : k.r = .effect) :
    (load (delivered k env t) (event+80) 8,load (delivered k env t) (event+88) 8) =
      (some (writeLE 8 (env.slide.toNat+0x3ea9b1)),some (writeLE 8 79)) := by
  rw [event_identity]
  simp only [inputs,effect,identity,Option.map_some]

/-- Every slot in this statement belongs to the same normal return.
The callback memory is the one used in invoked when registration succeeds. -/
structure Observed (k : Context) (env : Environment) (drop : Drop) (m t n : Memory)
    (root : Nat) (w : Work) : Prop where
  leave : ReportExit.leave k drop m = some ⟨t,wrapperSP,ReportExit.atClosure k⟩
  args : ReportExit.loadArgs t = some (ReportExit.arguments k)
  result : readResult t resultSlot = some (root,w)
  source : load m (resultSlot+40) 72 = some (counts w)
  restored : load t (resultSlot+40) 72 = some (counts w)
  erased : load (staged t) (argument+8) 72 = some (counts w)
  dispatching : physical k.r env k.relation.toNat argument t =
    dispatch env event (assembled k env t)
  tag : load (delivered k env t) event 8 = some (writeLE 8 2)
  work : load (delivered k env t) (event+8) 72 = some (counts w)
  operation : delivered k env t (event+96) = some 3
  finish : ReportExit.finish k drop (physical k.r env) m = some ⟨n,entrySP,k.g⟩
  copied : load n k.out.toNat 112 = load m resultSlot 112
  sent : load n (k.out.toNat+40) 72 = some (counts w)
  final : readResult n k.out.toNat = some (root,w)

theorem returned (k : Context) (env : Environment) {m : Memory} {drop : Drop}
    {root : Nat} {w : Work} (ready : Ready k m) (clean : Clean drop)
    (out : ReportExit.outside k.out.toNat) (ok : readResult m resultSlot = some (root,w)) :
    ∃ t n, Observed k env drop m t n root w := by
  obtain ⟨t,leave,stable⟩ := ReportExit.exit_ok clean ready
  obtain ⟨n,done,copied⟩ := ReportObserver.returned k env ready clean out
  have args := ReportExit.loaded_args (ReportExit.ready_keep ready (fun i hp _ => stable i hp))
  have same : load t resultSlot 112 = load m resultSlot 112 :=
    ReturnCleanup.load_eq resultSlot 112 fun i hi =>
      stable _ (.inl ⟨Nat.le_add_right _ _,Nat.add_lt_add_left hi _⟩)
  have result : readResult t resultSlot = some (root,w) := by
    unfold readResult at ok ⊢
    rwa [same]
  have final : readResult n k.out.toNat = some (root,w) := by
    unfold readResult at ok ⊢
    rwa [copied]
  have stagedBytes := stage_load result
  obtain ⟨tag,op⟩ := event_tag k env t
  exact ⟨t,n,leave,args,result,result_work ok,result_work result,stagedBytes,
    physical_eq k env result,tag,(payload k env t).trans stagedBytes,op,done,copied,
    result_work final,final⟩

/-- Start before the report is created. The replay uses the two actual
workspace copies, with the same stack and return slots as the wrapper. -/
theorem replay (k : Context) (env : Environment) (drop : Drop) (rights : ReturnBytes.Rights)
    (m : Memory) (root : Nat) (w : Work) (clean : Clean drop)
    (out : ReportExit.outside k.out.toNat)
    (access : ReturnBytes.Access rights (boundSP+8600) (boundSP+8672) resultSlot)
    (fits : root < 256^32) (small : ∀ n ∈ Codegen.counters w, n < 2^64) :
    ∃ z t n, ReportMemory.replay rights (ReportExit.prepare k m) boundSP resultSlot
        (ReportExecution.snapshot root w) = some z ∧
      Observed k env drop z t n root w := by
  obtain ⟨z,step,ready,ok⟩ := ReportExit.internal (ReportExit.prepared k m)
    rights root w access fits small
  obtain ⟨t,n,obs⟩ := returned k env ready clean out ok
  exact ⟨z,t,n,step,obs⟩

end Fastpq.Security.ObserverFields
