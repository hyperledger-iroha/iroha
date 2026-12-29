import FastpqScalarWords

/-! Graviola 0.4.5 VerifyingKey::verify after edwards25519_scalarmuldouble.
The kernel has written eight little-endian words at SP + 512 and restored
X19 to the signature pointer. The caller overwrites the X coordinate with
the compressed point, compares it with R and branches to word 5815.
TODO: derive the two affine coordinates from the native group operation. -/
namespace Fastpq.Security.ReturnPoint
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open SignatureInput (Point compress invert mul prime)
open ScalarWords (value load)
set_option maxRecDepth 16384
set_option maxHeartbeats 1500000

def text : List Nat := [
  0xf94103e8,0xf9411be9,0xf9411fea,0xb341010a,0x3dc08be0,0x3d8083e0,
  0xf9010be9,0xf9010fea,0xa9402e68,0xf94103ec,0xf94107ed,0xca0c0108,
  0xca0d016b,0xa941366c,0xca090189,0xca0a01aa,0xaa0b0108,0xaa0a0129,
  0xaa090108,0xf100011f,0x528000a8,0x5a9f1100,0x14000002]

/-- BFI X10, X8, #63, #1 implements the mask and shift in EdwardsPoint::compress. -/
def bfi (x y : UInt64) := (x <<< 63) ||| (y &&& 0x7fffffffffffffff)

theorem insert (x y : UInt64) :
    (bfi x y).toNat = x.toNat%2 * 2^63 + y.toNat%2^63 := by
  rw [bfi,UInt64.toNat_or,UInt64.toNat_shiftLeft,UInt64.toNat_and]
  change ((x.toNat <<< 63) % 2^64 ||| (y.toNat &&& (2^63 - 1))) = _
  rw [Nat.and_two_pow_sub_one_eq_mod,Nat.shiftLeft_eq]
  have cut : x.toNat * 2^63 % 2^64 = (x.toNat%2) <<< 63 := by
    rw [Nat.shiftLeft_eq]
    exact Nat.mul_mod_mul_right (2^63) x.toNat 2
  rw [cut,← Nat.shiftLeft_add_eq_or_of_lt (Nat.mod_lt _ (by decide : 0 < 2^63)),
    Nat.shiftLeft_eq]

abbrev Words := UInt64 × UInt64 × UInt64 × UInt64

def words (n : Nat) : Words :=
  (n.toUInt64, (n/2^64).toUInt64, (n/2^128).toUInt64, (n/2^192).toUInt64)

def limbs (r : Words) := [r.1,r.2.1,r.2.2.1,r.2.2.2]

def encoding (x y : Words) : Words :=
  (y.1,y.2.1,y.2.2.1,bfi x.1 y.2.2.2)

