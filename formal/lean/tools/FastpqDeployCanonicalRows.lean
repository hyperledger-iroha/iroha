import FastpqDeployRootImage
import FastpqGuardCanonical

/-! Preserve the sign from LDRSB and both original vectors. STRB masks
only byte 31 of the stack copy. Subsequent LDRBs and LDPs use the copy. -/
namespace Fastpq.Security.DeployCanonicalRows
open NoritoProof (Bytes)
open WideStack (Stack get put)
open GuardRows (byte high addMasks)
open GuardScalar (word stack)
set_option maxRecDepth 16384
set_option maxHeartbeats 200000

def spill (m : Stack) (p : Nat) (key : Bytes) :=
  let n := put m p key
  put n (p+31) [n (p+31) &&& 127]

theorem at31 (m : Stack) (p : Nat) :
    byte (get m p 32) 31 = m (p+31) := by
  simp only [byte,WideStack.get,List.getElem?_map,List.getElem?_range (show 31 < 32 by decide),
    Option.map_some,Option.getD_some]

theorem stored (m : Stack) (p : Nat) (k : Bytes) (w : k.length = 32) :
    get (spill m p k) p 32 = stack k := by
  have raw := AffineFrame.read m p 32 k w
  have last : put m p k (p+31) = byte k 31 := by rw [← at31 (put m p k) p,raw]
  have cut : get (put m p k) p 31 = k.take 31 := by
    have first := congrArg (List.take 31) raw
    exact first
  have join (s : Stack) : get s p 32 = get s p 31 ++ [s (p+31)] := by
    simp only [WideStack.get,show List.range 32 = List.range 31 ++ [31] from List.range_succ,
      List.map_append,List.map_cons,List.map_nil]
  rw [join,spill,AffineFrame.apart _ _ _ _ _ (.inl (Nat.le_refl _)),cut,last]
  simp [stack,GuardRows.high,WideStack.put]

theorem outside (m : Stack) (p : Nat) (k : Bytes) (w : k.length = 32)
    (i : Nat) (h : i < p ∨ p+32 ≤ i) : spill m p k i = m i := by
  rw [spill,WideStack.outside _ _ _ _ (by simp only [List.length_cons,List.length_nil];omega),
    WideStack.outside _ _ _ _ (by omega)]

theorem low (k : Bytes) (w : k.length = 32) (i : Nat) (h : i < 31) :
    byte (stack k) i = byte k i := by
  rw [byte,stack,List.getElem?_append_left (by simp [w];omega),List.getElem?_take]
  simp only [h,↓reduceIte,byte]

theorem top (k : Bytes) (w : k.length = 32) : byte (stack k) 31 = GuardRows.high k := by
  rw [byte,stack,List.getElem?_append_right (by simp [w])]
  simp [w]


def extend (k : Bytes) :=
  let x := (byte k 31).toNat
  let w8 := if x < 128 then x else 2^32-256+x
  w8

structure Scan where
  w8 : Nat
  w9 : UInt8
  w10 : UInt8
  w11 : UInt8
  w12 : UInt8
  w13 : UInt8
  w14 : UInt8
  w15 : UInt8
  w16 : UInt8
  x17 : Nat
  eq : Bool
  v0 : Bytes
  v1 : Bytes

def scan (k saved : Bytes) : Scan :=
  let v0 := k.take 16
  let v2 := (k.drop 16).take 16
  let w11 := byte saved 30
  let hi := if w11 = 255 then 236 < (byte v0 0).toNat else False
  let v3 := ((v0 ++ v2).drop 1).take 16
  let q := v3.map (· == 255)
  let w10 := byte saved 24
  let d := (w10 :: (v2.drop 1).take 7).map (· == 255)
  let x17 := addMasks q d
  let w17 := byte saved 27 &&& byte saved 26
  let w0 := byte saved 29 &&& byte saved 28
  let w17 := (w0 &&& w17) &&& byte saved 25
  let eq := if hi then w17 = 255 else False
  ⟨extend k,byte saved 31,w10,w11,byte saved 27,byte saved 25,byte saved 26,
    byte saved 29,byte saved 28,x17,if eq then decide ((x17+2)%2^64 = 0) else false,v0,v2⟩

def signed (s : Scan) : Bool := decide (s.w8/2^31%2 = 1)

def checkOne (s : Scan) (lit : Bytes) :=
  let q := List.zipWith (· == ·) s.v0 lit
  let d := (s.v1.take 8).map (· == 0)
  let w8 := s.w11 ||| s.w9
  let x10 := addMasks q d
  let w9 := s.w13 ||| s.w14
  let w10 := s.w16 ||| s.w10
  let w9 := w10 ||| w9
  let w10 := s.w12 ||| s.w15
  let w9 := w9 ||| w10
  let eq := if (x10+2)%2^64 = 0 then w9 = 0 else False
  (w8,w9,x10,if eq then decide (w8 = 0) else false)

def checkMinus (s : Bytes) :=
  let x8 := word s 0 ^^^ (2^64-20)
  let x10 := word s 8
  let x9 := word s 16
  let x11 := word s 24 ^^^ (2^63-1)
  let x8 := x8 ||| (x10 ^^^ (2^64-1))
  let x9 := x11 ||| (x9 ^^^ (2^64-1))
  let x8 := x8 ||| x9
  (x8,x9,x10,x11,decide (x8 = 0))

theorem maximum (k : Bytes) (w : k.length = 32) :
    (scan k (stack k)).eq = GuardRows.maximum k := by
  simp only [scan,low k w 24 (by decide),low k w 25 (by decide),low k w 26 (by decide),
    low k w 27 (by decide),low k w 28 (by decide),low k w 29 (by decide),low k w 30 (by decide)]
  rfl

theorem one (k : Bytes) (w : k.length = 32) :
    (checkOne (scan k (stack k)) DeployWords.one).2.2.2 = GuardRows.one k := by
  simp only [scan,checkOne,top k w,low k w 24 (by decide),low k w 25 (by decide),
    low k w 26 (by decide),low k w 27 (by decide),low k w 28 (by decide),
    low k w 29 (by decide),low k w 30 (by decide)]
  rfl

theorem minus (k : Bytes) :
    (checkMinus (stack k)).2.2.2.2 = GuardScalar.minus k := rfl

#print axioms stored
#print axioms outside
#print axioms maximum
#print axioms one
#print axioms minus
end Fastpq.Security.DeployCanonicalRows
