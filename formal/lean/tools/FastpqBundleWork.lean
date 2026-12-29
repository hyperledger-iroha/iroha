import FastpqBundleCapture
import Fastpq.Security.ReportBounds

/-! The ordinary, AXT and execution-effect loops each read the child's
successful return, convert the DEEP work to eight bundle counters and
stage the additions in a temporary copy. Only a successful addition
commits the counters and appends a row root. The model uses natural
numbers for 64-bit usize values, with explicit checked arithmetic. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::struct BundleVerificationWork {
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn from_deep(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn add_work(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn preflight_count_for(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_transfer_bundle_with<
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_axt_transfer_bundle_with<
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const QUERY_COUNT:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::pub const QUERY_COUNT:
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement.rs::impl Default for PublicTransferLimits {
-- Rust: crates/fastpq_prover/src/proof.rs::impl Default for VerifyLimits {
-- Rust: crates/fastpq_isi/src/resource_limits.rs::pub const FASTPQ_DEFAULT_MAX_TRANSITIONS_V1:
namespace Fastpq.Security.BundleWork
open VerifierReport (Work)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

def radix := 2^64
def queries := 77
def maxChildren := 256 / 2

structure Counters where
  proofBytes : Nat
  transcripts : Nat
  rowLeaves : Nat
  oracleLeaves : Nat
  friLeaves : Nat
  parentHashes : Nat
  airEvaluations : Nat
  terminalDegreeChecks : Nat
  deriving DecidableEq, Repr

def zero : Counters := ⟨0,0,0,0,0,0,0,0⟩

def project (w : Work) : Counters :=
  ⟨w.bytes,1,queries,queries,w.leaves-queries*2,w.parents,w.evaluations,1⟩

def checkedSub (x y : Nat) : Option Nat := if y ≤ x then some (x-y) else none
def checkedAdd (x y : Nat) : Option Nat := if x+y < radix then some (x+y) else none

/-- Unsigned carry and borrow are determined by the corresponding
wrapped word comparisons. A checked success returns the full value. -/
theorem carry (x y : Nat) (a : x < radix) (b : y < radix) :
    checkedAdd x y = if (x+y)%radix < x then none else some ((x+y)%radix) := by
  unfold checkedAdd radix at *
  split
  · rw [Nat.mod_eq_of_lt (by omega : x+y < 2^64)]
    split <;> first | rfl | omega
  · rw [Nat.mod_eq_sub_mod (by omega : 2^64 ≤ x+y),
      Nat.mod_eq_of_lt (by omega : x+y-2^64 < 2^64)]
    split <;> first | rfl | omega

theorem borrow (x y : Nat) (a : x < radix) (b : y < radix) :
    checkedSub x y = if x < (x+radix-y)%radix then none else some ((x+radix-y)%radix) := by
  unfold checkedSub radix at *
  split
  · rw [Nat.mod_eq_sub_mod (by omega : 2^64 ≤ x+2^64-y),
      Nat.mod_eq_of_lt (by omega : x+2^64-y-2^64 < 2^64)]
    split
    · omega
    · apply congrArg some; omega
  · rw [Nat.mod_eq_of_lt (by omega : x+2^64-y < 2^64)]
    split <;> first | rfl | omega

def fromDeep (w : Work) : Option Counters := do
  let fri ← checkedSub w.leaves (queries*2)
  return ⟨w.bytes,1,queries,queries,fri,w.parents,w.evaluations,1⟩

theorem from_deep (w : Work) :
    fromDeep w = if 154 ≤ w.leaves then some (project w) else none := by
  by_cases h : 154 ≤ w.leaves <;>
    simp only [fromDeep,checkedSub,queries,show 77*2 = 154 from rfl,h,↓reduceIte] <;> rfl

theorem from_deep_iff (w : Work) (c : Counters) :
    fromDeep w = some c ↔ 154 ≤ w.leaves ∧ c = project w := by
  rw [from_deep]
  by_cases h : 154 ≤ w.leaves <;> simp [h,eq_comm]

inductive Field where
  | proofBytes | transcripts | rowLeaves | oracleLeaves | friLeaves
  | parentHashes | airEvaluations | terminalDegreeChecks
  deriving DecidableEq, Repr

def order : List Field :=
  [.proofBytes,.transcripts,.rowLeaves,.oracleLeaves,.friLeaves,.parentHashes,
    .airEvaluations,.terminalDegreeChecks]

def get (x : Counters) : Field → Nat
  | .proofBytes => x.proofBytes
  | .transcripts => x.transcripts
  | .rowLeaves => x.rowLeaves
  | .oracleLeaves => x.oracleLeaves
  | .friLeaves => x.friLeaves
  | .parentHashes => x.parentHashes
  | .airEvaluations => x.airEvaluations
  | .terminalDegreeChecks => x.terminalDegreeChecks

def put (x : Counters) (n : Nat) : Field → Counters
  | .proofBytes => {x with proofBytes := n}
  | .transcripts => {x with transcripts := n}
  | .rowLeaves => {x with rowLeaves := n}
  | .oracleLeaves => {x with oracleLeaves := n}
  | .friLeaves => {x with friLeaves := n}
  | .parentHashes => {x with parentHashes := n}
  | .airEvaluations => {x with airEvaluations := n}
  | .terminalDegreeChecks => {x with terminalDegreeChecks := n}

def plus (x y : Counters) : Counters :=
  ⟨x.proofBytes+y.proofBytes,x.transcripts+y.transcripts,x.rowLeaves+y.rowLeaves,
    x.oracleLeaves+y.oracleLeaves,x.friLeaves+y.friLeaves,x.parentHashes+y.parentHashes,
    x.airEvaluations+y.airEvaluations,x.terminalDegreeChecks+y.terminalDegreeChecks⟩

theorem get_plus (x y : Counters) (f : Field) :
    get (plus x y) f = get x f + get y f := by cases f <;> rfl

theorem get_put (x : Counters) (n : Nat) (f g : Field) :
    get (put x n f) g = if g = f then n else get x g := by
  cases f <;> cases g <;> rfl

def Fits (x : Counters) := ∀ f ∈ order, get x f < radix
instance (x : Counters) : Decidable (Fits x) := by unfold Fits; infer_instance

theorem Fits.left {x y : Counters} (fit : Fits (plus x y)) : Fits x := by
  intro f mem
  have lim := fit f mem
  rw [get_plus] at lim
  omega

private theorem plus_assoc (x y z : Counters) : plus (plus x y) z = plus x (plus y z) := by
  simp only [plus,Nat.add_assoc]

private theorem zero_plus (x : Counters) : plus zero x = x := by
  simp only [plus,zero,Nat.zero_add]

/-- Snapshot of the local copy after the indicated fields have been
added. The checked loop visits those fields in source order. -/
def prepared (total c : Counters) (fs : List Field) :=
  fs.foldl (fun t f => put t (get t f + get c f) f) total

theorem staged_field (total c : Counters) (fs : List Field) (unique : fs.Nodup) (f : Field) :
    get (prepared total c fs) f =
      if f ∈ fs then get total f + get c f else get total f := by
  induction fs generalizing total with
  | nil => simp [prepared]
  | cons g gs ih =>
    obtain ⟨fresh,rest⟩ := List.nodup_cons.mp unique
    change get (prepared (put total (get total g + get c g) g) c gs) f = _
    rw [ih _ rest,get_put]
    by_cases eq : f = g
    · subst f; simp [fresh]
    · simp [eq]

/-- A failing step exposes the first overflow and its temporary copy
for analysis. Neither value is committed to the caller on error. -/
def stage (total c : Counters) : List Field → Except (Field × Counters) Counters
  | [] => .ok total
  | f::fs =>
    match checkedAdd (get total f) (get c f) with
    | none => .error (f,total)
    | some n => stage (put total n f) c fs

def addWork (total c : Counters) := (stage total c order).toOption

def committed (total c : Counters) := (addWork total c).getD total

def InRange (total c : Counters) (fs : List Field) :=
  ∀ f ∈ fs, get total f + get c f < radix

private theorem classify (t c : Counters) (fs : List Field) (nd : fs.Nodup) :
    (InRange t c fs ∧ stage t c fs = .ok (prepared t c fs)) ∨
    ∃ pre f post, fs = pre ++ f::post ∧ InRange t c pre ∧
      radix ≤ get t f + get c f ∧ stage t c fs = .error (f,prepared t c pre) := by
  induction fs generalizing t with
  | nil => exact .inl ⟨by simp [InRange],rfl⟩
  | cons a as ih =>
    obtain ⟨fresh,rest⟩ := List.nodup_cons.mp nd
    by_cases ok : get t a + get c a < radix
    · let next := put t (get t a + get c a) a
      have step : stage t c (a::as) = stage next c as := by
        simp only [stage,checkedAdd,ok,↓reduceIte,next]
      have same (f) (mem : f ∈ as) : get next f = get t f := by
        have ne : f ≠ a := by intro e; exact fresh (e ▸ mem)
        simp only [next,get_put,ne,↓reduceIte]
      rcases ih next rest with ⟨good,done⟩|⟨pre,f,post,eq,good,bad,done⟩
      · left
        refine ⟨?_,step.trans done⟩
        intro f mem
        rcases List.mem_cons.mp mem with rfl|later
        · exact ok
        · rw [← same f later]
          exact good f later
      · have hit : f ∈ as := eq.symm ▸ List.mem_append_right pre (.head post)
        rw [same f hit] at bad
        refine .inr ⟨a::pre,f,post,by rw [eq]; rfl,?_,bad,step.trans done⟩
        intro g mem
        rcases List.mem_cons.mp mem with rfl|later
        · exact ok
        · rw [← same g (by rw [eq]; exact List.mem_append_left _ later)]
          exact good g later
    · refine .inr ⟨[],a,as,rfl,by simp [InRange],by omega,?_⟩
      simp only [stage,checkedAdd,ok,↓reduceIte]
      rfl

theorem addition (t c : Counters) :
    addWork t c = if Fits (plus t c) then some (plus t c) else none := by
  rcases classify t c order (by decide) with ⟨good,done⟩|⟨pre,f,post,eq,_,bad,done⟩
  · have fit : Fits (plus t c) := fun f mem => by rw [get_plus]; exact good f mem
    simp only [addWork,done,fit,↓reduceIte]
    rfl
  · have over : ¬ Fits (plus t c) := by
      intro fit
      have hit : f ∈ order := eq.symm ▸ List.mem_append_right pre (.head post)
      have bound := fit f hit
      rw [get_plus] at bound
      omega
    simp only [addWork,done,over,↓reduceIte]
    rfl

theorem overflow (t c : Counters) (bad : ¬ Fits (plus t c)) :
    addWork t c = none ∧ committed t c = t ∧
    ∃ pre f post, order = pre ++ f::post ∧ InRange t c pre ∧
      radix ≤ get t f + get c f ∧ stage t c order = .error (f,prepared t c pre) := by
  have fail : addWork t c = none := by simp [addition,bad]
  refine ⟨fail,by simp [committed,fail],?_⟩
  rcases classify t c order (by decide) with ⟨good,_⟩|err
  · exact (bad (fun f mem => by rw [get_plus]; exact good f mem)).elim
  · exact err

abbrev Child := Nat × Work

structure State where
  work : Counters
  roots : List Nat
  deriving DecidableEq, Repr

def initial : State := ⟨zero,[]⟩

def append (s : State) (x : Child) : Option State := do
  let c ← fromDeep x.2
  let work ← addWork s.work c
  return ⟨work,s.roots ++ [x.1]⟩

/-- A missing child denotes an error before the work update. In this
loop the caller already owns a root vector with capacity for every frame. -/
def loop (s : State) : List (Option Child) → Option State
  | [] => some s
  | x::xs => (x.bind (append s)).bind fun t => loop t xs

def run := loop initial

def aggregate : List Child → Counters
  | [] => zero
  | x::xs => plus (project x.2) (aggregate xs)

def finish (s : State) (xs : List Child) :=
  State.mk (plus s.work (aggregate xs)) (s.roots ++ xs.map Prod.fst)

def Valid (xs : List Child) := ∀ x ∈ xs, 154 ≤ x.2.leaves

theorem loop_success (s : State) (fit : Fits s.work) (xs : List Child) (z : State) :
    loop s (xs.map some) = some z ↔
      Valid xs ∧ Fits (plus s.work (aggregate xs)) ∧ z = finish s xs := by
  induction xs generalizing s with
  | nil =>
    have hz : plus s.work zero = s.work := rfl
    simp [loop,aggregate,finish,Valid,hz,fit,eq_comm]
  | cons x xs ih =>
    have val : Valid (x::xs) ↔ 154 ≤ x.2.leaves ∧ Valid xs := List.forall_mem_cons
    rw [val,aggregate,← plus_assoc,List.map_cons,loop,Option.bind_some]
    by_cases ok : 154 ≤ x.2.leaves
    · by_cases good : Fits (plus s.work (project x.2))
      · let t : State := ⟨plus s.work (project x.2),s.roots++[x.1]⟩
        have done : append s x = some t := by simp [append,from_deep,ok,addition,good,t]
        rw [done,Option.bind_some,ih t good]
        simp [finish,t,aggregate,plus_assoc,ok]
      · have cannot : ¬ Fits (plus (plus s.work (project x.2)) (aggregate xs)) :=
          fun h => good h.left
        simp [append,from_deep,ok,addition,good,cannot]
    · simp [append,from_deep,ok]

theorem run_exact (xs : List Child) (z : State) :
    run (xs.map some) = some z ↔
      Valid xs ∧ Fits (aggregate xs) ∧ z = ⟨aggregate xs,xs.map Prod.fst⟩ := by
  simpa only [run,finish,initial,zero_plus,List.nil_append] using
    loop_success initial (by decide) xs z

theorem loop_append (s : State) (xs ys : List (Option Child)) :
    loop s (xs ++ ys) = (loop s xs).bind fun t => loop t ys := by
  induction xs generalizing s with
  | nil => rfl
  | cons x xs ih =>
    rw [List.cons_append,loop,loop]
    cases x.bind (append s) with
    | none => rfl
    | some t => exact ih t

theorem prefix_result (xs : List Child) (ys : List (Option Child)) {z : State}
    (ok : run (xs.map some ++ ys) = some z) :
    Valid xs ∧ Fits (aggregate xs) ∧
      run (xs.map some) = some ⟨aggregate xs,xs.map Prod.fst⟩ ∧
      loop ⟨aggregate xs,xs.map Prod.fst⟩ ys = some z := by
  rw [run,loop_append] at ok
  obtain ⟨t,pre,tail⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨valid,fit,rfl⟩ := (run_exact xs t).mp pre
  exact ⟨valid,fit,pre,tail⟩

theorem abort (xs ys : List (Option Child)) (x : Option Child) (s : State)
    (ok : run xs = some s) (err : x.bind (append s) = none) :
    run (xs ++ x::ys) = none := by
  unfold run at *
  rw [loop_append,ok,Option.bind_some,loop,err]
  rfl

private theorem all_some (s : State) (inputs : List (Option Child)) {z : State}
    (ok : loop s inputs = some z) : ∃ xs : List Child, inputs = xs.map some := by
  induction inputs generalizing s with
  | nil => exact ⟨[],rfl⟩
  | cons x xs ih =>
    rw [loop] at ok
    obtain ⟨t,pre,tail⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨c,rfl,_⟩ := Option.bind_eq_some_iff.mp pre
    obtain ⟨cs,rfl⟩ := ih t tail
    exact ⟨c::cs,rfl⟩

theorem run_iff (inputs : List (Option Child)) (z : State) :
    run inputs = some z ↔ ∃ xs : List Child, inputs = xs.map some ∧
      Valid xs ∧ Fits (aggregate xs) ∧ z = ⟨aggregate xs,xs.map Prod.fst⟩ := by
  constructor
  · intro ok
    obtain ⟨xs,rfl⟩ := all_some initial inputs ok
    exact ⟨xs,rfl,(run_exact xs z).mp ok⟩
  · rintro ⟨xs,rfl,ok⟩
    exact (run_exact xs z).mpr ok

/-- Distinguish a failed child, an inconsistent leaf count and a late
overflow. In each case the attempted step produces no new root. -/
theorem step_error (s : State) (x : Option Child) :
    x.bind (append s) = none ↔ x = none ∨
      ∃ t, x = some t ∧ (t.2.leaves < 154 ∨
        (154 ≤ t.2.leaves ∧ ¬ Fits (plus s.work (project t.2)))) := by
  cases x with
  | none => simp
  | some t =>
    by_cases ok : 154 ≤ t.2.leaves
    · simp [append,from_deep,ok,addition,Nat.not_lt.mpr ok]
    · simp [append,from_deep,ok,Nat.lt_of_not_le ok]

private theorem failed_step (s : State) (inputs : List (Option Child))
    (bad : loop s inputs = none) :
    ∃ pre x post t, inputs = pre ++ x::post ∧
      loop s pre = some t ∧ x.bind (append t) = none := by
  induction inputs generalizing s with
  | nil => cases bad
  | cons x xs ih =>
    rw [loop] at bad
    cases step : x.bind (append s) with
    | none => exact ⟨[],x,xs,s,rfl,rfl,step⟩
    | some u =>
      rw [step,Option.bind_some] at bad
      obtain ⟨pre,y,post,t,rfl,good,fail⟩ := ih u bad
      exact ⟨x::pre,y,post,t,rfl,by rw [loop,step,Option.bind_some,good],fail⟩

theorem first_error (inputs : List (Option Child)) :
    run inputs = none ↔
      ∃ xs : List Child, ∃ x post, inputs = xs.map some ++ x::post ∧
        Valid xs ∧ Fits (aggregate xs) ∧
        x.bind (append ⟨aggregate xs,xs.map Prod.fst⟩) = none := by
  constructor
  · intro bad
    obtain ⟨pre,x,post,t,rfl,ok,fail⟩ := failed_step initial inputs bad
    obtain ⟨xs,rfl,valid,fit,rfl⟩ := (run_iff _ _).mp ok
    exact ⟨xs,x,post,rfl,valid,fit,fail⟩
  · rintro ⟨xs,x,post,rfl,valid,fit,fail⟩
    exact abort _ _ _ _ ((run_exact xs _).mpr ⟨valid,fit,rfl⟩) fail

/-- Exact totals for any sequence with no subtraction underflow. The
sum of FRI leaves is stated additively to avoid truncated subtraction. -/
theorem totals (xs : List Child) (ok : Valid xs) :
    let t := aggregate xs
    t.proofBytes = (xs.map (fun x => x.2.bytes)).sum ∧
    t.transcripts = xs.length ∧ t.rowLeaves = 77*xs.length ∧
    t.oracleLeaves = 77*xs.length ∧
    t.friLeaves + 154*xs.length = (xs.map (fun x => x.2.leaves)).sum ∧
    t.parentHashes = (xs.map (fun x => x.2.parents)).sum ∧
    t.airEvaluations = (xs.map (fun x => x.2.evaluations)).sum ∧
    t.terminalDegreeChecks = xs.length := by
  induction xs with
  | nil => simp [aggregate,zero]
  | cons x xs ih =>
    have first := ok x (.head _)
    have recd := ih (fun y mem => ok y (.tail _ mem))
    dsimp only at recd
    simp only [aggregate,project,queries,plus,List.map_cons,List.sum_cons,List.length_cons]
    omega

/-- Bounds derived below from the committed verifier's returned words. -/
def Regular (x : Child) :=
  x.2.bytes ≤ 500084 ∧ x.2.evaluations = 1 ∧ 155 ≤ x.2.leaves ∧
    x.2.leaves + x.2.parents + 10 ≤ 5983

theorem capped (xs : List Child) (regular : ∀ x ∈ xs, Regular x) (f : Field) :
    get (aggregate xs) f ≤ xs.length * 500084 := by
  induction xs with
  | nil => cases f <;> decide
  | cons x xs ih =>
    obtain ⟨size,evs,minLeaves,maxHashes⟩ := regular x (.head _)
    have bound : get (project x.2) f ≤ 500084 := by
      cases f <;> simp only [get,project,queries] <;> omega
    have recd := ih (fun y mem => regular y (.tail _ mem))
    rw [aggregate,get_plus,List.length_cons]
    omega

theorem bounded (xs : List Child) (regular : ∀ x ∈ xs, Regular x)
    (cap : xs.length ≤ maxChildren) : Valid xs ∧ Fits (aggregate xs) := by
  constructor
  · intro x mem
    exact Nat.le_trans (by decide : 154 ≤ 155) (regular x mem).2.2.1
  · intro f _
    have bound := capped xs regular f
    unfold maxChildren at cap
    unfold radix
    omega

theorem run_regular (xs : List Child) (regular : ∀ x ∈ xs, Regular x)
    (cap : xs.length ≤ maxChildren) :
    run (xs.map some) = some ⟨aggregate xs,xs.map Prod.fst⟩ := by
  obtain ⟨valid,fit⟩ := bounded xs regular cap
  exact (run_exact xs _).mpr ⟨valid,fit,rfl⟩

open FieldRealization FixedAirInputs
noncomputable section
variable {σ : Type} (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
  (r : Native.Abi.Relation) (slide : UInt64)

theorem regular_result {root : Nat} {q : VerifierSchedule.Receipt}
    (ok : Implementation.decision v p h a log = some (root,q)) :
    Regular (Codegen.result v p h a log (root,q)) := by
  have hash := (ReportBounds.widths v p h a log ok).2
  rw [Implementation.decision_eq,NoritoScope.decision,CompiledVerifier.decision] at ok
  change ByteVerifier.decideFrame v (StatementVerifier.pub p h)
    (Implementation.request p a) log = some (root,q) at ok
  have accepted : DeepEndToEnd.verifyAttempt (ReportBounds.attempt v p h a log) log = some q := by
    rw [ReportBounds.attempt,ByteVerifier.equivalent,ok]; rfl
  obtain ⟨_,dec,_⟩ := ReportBounds.path accepted
  have n := (QuerySampler.accepted_geometry dec).1
  have size : a.bytes.length ≤ 500084 := (ReturnWidth.wire v _ _ _ ok).2
  simp only [Regular,Codegen.result,VerifierReport.report,ReportBounds.attempt,n] at hash ⊢
  refine ⟨size,True.intro,?_,?_⟩ <;> omega

/-- Read the actual packed child return of the retained ABI interpreter.
The verification closure itself is the typed Rust semantics. -/
def delivered (l : Codegen.Segment) : Option Child :=
  (BundleMachine.execute r slide l (Codegen.closure v p h a log) raw f).bind
    fun z => Codegen.unpack z.1

theorem machine (hs : Link.NativeLoading.placement slide) (l : Codegen.Segment) :
    delivered v p h a log raw f r slide l =
      (Implementation.decision v p h (Codegen.submitted a l) log).map
        (Codegen.result v p h (Codegen.submitted a l) log) := by
  rw [delivered,BundleMachine.result r slide hs,Option.bind_some,← RustLib.body_eq]
  change Codegen.unpack (Codegen.pack raw
    ((RustLib.body v log p h (Codegen.submitted a l)).map
      (Codegen.result v p h (Codegen.submitted a l) log))) = _
  cases b : RustLib.body v log p h (Codegen.submitted a l) with
  | error e => rfl
  | ok pair =>
    obtain ⟨root,q⟩ := pair
    have pass : Implementation.decision v p h (Codegen.submitted a l) log = some (root,q) := by
      rw [← RustLib.body_eq,b];rfl
    exact Codegen.recover raw root _ (ReportBounds.widths _ _ _ _ _ pass).1.rootWidth

variable (x : BundleCall.Input UInt64) (m : ReturnBytes.Memory)

def child : Option Child := do
  let (bytes,l) ← BundleVerify.enter r slide x m
  delivered v p h {a with bytes} log raw f r slide l

theorem child_iff (hs : Link.NativeLoading.placement slide) (t : Child) :
    child v p h a log raw f r slide x m = some t ↔
      ∃ bs l z, BundleVerify.enter r slide x m = some (bs,l) ∧
        Implementation.decision v p h (Codegen.submitted {a with bytes := bs} l) log = some z ∧
        t = Codegen.result v p h (Codegen.submitted {a with bytes := bs} l) log z := by
  unfold child
  cases e : BundleVerify.enter r slide x m with
  | none => simp
  | some pair =>
    obtain ⟨bs,l⟩ := pair
    simp only [bind,Option.bind_some,machine v p h _ log raw f r slide hs]
    rw [Option.map_eq_some_iff]
    constructor
    · rintro ⟨z,ok,rfl⟩
      exact ⟨bs,l,z,rfl,ok,rfl⟩
    · rintro ⟨b,tbl,z,eq,ok,rfl⟩
      cases eq
      exact ⟨z,ok,rfl⟩

theorem child_regular (hs : Link.NativeLoading.placement slide) {t : Child}
    (ok : child v p h a log raw f r slide x m = some t) : Regular t := by
  obtain ⟨bs,l,⟨root,q⟩,_,pass,rfl⟩ := (child_iff v p h a log raw f r slide x m hs t).mp ok
  exact regular_result _ _ _ _ _ pass

theorem child_accepts :
    BundleVerify.verify v p h a log raw f r slide x m = some true ↔
      (child v p h a log raw f r slide x m).isSome = true := by
  unfold BundleVerify.verify child
  cases BundleVerify.enter r slide x m with
  | none => simp
  | some pair =>
    obtain ⟨bs,l⟩ := pair
    simp only [bind,Option.bind_some,BundleMachine.accepts,delivered]
    cases BundleMachine.execute r slide l (Codegen.closure v p h {a with bytes := bs} log) raw f <;>
      simp

theorem child_bytes (hs : Link.NativeLoading.placement slide) {bs l t}
    (sup : BundleVerify.Supplied x m bs l) (ok : child v p h a log raw f r slide x m = some t) :
    t.2.bytes = x.length.toNat ∧ t.2.bytes = bs.length := by
  obtain ⟨bs',l',⟨root,q⟩,ent,_,rfl⟩ := (child_iff v p h a log raw f r slide x m hs t).mp ok
  rw [BundleVerify.read r slide hs sup] at ent
  cases ent
  exact ⟨sup.size.symm,rfl⟩

/-- One verifier call after the batch has prepared its ordinal's public
statement. Each invocation reads the slice and limits from its own memory. -/
structure Invocation where
  p : NoritoProof.Bytes
  h : StatementVerifier.Program
  a : Implementation.Submission
  log : Oracle.Table
  x : BundleCall.Input UInt64
  m : ReturnBytes.Memory

def invoke (i : Invocation) := child v i.p i.h i.a i.log raw f r slide i.x i.m

def calls (is : List Invocation) := run (is.map (invoke v raw f r slide))

theorem calls_exact (hs : Link.NativeLoading.placement slide) (is : List Invocation)
    (cap : is.length ≤ maxChildren) (z : State) :
    calls v raw f r slide is = some z ↔
      ∃ xs : List Child, is.map (invoke v raw f r slide) = xs.map some ∧
        z = ⟨aggregate xs,xs.map Prod.fst⟩ := by
  constructor
  · intro ok
    obtain ⟨xs,same,_,_,done⟩ := (run_iff _ _).mp ok
    exact ⟨xs,same,done⟩
  · rintro ⟨xs,same,rfl⟩
    rw [calls,same]
    have len := congrArg List.length same
    simp only [List.length_map] at len
    apply run_regular xs _ (len ▸ cap)
    intro y mem
    have hit : some y ∈ is.map (invoke v raw f r slide) := by
      rw [same]; exact List.mem_map.mpr ⟨y,mem,rfl⟩
    obtain ⟨i,_,pass⟩ := List.mem_map.mp hit
    exact child_regular v i.p i.h i.a i.log raw f r slide i.x i.m hs pass

private theorem sequence_iff (is : List Invocation) :
    (∃ xs : List Child, is.map (invoke v raw f r slide) = xs.map some) ↔
      ∀ i ∈ is, (invoke v raw f r slide i).isSome = true := by
  constructor
  · rintro ⟨xs,same⟩ i mem
    have hit : invoke v raw f r slide i ∈ is.map (invoke v raw f r slide) :=
      List.mem_map.mpr ⟨i,mem,rfl⟩
    rw [same] at hit
    obtain ⟨_,_,ok⟩ := List.mem_map.mp hit
    rw [← ok]; rfl
  · induction is with
    | nil => exact fun _ => ⟨[],rfl⟩
    | cons i is ih =>
      intro ok
      obtain ⟨y,pass⟩ := Option.isSome_iff_exists.mp (ok i (.head _))
      obtain ⟨xs,same⟩ := ih (fun j mem => ok j (.tail _ mem))
      exact ⟨y::xs,by rw [List.map_cons,pass,same];rfl⟩

/-- With the public-transfer cap enforced, checked arithmetic cannot
reject a list of accepted frames. This covers either compiled caller,
conditional on reaching each frame with the stated arguments. -/
theorem calls_iff (hs : Link.NativeLoading.placement slide) (is : List Invocation)
    (cap : is.length ≤ maxChildren) :
    (calls v raw f r slide is).isSome = true ↔
      ∀ i ∈ is, BundleVerify.verify v i.p i.h i.a i.log raw f r slide i.x i.m = some true := by
  simp only [child_accepts]
  change _ ↔ ∀ i ∈ is, (invoke v raw f r slide i).isSome = true
  rw [← sequence_iff v raw f r slide is,Option.isSome_iff_exists]
  constructor
  · rintro ⟨z,ok⟩
    obtain ⟨xs,same,_⟩ := (calls_exact v raw f r slide hs is cap z).mp ok
    exact ⟨xs,same⟩
  · rintro ⟨xs,same⟩
    exact ⟨_,(calls_exact v raw f r slide hs is cap _).mpr ⟨xs,same,rfl⟩⟩

/-- Successful entry and a disjoint input slice recover the exact
proof bytes charged to this frame, without assuming their contents. -/
theorem captured_bytes (hs : Link.NativeLoading.placement slide)
    (above : 0x12008 ≤ x.bytes.toNat) {t}
    (ok : child v p h a log raw f r slide x m = some t) :
    t.2.bytes = x.length.toNat ∧ ∃ bs, ReturnBytes.Has m x.bytes.toNat bs ∧
      bs.length = t.2.bytes := by
  obtain ⟨bs,l,_,entered,_⟩ := (child_iff v p h a log raw f r slide x m hs t).mp ok
  have sup := BundleCapture.captured r slide hs above entered
  have size := child_bytes v p h a log raw f r slide x m hs sup ok
  exact ⟨size.1,bs,sup.proof,size.2.symm⟩

private theorem counts (hs : Link.NativeLoading.placement slide)
    (is : List Invocation) (xs : List Child)
    (above : ∀ i ∈ is, 0x12008 ≤ i.x.bytes.toNat)
    (same : is.map (invoke v raw f r slide) = xs.map some) :
    xs.length = is.length ∧
    (xs.map (fun x => x.2.bytes)).sum = (is.map (fun i => i.x.length.toNat)).sum ∧
    (xs.map (fun x => x.2.evaluations)).sum = is.length ∧
    155*is.length ≤ (xs.map (fun x => x.2.leaves)).sum ∧
    (xs.map (fun x => x.2.leaves)).sum + (xs.map (fun x => x.2.parents)).sum ≤
      5973*is.length := by
  induction is generalizing xs with
  | nil => cases xs <;> simp_all
  | cons i is ih =>
    cases xs with
    | nil => cases same
    | cons t xs =>
      obtain ⟨first,rest⟩ := List.cons.inj same
      have fact := captured_bytes v i.p i.h i.a i.log raw f r slide i.x i.m hs
        (above i (.head _)) first
      obtain ⟨_,evs,leaves,hashes⟩ :=
        child_regular v i.p i.h i.a i.log raw f r slide i.x i.m hs first
      have step := ih xs (fun j mem => above j (.tail _ mem)) rest
      simp only [List.map_cons,List.sum_cons,List.length_cons]
      omega

/-- Sum the original payload lengths in order. Each accepted child pays
one AIR evaluation and at least one terminal leaf. The Merkle bound
excludes the ten non-tree hashes in the child's reported hash count. -/
theorem calls_totals (hs : Link.NativeLoading.placement slide)
    (is : List Invocation) (above : ∀ i ∈ is, 0x12008 ≤ i.x.bytes.toNat)
    {z : State} (ok : calls v raw f r slide is = some z) :
    z.roots.length = is.length ∧
    z.work.proofBytes = (is.map (fun i => i.x.length.toNat)).sum ∧
    z.work.transcripts = is.length ∧ z.work.rowLeaves = 77*is.length ∧
    z.work.oracleLeaves = 77*is.length ∧ is.length ≤ z.work.friLeaves ∧
    z.work.rowLeaves + z.work.oracleLeaves + z.work.friLeaves + z.work.parentHashes ≤
      5973*is.length ∧
    z.work.airEvaluations = is.length ∧ z.work.terminalDegreeChecks = is.length := by
  obtain ⟨xs,same,valid,_,rfl⟩ := (run_iff _ _).mp ok
  have facts := counts v raw f r slide hs is xs above same
  have work := totals xs valid
  dsimp only at work
  simp only [List.length_map]
  omega

end
end Fastpq.Security.BundleWork