theorem encoded (x y : Nat) :
    value (limbs (encoding (words x) (words y))) = y%2^255 + x%2*2^255 := by
  simp only [limbs,encoding,words,value,insert,Nat.toUInt64,UInt64.toNat_ofNat']
  omega

def diff (r t : Words) : UInt64 :=
  ((r.1 ^^^ t.1) ||| (r.2.1 ^^^ t.2.1)) |||
  ((r.2.2.1 ^^^ t.2.2.1) ||| (r.2.2.2 ^^^ t.2.2.2))

theorem equal (r t : Words) : diff r t = 0 ↔ value (limbs r) = value (limbs t) := by
  obtain ⟨a,b,c,d⟩ := r
  obtain ⟨e,f,g,h⟩ := t
  simp only [diff,UInt64.or_eq_zero_iff,UInt64.xor_eq_zero_iff,limbs,value]
  simp only [← UInt64.toNat_inj]
  have ha := a.toNat_lt
  have hb := b.toNat_lt
  have hc := c.toNat_lt
  have he := e.toNat_lt
  have hf := f.toNat_lt
  have hg := g.toNat_lt
  omega

/-- Eight-byte cells keyed by byte offset from SP. The two Q0 lanes retain
the order of the adjacent 64-bit words. Cells outside the buffer are arbitrary. -/
abbrev Stack := Nat → UInt64

def put (s : Stack) (i : Nat) (v : UInt64) : Stack := fun j => if j = i then v else s j

def place (s : Stack) (x y : Words) : Stack :=
  fun i => match i with
  | 512 => x.1
  | 520 => x.2.1
  | 528 => x.2.2.1
  | 536 => x.2.2.2
  | 544 => y.1
  | 552 => y.2.1
  | 560 => y.2.2.1
  | 568 => y.2.2.2
  | _ => s i

structure CPU where
  stack : Stack
  pc : Nat := 5791
  x8 : UInt64 := 0
  x9 : UInt64 := 0
  x10 : UInt64 := 0
  x11 : UInt64 := 0
  x12 : UInt64 := 0
  x13 : UInt64 := 0
  q0 : UInt64 × UInt64 := (0,0)
  zero : Bool := false
  w0 : UInt32 := 0

/-- X19 points to the first limb of R. The final branch skips MOV W0, #5
on the separate scalar rejection path. -/
def step (r : Words) (c : CPU) (instruction : Nat) : Option CPU :=
  let t := {c with pc := c.pc+1}
  match instruction with
  | 0xf94103e8 => some {t with x8 := c.stack 512}
  | 0xf9411be9 => some {t with x9 := c.stack 560}
  | 0xf9411fea => some {t with x10 := c.stack 568}
  | 0xb341010a => some {t with x10 := bfi c.x8 c.x10}
  | 0x3dc08be0 => some {t with q0 := (c.stack 544,c.stack 552)}
  | 0x3d8083e0 => some {t with stack := put (put c.stack 512 c.q0.1) 520 c.q0.2}
  | 0xf9010be9 => some {t with stack := put c.stack 528 c.x9}
  | 0xf9010fea => some {t with stack := put c.stack 536 c.x10}
  | 0xa9402e68 => some {t with x8 := r.1, x11 := r.2.1}
  | 0xf94103ec => some {t with x12 := c.stack 512}
  | 0xf94107ed => some {t with x13 := c.stack 520}
  | 0xca0c0108 => some {t with x8 := c.x8 ^^^ c.x12}
  | 0xca0d016b => some {t with x11 := c.x11 ^^^ c.x13}
  | 0xa941366c => some {t with x12 := r.2.2.1, x13 := r.2.2.2}
  | 0xca090189 => some {t with x9 := c.x12 ^^^ c.x9}
  | 0xca0a01aa => some {t with x10 := c.x13 ^^^ c.x10}
  | 0xaa0b0108 => some {t with x8 := c.x8 ||| c.x11}
  | 0xaa0a0129 => some {t with x9 := c.x9 ||| c.x10}
  | 0xaa090108 => some {t with x8 := c.x8 ||| c.x9}
  | 0xf100011f => some {t with zero := decide (c.x8 = 0)}
  | 0x528000a8 => some {t with x8 := 5}
  | 0x5a9f1100 => some {t with w0 := if !c.zero then c.x8.toUInt32 else ~~~(0 : UInt32)}
  | 0x14000002 => some {c with pc := c.pc+2}
  | _ => none

def run (code : List Nat) (r x y : Words) (s : CPU) :=
  code.foldlM (step r) {s with stack := place s.stack x y, pc := 5791}

def stored (s : Stack) (t : Words) :=
  put (put (put (put s 512 t.1) 520 t.2.1) 528 t.2.2.1) 536 t.2.2.2

def select (d : UInt64) : UInt32 :=
  if !(decide (d = 0)) then 5 else ~~~(0 : UInt32)

theorem trace (r x y : Words) (s : CPU) :
    (run text r x y s).map (fun c => (c.stack,c.pc,c.w0)) =
      some (stored (place s.stack x y) (encoding x y),5815,select (diff r (encoding x y))) := by
  rfl

theorem untouched (s : Stack) (t : Words) (i : Nat) (out : i < 512 ∨ 544 ≤ i) :
    stored s t i = s i := by
  simp only [stored,put]
  repeat
    first | rfl | omega | split

/-- Serialize the two Q0 lanes and the two scalar stores separately. -/
def memory (s : Stack) (offset : Nat) : Bytes :=
  writeLE 8 (s offset).toNat ++ (writeLE 8 (s (offset+8)).toNat ++
    (writeLE 8 (s (offset+16)).toNat ++ writeLE 8 (s (offset+24)).toNat))

theorem readBack (s : Stack) (i : Nat) :
    memory s i = writeLE 32 (value [s i,s (i+8),s (i+16),s (i+24)]) := by
  have a := (CompactFields.write_little (memory s i)).1
  have size : (memory s i).length = 32 := by simp [memory, CompactFields.width]
  have read : little (memory s i) = value [s i,s (i+8),s (i+16),s (i+24)] := by
    rw [memory,SignatureInput.little_append,SignatureInput.little_append,
      SignatureInput.little_append]
    simp only [CompactFields.width,CompactFields.little_write 8 _ (s i).toNat_lt,
      CompactFields.little_write 8 _ (s (i+8)).toNat_lt,
      CompactFields.little_write 8 _ (s (i+16)).toNat_lt,
      CompactFields.little_write 8 _ (s (i+24)).toNat_lt,value,Nat.mul_zero,Nat.add_zero]
  rw [size,read] at a
  exact a.symm

theorem output (r : Words) (x y : Nat) (s : CPU) :
    (run text r (words x) (words y) s).map (fun c => memory c.stack 512) =
      some (writeLE 32 (y%2^255 + x%2*2^255)) := by
  have h := congrArg (Option.map (fun c => memory c.1 512)) (trace r (words x) (words y) s)
  rw [Option.map_map,Option.map_some,readBack] at h
  rw [← encoded]
  exact h

def answer (code : List Nat) (r x y : Words) (s : CPU) : Option Nat := do
  let c ← run code r x y s
  guard (c.pc = 5815)
  return c.w0.toNat

theorem table (r x y : Words) (s : CPU) :
    answer text r x y s =
      some (if value (limbs (encoding x y)) = value (limbs r) then 0xffffffff else 5) := by
  have h := trace r x y s
  cases hr : run text r x y s with
  | none => rw [hr] at h; contradiction
  | some c =>
    rw [hr,Option.map_some] at h
    obtain ⟨_,pc,eq⟩ := Prod.mk.inj (Option.some.inj h) |>.imp_right Prod.mk.inj
    simp only [answer,hr,bind,Option.bind_some,pc,eq,select]
    by_cases ok : value (limbs (encoding x y)) = value (limbs r)
    · simp only [ok,↓reduceIte,(equal _ _).mpr ok.symm]
      rfl
    · have bad : diff r (encoding x y) ≠ 0 := fun zero => ok ((equal _ _).mp zero).symm
      simp only [ok,↓reduceIte,decide_eq_false bad]
      rfl

/-- The inline asm returns X and Y in eight u64 limbs. Read R as two
pairs of words from the immutable signature. -/
def executeXY (code : List Nat) (sig : Bytes) (x y : Nat) : Option Nat :=
  if sig.length = 64 then
    match load 4 (sig.take 32) with
    | [a,b,c,d] => answer code (a,b,c,d) (words x) (words y) {stack := fun _ => 0}
    | _ => none
  else none

theorem coordinates (sig : Bytes) (n : sig.length = 64) (x y : Nat) :
    executeXY text sig x y =
      some (if writeLE 32 (y%2^255 + x%2*2^255) = sig.take 32 then 0xffffffff else 5) := by
  have size : (sig.take 32).length = 32 := by rw [List.length_take,n]; rfl
  have count := ScalarWords.count 4 (sig.take 32)
  have read := ScalarWords.read 4 (sig.take 32) size
  simp only [executeXY,n,↓reduceIte]
  generalize load 4 (sig.take 32) = xs at count read ⊢
  obtain _|⟨a,_|⟨b,_|⟨c,_|⟨d,_|⟨e,rest⟩⟩⟩⟩⟩ := xs <;>
    simp only [List.length_cons,List.length_nil] at count <;> try omega
  have same : y%2^255 + x%2*2^255 = little (sig.take 32) ↔
      writeLE 32 (y%2^255 + x%2*2^255) = sig.take 32 := by
    constructor
    · intro h
      have back := (CompactFields.write_little (sig.take 32)).1
      rw [size] at back
      rw [h,back]
    · intro h
      rw [← h,CompactFields.little_write 32 _ (by omega)]
  simp only [table,encoded,show value (limbs (a,b,c,d)) = little (sig.take 32) from read,same]

/-- The specification supplies the group result in extended coordinates.
Only the canonical affine coordinates enter the instruction trace. -/
def execute (code : List Nat) (sig : Bytes) (p : Point) : Option Nat :=
  let inv := invert p.z
  executeXY code sig (mul p.x inv) (mul p.y inv)

theorem result (sig : Bytes) (n : sig.length = 64) (p : Point) :
    execute text sig p = some (if compress p = sig.take 32 then 0xffffffff else 5) := by
  have hy : mul p.y (invert p.z) < prime := Nat.mod_lt _ (by decide)
  rw [execute,coordinates _ n,Nat.mod_eq_of_lt (Nat.lt_trans hy (by decide : prime < 2^255))]
  rfl

end Fastpq.Security.ReturnPoint
