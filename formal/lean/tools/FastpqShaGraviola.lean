import FastpqShaSoft

/-! Graviola 0.4.5, src/low/generic/sha512.rs.

The first sixteen iterations load one big-endian word apiece into a
zeroed buffer. Later iterations read all four source words before writing
one slot. We relate this loop to the eagerly loaded ring in ShaSoft even
during the partially loaded phase. All additions are modulo 2^64. -/

namespace Fastpq.Security.ShaGraviola
open SignatureInput
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open ShaSoft (Ring Machine rotateRight wrappingAdd)
set_option maxRecDepth 4096
set_option maxHeartbeats 1000000

/-- Graviola indexes the half-open range from t*8 to (t+1)*8. -/
def chunk (bytes : Bytes) (t : Fin 16) : Bytes :=
  (bytes.take ((t.val+1)*8)).drop (t.val*8)

def read (bytes : Bytes) : Ring := fun t => (little (chunk bytes t).reverse).toUInt64

theorem slice (bytes : Bytes) (t : Fin 16) :
    chunk bytes t = (bytes.drop (8*t.val)).take 8 := by
  rw [chunk,List.drop_take,show (t.val+1)*8-t.val*8 = 8 from by omega,Nat.mul_comm t.val]

theorem bounds {bytes : Bytes} (size : bytes.length = 128) (t : Fin 16) :
    t.val * 8 ≤ (t.val+1)*8 ∧ (t.val+1)*8 ≤ bytes.length ∧ (chunk bytes t).length = 8 := by
  rw [slice,List.length_take,List.length_drop]
  omega

theorem read_eq (raw : Bytes) : read (Sha.pad raw) = ShaSoft.load (Sha.initial raw) := by
  funext t
  have bound : t.val < (Sha.initial raw).size := by simp [Sha.initial]
  rw [read,slice,ShaSoft.load,getElem!_pos (Sha.initial raw) _ bound]
  simp only [Sha.initial,List.getElem_toArray,List.getElem_map,List.getElem_range]

def ch (x y z : UInt64) := (x &&& y) ^^^ ((~~~x) &&& z)
def maj (x y z : UInt64) := (x &&& y) ^^^ (x &&& z) ^^^ (y &&& z)
def bsig0 (x : UInt64) := rotateRight x 28 ^^^ rotateRight x 34 ^^^ rotateRight x 39
def bsig1 (x : UInt64) := rotateRight x 14 ^^^ rotateRight x 18 ^^^ rotateRight x 41
def ssig0 (x : UInt64) := rotateRight x 1 ^^^ rotateRight x 8 ^^^ (x >>> 7)
def ssig1 (x : UInt64) := rotateRight x 19 ^^^ rotateRight x 61 ^^^ (x >>> 6)

def step (s : Sha.State) (k w : UInt64) : Sha.State :=
  let t1 := wrappingAdd (wrappingAdd (wrappingAdd (wrappingAdd s.h
    (bsig1 s.e)) (ch s.e s.f s.g)) k) w
  let t2 := wrappingAdd (bsig0 s.a) (maj s.a s.b s.c)
  let h := s.g
  let g := s.f
  let f := s.e
  let e := wrappingAdd s.d t1
  let d := s.c
  let c := s.b
  let b := s.a
  let a := wrappingAdd t1 t2
  ⟨a,b,c,d,e,f,g,h⟩

theorem t1_eq (h s1 choice k w : UInt64) :
    wrappingAdd (wrappingAdd (wrappingAdd (wrappingAdd h s1) choice) k) w =
    wrappingAdd (wrappingAdd (wrappingAdd (wrappingAdd s1 choice) k) w) h := by
  simp only [ShaSoft.add_eq]
  ac_rfl

theorem step_eq (s : Sha.State) (k w : UInt64) : step s k w = ShaSoft.step s k w := by
  rw [step,t1_eq s.h]
  rfl

def next (b : Ring) (t : Nat) : UInt64 :=
  let s1 := ssig1 (b (ShaSoft.slot (t-2)))
  let w7 := b (ShaSoft.slot (t-7))
  let s0 := ssig0 (b (ShaSoft.slot (t-15)))
  let w16 := b (ShaSoft.slot (t-16))
  wrappingAdd (wrappingAdd (wrappingAdd s1 w7) s0) w16

theorem next_eq (b : Ring) {t : Nat} (large : 16 ≤ t) : next b t = ShaSoft.next b t := by
  have same : ShaSoft.slot (t-16) = ShaSoft.slot t :=
    (ShaSoft.wrap (t-16)).symm.trans (congrArg ShaSoft.slot (Nat.sub_add_cancel large))
  dsimp only [next]
  rw [same]
  simp only [ShaSoft.next,ShaSoft.add_eq,ssig0,ssig1]
  ac_rfl

def tick (input : Ring) (m : Machine) (t : Nat) (k : UInt64) : Machine :=
  let w := if h : t < 16 then input ⟨t,h⟩ else next m.block t
  ⟨ShaSoft.save m.block t w,step m.state k w⟩

/-- The eager buffer contains the same live words as the lazy one.
All other slots still hold their respective input words. -/
def agrees (input : Ring) (t : Nat) (m n : Machine) : Prop :=
  m.state = n.state ∧
    ∀ i : Fin 16, n.block i = if i.val < t then m.block i else input i

