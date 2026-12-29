import FastpqCompressRound

/-! Single-block path of sha512_compress_blocks. PC values are instruction
indices. The input view at X1 comprises sixteen LDR/REV pairs. X17 points
to a 128-byte stack ring. The remaining constants are the unread suffix
of the table at X2. -/
namespace Fastpq.Security.CompressLoop
open SignatureInput
open ShaSoft (Machine Ring save rotateRight)
open CompressCode (text)
set_option maxRecDepth 8192
set_option maxHeartbeats 1800000

def target (pc op bits shift : Nat) :=
  let i := op / 2^shift % 2^bits
  if i < 2^(bits-1) then pc+i else pc+i-2^bits

def jump (ws : List Nat) (pc : Nat) : Nat :=
  let op := ws[pc]?.getD 0
  if op/2^26 = 5 then target pc op 26 0 else target pc op 19 5

theorem branches : [1,18,29,43,91,100,104].map (jump text) =
    [116,30,105,92,19,44,64] := by rfl

/-- Four scaled loads at words 46, 51, 52 and 58 precede the store at
63. ADD W24 and ADD W27 truncate to 32 bits before the ANDs. -/
def expand (b : Ring) (t : Nat) : UInt64 :=
  let x22 := (t+1)%2^64
  let x24 := b (ShaSoft.slot ((t+14)%2^32))
  let x25 := rotateRight x24 19
  let x26 := ShaSoft.slot x22
  let x27 := b (ShaSoft.slot ((t+9)%2^32))
  let x26 := b x26
  let x28 := rotateRight x26 1
  let x30 := ShaSoft.slot t
  let x25 := x25 ^^^ rotateRight x24 61
  let x24 := x25 ^^^ (x24 >>> 6)
  let x25 := x28 ^^^ rotateRight x26 8
  let x28 := b x30
  let x25 := x25 ^^^ (x26 >>> 7)
  let x26 := x27+x28
  let x24 := x24+x26
  x24+x25

theorem offsets (t : Nat) (lo : 16 ≤ t) (hi : t < 80) :
    ShaSoft.slot ((t+14)%2^32) = ShaSoft.slot (t-2) ∧ ShaSoft.slot ((t+9)%2^32) = ShaSoft.slot (t-7) ∧
    ShaSoft.slot ((t+1)%2^64) = ShaSoft.slot (t-15) ∧ ShaSoft.slot t = ShaSoft.slot (t-16) := by
  unfold ShaSoft.slot
  exact ⟨Fin.ext (by dsimp; omega),Fin.ext (by dsimp; omega),
    Fin.ext (by dsimp; omega),Fin.ext (by dsimp; omega)⟩

theorem expanded (b : Ring) (t : Nat) (lo : 16 ≤ t) (hi : t < 80) :
    expand b t = ShaGraviola.next b t := by
  obtain ⟨a,d,c,e⟩ := offsets t lo hi
  simp only [expand,a,d,c,e,ShaGraviola.next,ShaGraviola.ssig1,ShaGraviola.ssig0,ShaSoft.add_eq]
  ac_rfl

def schedule (ws : List Nat) (input b : Ring) (t : Nat) : Option UInt64 := do
  guard ((ws.drop 98).take 3 = [0x910004b6,0xf1003cbf,0x54fff908])
  if t > 15 then
    guard (jump ws 100 = 44)
    guard ((ws.drop 44).take 20 = [
      0x110038b8,0x92400f18,0xf8787a38,0x93d84f19,0x92400eda,
      0x110024bb,0x92400f7b,0xf87b7a3b,0xf87a7a3a,0x93da075c,
      0x92400cbe,0xcad8f739,0xca581b38,0xcada2399,0xf87e7a3c,
      0xca5a1f39,0x8b1c037a,0x8b1a0318,0x8b190318,0xf83e7a38])
    return expand b t
  else
    guard ((ws.drop 101).take 4 = [0xf8657838,0xdac00f18,0xf8257a38,0x17ffffd8])
    guard (jump ws 104 = 64)
    return input (ShaSoft.slot t)

theorem word (input b : Ring) (t : Nat) (hi : t < 80) :
    schedule text input b t =
      some (if h : t < 16 then input ⟨t,h⟩ else ShaGraviola.next b t) := by
  by_cases h : t < 16
  · simp only [h,↓reduceDIte]
    rw [← show ShaSoft.slot t = ⟨t,h⟩ from Fin.ext (Nat.mod_eq_of_lt h)]
    unfold schedule
    simp only [show ¬ t > 15 from by omega,↓reduceIte]
    rfl
  · simp only [h,↓reduceDIte]
    rw [← expanded b t (by omega) hi]
    unfold schedule
    simp only [show t > 15 from by omega,↓reduceIte]
    rfl

def tick (ws : List Nat) (input : Ring) (m : Machine) (t : Nat) (k : UInt64) :
    Option (Machine × Nat × Nat) := do
  let w ← schedule ws input m.block t
  let (out,i) ← CompressRound.execute ws m.state t k w
  guard ((ws.drop 90).take 2 = [0xf10142df,0x54fff700])
  return (⟨save m.block t w,out⟩,i.toNat,if i.toNat = 80 then jump ws 91 else 92)

theorem iteration (input : Ring) (m : Machine) (t : Nat) (k : UInt64) (hi : t < 80) :
    tick text input m t k =
      some (ShaGraviola.tick input m t k,t+1,if t+1 = 80 then 19 else 92) := by
  have inc : (t.toUInt64+1).toNat = t+1 := by
    simp only [UInt64.toNat_add,UInt64.toNat_one,UInt64.toNat_ofNat']
    omega
  simp only [tick,word input m.block t hi,bind,Option.bind_some,CompressRound.round,inc]
  rfl

def run (ws : List Nat) (input : Ring) (m : Machine) (t pc : Nat) :
    List UInt64 → Option Machine
  | [] => if pc = 19 then some m else none
  | k::ks => do
    guard (pc = 92)
    let (n,i,next) ← tick ws input m t k
    run ws input n i next ks

theorem loop (input : Ring) (m : Machine) (t : Nat) (ks : List UInt64)
    (count : t+ks.length = 80) :
    run text input m t (if t = 80 then 19 else 92) ks =
      some (ShaGraviola.run input m t ks) := by
  induction ks generalizing t m with
  | nil =>
    simp only [List.length_nil,Nat.add_zero] at count
    subst t; rfl
  | cons k ks ih =>
    rw [List.length_cons] at count
    have lt : t < 80 := by omega
    simp only [show t ≠ 80 from by omega,↓reduceIte]
    rw [run,ShaGraviola.run]
    simp only [guard,↓reduceIte,pure,bind,Option.bind_some,iteration _ _ _ _ lt]
    exact ih _ _ (by omega)

end Fastpq.Security.CompressLoop
