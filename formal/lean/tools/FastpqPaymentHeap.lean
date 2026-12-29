import FastpqHeapBridge
import FastpqPaymentDecision

/-! Populate the returned payment's retained Vec headers from its own
wire decode. Non-header locations come from the verifier at return.
The proof checks that the save areas, result copies and earlier drops
preserve every byte read by the final destructor. -/
namespace Fastpq.Security.PaymentHeap
open HeapBridge
open HeapPlan (Address)
open PaymentDecision (Frame Valid result after)
open BodyArguments (entrySP wrapperSP closureSP decodedSP boundSP proofSlot resultSlot)
open ReturnBytes (Memory)
open ProofArrays (DeepProof)
open FieldRealization FixedAirInputs
noncomputable section
set_option maxRecDepth 8192
set_option maxHeartbeats 1400000

def slotByte (q : DecodedHeap.Request) (i : Nat) := q.slot ≤ i ∧ i < q.slot+24
instance (q : DecodedHeap.Request) (i : Nat) : Decidable (slotByte q i) := by
  unfold slotByte
  infer_instance

def install (m : Memory) (a : Address) (d : DeepProof) : Memory :=
  fun i => if (dst a d).any (fun q => decide (slotByte q i)) then build m a d i else m i

theorem installed (m : Memory) (a : Address) (d : DeepProof)
    (q) (mem : q ∈ dst a d) (i : Nat) (inside : slotByte q i) :
    install m a d i = build m a d i := by
  have test : (dst a d).any (fun r => decide (slotByte r i)) = true :=
    List.any_eq_true.mpr ⟨q,mem,decide_eq_true inside⟩
  simp only [install,test,↓reduceIte]

theorem other (m : Memory) (a : Address) (d : DeepProof) (i : Nat)
    (outside : ∀ q ∈ dst a d, ¬slotByte q i) : install m a d i = m i := by
  unfold install
  split
  · rename_i test
    obtain ⟨q,mem,hit⟩ := List.any_eq_true.mp test
    exact (outside q mem (of_decide_eq_true hit)).elim
  · rfl

def Region (i : Nat) :=
  (proofSlot ≤ i ∧ i < proofSlot+1096) ∨ entrySP ≤ i

theorem region {p i : Nat} (loc : Slot p) (lo : p ≤ i) (hi : i < p+24) : Region i := by
  rcases loc with high | ⟨t,mem,rfl⟩
  · exact .inr (by omega)
  · have bounds : (DecodedRecipe.proof ++ DecodedRecipe.plans).all
        (fun t => decide (proofSlot+t.field.offset+24 ≤ proofSlot+1096)) = true := by
      decide +kernel
    have lim := of_decide_eq_true (List.all_eq_true.mp bounds t mem)
    exact .inl (by omega)

theorem prepared (k : ReportExit.Context) (m : Memory) (i : Nat) (off : Region i) :
    ReportExit.prepare k m i = m i := by
  have save (p : Nat) (ws : List Nat) (b : Memory)
      (away : p+8*ws.length ≤ proofSlot ∨
        (proofSlot+1096 ≤ p ∧ p+8*ws.length ≤ entrySP)) :
      ReportMemory.overlay b p (DecoderRefinement.bytesOf ws) i = b i := by
    unfold ReportMemory.overlay
    rw [ReturnBytes.width]
    have top : proofSlot+1096 ≤ entrySP := by decide
    unfold Region at off
    split
    · omega
    · rfl
  unfold ReportExit.prepare
  repeat' first | rfl | rw [save] | simp only [ReportExit.registers,
    ReportExit.arguments,List.length_cons,List.length_nil] | decide

theorem above {i : Nat} (off : Region i) : boundSP+0x3b0 ≤ i := by
  rcases off with h|h
  · exact Nat.le_trans (by decide) h.1
  · exact Nat.le_trans (by decide) h

theorem copied (c : Frame) (valid : Valid c) {m t} (done : after c t = some m)
    (i : Nat) (off : Region i) : m i = c.memory i := by
  have apart : (i < boundSP+8600 ∨ boundSP+8776 ≤ i) ∧
      (i < resultSlot ∨ resultSlot+112 ≤ i) := by
    rcases off with h|h
    · exact ⟨.inr (Nat.le_trans (by decide) h.1),.inl (Nat.lt_of_lt_of_le h.2 (by decide))⟩
    · exact ⟨.inr (Nat.le_trans (by decide) h),.inr (Nat.le_trans (by decide) h)⟩
  have keep := ReportMemory.unchanged c.rights (ReportExit.prepare c.context c.memory)
    boundSP resultSlot t.1 t.2 (by decide) valid.access i apart.1 apart.2
  unfold after at done
  rw [done,Option.map_some] at keep
  exact (Option.some.inj keep).trans (prepared _ _ _ off)

