import FastpqGuardText
import FastpqKeyStoreOps

/-! public_key::validate, words 27–50. The stack contains an indirect
result at SP+168, the encoded key at SP+336 and saved registers at
SP+368. The nonzero result tag selects a 160-byte point copy. The
decompressor itself lies between these two sequences of moves. -/
namespace Fastpq.Security.GuardCopy
open NoritoProof (Bytes)
open WideStack (Stack get put)
open GuardText (validate validateEntry)
open KeyStoreOps (width)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

inductive Op where
  | ldur (d off : Nat)
  | stp (a b off : Nat)

def encode : Op → Nat
  | .ldur d off => KeyStoreOps.vec 0x3cc00000 d 8 off
  | .stp a b off => KeyStoreOps.pair 0xad000000 a b 31 (off/16)

def moves : List Op := [
  .ldur 0 152,.ldur 1 88,.ldur 2 104,.ldur 3 120,.stp 2 3 96,
  .ldur 2 136,.stp 2 0 128,.ldur 0 24,.ldur 2 40,.ldur 3 56,
  .stp 2 3 32,.ldur 2 72,.stp 2 1 64,.ldur 1 8,.stp 1 0 0]

def setup := InvCode.imm 0x91000000 8 31 168
def body :=
  [KeyStoreOps.pair 0xad400000 0 1 19 0,KeyStoreOps.pair 0xad000000 0 1 29 (128-48/16),
   setup,InvCode.imm 0xd1000000 0 29 48,0x9412540a,InvCode.ldr 8 168,
   0xb4000008+32*(61-33),setup] ++ moves.map encode ++ [InvCode.mov 0 19]

def Linked : Prop :=
  (validate.drop 27).take 24 = body ∧ body.length = 24 ∧
  validate[3]? = some (InvCode.imm 0x91000000 29 31 384) ∧
  validate[61]? = some (0x52800000+32*2) ∧ validate[62]? = some (0x14000000+(64-62))

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl,rfl⟩

theorem target (slide : Nat) :
    slide+validateEntry+4*31 + 4*(validate[31]!%2^26) = slide+0x100f2e1d8 := by
  simp only [Nat.add_assoc]; rfl

/-- Registers X0 and X8 at the call to CompressedEdwardsY::decompress. -/
def input (sp : Nat) := (sp+384)-48
def result (sp : Nat) := sp+168

def stage (s : Stack) (sp ptr : Nat) :=
  let q0 := get s ptr 16
  let q1 := get s (ptr+16) 16
  put (put s (input sp) q0) (input sp+16) q1

theorem arguments (s : Stack) (sp ptr : Nat) :
    input sp = sp+336 ∧ result sp+168 = input sp ∧
    stage s sp ptr = put s (sp+336) (get s ptr 32) ∧
    get (stage s sp ptr) (input sp) 32 = get s ptr 32 := by
  have addr : input sp = sp+336 := by unfold input; omega
  have eq := (KeyStoreOps.halves s s ptr (input sp)).1
  refine ⟨addr,by rw [addr];rfl,?_,?_⟩
  · rw [stage,eq,addr]
  · rw [stage,eq,AffineFrame.read _ _ _ _ (width ..)]

abbrev Bank := Nat → Bytes

structure CPU where
  mem : Stack
  q : Bank

def stepWith (rd : Stack → Nat → Nat → Bytes) (wr : Stack → Nat → Bytes → Stack)
    (sp : Nat) (s : CPU) : Op → CPU
  | .ldur d off =>
      { s with q := fun i => if i = d then rd s.mem (result sp+off) 16 else s.q i }
  | .stp a b off =>
      { s with mem := wr (wr s.mem (sp+off) (s.q a)) (sp+off+16) (s.q b) }

def copy (s : Stack) (sp : Nat) (q : Bank) :=
  (moves.foldl (stepWith WideStack.get put sp) ⟨s,q⟩).mem

private def raw (rd : Stack → Nat → Nat → Bytes) (wr : Stack → Nat → Bytes → Stack)
    (sp : Nat) (s : Stack) :=
  let takeQ := fun m off => rd m (result sp+off) 16
  let a := wr (wr s (sp+96) (takeQ s 104)) (sp+112) (takeQ s 120)
  let b := wr (wr a (sp+128) (takeQ a 136)) (sp+144) (takeQ s 152)
  let c := wr (wr b (sp+32) (takeQ b 40)) (sp+48) (takeQ b 56)
  let d := wr (wr c (sp+64) (takeQ c 72)) (sp+80) (takeQ s 88)
  wr (wr d sp (takeQ d 8)) (sp+16) (takeQ b 24)

