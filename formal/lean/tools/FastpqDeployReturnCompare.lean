import FastpqDeployReturnOutput

/-! V5791–5813 in the mapped caller. Three stores replace the X coordinate.
The comparison uses the two low words reloaded from these stores and the
two high words retained in X9 and X10. -/
namespace Fastpq.Security.DeployReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (sp get Stack)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open PlatformProcess (allow bytes)
open DeployPadReturn (Access patch patch_allow patch_read patch_away)
open ReturnPoint (Words encoding bfi select diff limbs words)
open ScalarWords (value)
set_option maxRecDepth 16000
set_option maxHeartbeats 750000

private def word (m : Process) (p : Nat) := (little (get (bytes m) p 8)).toUInt64

private def quad (m : Process) (p : Nat) : Words :=
  (word m p,word m (p+8),word m (p+16),word m (p+24))

private def lane (w : UInt64) : Bytes := writeLE 8 w.toNat
private def pack (v : Words) := (lane v.1 ++ lane v.2.1) ++ (lane v.2.2.1 ++ lane v.2.2.2)

private theorem pack_eq (v : Words) : pack v = writeLE 32 (value (limbs v)) := by
  rw [pack,List.append_assoc]
  exact ReturnPoint.readBack (ReturnPoint.stored (fun _ => 0) v) 512

private theorem splitAt (s : Stack) (p n k : Nat) :
    get s p (n+k) = get s p n ++ get s (p+n) k := by
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

private theorem lane_eq (m : Process) (p : Nat) :
    lane (word m p) = get (bytes m) p 8 := by
  have h := CompactFields.write_little (get (bytes m) p 8)
  rw [show (get (bytes m) p 8).length = 8 by simp [WideStack.get]] at h
  rw [lane,word,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h.2,h.1]

private theorem packed (m : Process) (p : Nat) :
    pack (quad m p) = get (bytes m) p 32 := by
  simp only [pack,quad,lane_eq]
  rw [splitAt _ p 16 16,splitAt _ p 8 8,splitAt _ (p+16) 8 8]

private theorem fitted (v : Words) : value (limbs v) < 2^256 := by
  have h₁ := v.1.toNat_lt
  have h₂ := v.2.1.toNat_lt
  have h₃ := v.2.2.1.toNat_lt
  have h₄ := v.2.2.2.toNat_lt
  simp only [limbs,value]
  omega

