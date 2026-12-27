import Fastpq.Security.StatementBinding
import Fastpq.Security.CompiledVerifier

/-! Install the sealed statement in the verifier. The prefix and the
arithmetic inputs are computed from one source. The fixed hash program
and equations are shared by every submission. The framing owner provides
the frozen profile descriptor, and the enclosing caller provides its
authenticated context. Neither depends on the decoded child proof. -/

-- Rust: crates/fastpq_prover/src/backend/deep_relation.rs::trait DeepRelation:
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::impl<R: DeepRelation> SemanticAir for SealedView<'_, R>
-- Rust: crates/fastpq_prover/src/backend/compact_axt_batch.rs::impl FixedAir for AxtTransferSegmentAir
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::impl FixedAir for ExecutionEffectSegmentAir
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::impl FixedAir for CompactTransferAir
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn new(statement: &PublicStatement,
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn evaluate_at<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn new(statement: &PublicStatement)
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn evaluate_fixed<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn residues<
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn for_relation(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn preflight_relation(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(

namespace Fastpq.Security.StatementVerifier
open Lean.Grind SmtFixedRows FieldRealization FixedAirInputs FixedColumnGeometry VerifierSchedule
open StatementBinding (Source label)
open NoritoProof (Bytes)
attribute [local instance] Semiring.natCast
noncomputable section

/-- The arithmetic constructor checks all six digest markers. The bound
statement encodes precisely the same updates and roots that pass this test. -/
def prepare (identity : Bytes) (s : Statement) (caller : Option Bytes) : Option Source :=
  (construct s).map fun fixed => ⟨identity,fixed,caller⟩

theorem prepared (identity : Bytes) (s : Statement) (caller : Option Bytes) (src : Source) :
    prepare identity s caller = some src ↔
      src.identity = identity ∧ src.fixed.statement = s ∧ src.caller = caller := by
  constructor
  · intro h
    obtain ⟨a,ok,rfl⟩ := Option.map_eq_some_iff.mp h
    exact ⟨rfl,roots_bound ok,rfl⟩
  · rcases src with ⟨id,⟨t,ok⟩,ctx⟩
    rintro ⟨rfl,rfl,rfl⟩
    simp [prepare,construct,ok]

/-- The outer wrapper supplies its identity. The inner arithmetic owner
retains exactly the same statement, geometry and constraint count. -/
def relation (s : Source) : VerifierPolicy.Relation :=
  let schema : VerifierPolicy.Schema := ⟨65536,342,923⟩
  ⟨schema,schema,s.identity,s.payload,s.payload⟩

theorem envelope (s : Source) :
    VerifierPolicy.envelope (relation s) = true ↔
    0 < s.identity.length ∧ s.identity.length ≤ 256 ∧
    0 < s.payload.length ∧ s.payload.length ≤ 240*1024 := by
  simp [VerifierPolicy.envelope,relation]

/-- Fixed hash ledger, independent of the public inputs and every proof. -/
structure Program where
  count : Nat
  code : AirEvaluator.Program count
  quadratic : QuadraticLedger.maxDegree code = 2
  equations : HashLedger.Equations count

/-- The verifier receives the actual coefficient vector from the
transcript. The static AIR data carry no preselected coefficient values. -/
def data (h : Program) (s : Checked) : PublicData Extension :=
  ⟨h.count,h.code,h.quadratic,h.equations,s,fun _ => 0⟩

/-- Totalize the game's index outside the image of sealed requests.
Lookup at any request, including a rejected one, uses the first branch. -/
private def unused : Checked :=
  let d : Digest := fun _ => 0x01000000
  ⟨⟨⟨d,d⟩,fun _ => ⟨d,d,0⟩⟩,by decide⟩

def pub (p : Bytes) (h : Program) (n : Nat) : PublicData Extension := by
  classical
  exact data h (if e : ∃ s, label p s = n then e.choose.fixed else unused)

theorem lookup (p : Bytes) (h : Program) (s : Source) :
    pub p h (label p s) = data h s.fixed := by
  have hit : ∃ t, label p t = label p s := ⟨s,rfl⟩
  rw [pub,dif_pos hit,StatementBinding.label_eq.mp hit.choose_spec]

/-- The sparse writes in CompactSmtFixedColumns, indexed in the ordered
704-row table. The default is unreachable by rows_from_writes. -/
def writes (s : Statement) (i : Fin 704) (j : Fin 49) : Base :=
  ((observed s (SparsePublicTable.position i.val) j.val).map (fun n => (n : Base))).getD 0

theorem written (s : Checked) : writes s.statement = rows Base s := by
  funext i j
  rw [writes,rows_from_writes Base s]
  rfl

variable (v : Verifier.Profile Base Extension) (p : Bytes) (h : Program)

def inputs (s : Statement) (x : Extension) :=
  verifier ((SparsePublicTable.profileRows (writes s)).map (SparsePublicTable.Row.map v.m)) x

/-- Derive the public root constants, all 704×49 sparse writes, and
the full 41-column reconstruction at each of the two evaluation points. -/
theorem projection (s : Source) :
    let d := pub p h (label p s)
    d.statement = s.fixed.statement.roots ∧ d.fixedRows (B := Base) = writes s.fixed.statement ∧
    d.checker v.m = inputs v s.fixed.statement ∧ d.ledger = HashLedger.compile h.code h.equations := by
  rw [lookup,written]
  refine ⟨rfl,rfl,?_,rfl⟩
  unfold inputs
  rw [written]
  rfl

/-- A submission has one public source. The model takes no independently
chosen context label, outer statement, reference statement or AIR table. -/
structure Submission where
  source : Source
  bytes : Bytes
  policy : VerifierPolicy.Limits
  registers : ProofArrays.Registers
  scheduler : TraceCalls.Scheduler
  charge : Nat
  remaining : Nat

def request (a : Submission) : ByteVerifier.Request :=
  ⟨a.bytes,relation a.source,a.policy,label p a.source,
    a.registers,a.scheduler,a.charge,a.remaining⟩

/-- The segment policy is checked before the transcript is constructed.
No successfully decoded request needs a further context-size hypothesis. -/
theorem context_limit (a : Submission) {d : ProofArrays.DeepProof}
    (ok : ByteVerifier.read (request p a) = some d) :
    0 < a.source.encoded.length ∧ a.source.encoded.length ≤ 256*1024 := by
  have accepted := ((ByteVerifier.canonical _ _).mp ok).1
  have checks := (Bool.and_eq_true_iff.mp accepted).1
  have valid := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp checks).1).2
  have limits := (envelope a.source).mp valid
  exact StatementBinding.context_bound _ _ limits.2.1 limits.2.2.2

theorem context (a : Submission) (log : Oracle.Table) :
    (ByteVerifier.attempt v (pub p h) (request p a) log).context =
      StatementBinding.name (StatementBinding.absorbed p a.source.encoded) :=
  CompiledVerifier.context _ _ _ _

/-- Equal contexts on any two work labels, even with unrelated child
frames and logs, select the same immutable statement and caller bytes. -/
theorem same_source (a b : Submission) (x y : Oracle.Table) :
    (ByteVerifier.attempt v (pub p h) (request p a) x).context =
      (ByteVerifier.attempt v (pub p h) (request p b) y).context ↔ a.source = b.source := by
  rw [CompiledVerifier.context,CompiledVerifier.context]
  exact StatementBinding.label_eq (p := p)

/-- The OOD arithmetic checks exactly the two submitted openings with
the public values from the sealed relation. The 923 mixture coefficients
come from the challenge tape and never from a field of the submission. -/
theorem ood (a : Submission) (d : ProofArrays.DeepProof) (complete : Bool)
    (alpha : VerifierSchedule.Vector) (point : Fp4) :
    (VerifierTrace.owners v (pub p h) (ByteVerifier.load (request p a) d) complete).ood alpha point =
    let weights := alpha.map (Tapes.fp4 v.g)
    let z := Tapes.fp4 v.g point
    let s := a.source.fixed.statement
    let residues := AirEvaluator.residues (HashLedger.compile h.code h.equations) s.roots
      (inputs v s z) d.ood.current d.ood.next
    if weights.length = 923 then
      let numerator := (residues.zip weights).foldl (fun sum pair => sum + pair.1 * pair.2) 0
      let t := z^65536
      decide (numerator = (t - 1) * (d.ood.quotient.1 + t * d.ood.quotient.2))
    else false := by
  change DeepOOD.ood v.m (pub p h (label p a.source)) v.g d.ood alpha point = _
  obtain ⟨roots,_,fixed,ledger⟩ := projection v p h a.source
  simp only [DeepOOD.ood,roots,fixed,ledger,AirEvaluator.residues_length,if_true] <;> rfl

/-- Falsity here concerns the pointwise AIR on the given public roots
and sparse writes. No transcript labels appear in this predicate. -/
def Satisfiable (s : Statement) :=
  ∃ r : Extension → Fin 301 → Extension,
    (∀ x : Base, ∀ i, ∃ b, v.m.apply b = r (v.m.apply x) i) ∧
    ∀ x : Base, x^65536 = 1 →
      ∀ y ∈ AirEvaluator.residues (HashLedger.compile h.code h.equations) s.roots
          (inputs v s (v.m.apply x)) (r (v.m.apply x))
          (r (v.m.apply (rotation : Base)*v.m.apply x)), y = 0

theorem predicate (s : Source) :
    Compiled.Satisfiable v.m (pub p h (label p s)) ↔ Satisfiable v h s.fixed.statement := by
  obtain ⟨roots,_,fixed,ledger⟩ := projection v p h s
  simp only [Compiled.Satisfiable,CandidateWidth.slotsAt,roots,fixed,ledger,Satisfiable] <;> rfl

theorem classical_win {σ : Type} (callback : VerifierReport.Event → σ)
    (submit : Nat → Oracle.Table → Submission) (w : Nat) (table : Oracle.Table) :
    ReceiptGame.wins v (DeepWire.keys FrameBinding.labels) DeepPayload.decoders (pub p h)
      (ByteVerifier.host v (pub p h) fun i t => request p (submit i t)) w table ↔
    let a := submit w table
    let r := request p a
    let calls := ByteVerifier.calls v (pub p h) r table
    ¬ Satisfiable v h a.source.fixed.statement ∧
      (CompiledVerifier.verifyCommitted v (pub p h) r calls callback).1.isSome := by
  rw [CompiledVerifier.classical_win _ _ callback]
  exact and_congr (not_congr (predicate v p h _)) Iff.rfl

theorem quantum_event {σ : Type} (callback : VerifierReport.Event → σ)
    (submit : Nat → Submission) (logs : Nat → Purified.Log alphabet) (w : Nat) :
    Purified.event v (VerifierLog.candidates (pub p h) fun i =>
      ByteVerifier.attempt v (pub p h) (request p (submit i)) (logs i).calls) logs w = true ↔
    ¬ Satisfiable v h (submit w).source.fixed.statement ∧
      (CompiledVerifier.verifyCommitted v (pub p h) (request p (submit w))
        (logs w).calls callback).1.isSome := by
  rw [CompiledVerifier.quantum_event _ _ callback (fun i => request p (submit i))]
  exact and_congr (not_congr (predicate v p h _)) Iff.rfl

end
end Fastpq.Security.StatementVerifier