variable (p : NoritoProof.Bytes) (u : Implementation.Submission) (c : Frame) (a : Address)

def construct : Frame :=
  {c with memory := match NoritoScope.decode u.env (Implementation.wire p u) with
    | none => c.memory
    | some d => install c.memory a d}

theorem valid (h : Valid c) : Valid (construct p u c a) :=
  ⟨h.clear,h.writable,h.access⟩

def Protects (g : DecodedReturn.Grants) (d : DeepProof) :=
  ∀ q ∈ dst a d, ∀ i, slotByte q i → g.body.unowned i ∧ g.binding.unowned i

theorem exact_requests {d m z t} (hv : Valid c)
    (wire : NoritoScope.decode u.env (Implementation.wire p u) = some d)
    (ok : Placed a d)
    (done : after (construct p u c a) t = some m)
    (trace : DecodedReturn.trace c.grants m = some z)
    (kept : ∀ q ∈ dst a d, ∀ i, slotByte q i → z.bindingExit i = m i) :
    z.requests = dst a d := by
  have read : DecodedHeap.schedule z.bindingExit proofSlot = some (dst a d) := by
    apply HeapPlan.recovered _ _ _ (HeapBuild.program a d)
    intro q mem
    have pair := initialized c.memory a d ok q mem
    refine ⟨pair.1,Eq.trans ?_ pair.2⟩
    apply DecodeMoves.header_eq
    intro j hj
    have inside : slotByte q (q.slot+j) := by unfold slotByte; omega
    have reg := region (located a d ok.1 q mem) inside.1 inside.2
    rw [kept q mem _ inside,copied _ (valid p u c a hv) done _ reg]
    simp only [construct,wire,installed c.memory a d q mem _ inside]
  exact Option.some.inj ((DecodedReturn.traced trace).2.2.2.1.symm.trans read)

def Safe :=
  ∀ d, NoritoScope.decode u.env (Implementation.wire p u) = some d →
    Placed a d ∧ Protects a c.grants d

theorem represents (hv : Valid c) (safe : Safe p u c a) :
    PaymentDecision.Represents p u (construct p u c a) := by
  intro t m z d done trace wire
  obtain ⟨ok,disjoint⟩ := safe d wire
  have pre := ((NoritoScope.decode_exact ..).mp wire).1.2.1
  have keep : ∀ q ∈ dst a d, ∀ i, slotByte q i → z.bindingExit i = m i := by
    intro q mem i inside
    have reg := region (located a d ok.1 q mem) inside.1 inside.2
    obtain ⟨localDone,_,prefixDone,_⟩ := DecodedReturn.traced trace
    obtain ⟨body,binding⟩ := disjoint q mem i inside
    exact (PrefixRelease.outside binding prefixDone).trans
      (ReportDrop.bound_frame _ _ _ _ (above reg) body _ _ localDone).1
  rw [exact_requests p u c a hv wire ok done trace keep]
  exact HeapBuild.matched a _ d pre

theorem storage (v : Verifier.Profile Base Extension) (h : StatementVerifier.Program)
    (log : Oracle.Table) (hv : Valid c) (safe : Safe p u c a) {t}
    (ok : result v p h u log (construct p u c a) = some t) :
    ∃ m z, after (construct p u c a) t = some m ∧ DecodedReturn.trace c.grants m = some z ∧
      z.requests.length = 39 ∧ (DecodedHeap.released z.requests).Nodup ∧
      ((z.requests.take 20).map (fun q =>
        Runtime.Vec.capacity q.header.length 16 * 16 + q.bytes)).sum ≤ 664664 ∧
      ∀ q ∈ z.requests, ∀ i, q.header.pointer ≤ i → i < q.header.pointer+q.bytes →
        z.finalState.2 i = none :=
  PaymentDecision.storage v p h u log _ (valid p u c a hv) (represents p u c a hv safe) ok

end
end Fastpq.Security.PaymentHeap
