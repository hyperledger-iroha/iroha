import FastpqIteratorFrames
import FastpqIteratorRoute
import FastpqBundleWork

/-! The iterator cursor comes from the outer Vec. The loop asks the
retained enumerator for its next item, borrows the inner slice and
verifies it before advancing again. The prepared public statement and
oracle table are supplied per ordinal. The borrowed memory is shared
read-only across the loop. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_transfer_bundle_with<
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_axt_transfer_bundle_with<
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.IteratorLoop
open IteratorMachine (Triple execute)
open IteratorFrames (Stored registers cursor borrow)
open NoritoProof (Bytes)
open DecodedHeap (Header header)
open BundleCall (Input)
open ReturnBytes (Memory)
open BundleWork (State Invocation Child)
open FieldRealization FixedAirInputs
open Link.NativeLoading (placement)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

/-- Distinguish normal exhaustion from failed execution or a failed
borrow. The second result register distinguishes the two next results. -/
def read (m : Memory) (d : Triple) : Option (Option (Input UInt64 × Triple)) :=
  match execute 26 d with
  | .returned _ .unknown (.word 0) => some none
  | .returned t (.word i) (.word p) => (borrow m i p).map fun x => some (x,t)
  | _ => none

/-- The last step in a route executes the exhausted iterator. -/
inductive Route (m : Memory) : Triple → List (Input UInt64) → Prop where
  | stop : read m d = some none → Route m d []
  | yieldFrame : read m d = some (some (x,t)) → Route m t xs → Route m d (x::xs)

variable {m : Memory} {outer : Nat} {h : Header} {frames : List Bytes} {l : Codegen.Segment}

theorem stopped (store : Stored m outer h frames l) :
    read m (cursor h frames.length) = some none ∧ registers m outer frames.length = none := by
  rw [← store.size]
  exact ⟨by simp [read,IteratorFrames.exhausted store.valid],
    IteratorFrames.stopped store.array store.valid (Nat.le_refl _)⟩

theorem step (store : Stored m outer h frames l) {i : Nat} {bs : Bytes}
    (inside : frames[i]? = some bs) :
    ∃ x, read m (cursor h i) = some (some (x,cursor h (i+1))) ∧
      registers m outer i = some x ∧ x.ordinal.toNat = i ∧
      x.frame.toNat = h.pointer+24*i ∧ BundleVerify.Supplied x m bs l := by
  obtain ⟨x,reg,ordinal,addr,sup⟩ := IteratorFrames.supplied_at store inside
  refine ⟨x,?_,reg,ordinal,addr,sup⟩
  have bound := (List.getElem?_eq_some_iff.mp inside).choose
  rw [← store.size] at bound
  rw [IteratorFrames.selected store.array store.valid bound] at reg
  rw [read,IteratorFrames.yielded store.valid i bound]
  exact congrArg (Option.map (fun a => some (a,cursor h (i+1)))) reg

private theorem remaining (store : Stored m outer h frames l) (n i : Nat)
    (count : i+n = frames.length) :
    ∃ xs : List (Input UInt64), Route m (cursor h i) xs ∧ xs.length = n ∧
      ∀ j, xs[j]? = registers m outer (i+j) := by
  induction n generalizing i with
  | zero =>
    have eq : i = frames.length := count
    subst i
    refine ⟨[],.stop (stopped store).1,rfl,?_⟩
    intro j
    rw [IteratorFrames.stopped store.array store.valid (by rw [store.size];omega)]
    simp
  | succ n ih =>
    have inside : i < frames.length := by omega
    obtain ⟨x,first,reg,_⟩ := step store (List.getElem?_eq_getElem inside)
    obtain ⟨xs,rest,len,pos⟩ := ih (i+1) (by omega)
    refine ⟨x::xs,.yieldFrame first rest,by rw [List.length_cons,len],?_⟩
    intro j
    cases j with
    | zero => exact reg.symm
    | succ j =>
      rw [List.getElem?_cons_succ,pos,show i+1+j = i+(j+1) by omega]

