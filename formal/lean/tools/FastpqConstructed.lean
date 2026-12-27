import FastpqLocalLayout
import FastpqLocalReceipt
import FastpqPlanEntry

/-! Supply a concrete frame and allocation layout for every successful
decision. Only the caller's report area and verifier stack get exclusive
copy rights. These addresses witness feasibility of the memory model. -/
namespace Fastpq.Security.Constructed
open FieldRealization FixedAirInputs
open LocalLayout (blocks address)
open LocalReceipt (frame owner views)
open BodyArguments (boundSP entrySP resultSlot)
open NoritoProof (Bytes digits)
open DecoderRefinement (writeLE)
open PaymentDecision (Frame)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

def rights : ReturnBytes.Rights := fun i =>
  if boundSP ≤ i ∧ i < entrySP+112 then .exclusive else .unmapped

def caller (c : Frame) : Frame :=
  {c with rights := rights, context := {c.context with out := entrySP.toUInt64}}

theorem access (c : Frame) : LocalFrame.Access (caller c) := by
  have r (p n : Nat) (lo : boundSP ≤ p) (hi : p+n ≤ entrySP+112) :
      ReturnBytes.Writable rights p n ∧ ReturnBytes.Readable rights p n := by
    have ex (i : Fin n) : rights (p+i.val) = .exclusive := by
      simp only [rights,show boundSP ≤ p+i.val ∧ p+i.val < entrySP+112 by omega,and_self,↓reduceIte]
    exact ⟨ex,fun i => by rw [ex]; intro contra; cases contra⟩
  exact ⟨by decide,by decide,by decide,
    (r _ _ (by decide) (by decide)).2,(r _ _ (by decide) (by decide)).2,
    (r _ _ (by decide) (by decide)).1,(r _ _ (by decide) (by decide)).1⟩

theorem output (c : Frame) : ReportExit.outside (caller c).context.out.toNat := by
  change ReportExit.outside entrySP
  decide

private theorem width (n x : Nat) : (writeLE n x).length = n := by
  induction n generalizing x <;> simp [writeLE, *]

private theorem budget (k n : Nat) : (digits k n).length ≤ k := by
  induction k generalizing n with
  | zero => exact Nat.le_refl _
  | succ k ih =>
    rw [digits]
    split
    · simp
    · rw [List.length_cons]
      exact Nat.succ_le_succ (ih _)

theorem size (p ctx : Bytes) (small : p.length < 2^60) (limit : ctx.length ≤ 256*1024) :
    0 < (StatementBinding.absorbed p ctx).length ∧
      (StatementBinding.absorbed p ctx).length < 2^63 := by
  have fieldSize (b : Bytes) : (StatementBinding.field (StatementBinding.vector b)).length ≤
      2*b.length+17 := by
    have len : (StatementBinding.vector b).length = 8+b.length := by
      rw [StatementBinding.vector,List.length_append,width]
    rw [StatementBinding.field,List.length_append,len]
    have digitsFit := budget (8+b.length+1) (8+b.length)
    omega
  have header (b : Bytes) : (StatementBinding.header StatementBinding.prefixSchema b).length = 40 := by
    simp only [StatementBinding.header,List.length_append,width]
    rfl
  have fixed : (StatementBinding.field (writeLE 2 1)).length +
      (StatementBinding.field (StatementBinding.vector
        "iroha-privacy-exact12-v1".toUTF8.data.toList)).length +
      (StatementBinding.field (StatementBinding.vector
        "fips202-atomic-whole-tape-transcript-v1".toUTF8.data.toList)).length < 128 := by decide
  have a := fieldSize p
  have b := fieldSize ctx
  simp only [StatementBinding.absorbed,StatementBinding.frame,List.length_append,header,
    StatementBinding.preamble]
  omega

variable (p : Bytes) (u : Implementation.Submission) (c : Frame)
  (v : Verifier.Profile Base Extension) (h : StatementVerifier.Program) (log : Oracle.Table)

theorem bound {t}
    (ok : (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t) :
    u.source.encoded.length ≤ 256*1024 := by
  rw [Implementation.decision_eq] at ok
  obtain ⟨_,run,_⟩ := Option.map_eq_some_iff.mp ok
  obtain ⟨_,read,_⟩ := Option.bind_eq_some_iff.mp run
  unfold NoritoScope.read at read
  split at read
  · rename_i test
    have env := ((VerifierPolicy.admission (by decide : 32 ≤ 64) _ _ _).mp test).2.1
    have lim := (StatementVerifier.envelope u.source).mp env
    exact (StatementBinding.context_bound _ _ lim.2.1 lim.2.2.2).2
  · cases read

theorem setup (small : p.length < 2^60) {t}
    (ok : (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t) :
    ∃ d, LocalReceipt.Setup p u (caller c) blocks address d ∧ d.rowRoot = t.1 := by
  obtain ⟨d,wire,valid,root⟩ := LocalReceipt.decoded _ _ _ _ _ ok
  obtain ⟨fit,safe,placed⟩ := LocalLayout.layout valid (size p _ small (bound _ _ _ _ _ ok))
  exact ⟨d,⟨fit,safe,placed,access c,output c,wire⟩,root⟩

theorem returned (small : p.length < 2^60) {t}
    (ok : (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t) :
    ∃ d, NoritoScope.decode u.env (Implementation.wire p u) = some d ∧
      HeapReceipt.Ready p u (frame p u (caller c) blocks) address (owner p u blocks address d) ∧
      HeapReceipt.run p u (frame p u (caller c) blocks) address (owner p u blocks address d)
        v h log = some (views p u blocks address d,t) := by
  obtain ⟨d,start,_⟩ := setup _ _ c _ _ _ small ok
  exact ⟨d,start.wire,LocalReceipt.ready _ _ _ _ _ _ start,
    LocalReceipt.complete _ _ _ _ _ _ _ _ _ start ok⟩

end
end Fastpq.Security.Constructed
