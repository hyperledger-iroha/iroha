import FastpqContextLink
import FastpqCompressMachine

/-! Justification of the specialized LDR X5,[X2,X5,LSL #3] in the
compressor. The schedule paths preserve X2 and X5. The early rounds
use X5 as the input index too. -/
namespace Fastpq.Security.CompressTable
open CompressRound (Regs issue pack move)
open CompressCode (text table)
open IteratorMapping (Process)
open SignatureInput
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

private theorem readIndex {f : Nat → Option Nat} {is vs : List Nat}
    (h : is.mapM f = some vs) (j : Nat) :
    is[j]?.bind f = vs[j]? := by
  induction is generalizing vs j with
  | nil =>
    simp at h
    subst vs
    simp
  | cons i is ih =>
    rw [List.mapM_cons] at h
    cases a : f i with
    | none => rw [a] at h; contradiction
    | some x =>
      cases b : is.mapM f with
      | none => rw [a,b] at h; contradiction
      | some xs =>
        rw [a,b] at h
        have eq : x::xs = vs := Option.some.inj h
        subst vs
        cases j with
        | zero => exact a
        | succ j => exact ih b j

def address (base t : Nat) (s : Sha.State) (w : UInt64) : Option Nat := do
  let r ← ((text.drop 92).take 6).foldlM (issue 0) (move (pack s t) 2 base.toUInt64)
  let q ← ((text.drop 64).take 6).foldlM (issue 0) (move (move r 22 (r 5+1)) 24 w)
  return ((q 2).toNat+8*(q 5).toNat)%2^64

theorem registers (base t : Nat) (s : Sha.State) (w : UInt64) (bound : base+8*t < 2^64) :
    address base t s w = some (base+8*t) := by
  change some ((base.toUInt64.toNat+8*t.toUInt64.toNat)%2^64) = _
  simp only [UInt64.toNat_ofNat',Option.some.injEq]
  omega

def lookup (m : Process) (slide t : Nat) (s : Sha.State) (w : UInt64) : Option UInt64 := do
  let p ← address (CompressMachine.address slide text) t s w
  (ContextLink.read64 m p).map Nat.toUInt64

theorem constant {m : Process} {slide : Nat} (h : ContextLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (t : Nat) (n : t < 80) (s : Sha.State) (w : UInt64) :
    lookup m slide t s w = Sha.constants[t]? := by
  have bounds : slide+table+8*t < 2^64 := by
    unfold ScalarLink.Valid ScalarLink.base ScalarLink.span at v
    unfold table; omega
  have idx : (List.range 80)[t]? = some t := by
    rw [List.getElem?_eq_getElem (by simpa using n),List.getElem_range]
  have read := readIndex (ContextLink.table h) t
  rw [idx,Option.bind_some] at read
  rw [lookup,CompressMachine.pointer v,registers _ _ _ _ bounds,
    ← CompressCode.values,List.getElem?_map]
  exact congrArg (Option.map Nat.toUInt64) read

end Fastpq.Security.CompressTable
