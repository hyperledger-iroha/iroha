import FastpqWideCode
import FastpqWideEstimate
import FastpqWideLink

/-! The checked path of the eight-word call. A live branch state contains
the remaining count and the four result words. Instruction fetches use
the linked text, including the backward branch and final jump. -/
namespace Fastpq.Security.WideTrace
open WideCode (Quad CPU run start)
open WideLink (text)
open WideEstimate (v firstQ nextQ nextTop)
open WideLimbs (adcs csel finish n0 n1)
open SignatureInput (order)
set_option maxRecDepth 32768
set_option maxHeartbeats 1350000

def top (e f g h : UInt64) : Quad :=
  finish false e.toNat f.toNat g.toNat (h.toNat % 2^60) (firstQ h.toNat)

def takeWord (r : Quad) (x : UInt64) : Quad :=
  finish true x.toNat r.1 r.2.1 (nextTop r.2.2.1 r.2.2.2) (nextQ r.2.2.1 r.2.2.2)

def live (k : Nat) (u : Quad) : CPU :=
  { pc := if k = 0 then 73 else 48, k, x3 := u.1, x4 := u.2.1,
    x5 := u.2.2.1, x6 := u.2.2.2, x11 := n0, x12 := n1 }

def store (u : Quad) : CPU :=
  {live 0 u with pc := 89, output := [u.1,u.2.1,u.2.2.1,u.2.2.2]}

def high (e f g h : UInt64) : CPU :=
  {pc := 28, k := 4, x3 := e.toNat, x4 := f.toNat, x5 := g.toNat, x6 := h.toNat,
   x7 := 4, x11 := n0, x12 := n1, c := 1}

def times (r : CPU) (q : Nat) : CPU :=
  let p := WideLimbs.product q
  {r with pc := r.pc+6, x7 := p.1, x8 := p.2.1, x9 := p.2.2,
          c := (WideLimbs.adcs (WideLimbs.mul n1 q) (WideLimbs.umulh n0 q) 0).2}

def initQ (r : CPU) : CPU :=
  {r with pc := 30, x13 := firstQ r.x6, x6 := r.x6 % 2^60}

def shiftQ (r : CPU) : CPU :=
  {r with pc := 53, x13 := nextQ r.x5 r.x6, x5 := nextTop r.x5 r.x6, x6 := r.x6/2^60*2^60}

def loaded (e f g h : UInt64) : CPU :=
  {pc := 20, k := 4, x3 := e.toNat, x4 := f.toNat, x5 := g.toNat, x6 := h.toNat, x7 := 4, c := 1}

private theorem advance (xs : List UInt64) (s : CPU) (u : CPU) (n m : Nat)
    (eq : run text xs s n = some u) : run text xs s (n+m) = run text xs u m := by
  rw [WideCode.split,eq,Option.bind_some]

theorem load (a b c d e f g h : UInt64) :
    run text [a,b,c,d,e,f,g,h] start 15 = some (high e f g h) := by
  rw [advance _ _ {pc := 15, k := 8, c := 1} 2 13 (by rfl)]
  rw [advance _ _ {pc := 16, k := 4, c := 1} 1 12 (by rfl)]
  rw [advance _ _ {pc := 18, k := 4, x7 := 4, c := 1} 2 10 (by rfl)]
  rw [advance _ _ (loaded e f g h) 2 8 (by rfl)]
  let m := WideCode.insert16
  let lo := m (m (m 0xd3ed 0x5cf5 16) 0x631a 32) 0x5812 48
  let hi := m (m (m 0x9cd6 0xa2f7 16) 0xf9de 32) 0x14de 48
  rw [advance _ _ {loaded e f g h with pc := 24, x11 := lo} 4 4 (by rfl)]
  rw [advance _ _ {loaded e f g h with pc := 28, x11 := lo, x12 := hi} 4 0 (by rfl)]
  have low : lo = n0 := by unfold lo m n0; decide +kernel
  have highEq : hi = n1 := by unfold hi m n1; decide +kernel
  rw [low,highEq]
  rfl

theorem firstProduct (xs : List UInt64) (e f g h : UInt64) :
    let r := initQ (high e f g h)
    run text xs (high e f g h) 8 = some (times r r.x13) := by rfl


theorem loopProduct (xs : List UInt64) (k : Nat) (u : Quad) :
    let r := shiftQ (live (k+1) u)
    run text xs (live (k+1) u) 11 = some (times r r.x13) := by rfl


abbrev Difference := Nat × Nat × Nat × Nat × Nat

def initDiff (r : CPU) (z : Difference) : CPU :=
  {r with pc := 40, k := 4, x3 := z.1, x4 := z.2.1, x5 := z.2.2.1, x6 := z.2.2.2.1,
          c := z.2.2.2.2, x11 := n0, x12 := n1}

def stepDiff (r : CPU) (k : Nat) (z : Difference) : CPU :=
  {r with pc := 65, k, x7 := z.1, x8 := z.2.1, x9 := z.2.2.1, x10 := z.2.2.2.1,
          c := z.2.2.2.2, x11 := n0, x12 := n1}