structure Ordered (m : Memory) (outer : Nat) (h : Header) (frames : List Bytes)
    (xs : List (Input UInt64)) : Prop where
  route : Route m (cursor h 0) xs
  count : xs.length = frames.length
  lookup : ∀ i, xs[i]? = registers m outer i

theorem ordered (store : Stored m outer h frames l) :
    ∃ xs, Ordered m outer h frames xs := by
  obtain ⟨xs,path,len,lookup⟩ := remaining store frames.length 0 (Nat.zero_add _)
  exact ⟨xs,path,len,by simpa only [Nat.zero_add] using lookup⟩

/-- Dispatch both iterator operations through the caller's linked stubs.
The inner descriptor is loaded from the address returned by next. -/
def linkedBorrow (r : Native.Abi.Relation) (slide : UInt64) (base : Nat)
    (lookup : IteratorLink.Resolver) (m : Memory) (ord frame : Nat) :
    Option (Input UInt64) := do
  let inner ← header m frame
  let .returned _ (.word p) (.word n) ←
    IteratorRoute.invoke r .deref slide base lookup (IteratorFrames.descriptor inner) | none
  let budget ← ReportDrop.word m 0x12000
  return ⟨ord.toUInt64,frame.toUInt64,p.toUInt64,n.toUInt64,budget.toUInt64⟩

def linkedRead (r : Native.Abi.Relation) (slide : UInt64) (base : Nat)
    (lookup : IteratorLink.Resolver) (m : Memory) (d : Triple) :
    Option (Option (Input UInt64 × Triple)) := do
  match ← IteratorRoute.invoke r .next slide base lookup d with
  | .returned _ .unknown (.word 0) => some none
  | .returned t (.word i) (.word p) =>
    (linkedBorrow r slide base lookup m i p).map fun x => some (x,t)
  | _ => none

theorem linked_borrow (r : Native.Abi.Relation) {slide base lookup}
    (link : IteratorRoute.Linked slide base lookup) :
    linkedBorrow r slide base lookup = borrow := by
  funext m i p
  simp only [linkedBorrow,IteratorRoute.invoke_eq r .deref _ link,borrow,bind,Option.bind_some]
  rfl

theorem linked_read (r : Native.Abi.Relation) {slide base lookup}
    (link : IteratorRoute.Linked slide base lookup) :
    linkedRead r slide base lookup = read := by
  funext m d
  simp only [linkedRead,IteratorRoute.invoke_eq r .next _ link,linked_borrow r link,bind,
    Option.bind_some]
  rfl

structure Context where
  p : Bytes
  h : StatementVerifier.Program
  a : Implementation.Submission
  log : Oracle.Table

def bindCall (ctx : Nat → Context) (m : Memory) (x : Input UInt64) : Invocation :=
  let c := ctx x.ordinal.toNat
  ⟨c.p,c.h,c.a,c.log,x,m⟩

