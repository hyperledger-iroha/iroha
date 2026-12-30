import FastpqDeployUpdateBank

/-! Four little-endian STP pairs occupy offsets 128 through 191 in
the 192-byte update frame. The physical registers are 64-bit words
even when the caller supplies arbitrary natural numbers for scratch. -/
namespace Fastpq.Security.DeploySpill
open ContextUpdate (Saved)
open ScalarMachine (Caller)
open DeployUpdate (startBank issueAt)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 700000

def normalize (r : Saved) : Saved :=
  ⟨r.x19%2^64,r.x20%2^64,r.x21%2^64,r.x22%2^64,r.x23%2^64,r.x24%2^64,r.x29%2^64,r.x30%2^64⟩

private def pair (p : Nat × Nat) :=
  writeLE 8 (p.1%2^64) ++ writeLE 8 (p.2%2^64)

def encode (r : Saved) : Bytes :=
  [(r.x24,r.x23),(r.x22,r.x21),(r.x20,r.x19),(r.x29,r.x30)].flatMap pair

private def readPair (v : Bytes) (i : Nat) :=
  let rest := v.drop i
  (little (rest.take 8),little ((rest.drop 8).take 8))

def decode (v : Bytes) : Option Saved := do
  guard (v.length = 64)
  let (x29,x30) := readPair v 48
  let (x20,x19) := readPair v 32
  let (x22,x21) := readPair v 16
  let (x24,x23) := readPair v 0
  return ⟨x19,x20,x21,x22,x23,x24,x29,x30⟩

theorem width (r : Saved) : (encode r).length = 64 := by
  simp only [encode,List.flatMap_cons,List.flatMap_nil,pair,List.length_append,
    CompactFields.width,List.length_nil]

private theorem first (x y : Nat) (v : Bytes) :
    readPair (pair (x,y) ++ v) 0 = (x%2^64,y%2^64) := by
  have word (n : Nat) : little (writeLE 8 (n%2^64)) = n%2^64 :=
    CompactFields.little_write 8 _ (Nat.mod_lt n (by decide : 0 < 2^64))
  simp only [readPair,List.drop_zero,pair,List.append_assoc,
    List.take_left' (CompactFields.width 8 (x%2^64)),
    List.drop_left' (CompactFields.width 8 (x%2^64)),
    List.take_left' (CompactFields.width 8 (y%2^64)),word]

private theorem skip (p : Nat × Nat) (v : Bytes) (n : Nat) (lo : 16 ≤ n) :
    readPair (pair p ++ v) n = readPair v (n-16) := by
  have len : (pair p).length = 16 := by simp [pair,CompactFields.width]
  have tail : (pair p ++ v).drop n = v.drop (n-16) := by
    conv => lhs; arg 1; rw [show n = (pair p).length + (n-16) by omega]
    rw [List.drop_length_add_append]
  rw [readPair,tail]
  rfl

theorem roundtrip (r : Saved) : decode (encode r) = some (normalize r) := by
  rw [decode,width]
  simp (disch := decide) only [encode,List.flatMap_cons,List.flatMap_nil,skip,Nat.reduceSub,
    first,normalize,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

theorem loaded (d : Stack) (p : Nat) (r : Saved) :
    decode (get (WideStack.put d p (encode r)) p 64) = some (normalize r) := by
  rw [AffineFrame.read _ _ _ _ (width r),roundtrip]

theorem exactWords (d : Stack) (p : Nat) (x19 x20 x21 x22 x23 x24 x29 x30 : UInt64) :
    let r : Saved := ⟨x19.toNat,x20.toNat,x21.toNat,x22.toNat,
      x23.toNat,x24.toNat,x29.toNat,x30.toNat⟩
    decode (get (WideStack.put d p (encode r)) p 64) = some r := by
  intro r
  have fit (v : UInt64) : v.toNat%2^64 = v.toNat := Nat.mod_eq_of_lt v.toNat_lt
  simp only [loaded,r,normalize,fit]

def bank (v : Nat → Nat) : Nat → Nat := fun i => v i%2^64

theorem bank_idem (v : Nat → Nat) : bank (bank v) = bank v := by
  funext i
  exact Nat.mod_mod _ _

theorem restored (a : Caller) (s : Nat) (v : Nat → Nat) {lr : Nat} (lim : lr < 2^64) :
    normalize {startBank a s v with x30 := lr} = {startBank a s (bank v) with x30 := lr} := by
  have fit (x : UInt64) : x.toNat%2^64 = x.toNat := Nat.mod_eq_of_lt x.toNat_lt
  simp only [normalize,startBank,bank,fit,Nat.mod_eq_of_lt lim]

theorem issued (a : Caller) (s : Nat) (v : Nat → Nat) {lr : Nat} (lim : lr < 2^64)
    (base : Nat) (ops : List DeployArgs.Op) :
    issueAt s base (normalize {startBank a s v with x30 := lr}) ops =
      issueAt s base {startBank a s v with x30 := lr} ops := by
  rw [restored a s v lim]
  have same : DeployUpdate.file {startBank a s (bank v) with x30 := lr} =
      DeployUpdate.file {startBank a s v with x30 := lr} := by
    funext i
    simp only [DeployUpdate.file.eq_def,startBank]
  rw [issueAt,issueAt,same]

#print axioms width
#print axioms roundtrip
#print axioms loaded
#print axioms exactWords
#print axioms bank_idem
#print axioms restored
#print axioms issued
end Fastpq.Security.DeploySpill
