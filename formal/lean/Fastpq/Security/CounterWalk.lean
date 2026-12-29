import Fastpq.Security.CounterWork

/-! The check_chains closure and the counter schedule of an accepted walk.
The schedule supplies the data dependencies between the machine blocks.
The bound on every intermediate sum follows from the final receipt. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.CounterWalk
open CounterExecution CounterWork FieldRealization FixedAirInputs VerifierSchedule
open QueryPaths (Frame Samples)
open ReportMachine (State setReg store)
set_option maxRecDepth 16384
set_option maxHeartbeats 4000000

/-- Stack offsets are relative to the adjusted SP. Translate the three
negative FP offsets after establishing FP = SP+0x50. -/
def forwardStep (s : State) (i : Nat) : Option State := do
  let w ← CounterMachine.fetch CounterImage.forward i
  match w with
  | 0xd10083a2 | 0x3c9e03a0 | 0x3c9f03a0 =>
    guard (s.regs 29 == .ptr .stack 0x50)
    let op : ReportCode.Op := if w == 0xd10083a2 then .plus 2 31 0x30
      else .strQ 0 31 (if w == 0x3c9e03a0 then 0x30 else 0x40)
    ReportMachine.instruction s op
  | _ => ReportMachine.instruction s (← CounterMachine.code CounterImage.forward i)

/-- A normal call to walk_chains preserves the saved FP/LR pair. -/
def forward (u v w z a b c fp lr : Nat) : Option State := do
  let fetch := CounterMachine.fetch CounterImage.forward
  guard ([0,1,20,21,22].mapM fetch == some
    [0xd10183ff,0xa9057bfd,0xa9457bfd,0x910183ff,0xd65f03c0])
  let proof := fun m i n => store m .proof i (.num n)
  let src := proof (proof (proof (proof blank 0 u) 8 v) 16 w) 24 z
  let m := put (put (put src 0x60 c) 0x50 fp) 0x58 lr
  let s := setReg (setReg (setReg (start m) 2 (.ptr .proof 0)) 6 (.num a)) 7 (.num b)
  let out ← (List.range' 2 17).foldlM forwardStep s
  guard (CounterMachine.code CounterImage.forward 19 == some (.call CounterImage.spills.base))
  return out

theorem forwarded (u v w z a b c fp lr : Nat) :
    (forward u v w z a b c fp lr).map (fun s =>
      (s.regs 8,s.regs 2,[0,8,24,32,40,48,56,64,72,80,88].map (read s))) =
    some (.ptr .result 0,.ptr .stack 48,[.num c,.ptr .stack 24,.num b,.num c,.num a,
      .num u,.num v,.num w,.num z,.num fp,.num lr]) := by rfl

noncomputable section

def run (pad : UInt64) : List (Frame Extension) → Samples Extension → Counts → Option Counts
  | [],_,c => some c
  | r::rs,known,c => do
    let f ← edges (ReturnWidth.scan r.width r.indices known) c
    let p ← planned pad r.width.log2 r.indices
    let t ← addRound f r.indices.length p
    run pad rs (QueryPaths.advance r.toRound r.indices (QueryPaths.expand r known)) t

theorem run_eq (pad : UInt64) (rs : List (Frame Extension)) (known : Samples Extension) (c : Counts)
    (folds : c.checks+ReturnWidth.checks rs known < 2^64)
    (leaf : c.leaves+(VerifierReport.tally known.length rs).2.1 < 2^64)
    (parent : c.parents+(VerifierReport.tally known.length rs).2.2 < 2^64) :
    run pad rs known c = some ⟨c.checks+ReturnWidth.checks rs known,
      c.leaves+(VerifierReport.tally known.length rs).2.1,
      c.parents+(VerifierReport.tally known.length rs).2.2⟩ := by
  induction rs generalizing known c with
  | nil => rfl
  | cons r rs ih =>
    simp only [ReturnWidth.checks,VerifierReport.tally] at folds leaf parent ⊢
    rw [run,edges_eq _ _ (by omega)]
    simp only [bind,Option.bind_some,planned_eq]
    rw [round_eq _ _ _ (by dsimp; omega) (by dsimp; omega)]
    simp only [Option.bind_some]
    rw [ih _ _ (by dsimp; omega)
      (by simpa only [QueryPaths.advance,List.length_map,Nat.add_assoc] using leaf)
      (by simpa only [QueryPaths.advance,List.length_map,Nat.add_assoc] using parent)]
    simp only [QueryPaths.advance,List.length_map,Nat.add_assoc]

def computed (pad : UInt64) (s : VerifierLog.Attempt Extension) (q : Receipt) :
    Option (Tuple × Tuple) := do
  let u ← authenticate pad q.queries
  let (_,_,_,.num f,.num l,.num p) ← startWalk | none
  let c ← run pad s.chain.frames (q.queries.map fun i => (i,s.chain.valueAt i)) ⟨f,l,p⟩
  let result ← finishWalk pad c
  return (u,result)

def outputs (pad : UInt64) (t : ReportMachine.Args) :=
  (tuple pad [t.firstLeaves,t.firstParents],tuple pad [t.folds,t.friLeaves,t.friParents])

theorem counted (pad : UInt64) (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
    (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
    {row : Nat} {q : Receipt} (ok : Implementation.decision v p h a log = some (row,q)) :
    computed pad (ReportBounds.attempt v p h a log) q =
      some (outputs pad (ReportVerifier.input v p h a log row q)) := by
  have sizes := (ReportBounds.widths v p h a log ok).1.inputs
  simp only [ReturnWidth.parameters,List.forall_mem_cons] at sizes
  obtain ⟨_,_,hl,hp,hf,hfl,hfp,_⟩ := sizes
  rw [Implementation.decision_eq,NoritoScope.decision,CompiledVerifier.decision] at ok
  change ByteVerifier.decideFrame v (StatementVerifier.pub p h) (Implementation.request p a) log =
    some (row,q) at ok
  have chk : DeepEndToEnd.verifyAttempt (ReportBounds.attempt v p h a log) log = some q := by
    rw [ReportBounds.attempt,ByteVerifier.equivalent,ok]
    rfl
  obtain ⟨_,query,walk⟩ := ReportBounds.path chk
  have count := (QuerySampler.accepted_geometry query).1
  simp only [QueryPaths.verifyQ77,query,Bool.and_eq_true,decide_eq_true_eq] at walk
  have eq := (ReturnWidth.tally_bound walk.2 (by simp [count])).1
  rw [List.length_map] at eq
  rw [computed,authenticated pad _ hl hp]
  simp only [bind,Option.bind_some,zeroed]
  rw [run_eq _ _ _ _ (by simpa only [Nat.zero_add,eq] using hf)
    (by simpa only [Nat.zero_add,List.length_map] using hfl)
    (by simpa only [Nat.zero_add,List.length_map] using hfp)]
  simp only [eq,List.length_map,Nat.zero_add,Option.bind_some,triple_trace]
  rfl

end
end Fastpq.Security.CounterWalk
