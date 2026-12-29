import FastpqDispatchConstructor

/-! The constructor, its two initializers and the three byte copies
preserve every byte outside the nested stack frames and the output
object. This includes unaligned bytes adjacent to either region. -/

-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn new(transaction: &'a SignedTransaction)
namespace Fastpq.Security.DispatchFootprint
open DispatchConstructor
open DispatchCapture (Heap)
open DispatchCopy (word copy store byte_store_other byte_copy_other)
set_option maxRecDepth 16384
set_option maxHeartbeats 750000

def Outside (m : Cpu) (p : Nat) : Prop :=
  (p < m.sp - 288 ∨ m.sp ≤ p) ∧ (p < m.reg 8 ∨ m.reg 8 + 80 ≤ p)

private theorem entryByte (m : Cpu) (p : Nat) (room : 144 ≤ m.sp)
    (outside : p < m.sp-144 ∨ m.sp ≤ p) :
    entryMem bytes m p = m.mem p := by
  simp only [entryMem,show bytes.st = store from rfl]
  rw [byte_store_other,byte_store_other,byte_store_other,byte_store_other,
      byte_store_other] <;> omega

private theorem cellByte (m : Cpu) (p : Nat) (room : 32 ≤ m.sp)
    (outside : p < m.sp-32 ∨ m.sp ≤ p) (apart : p < m.reg 8 ∨ m.reg 8+24 ≤ p) :
    (cell bytes m).mem p = m.mem p := by
  rw [cell_effect]
  simp only [cellMem,show bytes.st = store from rfl]
  rw [byte_store_other,byte_store_other,byte_store_other,byte_store_other,
      byte_store_other,byte_store_other] <;> omega

private theorem onceByte (noise : Nat → Heap) (m : Cpu) (p : Nat)
    (room : 144 ≤ m.sp) (wide : m.sp < 2^64) (fit : m.reg 8 < 2^64)
    (outside : p < m.sp-144 ∨ m.sp ≤ p) (apart : p < m.reg 8 ∨ m.reg 8+48 ≤ p) :
    (once bytes noise m).mem p = m.mem p := by
  have mem := (once_effect bytes noise m).1
  obtain ⟨dst,src,n⟩ := once_args m wide fit
  simp only [onceMem,show bytes.ld = word from rfl,show bytes.cp = copy from rfl] at mem
  rw [mem,dst,src,n,byte_copy_other _ _ _ _ _ apart]
  simp only [onceTemp,show bytes.st = store from rfl,show bytes.cp = copy from rfl]
  rw [byte_copy_other,byte_store_other,byte_store_other,byte_store_other,
      byte_store_other,byte_store_other,byte_store_other] <;> omega

/-- Both initializer outputs are in the caller's 144-byte frame. Each
helper reuses the space below that frame, at most another 144 bytes. -/
private theorem localByte (noise : Nat → Heap) (m : Cpu) (ok : Layout m) (p : Nat)
    (outside : p < m.sp-288 ∨ m.sp ≤ p) :
    (localResult bytes noise m).mem p = m.mem p := by
  let bl := calls bytes (cell bytes) (once bytes noise) noise
  let a := enterCell bytes bl m
  let c := cell bytes a
  let b := enterOnce bytes bl c
  have low := ok.low
  have high := ok.high
  obtain ⟨sa,da,fa,_,ma⟩ := entry_effect bytes bl m
  have start : a.sp = m.sp-144 := sa
  have dest : a.reg 8 = a.sp+32 := da
  obtain ⟨_,sc,fc,_,_⟩ := cell_frame a a.sp (by omega) (.inr (Nat.le_refl _)) (.inl (by omega))
  obtain ⟨sb,db,_,_,_,mb⟩ := next_effect bytes bl c
  have middle : c.sp = m.sp-144 := sc.trans sa
  have top : b.sp = m.sp-144 := sb.trans middle
  have buf : b.reg 8 = b.sp+80 := by rw [db,fc,fa,top,sa]; omega
  have first : a.mem p = m.mem p := by
    rw [ma]
    exact entryByte m p (by omega) (by omega)
  have second : c.mem p = a.mem p := cellByte a p (by omega) (by omega) (by omega)
  have third : b.mem p = c.mem p := by
    rw [mb,show bytes.st = store from rfl]
    exact byte_store_other _ _ _ _ (by omega)
  exact (onceByte noise b p (by omega) (by omega) (by omega) (by omega) (by omega)).trans
    (third.trans (second.trans first))

private theorem outputByte (m z : Cpu) (ready : Frame m z) (p : Nat)
    (apart : p < m.reg 8 ∨ m.reg 8+80 ≤ p) :
    finishMem bytes z p = z.mem p := by
  simp only [finishMem,show bytes.ld = word from rfl,show bytes.st = store from rfl,
    show bytes.cp = copy from rfl,ready.buffer]
  rw [byte_copy_other,byte_store_other,byte_store_other,byte_store_other,
      byte_store_other] <;> omega

theorem preserved (noise : Nat → Heap) (m : Cpu) (ok : Layout m) (p : Nat)
    (out : Outside m p) : (returned noise m).mem p = m.mem p := by
  let z := localResult bytes noise m
  have eq : returned noise m = finish bytes (cell bytes) (once bytes noise) noise z :=
    compose bytes (cell bytes) (once bytes noise) noise m
  have mem := (effect bytes (cell bytes) (once bytes noise) noise z).1
  rw [eq,mem,outputByte m z (frame noise m ok) p out.2]
  exact localByte noise m ok p out.1

#print axioms preserved

end Fastpq.Security.DispatchFootprint