theorem start (input : Ring) (s : Sha.State) :
    agrees input 0 ⟨fun _ => 0,s⟩ ⟨input,s⟩ := by
  exact ⟨rfl,fun i => by simp⟩

theorem loaded {input t m n} (h : agrees input t m n) (large : 16 ≤ t) : m = n := by
  have eq : n.block = m.block := by
    funext i
    rw [h.2]
    simp only [show i.val < t from by omega,↓reduceIte]
  cases m
  cases n
  obtain ⟨state,_⟩ := h
  exact congr (congrArg Machine.mk eq.symm) state

theorem interleaved {input t m n} (h : agrees input t m n) (small : t < 16) (k : UInt64) :
    agrees input (t+1) (tick input m t k) (ShaSoft.tick n t k) := by
  have here : n.block ⟨t,small⟩ = input ⟨t,small⟩ := by
    rw [h.2]
    simp
  have ix : ShaSoft.slot t = ⟨t,small⟩ := Fin.ext (Nat.mod_eq_of_lt small)
  simp only [agrees,tick,ShaSoft.tick,small,↓reduceDIte,step_eq,h.1,here]
  refine ⟨trivial,fun i => ?_⟩
  rw [ShaSoft.save,ix]
  by_cases hit : i.val = t
  · rw [show i = ⟨t,small⟩ from Fin.ext hit,here]
    simp
  · have old : i ≠ ⟨t,small⟩ := fun eq => hit (congrArg Fin.val eq)
    rw [h.2]
    simp only [old,↓reduceIte,show i.val < t+1 ↔ i.val < t from by omega]

theorem streaming (input : Ring) (m : Machine) {t : Nat} (large : 16 ≤ t) (k : UInt64) :
    tick input m t k = ShaSoft.tick m t k := by
  have no : ¬ t < 16 := Nat.not_lt.mpr large
  have saved (x : UInt64) : ShaSoft.save m.block t x (ShaSoft.slot t) = x := by simp [ShaSoft.save]
  simp only [tick,ShaSoft.tick,no,↓reduceDIte,step_eq,next_eq _ large,saved]

theorem advance {input t m n} (h : agrees input t m n) (k : UInt64) :
    agrees input (t+1) (tick input m t k) (ShaSoft.tick n t k) := by
  by_cases early : t < 16
  · exact interleaved h early k
  · have large := Nat.le_of_not_lt early
    rw [loaded h large,streaming _ _ large]
    exact ⟨rfl,fun i => by simp only [show i.val < t+1 from by omega,↓reduceIte]⟩

def run (input : Ring) (m : Machine) (t : Nat) : List UInt64 → Machine
  | [] => m
  | k :: ks => run input (tick input m t k) (t+1) ks

theorem prefix_agrees {input t m n} (h : agrees input t m n) (ks : List UInt64) :
    agrees input (t + ks.length) (run input m t ks) (ShaSoft.run n t ks) := by
  induction ks generalizing t m n with
  | nil => exact h
  | cons k ks ih =>
    rw [run,ShaSoft.run,List.length_cons,show t+(ks.length+1) = t+1+ks.length from by omega]
    exact ih (advance h k)

def process (s : Sha.State) (input : Ring) (ks : List UInt64) : Sha.State :=
  (run input ⟨fun _ => 0,s⟩ 0 ks).state

/-- After any number of rounds the chaining values agree, even when
the input reader has not yet visited all sixteen slots. -/
theorem process_eq (s : Sha.State) (words : Array UInt64) (ks : List UInt64) :
    process s (ShaSoft.load words) ks = ShaSoft.process s words ks :=
  (prefix_agrees (start _ _) ks).1

def compress (s : Sha.State) (input : Ring) (ks : List UInt64) : List UInt64 :=
  ShaSoft.feedForward s (process s input ks)

theorem compress_eq (s : Sha.State) (words : Array UInt64) (ks : List UInt64)
    (width : words.size = 16) (count : ks.length = 80) :
    compress s (ShaSoft.load words) ks =
      ShaSoft.feedForward s ((ks.zip (((List.range 64).foldl Sha.expand words).toList)).foldl
        ShaSoft.fold s) := by
  rw [compress,process_eq,ShaSoft.process_eq _ _ _ width count]

def finish (input : Ring) : Bytes :=
  (compress Sha.iv input Sha.constants).flatMap fun w => (writeLE 8 w.toNat).reverse

def block (words : Array UInt64) : Bytes := finish (ShaSoft.load words)

theorem block_eq (raw : Bytes) : block (Sha.initial raw) = Sha.digest raw := by
  rw [block,finish,compress,process_eq]
  exact ShaSoft.block_eq raw

/-- Read the single block directly from the padded R || A || M transcript.
Every slice is exactly eight bytes and lies inside the 128-byte block. -/
theorem digest_eq (raw : Bytes) (size : raw.length = 96) :
    (∀ t, (chunk (Sha.pad raw) t).length = 8) ∧
      finish (read (Sha.pad raw)) = Sha.digest raw := by
  refine ⟨fun t => (bounds (Sha.padded raw size).1 t).2.2,?_⟩
  rw [read_eq]
  exact block_eq raw

end Fastpq.Security.ShaGraviola
