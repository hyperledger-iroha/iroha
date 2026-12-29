import FastpqGuardDalekText
import FastpqGuardCopy

/-! The decompressor returns an option through X8. The first byte of
the square-root result at FP−112 goes via step_1's result byte 80
to CBZ. The result point consists of four 40-byte field elements.
This projection takes the selected X, Y, Z and product T as inputs.
TODO: derive these bytes and the square-root flag from Dalek arithmetic. -/
namespace Fastpq.Security.GuardDalekStore
open GuardDalekText (decompress step1)
open WideStack (Stack get put)
open DecoderRefinement (little writeLE)
open KeyStoreOps (width vec)
open InvCode (imm rn mov)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

def add := imm 0x91000000
def sub := imm 0xd1000000
def str (src base off : Nat) := imm 0xf9000000 src base (off/8)

/-- Words carrying the square-root flag, the caller's saved result
pointer and the branch to the common tag store. -/
def Sites : Prop :=
  (step1.drop 6).take 3 = [add 29 31 288,mov 19 8,sub 25 29 112] ∧
  (step1.drop 139).take 4 = [sub 8 29 112,add 0 31 40,add 1 31 80,0x97ffd7eb] ∧
  (step1.drop 150).take 2 = [vec 0x38400000 8 29 (512-112),imm 0x39000000 8 19 80] ∧
  (decompress.drop 6).take 6 = [mov 19 8,add 21 31 0,add 8 31 0,0x940011f8,
    imm 0x39400000 8 31 80,0x34000008+32*(76-11)] ∧
  (decompress.drop 54).take 24 = [
    KeyStoreOps.pair 0xad400000 1 0 31 0,vec 0x3c800000 0 19 24,
    InvCode.ldr 8 32,str 8 19 40,vec 0x3c800000 1 19 8,
    add 8 19 128,add 0 31 0,add 1 21 40,0x97fff4ee,
    vec 0x3cc00000 0 31 40,vec 0x3cc00000 1 31 56,KeyStoreOps.pair 0xad000000 0 1 19 3,
    InvCode.ldr 8 72,str 8 19 80,vec 0x3cc00000 0 31 88,vec 0x3c800000 0 19 88,
    vec 0x3cc00000 0 31 104,vec 0x3c800000 0 19 104,InvCode.ldr 9 120,
    0x52800008+32,str 9 19 120,0x14000000+(77-75),InvCode.movz 8 0 0,str 8 19 0]

theorem sites : Sites := ⟨rfl,rfl,rfl,rfl,rfl⟩

def transfer (ratio localFrame : Stack) (stepSp sp : Nat) : Stack :=
  let flag := ratio ((stepSp+288)-112)
  put localFrame (sp+80) [flag]

theorem flagLoad (ratio localFrame : Stack) (stepSp sp : Nat) :
    transfer ratio localFrame stepSp sp (sp+80) = ratio (stepSp+176) := by
  simp only [transfer,put,Nat.le_refl,↓reduceIte,Nat.sub_self,
    show stepSp+288-112 = stepSp+176 by omega]
  rfl

/-- CBZ inspects a zero-extended byte. Only the nonzero path uses
the indirect result of Mul at word 62, in bytes 128 through 167. -/
def tag (flag : UInt8) : UInt64 := if flag = 0 then 0 else 1

private def part (s : Stack) (d : Nat) (p : Stack) (off n : Nat) :=
  put s (d+off) (get p off n)

private def coordinates (s : Stack) (d : Nat) (p : Stack) : Stack :=
  let s := part s d p 16 16
  let s := part s d p 32 8
  let s := part s d p 0 16
  let s := part s d p 120 40
  let s := part s d p 40 32
  let s := part s d p 72 8
  let s := part s d p 80 16
  let s := part s d p 96 16
  part s d p 112 8

def write (s : Stack) (dst : Nat) (flag : UInt8) (point : Stack) : Stack :=
  let body := if flag = 0 then s else coordinates s (dst+8) point
  let idx := if flag = 0 then 76 else 73
  let x8 := decompress[idx]! / 32 % 65536
  put body dst (writeLE 8 x8)

private theorem cell (s : Stack) (d : Nat) (p : Stack) (off n i : Nat) :
    part s d p off n i =
      if d+off ≤ i ∧ i < d+off+n then p (i-d) else s i := by
  by_cases hit : d+off ≤ i ∧ i < d+off+n
  · have bound : i-(d+off) < (get p off n).length := by rw [width];omega
    simp only [hit,part,put,↓reduceIte,and_self,List.getElem?_eq_getElem bound,Option.getD_some]
    simp only [WideStack.get,List.getElem_map,List.getElem_range,show off+(i-(d+off)) = i-d by omega]
  · simp only [hit,↓reduceIte]
    rw [part,WideStack.outside _ _ _ _ (by rw [width];omega)]

private theorem placed (s : Stack) (d : Nat) (p : Stack) :
    coordinates s d p = put s d (get p 0 160) := by
  change coordinates s d p = part s d p 0 160
  funext i
  simp only [coordinates,cell]
  repeat' first | rfl | split | omega

theorem written (s : Stack) (dst : Nat) (flag : UInt8) (point : Stack) :
    write s dst flag point =
      if flag = 0 then put s dst (writeLE 8 0)
      else put s dst (writeLE 8 1 ++ get point 0 160) := by
  by_cases h : flag = 0
  · simp only [write,h,↓reduceIte]; rfl
  · simp only [write,h,↓reduceIte,placed]
    exact (KeyStoreOps.adjacent s dst (writeLE 8 1) (get point 0 160)).2

theorem outside (s : Stack) (dst : Nat) (flag : UInt8) (point : Stack) (i : Nat)
    (h : i < dst ∨ dst+168 ≤ i) : write s dst flag point i = s i := by
  rw [written]
  split <;> apply WideStack.outside <;>
    simp only [List.length_append,CompactFields.width,width] <;> omega

theorem observed (s : Stack) (sp : Nat) (flag : UInt8) (point : Stack) :
    GuardCopy.tag (write s (GuardCopy.result sp) flag point) sp = (tag flag).toNat := by
  simp only [GuardCopy.tag,write,tag]
  split <;> rw [AffineFrame.read _ _ _ _ (CompactFields.width ..)] <;> rfl

theorem point (s : Stack) (sp : Nat) (flag : UInt8) (p : Stack) (h : flag ≠ 0) :
    get (write s (GuardCopy.result sp) flag p) (sp+176) 160 = get p 0 160 := by
  simp only [write,h,↓reduceIte,placed,GuardCopy.result]
  rw [AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega)]
  exact AffineFrame.read _ _ _ _ (width ..)

structure Checked : Prop where
  linked : Sites
  flag : ∀ ratio localFrame stepSp sp,
    transfer ratio localFrame stepSp sp (sp+80) = ratio (stepSp+176)
  footprint : ∀ s dst flag p i, i < dst ∨ dst+168 ≤ i → write s dst flag p i = s i
  decoded : ∀ s sp flag p,
    GuardCopy.tag (write s (GuardCopy.result sp) flag p) sp = (tag flag).toNat
  coordinates : ∀ s sp flag p, flag ≠ 0 →
    get (write s (GuardCopy.result sp) flag p) (sp+176) 160 = get p 0 160

theorem checked : Checked := ⟨sites,flagLoad,outside,observed,point⟩

end Fastpq.Security.GuardDalekStore
