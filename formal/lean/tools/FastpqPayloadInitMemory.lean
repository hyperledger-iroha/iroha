import FastpqPayloadInitCode

/-! Each saved register pair and each constant is read back through
the byte stack. The hash buffer starts empty. Its 128 unused bytes
and seven padding bytes are left untouched. -/
namespace Fastpq.Security.PayloadNative.Init
open WideStack (Stack get put)
open GuardSave (Bank)
open ReturnSave (store)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 860000
set_option maxRecDepth 20000

def save (m : Stack) (f : Nat) (r : Bank) : Stack :=
  let m := store m (f+512) (r 22,r 21)
  let m := store m (f+528) (r 20,r 19)
  store m (f+544) (r 29,r 30)

def part (m : Stack) (f : Nat) := put m f (first ++ second)
def body (m : Stack) (f : Nat) := put (part m f) (f+32) (third ++ fourth)
def reset (m : Stack) (f : Nat) :=
  put (put m (f+64) (List.replicate 8 0)) (f+200) [0]

def after (m : Stack) (f : Nat) (r : Bank) := reset (body (save m f r) f) f

structure Started (m : Stack) (f : Nat) : Prop where
  iv : get m f 64 = chain PaymentDigest.payment.initial
  counter : load m (f+64) = 0
  used : m (f+200) = 0

structure Saved (m : Stack) (f : Nat) (r : Bank) : Prop where
  x22 : load m (f+512) = r 22
  x21 : load m (f+520) = r 21
  x20 : load m (f+528) = r 20
  x19 : load m (f+536) = r 19
  fp : load m (f+544) = r 29
  lr : load m (f+552) = r 30

variable {m : Stack} {f s : Nat} {r : Bank}

theorem save_out (i : Nat) (apart : i < f+512 ∨ f+560 ≤ i) : save m f r i = m i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [save,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem part_out (i : Nat) (apart : i < f ∨ f+32 ≤ i) : part m f i = m i :=
  WideStack.outside m f (first ++ second) i apart

theorem outside (i : Nat) (apart : i < f ∨ (f+72 ≤ i ∧ i < f+200) ∨
    (f+201 ≤ i ∧ i < f+512) ∨ f+560 ≤ i) : after m f r i = m i := by
  have width : (third ++ fourth).length = 32 := rfl
  simp (disch := simp only [List.length_replicate,List.length_cons,List.length_nil,width];omega)
    only [after,reset,body,WideStack.outside]
  rw [part_out _ (by omega),save_out _ (by omega)]

theorem loaded_save (x : Loaded m s) (sep : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f) :
    Loaded (save m f r) s ∧ Loaded (part (save m f r) f) s := by
  have rd (p : Nat) (lo : s+0x100000000 ≤ p) (hi : p+16 ≤ s+0x118d08000) :
      get (save m f r) p 16 = get m p 16 ∧
      get (part (save m f r) f) p 16 = get m p 16 := by
    constructor <;> apply List.map_congr_left <;> intro i mem <;>
      have := List.mem_range.mp mem
    · exact save_out _ (by omega)
    · rw [part_out _ (by omega),save_out _ (by omega)]
  obtain ⟨a,b⟩ := rd (s+0x1136510b0) (by omega) (by omega)
  obtain ⟨c,d⟩ := rd (s+0x11362dea0) (by omega) (by omega)
  obtain ⟨e,g⟩ := rd (s+0x11362deb0) (by omega) (by omega)
  obtain ⟨h,i⟩ := rd (s+0x11362dec0) (by omega) (by omega)
  exact ⟨⟨a.trans x.one,c.trans x.two,e.trans x.three,h.trans x.four⟩,
    ⟨b.trans x.one,d.trans x.two,g.trans x.three,i.trans x.four⟩⟩

theorem started (m : Stack) (f : Nat) (r : Bank) : Started (after m f r) f := by
  have a : (first ++ second).length = 32 := rfl
  have b : (third ++ fourth).length = 32 := rfl
  have bytes (t : Stack) : get t f 64 = get t f 32 ++ get t (f+32) 32 := by
    change get t f (32+32) = _
    simp only [WideStack.get,List.range_add,List.map_append,List.map_map,Function.comp_def,Nat.add_assoc]
  constructor
  · rw [bytes,← initial]
    simp (disch := simp only [List.length_replicate,List.length_cons,List.length_nil,b];omega) only
      [after,reset,body,part,AffineFrame.apart,AffineFrame.read _ _ _ _ a,AffineFrame.read _ _ _ _ b]
  · rw [after,reset,load,AffineFrame.apart _ _ _ _ _ (Or.inl (by omega)),
      AffineFrame.read _ _ _ _ (List.length_replicate ..)]
    rfl
  · have h : get (after m f r) (f+200) 1 = [0] := AffineFrame.read _ _ _ [0] rfl
    exact Option.some.inj ((DeployWire.byteAt (m:=after m f r) (p:=f+200)
      (n:=1) (i:=0) (by decide)).symm.trans (by rw [h];rfl))

private theorem read_pair {t : Stack} {p : Nat} {x y : UInt64}
    (eq : ReturnSave.load t p = (x,y)) : load t p = x ∧ load t (p+8) = y :=
  ⟨congrArg Prod.fst eq,congrArg Prod.snd eq⟩

theorem saved (m : Stack) (f : Nat) (r : Bank) : Saved (after m f r) f r := by
  have eq (n : Nat) (lo : 512 ≤ n) :
      ReturnSave.load (after m f r) (f+n) = ReturnSave.load (save m f r) (f+n) := by
    have width : (third ++ fourth).length = 32 := rfl
    have low : (first ++ second).length = 32 := rfl
    simp (disch := simp only [List.length_replicate,List.length_cons,List.length_nil,width,low];omega)
      only [ReturnSave.load,ChallengeStack.word,after,reset,body,part,AffineFrame.apart]
  have a := eq 512 (by decide)
  have b := eq 528 (by decide)
  have c := eq 544 (by decide)
  simp (disch := omega) only [save,ReturnSave.disjoint,ReturnSave.stored] at a b c
  have i := read_pair a
  have j := read_pair b
  have k := read_pair c
  exact ⟨i.1,i.2,j.1,j.2,k.1,k.2⟩

#print axioms save_out
#print axioms part_out
#print axioms outside
#print axioms loaded_save
#print axioms started
#print axioms saved
end Fastpq.Security.PayloadNative.Init
