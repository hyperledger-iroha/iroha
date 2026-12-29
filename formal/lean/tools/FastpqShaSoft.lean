import FastpqSignatureInput

/-! RustCrypto sha2 0.11.1, sha512/soft/unroll.rs.

The default software backend reuses a sixteen-word block. At round i ≥ 16
the four reads all precede the store to slot i % 16. The ring invariant
relates every live word to the append-only schedule, including when the
first and last still-live words straddle slot zero. The constant list
models the values read from K64. The input words, immutable constant loads
and output byte writer are the interfaces to this computation. -/

namespace Fastpq.Security.ShaSoft
open SignatureInput
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 4096
set_option maxHeartbeats 1000000

def rotateRight (x : UInt64) (n : Nat) : UInt64 :=
  UInt64.ofBitVec (x.toBitVec.rotateRight n)

def wrappingAdd (x y : UInt64) : UInt64 :=
  UInt64.ofBitVec (x.toBitVec + y.toBitVec)

theorem rotate_eq (x : UInt64) (n : Nat) (lo : 0 < n) (hi : n < 64) :
    rotateRight x n = Sha.rot x n.toUInt64 := by
  apply UInt64.toBitVec_inj.mp
  rw [rotateRight,UInt64.toBitVec_ofBitVec,BitVec.rotateRight_def,Nat.mod_eq_of_lt hi,
    Sha.rot,UInt64.toBitVec_or,UInt64.toBitVec_shiftRight,UInt64.toBitVec_shiftLeft,
    BitVec.ushiftRight_eq',BitVec.shiftLeft_eq']
  congr 2
  · simp only [BitVec.toNat_umod,UInt64.toNat_toBitVec,UInt64.toNat_ofNat']
    change n = (n % 2^64) % 64
    omega
  · simp only [BitVec.toNat_umod,UInt64.toNat_toBitVec,UInt64.toNat_sub,
      UInt64.toNat_ofNat']
    change 64-n = ((2^64 - n%2^64 + 64)%2^64)%64
    omega

theorem add_eq (x y : UInt64) : wrappingAdd x y = x + y := by rfl

/-- The eight assignments read the pre-assignment state. In particular
the new e uses the old d and the new a uses the two saved temporaries. -/
def step (s : Sha.State) (k w : UInt64) : Sha.State :=
  let s1 := rotateRight s.e 14 ^^^ rotateRight s.e 18 ^^^ rotateRight s.e 41
  let ch := (s.e &&& s.f) ^^^ ((~~~s.e) &&& s.g)
  let t1 := wrappingAdd (wrappingAdd (wrappingAdd (wrappingAdd s1 ch) k) w) s.h
  let s0 := rotateRight s.a 28 ^^^ rotateRight s.a 34 ^^^ rotateRight s.a 39
  let maj := (s.a &&& s.b) ^^^ (s.a &&& s.c) ^^^ (s.b &&& s.c)
  let t2 := wrappingAdd s0 maj
  let h := s.g
  let g := s.f
  let f := s.e
  let e := wrappingAdd s.d t1
  let d := s.c
  let c := s.b
  let b := s.a
  let a := wrappingAdd t1 t2
  ⟨a,b,c,d,e,f,g,h⟩

theorem step_eq (s : Sha.State) (k w : UInt64) : step s k w = Sha.step s k w := by
  unfold step
  rw [rotate_eq _ 14 (by decide) (by decide),rotate_eq _ 18 (by decide) (by decide),
    rotate_eq _ 41 (by decide) (by decide),rotate_eq _ 28 (by decide) (by decide),
    rotate_eq _ 34 (by decide) (by decide),rotate_eq _ 39 (by decide) (by decide)]
  rfl

abbrev Ring := Fin 16 → UInt64

def slot (i : Nat) : Fin 16 := ⟨i % 16,Nat.mod_lt _ (by decide)⟩

def load (ws : Array UInt64) : Ring := fun p => ws[p.val]!

def save (b : Ring) (i : Nat) (w : UInt64) : Ring :=
  fun p => if p = slot i then w else b p

def next (b : Ring) (i : Nat) : UInt64 :=
  let w15 := b (slot (i - 15))
  let s0 := rotateRight w15 1 ^^^ rotateRight w15 8 ^^^ (w15 >>> 7)
  let w2 := b (slot (i - 2))
  let s1 := rotateRight w2 19 ^^^ rotateRight w2 61 ^^^ (w2 >>> 6)
  wrappingAdd (wrappingAdd (wrappingAdd (b (slot i)) s0) (b (slot (i - 7)))) s1

def window (ws : Array UInt64) (j : Nat) (b : Ring) : Prop :=
  ws.size = j + 16 ∧ ∀ t, t < 16 → b (slot (j+t)) = ws[j+t]!

theorem start {ws : Array UInt64} (width : ws.size = 16) : window ws 0 (load ws) := by
  refine ⟨width,fun t small => ?_⟩
  simp only [load,slot,Nat.zero_add,Nat.mod_eq_of_lt small]

theorem wrap (j : Nat) : slot (j+16) = slot j := by
  apply Fin.ext
  simp [slot]

theorem word {ws : Array UInt64} {j : Nat} {b : Ring} (win : window ws j b) :
    Sha.expand ws j = ws.push (next b (j+16)) := by
  have read := win.2
  dsimp only [next]
  rw [rotate_eq _ 1 (by decide) (by decide),rotate_eq _ 8 (by decide) (by decide),
    rotate_eq _ 19 (by decide) (by decide),rotate_eq _ 61 (by decide) (by decide)]
  rw [show j+16-15 = j+1 from by omega,show j+16-2 = j+14 from by omega,
    show j+16-7 = j+9 from by omega,wrap,read 1 (by decide),read 14 (by decide),
    read 9 (by decide),show b (slot j) = ws[j]! from read 0 (by decide)]
  rfl

/-- None of the other fifteen words aliases the replacement slot. -/
theorem retained (j t : Nat) (small : t < 15) :
    slot (j+1+t) ≠ slot (j+16) := by
  intro eq
  have same := congrArg Fin.val eq
  simp only [slot] at same
  omega

theorem advance {ws : Array UInt64} {j : Nat} {b : Ring} (win : window ws j b) :
    window (Sha.expand ws j) (j+1) (save b (j+16) (next b (j+16))) := by
  rw [word win]
  obtain ⟨size,read⟩ := win
  refine ⟨by rw [Array.size_push,size],fun t small => ?_⟩
  rw [getElem!_pos _ _ (by rw [Array.size_push,size]; omega),Array.getElem_push]
  by_cases old : t < 15
  · have bound : j + 1 + t < ws.size := by omega
    simp only [bound,save,retained j t old,↓reduceDIte,↓reduceIte]
    rw [← getElem!_pos ws _ bound,
      show j+1+t = j+(t+1) from by omega,read (t+1) (by omega)]
  · have gone : ¬ j + 1 + t < ws.size := by omega
    have same : slot (j+1+t) = slot (j+16) := by congr 1; omega
    simp only [gone,save,same,↓reduceDIte,↓reduceIte]

structure Machine where
  block : Ring
  state : Sha.State

/-- Indices 0 through 15 read the original block. Each later index
overwrites the oldest word before using that slot for the round. -/
def tick (m : Machine) (i : Nat) (k : UInt64) : Machine :=
  if small : i < 16 then
    ⟨m.block,step m.state k (m.block ⟨i,small⟩)⟩
  else
    let block := save m.block i (next m.block i)
    ⟨block,step m.state k (block (slot i))⟩

def run (m : Machine) (i : Nat) : List UInt64 → Machine
  | [] => m
  | k :: ks => run (tick m i k) (i+1) ks

theorem split_run (m : Machine) (i : Nat) (ks more : List UInt64) :
    run m i (ks ++ more) = run (run m i ks) (i + ks.length) more := by
  induction ks generalizing i m with
  | nil => rfl
  | cons k ks ih =>
    rw [List.cons_append,run,ih,run,List.length_cons,show i+1+ks.length = i+(ks.length+1)
      from by omega]

def fold (s : Sha.State) (row : UInt64 × UInt64) : Sha.State := Sha.step s row.1 row.2

theorem first (ws : Array UInt64) (size : ws.size = 16) (s : Sha.State) (i : Nat)
    (ks : List UInt64) (small : i + ks.length ≤ 16) :
    run ⟨load ws,s⟩ i ks = ⟨load ws,(ks.zip (ws.toList.drop i)).foldl fold s⟩ := by
  induction ks generalizing s i with
  | nil => simp [run]
  | cons k ks ih =>
    rw [List.length_cons] at small
    have inside : i < 16 := by omega
    rw [run]
    simp only [tick,inside,↓reduceDIte]
    rw [step_eq,ih _ _ (by omega),
      List.drop_eq_getElem_cons (i := i) (by rw [Array.length_toList,size]; exact inside),
      List.zip_cons_cons,List.foldl_cons]
    dsimp only [load,fold]
    rw [getElem!_pos ws i (by omega),Array.getElem_toList]

def extend (ws : Array UInt64) (j count : Nat) : Array UInt64 :=
  (List.range' j count).foldl Sha.expand ws

theorem extend_more (ws : Array UInt64) (j count : Nat) :
    extend ws j (count+1) = extend (Sha.expand ws j) (j+1) count := by
  rw [extend,List.range'_succ,List.foldl_cons,extend]

theorem extended (ws : Array UInt64) (j count : Nat) :
    ∃ rest, (extend ws j count).toList = ws.toList ++ rest := by
  induction count generalizing j ws with
  | zero => exact ⟨[],by simp [extend]⟩
  | succ count ih =>
    rw [extend_more]
    obtain ⟨rest,eq⟩ := ih (Sha.expand ws j) (j+1)
    rw [eq]
    simp only [Sha.expand,Array.toList_push,List.append_assoc]
    exact ⟨_,rfl⟩

theorem emitted {ws : Array UInt64} {j : Nat} {b : Ring} (win : window ws j b) (count : Nat) :
    (extend ws j (count+1)).toList.drop (j+16) =
      next b (j+16) :: (extend (Sha.expand ws j) (j+1) count).toList.drop (j+1+16) := by
  obtain ⟨rest,eq⟩ := extended (Sha.expand ws j) (j+1) count
  rw [extend_more,eq,word win,Array.toList_push,List.append_assoc,
    List.drop_append,List.drop_append (l₁ := ws.toList)]
  have size : ws.toList.length = j+16 := Array.length_toList.trans win.1
  rw [List.drop_eq_nil_of_le (by omega : ws.toList.length ≤ j+16),
    List.drop_eq_nil_of_le (by omega : ws.toList.length ≤ j+1+16),size,
    Nat.sub_self,show j+1+16-(j+16) = 1 from by omega]
  rfl

theorem later {ws : Array UInt64} {j : Nat} {b : Ring} (win : window ws j b)
    (s : Sha.State) (ks : List UInt64) :
    (run ⟨b,s⟩ (j+16) ks).state =
      (ks.zip ((extend ws j ks.length).toList.drop (j+16))).foldl fold s := by
  induction ks generalizing ws j b s with
  | nil => simp [run]
  | cons k ks ih =>
    have hit : save b (j+16) (next b (j+16)) (slot (j+16)) = next b (j+16) := by
      simp [save]
    have large : ¬ j + 16 < 16 := by omega
    rw [run]
    simp only [tick,large,↓reduceDIte]
    rw [List.length_cons,emitted win,
      List.zip_cons_cons,List.foldl_cons]
    dsimp only [fold]
    rw [hit,step_eq,show j+16+1 = j+1+16 from by omega]
    exact ih (advance win) _

def process (s : Sha.State) (ws : Array UInt64) (ks : List UInt64) : Sha.State :=
  (run ⟨load ws,s⟩ 0 ks).state

/-- All 80 steps agree for any chaining state, input block and table of
constants. The left side reads the block in place. The right side first
expands all 80 words and then uses the scalar round specification. -/
theorem process_eq (s : Sha.State) (ws : Array UInt64) (ks : List UInt64)
    (size : ws.size = 16) (count : ks.length = 80) :
    process s ws ks =
    (ks.zip (((List.range 64).foldl Sha.expand ws).toList)).foldl fold s := by
  have keys : (ks.take 16).length = 16 := by rw [List.length_take,count]; rfl
  have rest : (ks.drop 16).length = 64 := by rw [List.length_drop,count]
  have split : ks = ks.take 16 ++ ks.drop 16 := (List.take_append_drop ..).symm
  have schedule : (List.range 64).foldl Sha.expand ws = extend ws 0 64 := by
    rw [List.range_eq_range',extend]
  obtain ⟨words,eq⟩ := extended ws 0 64
  rw [process,split,split_run,first ws size _ _ _ (by omega),keys,
    later (start size),rest,schedule,eq,List.zip_append (by rw [keys,Array.length_toList,size]),
    List.foldl_append,List.drop_zero,
    List.drop_append_of_le_length (by rw [Array.length_toList,size]; exact Nat.le_refl 16),
    List.drop_eq_nil_of_le (as := ws.toList) (by rw [Array.length_toList,size]; exact Nat.le_refl 16),
    List.nil_append]

def rounds (raw : Bytes) : Sha.State :=
  process Sha.iv (Sha.initial raw) Sha.constants

theorem rounds_eq (raw : Bytes) : rounds raw = Sha.rounds raw :=
  process_eq _ _ _ (by simp [Sha.initial]) (Sha.schedule_width raw).2

def feedForward (s t : Sha.State) : List UInt64 :=
  [wrappingAdd s.a t.a,wrappingAdd s.b t.b,wrappingAdd s.c t.c,wrappingAdd s.d t.d,
   wrappingAdd s.e t.e,wrappingAdd s.f t.f,wrappingAdd s.g t.g,wrappingAdd s.h t.h]

theorem sums_eq (t : Sha.State) : feedForward Sha.iv t = Sha.sums t := by rfl

def block (words : Array UInt64) : Bytes :=
  (feedForward Sha.iv (process Sha.iv words Sha.constants)).flatMap fun w =>
    (writeLE 8 w.toNat).reverse

theorem block_eq (raw : Bytes) : block (Sha.initial raw) = Sha.digest raw := by
  rw [block,← rounds,rounds_eq,sums_eq,Sha.digest]

def digest (raw : Bytes) : Bytes := block (Sha.initial raw)

theorem digest_eq (raw : Bytes) : digest raw = Sha.digest raw := block_eq raw

end Fastpq.Security.ShaSoft