theorem initAdd (xs : List UInt64) (r : CPU) (z : Difference) :
    run text xs (initDiff r z) 8 = some (live 4 (WideLimbs.addback false z)) := by
  let b := {initDiff r z with pc := 42, x7 := csel n0 z.2.2.2.2, x8 := csel n1 z.2.2.2.2}
  rw [advance _ _ b 2 6 (by rfl)]
  let l := adcs b.x3 b.x7 0
  let m := adcs b.x4 b.x8 l.2
  let p := {b with pc := 44, x3 := l.1, x4 := m.1, c := m.2}
  rw [advance _ _ p 2 4 (by rfl)]
  rfl

theorem stepAdd (xs : List UInt64) (r : CPU) (k : Nat) (z : Difference) :
    run text xs (stepDiff r k z) 8 = some (live k (WideLimbs.addback true z)) := by
  let b := {stepDiff r k z with pc := 67, x3 := csel n0 z.2.2.2.2, x4 := csel n1 z.2.2.2.2}
  rw [advance _ _ b 2 6 (by rfl)]
  let l := adcs b.x7 b.x3 0
  let m := adcs b.x8 b.x4 l.2
  let p := {b with pc := 70, x3 := l.1, x4 := m.1, x6 := b.x4 &&& 0x1000000000000000, c := m.2}
  rw [advance _ _ p 3 3 (by rfl)]
  rfl


theorem firstEnd (xs : List UInt64) (e f g h : UInt64) :
    let r := initQ (high e f g h)
    run text xs (times r r.x13) 12 = some (live 4 (top e f g h)) := by
  let r := initQ (high e f g h)
  let s := times r r.x13
  let x := WideLimbs.subtract e.toNat f.toNat g.toNat r.x6 (WideLimbs.product r.x13)
  dsimp only
  rw [advance _ _ (initDiff s x) 4 8 (by rfl)]
  exact initAdd xs s x

theorem loopEnd (xs : List UInt64) (k : Nat) (u : Quad) (x : UInt64) :
    let r := shiftQ (live (k+1) u)
    let s := times r r.x13
    run text xs {s with pc := 61, k, x13 := x.toNat} 12 =
      some (live k (takeWord u x)) := by
  let r := shiftQ (live (k+1) u)
  let s := {times r r.x13 with pc := 61, k, x13 := x.toNat}
  let t := WideLimbs.subtract x.toNat u.1 u.2.1 r.x5 (WideLimbs.product r.x13)
  dsimp only
  rw [advance _ _ (stepDiff s k t) 4 8 (by rfl)]
  exact stepAdd xs s k t

theorem setup (a b c d e f g h : UInt64) :
    run text [a,b,c,d,e,f,g,h] start 35 = some (live 4 (top e f g h)) := by
  rw [advance _ _ _ 15 20 (load ..),advance _ _ _ 8 12 (firstProduct ..)]
  exact firstEnd ..

theorem iteration (xs : List UInt64) (k : Nat) (u : Quad) (x : UInt64)
    (small : k < 4) (rd : xs[k]? = some x) :
    run text xs (live (k+1) u) 25 = some (live k (takeWord u x)) := by
  let r := shiftQ (live (k+1) u)
  let s := times r r.x13
  have idx : (k+1+2^64-1)%2^64 = k := by omega
  have next : run text xs s 2 = some {s with pc := 61, k, x13 := x.toNat} := by
    let t := {s with pc := 60, k := (k+1+2^64-1)%2^64}
    rw [advance _ _ t 1 1 (by rfl)]
    change (xs[(k+1+2^64-1)%2^64]?.map (fun d => {t with pc := 61, x13 := d.toNat})).bind (fun v => run text xs v 0) = _
    dsimp only [t]
    rw [idx,rd]
    rfl
  rw [advance _ _ _ 11 14 (loopProduct xs k u),advance _ _ _ 2 12 next]
  exact loopEnd ..

theorem writeback (xs : List UInt64) (u : Quad) :
    run text xs (live 0 u) 3 = some (store u) := by rfl

def reduced (a b c d e f g h : UInt64) :=
  [d,c,b,a].foldl takeWord (top e f g h)

theorem trace (a b c d e f g h : UInt64) :
    run text [a,b,c,d,e,f,g,h] start 138 = some (store (reduced a b c d e f g h)) := by
  rw [WideCode.split _ _ _ 35 103,setup,Option.bind_some,
    WideCode.split _ _ _ 25 78,iteration _ 3 _ d (by decide) rfl,Option.bind_some,
    WideCode.split _ _ _ 25 53,iteration _ 2 _ c (by decide) rfl,Option.bind_some,
    WideCode.split _ _ _ 25 28,iteration _ 1 _ b (by decide) rfl,Option.bind_some,
    WideCode.split _ _ _ 25 3,iteration _ 0 _ a (by decide) rfl,Option.bind_some,writeback]
  rfl

end Fastpq.Security.WideTrace