private theorem unpack (v : Words) : words (little (pack v)) = v := by
  rw [pack_eq,CompactFields.little_write 32 _ (fitted v)]
  obtain ⟨a,b,c,d⟩ := v
  have ha := a.toNat_lt
  have hb := b.toNat_lt
  have hc := c.toNat_lt
  have hd := d.toNat_lt
  simp only [words,limbs,value,Prod.mk.injEq,← UInt64.toNat_inj,
    Nat.toUInt64,UInt64.toNat_ofNat']
  omega

private theorem quad_eq {m : Process} {p x : Nat} (read : little (get (bytes m) p 32) = x) :
    quad m p = words x := by
  rw [← read,← packed,unpack]

private theorem decision (r t : Words) :
    (select (diff r t)).toNat = if pack t = pack r then 0xffffffff else 5 := by
  by_cases h : pack t = pack r
  · have eq : t = r := by rw [← unpack t,h,unpack]
    simp only [eq,↓reduceIte,select,(ReturnPoint.equal r r).mpr rfl]
    rfl
  · have ne : diff r t ≠ 0 := fun d => h (by rw [pack_eq,pack_eq,(ReturnPoint.equal _ _).mp d])
    simp only [h,↓reduceIte,select,decide_eq_false ne]
    rfl

/-- V5791–5795. Load X8, X9 and X10 before the bit insertion, then Q0. -/
private def prepare (a : Caller) (m : Process) : Option Words := do
  guard (allow m false (sp a+512) 8)
  let x8 := word m (sp a+512)
  guard (allow m false (sp a+560) 8)
  let x9 := word m (sp a+560)
  guard (allow m false (sp a+568) 8)
  let x10 := bfi x8 (word m (sp a+568))
  guard (allow m false (sp a+544) 16)
  return (word m (sp a+544),word m (sp a+552),x9,x10)

/-- V5796–5798. Check Q0 as one store, then X9 and X10 separately. -/
private def overwrite (a : Caller) (m : Process) (t : Words) : Option Process := do
  guard (allow m true (sp a+512) 16)
  let u := patch m (sp a+512) (lane t.1 ++ lane t.2.1)
  guard (allow u true (sp a+528) 8)
  let v := patch u (sp a+528) (lane t.2.2.1)
  guard (allow v true (sp a+536) 8)
  return patch v (sp a+536) (lane t.2.2.2)

/-- V5799–5813. The first two XORs precede the second pair read from R. -/
private def compareHead (a : Caller) (m : Process) (p : Nat) (x9 x10 : UInt64) : Option Nat := do
  guard (allow m false p 16)
  let x8 := word m p
  let x11 := word m (p+8)
  guard (allow m false (sp a+512) 8)
  let x12 := word m (sp a+512)
  guard (allow m false (sp a+520) 8)
  let x13 := word m (sp a+520)
  let x8 := x8 ^^^ x12
  let x11 := x11 ^^^ x13
  guard (allow m false (p+16) 16)
  let x9 := word m (p+16) ^^^ x9
  let x10 := word m (p+24) ^^^ x10
  return (select ((x8 ||| x11) ||| (x9 ||| x10))).toNat

def compareXY (code : List Nat) (a : Caller) (m : Process) (ptr : Nat) : Option (Process × Nat) := do
  guard (code = ReturnPoint.text)
  let t ← prepare a m
  let out ← overwrite a m t
  let w ← compareHead a out ptr t.2.2.1 t.2.2.2
  return (out,w)

variable {a : Caller} {m : Process} {sig : Bytes} {x y : Nat}

private theorem prepared (acc : Access a m) (loaded : loadXY a m = some (x,y)) :
    prepare a m = some (encoding (words x) (words y)) := by
  have rx := acc false (sp a+512) 32 (by omega) (by omega)
  have ry := acc false (sp a+544) 32 (by omega) (by omega)
  simp only [loadXY,rx,ry,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,Option.some.injEq,Prod.mk.injEq] at loaded
  rw [← quad_eq loaded.1,← quad_eq loaded.2]
  have h₁ := acc false (sp a+512) 8 (by omega) (by omega)
  have h₂ := acc false (sp a+560) 8 (by omega) (by omega)
  have h₃ := acc false (sp a+568) 8 (by omega) (by omega)
  have h₄ := acc false (sp a+544) 16 (by omega) (by omega)
  simp only [prepare,guard,h₁,h₂,h₃,h₄,↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some]
  rfl

private theorem written (acc : Access a m) (t : Words) :
    ∃ out, overwrite a m t = some out ∧ allow out = allow m ∧
      get (bytes out) (sp a+512) 32 = pack t ∧
      ∀ p, p+32 ≤ sp a+512 ∨ sp a+544 ≤ p → get (bytes out) p 32 = get (bytes m) p 32 := by
  let q := lane t.1 ++ lane t.2.1
  let x9 := lane t.2.2.1
  let x10 := lane t.2.2.2
  let u := patch m (sp a+512) q
  let v := patch u (sp a+528) x9
  let out := patch v (sp a+536) x10
  have lq : q.length = 16 := by simp [q,lane,CompactFields.width]
  have l9 : x9.length = 8 := CompactFields.width _ _
  have l10 : x10.length = 8 := CompactFields.width _ _
  have pu : allow u = allow m := patch_allow m _ _
  have pv : allow v = allow m := (patch_allow u _ _).trans pu
  have wr₁ := acc true (sp a+512) 16 (by omega) (by omega)
  have wr₂ := (acc.same pu) true (sp a+528) 8 (by omega) (by omega)
  have wr₃ := (acc.same pv) true (sp a+536) 8 (by omega) (by omega)
  refine ⟨out,?_,(patch_allow v _ _).trans pv,?_,?_⟩
  · simp only [v,u,q,x9] at wr₂ wr₃
    simp only [overwrite,guard,wr₁,wr₂,wr₃,↓reduceIte,Option.pure_def,
      Option.bind_eq_bind,Option.bind_some]
    rfl
  · have r₁ : get (bytes u) (sp a+512) 16 = q :=
      by rw [← lq]; exact patch_read (v:=q) (by rw [lq,wr₁])
    have r₂ : get (bytes v) (sp a+528) 8 = x9 :=
      by rw [← l9]; exact patch_read (v:=x9) (by rw [l9,wr₂])
    have r₃ : get (bytes out) (sp a+536) 8 = x10 :=
      by rw [← l10]; exact patch_read (v:=x10) (by rw [l10,wr₃])
    have low : get (bytes out) (sp a+512) 16 = q :=
      (patch_away v _ x10 _ 16 (.inl (by omega))).trans
        ((patch_away u _ x9 _ 16 (.inl (by omega))).trans r₁)
    have mid : get (bytes out) (sp a+528) 8 = x9 :=
      (patch_away v _ x10 _ 8 (.inl (by omega))).trans r₂
    rw [splitAt _ _ 16 16,splitAt _ (sp a+512+16) 8 8,low,mid,r₃]
    rfl
  · intro p apart
    refine (patch_away v (sp a+536) x10 p 32 (by omega)).trans ?_
    refine (patch_away u (sp a+528) x9 p 32 (by omega)).trans ?_
    exact patch_away m (sp a+512) q p 32 (by omega)

private theorem comparedHead {ptr : Nat} {t : Words} (acc : Access a m)
    (rd : allow m false ptr 32 = true)
    (head : get (bytes m) ptr 32 = sig.take 32)
    (stored : get (bytes m) (sp a+512) 32 = pack t) :
    compareHead a m ptr t.2.2.1 t.2.2.2 =
      some (if pack t = sig.take 32 then 0xffffffff else 5) := by
  have all := PlatformProcess.allow_iff.mp rd
  have fst : allow m false ptr 16 = true := by
    apply PlatformProcess.allowed (by omega)
    intro i hi
    exact all.2 i (by omega)
  have snd : allow m false (ptr+16) 16 = true := by
    apply PlatformProcess.allowed (by omega)
    intro i hi
    rw [Nat.add_assoc]
    exact all.2 (16+i) (by omega)
  have lo := acc false (sp a+512) 8 (by omega) (by omega)
  have hi := acc false (sp a+520) 8 (by omega) (by omega)
  have reloaded : quad m (sp a+512) = t :=
    (quad_eq (x:=little (pack t)) (congrArg little stored)).trans (unpack t)
  have r : pack (quad m ptr) = sig.take 32 := (packed m ptr).trans head
  simp only [compareHead,guard,fst,snd,lo,hi,↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some]
  change some (select (diff (quad m ptr) ((quad m (sp a+512)).1,
    (quad m (sp a+512)).2.1,t.2.2.1,t.2.2.2))).toNat = _
  rw [reloaded,show (t.1,t.2.1,t.2.2.1,t.2.2.2) = t from rfl,decision,r]

theorem comparedXY {ptr : Nat} (acc : Access a m) (len : sig.length = 64)
    (rd : allow m false ptr 32 = true)
    (head : get (bytes m) ptr 32 = sig.take 32)
    (apart : ptr+32 ≤ sp a+512 ∨ sp a+576 ≤ ptr)
    (loaded : loadXY a m = some (x,y)) :
    ∃ out w, compareXY ReturnPoint.text a m ptr = some (out,w) ∧
      ReturnPoint.executeXY ReturnPoint.text sig x y = some w ∧
      get (bytes out) (sp a+512) 32 = writeLE 32 (y%2^255 + x%2*2^255) ∧
      w = (if writeLE 32 (y%2^255 + x%2*2^255) = sig.take 32 then 0xffffffff else 5) ∧
      allow out = allow m := by
  let t := encoding (words x) (words y)
  obtain ⟨out,wr,perm,stored,away⟩ := written acc t
  have first : prepare a m = some t := prepared acc loaded
  have answer := comparedHead (sig:=sig) (acc.same perm) (by rw [perm,rd])
    ((away ptr (by omega)).trans head) stored
  have compressed : pack t = writeLE 32 (y%2^255 + x%2*2^255) := by
    rw [pack_eq,ReturnPoint.encoded]
  rw [compressed] at answer
  refine ⟨out,_,?_,ReturnPoint.coordinates sig len x y,stored.trans compressed,rfl,perm⟩
  simp only [compareXY,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,first,wr,answer]

#print axioms comparedXY
end Fastpq.Security.DeployReturn