private theorem flow (rd : Stack → Nat → Nat → Bytes) (wr : Stack → Nat → Bytes → Stack)
    (s : Stack) (sp : Nat) (q : Bank) :
    (moves.foldl (stepWith rd wr sp) ⟨s,q⟩).mem = raw rd wr sp s := by
  simp [moves,stepWith,raw]

private def piece (s : Stack) (sp off n : Nat) (m : Stack) :=
  put m (sp+off) (get s (sp+176+off) n)

private theorem pieces (s : Stack) (sp : Nat) (q : Bank) :
    copy s sp q = piece s sp 0 32 (piece s sp 64 32
      (piece s sp 32 32 (piece s sp 128 32 (piece s sp 96 32 s)))) := by
  rw [copy,flow,raw]
  simp (disch := simp only [width,result]; omega) only [AffineFrame.apart]
  rw [(KeyStoreOps.halves s _ (result sp+104) (sp+96)).1,
      (KeyStoreOps.halves s _ (result sp+136) (sp+128)).1,
      (KeyStoreOps.halves s _ (result sp+40) (sp+32)).1,
      (KeyStoreOps.halves s _ (result sp+72) (sp+64)).1,
      (KeyStoreOps.halves s _ (result sp+8) sp).1]
  rfl

private theorem join (s : Stack) (sp off n k : Nat) (m : Stack) :
    piece s sp (off+n) k (piece s sp off n m) = piece s sp off (n+k) m ∧
    piece s sp off n (piece s sp (off+n) k m) = piece s sp off (n+k) m := by
  let p := sp+176+off
  have both : get s p n ++ get s (p+n) k = get s p (n+k) := by
    unfold WideStack.get
    rw [List.range_add,List.map_append,List.map_map]
    simp only [Function.comp_def,Nat.add_assoc]
  have e := KeyStoreOps.adjacent m (sp+off) (get s p n) (get s (p+n) k)
  rw [width,both] at e
  unfold piece
  rw [← Nat.add_assoc,← Nat.add_assoc]
  exact e

theorem copied (s : Stack) (sp : Nat) (q : Bank) :
    copy s sp q = put s sp (get s (sp+176) 160) := by
  rw [pieces,(join s sp 96 32 32 s).1,(join s sp 32 32 32 _).1,
    (join s sp 32 64 64 s).2,(join s sp 0 32 128 s).2]
  rfl

theorem preserved (s : Stack) (sp : Nat) (q : Bank) (i : Nat)
    (outside : i < sp ∨ sp+160 ≤ i) : copy s sp q i = s i := by
  rw [copied,WideStack.outside _ _ _ _ (by rwa [width])]

theorem region (s : Stack) (sp : Nat) (q : Bank) :
    get (copy s sp q) sp 160 = get s (sp+176) 160 := by
  rw [copied,AffineFrame.read _ _ _ _ (width ..)]

/-- LDR X8 reads all eight tag bytes. A zero tag branches to MOV W0,#2.
On the other arm MOV X0,X19 restores the original key pointer. -/
def tag (s : Stack) (sp : Nat) := DecoderRefinement.little (get s (result sp) 8)
def resume (s : Stack) (sp ptr : Nat) (q : Bank) : Nat × Stack :=
  if tag s sp = 0 then (2,s) else (ptr,copy s sp q)

theorem rejected (s : Stack) (sp ptr : Nat) (q : Bank) (h : tag s sp = 0) :
    resume s sp ptr q = (2,s) := by simp only [resume,h,↓reduceIte]

theorem passed (s : Stack) (sp ptr : Nat) (q : Bank) (h : tag s sp ≠ 0) :
    resume s sp ptr q = (ptr,put s sp (get s (sp+176) 160)) := by
  simp only [resume,h,↓reduceIte,copied]

structure Checked : Prop where
  linked : Linked
  call : ∀ slide, slide+validateEntry+4*31 + 4*(validate[31]!%2^26) = slide+0x100f2e1d8
  key : ∀ s sp ptr, input sp = sp+336 ∧ result sp+168 = input sp ∧
    stage s sp ptr = put s (sp+336) (get s ptr 32) ∧
    get (stage s sp ptr) (input sp) 32 = get s ptr 32
  error : ∀ s sp ptr q, tag s sp = 0 → resume s sp ptr q = (2,s)
  next : ∀ s sp ptr q, tag s sp ≠ 0 →
    resume s sp ptr q = (ptr,put s sp (get s (sp+176) 160))
  point : ∀ s sp q, get (copy s sp q) sp 160 = get s (sp+176) 160
  other : ∀ s sp q i, i < sp ∨ sp+160 ≤ i → copy s sp q i = s i

theorem checked : Checked := ⟨sites,target,arguments,rejected,passed,region,preserved⟩

end Fastpq.Security.GuardCopy