noncomputable section
variable {σ : Type} (v : Verifier.Profile Base Extension)
  (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
  (r : Native.Abi.Relation) (slide : UInt64) (ctx : Nat → Context)

/-- One unit of fuel for each frame and one for termination. No later
iterator step is taken after a failed child or work update. -/
def loop (advance : Memory → Triple → Option (Option (Input UInt64 × Triple)))
    (m : Memory) : Nat → Triple → State → Option State
  | 0,_,_ => none
  | n+1,d,s => do
    match ← advance m d with
    | none => return s
    | some (x,t) =>
      let item ← BundleWork.invoke v raw f r slide (bindCall ctx m x)
      let next ← BundleWork.append s item
      loop advance m n t next

def run (m : Memory) (outer : Nat) : Option State := do
  let array ← header m outer
  loop v raw f r slide ctx read m (array.length+1) (cursor array 0) BundleWork.initial

def linkedRun (base : Nat) (lookup : IteratorLink.Resolver) (m : Memory) (outer : Nat) :
    Option State := do
  let array ← header m outer
  loop v raw f r slide ctx (linkedRead r slide base lookup) m (array.length+1)
    (cursor array 0) BundleWork.initial

theorem linked {base lookup} (link : IteratorRoute.Linked slide base lookup) :
    linkedRun v raw f r slide ctx base lookup = run v raw f r slide ctx := by
  funext mem addr
  rw [linkedRun,linked_read r link]
  rfl

theorem unresolved (hs : placement slide) (base : Nat) (lookup : IteratorLink.Resolver)
    (missing : lookup (IteratorRoute.symbol .next) = none) (m : Memory) (outer : Nat) :
    linkedRun v raw f r slide ctx base lookup m outer = none := by
  cases found : header m outer with
  | none => simp [linkedRun,found]
  | some array =>
    simp only [linkedRun,found,bind,Option.bind_some,loop,linkedRead,
      IteratorRoute.missing r .next _ hs base missing,Option.bind_none]

theorem iterated {d xs} (path : Route m d xs) (s : State) :
    loop v raw f r slide ctx read m (xs.length+1) d s =
      BundleWork.loop s ((xs.map (bindCall ctx m)).map (BundleWork.invoke v raw f r slide)) := by
  induction path generalizing s with
  | stop done => rw [loop,done]; rfl
  | @yieldFrame d x t xs first _ ih =>
    rw [List.length_cons,loop,first,List.map_cons,List.map_cons,BundleWork.loop]
    simp only [bind,Option.bind_some]
    cases BundleWork.invoke v raw f r slide (bindCall ctx m x) with
    | none => rfl
    | some item =>
      simp only [Option.bind_some]
      cases BundleWork.append s item with
      | none => rfl
      | some u => exact ih u

theorem executed (store : Stored m outer h frames l) {xs}
    (ord : Ordered m outer h frames xs) :
    run v raw f r slide ctx m outer = BundleWork.calls v raw f r slide (xs.map (bindCall ctx m)) := by
  rw [run,store.array]
  simp only [bind,Option.bind_some,store.size,← ord.count]
  exact iterated v raw f r slide ctx ord.route BundleWork.initial

def check (call : Invocation) :=
  BundleVerify.verify v call.p call.h call.a call.log raw f r slide call.x call.m

def submission (c : Context) (l : Codegen.Segment) (bs : Bytes) :=
  Codegen.submitted {c.a with bytes := bs} l

def decision (l : Codegen.Segment) (i : Nat) (bs : Bytes) :=
  let c := ctx i
  Implementation.decision v c.p c.h (submission c l bs) c.log

def report (l : Codegen.Segment) (i : Nat) (bs : Bytes) :=
  let c := ctx i
  Codegen.result v c.p c.h (submission c l bs) c.log

theorem projected (hs : placement slide) (store : Stored m outer h frames l)
    {i bs x} (get : frames[i]? = some bs) (reg : registers m outer i = some x) :
    check v raw f r slide (bindCall ctx m x) = some (decision v ctx l i bs).isSome ∧
    BundleWork.invoke v raw f r slide (bindCall ctx m x) =
      (decision v ctx l i bs).map (report v ctx l i bs) := by
  obtain ⟨y,got,ord,_,sup⟩ := IteratorFrames.supplied_at store get
  cases Option.some.inj (got.symm.trans reg)
  rw [bindCall,ord]
  refine ⟨BundleVerify.decision v _ _ _ _ raw f r slide hs sup,?_⟩
  simp only [BundleWork.invoke,BundleWork.child,BundleVerify.read r slide hs sup,bind,
    Option.bind_some]
  exact BundleWork.machine v _ _ _ _ raw f r slide hs l

theorem accepts (hs : placement slide) (store : Stored m outer h frames l)
    (cap : frames.length ≤ BundleWork.maxChildren) :
    (run v raw f r slide ctx m outer).isSome = true ↔
      ∀ i bs, frames[i]? = some bs → (decision v ctx l i bs).isSome = true := by
  obtain ⟨xs,ord⟩ := ordered store
  rw [executed v raw f r slide ctx store ord,
    BundleWork.calls_iff v raw f r slide hs _ (by rw [List.length_map,ord.count];exact cap)]
  constructor
  · intro all i bs get
    obtain ⟨x,reg,_⟩ := IteratorFrames.supplied_at store get
    have mem : x ∈ xs := List.mem_of_getElem? ((ord.lookup i).trans reg)
    have pass : check v raw f r slide (bindCall ctx m x) = some true :=
      all _ (List.mem_map.mpr ⟨x,mem,rfl⟩)
    rw [(projected v raw f r slide ctx hs store get reg).1] at pass
    exact Option.some.inj pass
  · intro all call mem
    obtain ⟨x,has,rfl⟩ := List.mem_map.mp mem
    obtain ⟨i,hi,atIndex⟩ := List.mem_iff_getElem.mp has
    have reg : registers m outer i = some x := by
      rw [← ord.lookup,List.getElem?_eq_getElem hi,atIndex]
    obtain ⟨_,_,_,bs,get,_⟩ := IteratorFrames.position store reg
    change check v raw f r slide (bindCall ctx m x) = some true
    rw [(projected v raw f r slide ctx hs store get reg).1,all i bs get]

/-- The nth result comes from the nth original frame, including when
two ordinals carry identical proof bytes. The total is a mathematical
sum over those precise reports, with roots in the same order. -/
theorem results (hs : placement slide) (store : Stored m outer h frames l)
    (cap : frames.length ≤ BundleWork.maxChildren) (z : State) :
    run v raw f r slide ctx m outer = some z ↔
      ∃ ys : List Child, ys.length = frames.length ∧
        (∀ i bs, frames[i]? = some bs →
          ys[i]? = (decision v ctx l i bs).map (report v ctx l i bs)) ∧
        z = ⟨BundleWork.aggregate ys,ys.map Prod.fst⟩ := by
  obtain ⟨xs,ord⟩ := ordered store
  rw [executed v raw f r slide ctx store ord,
    BundleWork.calls_exact v raw f r slide hs _ (by rw [List.length_map,ord.count];exact cap)]
  constructor
  · rintro ⟨ys,same,rfl⟩
    have len := congrArg List.length same
    simp only [List.length_map,ord.count] at len
    refine ⟨ys,len.symm,?_,rfl⟩
    intro i bs get
    obtain ⟨x,reg,_⟩ := IteratorFrames.supplied_at store get
    have entry := congrArg (fun items : List (Option Child) => items[i]?) same
    simp only [List.getElem?_map,ord.lookup,reg,Option.map_some,
      (projected v raw f r slide ctx hs store get reg).2] at entry
    cases atIndex : ys[i]? with
    | none => rw [atIndex] at entry;cases entry
    | some t =>
      rw [atIndex,Option.map_some] at entry
      exact (Option.some.inj entry).symm
  · rintro ⟨ys,len,each,rfl⟩
    refine ⟨ys,?_,rfl⟩
    apply List.ext_getElem?
    intro i
    rw [List.getElem?_map,List.getElem?_map,ord.lookup,List.getElem?_map]
    cases get : frames[i]? with
    | none =>
      have past := List.getElem?_eq_none_iff.mp get
      rw [IteratorFrames.stopped store.array store.valid (by rw [store.size]; exact past),
        List.getElem?_eq_none (by rw [len];exact past)]
      rfl
    | some bs =>
      obtain ⟨x,reg,_⟩ := IteratorFrames.supplied_at store get
      rw [reg,Option.map_some,Option.map_some,(projected v raw f r slide ctx hs store get reg).2,
        ← each i bs get]
      have bound := (List.getElem?_eq_some_iff.mp get).choose
      rw [List.getElem?_eq_getElem (by rw [len];exact bound)]
      rfl

/-- Each root is the returned root from this exact ordinal. The same
call consumes the original bytes with the limits stored in memory. -/
theorem selected (hs : placement slide) (store : Stored m outer h frames l)
    {i bs z} (get : frames[i]? = some bs) (ok : run v raw f r slide ctx m outer = some z) :
    ∃ x receipt, registers m outer i = some x ∧ x.ordinal.toNat = i ∧
      x.frame.toNat = h.pointer+24*i ∧ BundleVerify.Supplied x m bs l ∧
      check v raw f r slide (bindCall ctx m x) = some true ∧
      decision v ctx l i bs = some receipt ∧ z.roots[i]? = some receipt.1 ∧
      BundleWork.invoke v raw f r slide (bindCall ctx m x) =
        some (report v ctx l i bs receipt) := by
  obtain ⟨xs,ord⟩ := ordered store
  obtain ⟨x,reg,number,addr,sup⟩ := IteratorFrames.supplied_at store get
  rw [executed v raw f r slide ctx store ord,BundleWork.calls] at ok
  obtain ⟨ys,same,_,_,rfl⟩ := (BundleWork.run_iff _ _).mp ok
  have atIndex := congrArg (fun items : List (Option Child) => items[i]?) same
  simp only [List.getElem?_map,ord.lookup,reg,Option.map_some] at atIndex
  obtain ⟨first,second⟩ := projected v raw f r slide ctx hs store get reg
  cases atChild : ys[i]? with
  | none => rw [atChild] at atIndex; cases atIndex
  | some t =>
    rw [atChild,Option.map_some] at atIndex
    have accepted := Option.some.inj atIndex
    rw [second] at accepted
    obtain ⟨receipt,pass,rfl⟩ := Option.map_eq_some_iff.mp accepted
    refine ⟨x,receipt,reg,number,addr,sup,?_,pass,?_,?_⟩
    · rw [first,pass];rfl
    · simp only [List.getElem?_map,atChild];rfl
    · rw [second,pass];rfl

theorem totals (hs : placement slide) (store : Stored m outer h frames l)
    {z} (ok : run v raw f r slide ctx m outer = some z) :
    z.roots.length = frames.length ∧
    z.work.proofBytes = (frames.map List.length).sum ∧
    z.work.transcripts = frames.length ∧ z.work.rowLeaves = 77*frames.length ∧
    z.work.oracleLeaves = 77*frames.length ∧ frames.length ≤ z.work.friLeaves ∧
    z.work.rowLeaves + z.work.oracleLeaves + z.work.friLeaves + z.work.parentHashes ≤
      5973*frames.length ∧
    z.work.airEvaluations = frames.length ∧ z.work.terminalDegreeChecks = frames.length := by
  obtain ⟨xs,ord⟩ := ordered store
  rw [executed v raw f r slide ctx store ord] at ok
  have above : ∀ c ∈ xs.map (bindCall ctx m), 0x12008 ≤ c.x.bytes.toNat := by
    intro c mem
    obtain ⟨x,hx,rfl⟩ := List.mem_map.mp mem
    obtain ⟨i,hi,atIndex⟩ := List.mem_iff_getElem.mp hx
    have reg : registers m outer i = some x := by
      rw [← ord.lookup,List.getElem?_eq_getElem hi,atIndex]
    obtain ⟨_,_,_,_,_,sup⟩ := IteratorFrames.position store reg
    exact sup.separate
  have lengths : (xs.map (bindCall ctx m)).map (fun c => c.x.length.toNat) =
      frames.map List.length := by
    apply List.ext_getElem?
    intro i
    rw [List.getElem?_map,List.getElem?_map,ord.lookup,List.getElem?_map]
    cases get : frames[i]? with
    | none =>
      have past : h.length ≤ i := by rw [store.size];exact List.getElem?_eq_none_iff.mp get
      rw [IteratorFrames.stopped store.array store.valid past];rfl
    | some bs =>
      obtain ⟨x,reg,_,_,sup⟩ := IteratorFrames.supplied_at store get
      rw [reg]
      exact congrArg some sup.size
  have sum := BundleWork.calls_totals v raw f r slide hs _ above ok
  rw [lengths,List.length_map,ord.count] at sum
  exact sum

end
end Fastpq.Security.IteratorLoop
