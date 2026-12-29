import FastpqLocalRecords
import FastpqHeapGrants

/-! Initialize the prefix bytes and local headers for a specific
submission. The later install of the 39 proof records, the register
saves and report copy preserve the local drop inputs. -/
namespace Fastpq.Security.LocalFrame
open LocalRecords
open BodyArguments (boundSP closureSP decodedSP entrySP proofSlot resultSlot)
open PaymentDecision (Frame after)
open ReturnBytes (Memory)
open HeapPlan (Address)
open HeapBridge (dst Placed)
open HeapGrants (Safe)
open FieldRealization FixedAirInputs
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

def encoded (p : NoritoProof.Bytes) (u : Implementation.Submission) :=
  StatementBinding.absorbed p u.source.encoded

def make (c : Frame) (x : Blocks) (bs : NoritoProof.Bytes) :=
  {c with memory := put (ReportMemory.overlay c.memory x.encoded bs) x bs.length}

def Access (c : Frame) :=
  ReturnBytes.Access c.rights (boundSP+8600) (boundSP+8672) resultSlot

variable {x : Blocks} {n : Nat} {a : Address} {d : ProofArrays.DeepProof}

theorem parent (ok : Safe (records x n (dst a d))) :
    ReturnBytes.Apart x.arc 448 (a 8) 240 ∧ entrySP ≤ a 8 := by
  let r : DecodedHeap.Request := ⟨ReturnCleanup.arcSlot,8,1,⟨x.arc,448,448⟩⟩
  have mem : r ∈ locals x n := .tail _ (.tail _ (.tail _ (.tail _ (.head _))))
  unfold records at ok
  exact ⟨ok.cross r mem _ (HeapStack.parent_mem a d) (show 0 < 448 by decide) (show 0 < 240 by decide),
    ok.right.1 _ (HeapStack.parent_mem a d) (show 0 < 240 by decide)⟩

theorem untouched (fit : Fits x n) (ok : Safe (records x n (dst a d))) (m : Memory) :
    Same x m (PaymentHeap.install m a d) := by
  intro i hit
  apply PaymentHeap.other
  intro q mem inside
  have loc := HeapStack.location a d q mem i inside
  obtain ⟨sep,high⟩ := parent ok
  have first : boundSP+8600 ≤ proofSlot := by decide
  have mid : closureSP ≤ proofSlot := by decide
  have top : proofSlot+1096 ≤ entrySP := by decide
  have arc := fit.arc.1
  unfold Area at hit
  unfold ReturnBytes.Apart at sep
  omega

theorem prepared (fit : Fits x n) (k : ReportExit.Context) (m : Memory) :
    Same x m (ReportExit.prepare k m) := by
  intro i hit
  have save (p : Nat) (ws : List Nat) (b : Memory)
      (away : (boundSP+8600 ≤ p ∧ p+8*ws.length ≤ decodedSP) ∨
        (closureSP-32 ≤ p ∧ p+8*ws.length ≤ entrySP)) :
      ReportMemory.overlay b p (DecoderRefinement.bytesOf ws) i = b i := by
    unfold ReportMemory.overlay
    rw [ReturnBytes.width]
    have lo : boundSP+8600 ≤ closureSP-32 := by decide
    have hi : decodedSP ≤ entrySP := by decide
    have arc := fit.arc.1
    unfold Area at hit
    split
    · omega
    · rfl
  unfold ReportExit.prepare
  repeat' first | rfl | rw [save] | simp only [ReportExit.registers,
    ReportExit.arguments,List.length_cons,List.length_nil] | decide

theorem outside (fit : Fits x n) (i : Nat) (hit : Area x i) :
    (i < boundSP+8600 ∨ boundSP+8776 ≤ i) ∧ (i < resultSlot ∨ resultSlot+112 ≤ i) := by
  have low : boundSP+8776 ≤ decodedSP := by decide
  have mid : closureSP ≤ resultSlot := by decide
  have top : resultSlot+112 ≤ entrySP := by decide
  have span : decodedSP ≤ closureSP := by decide
  have arc := fit.arc.1
  unfold Area at hit
  omega

theorem copied (fit : Fits x n) (c : Frame) (access : Access c) {t m}
    (ok : after c t = some m) : Same x c.memory m := by
  intro i hit
  have keep := prepared fit c.context c.memory i hit
  have off := outside fit i hit
  have eq := ReportMemory.unchanged c.rights (ReportExit.prepare c.context c.memory)
    boundSP resultSlot t.1 t.2 (by decide) access i off.1 off.2
  unfold after at ok
  rw [ok,Option.map_some] at eq
  exact (Option.some.inj eq).trans keep

variable (p : NoritoProof.Bytes) (u : Implementation.Submission) (c : Frame)

theorem available (fit : Fits x (encoded p u).length)
    (ok : Safe (records x (encoded p u).length (dst a d))) (access : Access c)
    (wire : NoritoScope.decode u.env (Implementation.wire p u) = some d)
    {m t} (done : after (PaymentHeap.construct p u (make c x (encoded p u)) a) t = some m) :
    Holds x (encoded p u).length m := by
  refine holds_of_same ?_ (copied fit (PaymentHeap.construct p u (make c x (encoded p u)) a) access done)
  simp only [PaymentHeap.construct,wire]
  exact holds_of_same (initialized (ReportMemory.overlay c.memory x.encoded (encoded p u)) _ _ fit) (untouched fit ok _)

theorem report (v : Verifier.Profile Base Extension) (h : StatementVerifier.Program)
    (log : Oracle.Table) {t} (access : Access c)
    (ok : (Implementation.decision v p h u log).map (Codegen.result v p h u log) = some t) :
    ∃ m, after c t = some m := by
  obtain ⟨⟨root,q⟩,receipt,rfl⟩ := Option.map_eq_some_iff.mp ok
  have fit := (ReportBounds.widths v p h u log receipt).1
  let w := (Codegen.result v p h u log (root,q)).2
  obtain ⟨m,done,_⟩ := ReportExit.internal (ReportExit.prepared c.context c.memory)
    c.rights root w access fit.rootWidth fit.counters
  exact ⟨m,done⟩

end
end Fastpq.Security.LocalFrame
