import FastpqPayloadInitCode

/-! Memory representation of the selected writer layout. Byte 200
counts the pending bytes. The unused suffix of the 128-byte buffer and
the seven bytes after the count have no initialization requirement
in this relation. The 64-bit counter is interpreted modulo 2^64. -/
namespace Fastpq.Security.PayloadNative.Writer
open WideStack (Stack get)
open DeployFlow.Digest (load)
set_option maxRecDepth 16000
set_option maxHeartbeats 900000

structure Represents (m : Stack) (p : Nat) (st : HashWriter.State BlakeCore.Digest) : Prop where
  chain : get m p 64 = Init.chain st.chain
  count : load m (p+64) = st.count.toUInt64
  used : (m (p+200)).toNat = st.pending.length
  pending : get m (p+72) st.pending.length = st.pending

variable {m t : Stack} {p q : Nat} {st : HashWriter.State BlakeCore.Digest}

private theorem at_byte (eq : get t q 208 = get m p 208) (i : Nat) (hi : i < 208) :
    t (q+i) = m (p+i) := by
  have l : i < (get t q 208).length := by simp [WideStack.get,hi]
  have r : i < (get m p 208).length := by simp [WideStack.get,hi]
  have h : (get t q 208)[i] = (get m p 208)[i] := by simp only [eq]
  simpa only [WideStack.get,List.getElem_map,List.getElem_range] using h

private theorem slice (eq : get t q 208 = get m p 208) (off n : Nat) (fit : off+n ≤ 208) :
    get t (q+off) n = get m (p+off) n := by
  apply List.map_congr_left
  intro i h
  have := List.mem_range.mp h
  simp only [Nat.add_assoc]
  exact at_byte eq _ (by omega)

theorem moved (rep : Represents m p st) (len : st.pending.length ≤ 128)
    (eq : get t q 208 = get m p 208) : Represents t q st := by
  refine ⟨(slice eq 0 64 (by decide)).trans rep.chain,?_,?_,?_⟩
  · rw [← rep.count]
    unfold load
    rw [slice eq 64 8 (by decide)]
  · rw [at_byte eq 200 (by decide),rep.used]
  · exact (slice eq 72 _ (by omega)).trans rep.pending

/-- Final output truncates the unmarked little-endian chain to 32 bytes. -/
theorem output32 {h : BlakeCore.Digest} (rep : get m p 64 = Init.chain h) :
    get m p 32 = (PaymentDigest.payment.output h).toList := by
  change get m p 32 = (BlakeCore.output h).toList
  apply List.ext_getElem
  · simp [WideStack.get]
  · intro i l r
    have hi : i < 64 := by simp only [WideStack.get,List.length_map,List.length_range] at l;omega
    have a : i < (get m p 64).length := by simp [WideStack.get,hi]
    have b : i < (Init.chain h).length := by simp [Init.chain,hi]
    have e : (get m p 64)[i] = (Init.chain h)[i] := by simp only [rep]
    simpa [WideStack.get,Init.chain,BlakeCore.output] using e

theorem counter (rep : Represents m p st) :
    load m (p+64) + (m (p+200)).toUInt64 = (st.count + st.pending.length).toUInt64 := by
  rw [rep.count,← rep.used]
  have widen (b : UInt8) : b.toUInt64 = b.toNat.toUInt64 := by
    apply UInt64.toNat_inj.mp
    rw [GuardPowerBytes.repr (by have := b.toNat_lt;omega)]
    simp
  rw [widen]
  exact (UInt64.ofNat_add st.count (m (p+200)).toNat).symm

#print axioms moved
#print axioms output32
#print axioms counter
end Fastpq.Security.PayloadNative.Writer
