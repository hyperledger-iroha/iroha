import FastpqKeyStoreOps

/-! The caller of the arm64 point decoder sees a tag and three 32-byte
fields on success. The two error paths set distinct error bytes. Both
paths restore four register pairs from the top of the 336-byte frame. -/
namespace Fastpq.Security.KeyStore
open KeyStoreOps (CPU execute shuffled copied)
open WideStack (Stack put get outside)
open DecoderRefinement (writeLE)
open CompactFields (width)
open AffineFrame (apart)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 1600000

private theorem splitLE (n m x : Nat) :
    writeLE n x ++ writeLE m (x/256^n) = writeLE (n+m) x := by
  induction n generalizing x with
  | zero => simp [writeLE]
  | succ n ih =>
    rw [Nat.succ_add,writeLE,writeLE,List.cons_append,Nat.pow_succ',← Nat.div_div_eq_div_mul]
    exact congrArg (List.cons x.toUInt8) (ih (x/256))

/-- The four STPs at words 312–315 write consecutive pairs of 64-bit
limbs via X19. The caller subsequently reads the same bytes as vectors. -/
def point (s : Stack) (x y : Nat) :=
  let t := put (put s 0 (writeLE 16 x)) 16 (writeLE 16 (x/2^128))
  put (put t 32 (writeLE 16 y)) 48 (writeLE 16 (y/2^128))

theorem point_eq (s : Stack) (x y : Nat) :
    point s x y = put (put s 0 (writeLE 32 x)) 32 (writeLE 32 y) := by
  have e (m : Stack) (d v : Nat) :
      put (put m d (writeLE 16 v)) (d+16) (writeLE 16 (v/2^128)) = put m d (writeLE 32 v) := by
    have h := (KeyStoreOps.adjacent m d (writeLE 16 v) (writeLE 16 (v/2^128))).1
    rw [width,show (2:Nat)^128 = 256^16 by decide,splitLE] at h
    exact h
  rw [point,e s 0 x,e _ 32 y]

private theorem hit (s : Stack) (d v : Nat) :
    get (put s d (writeLE 32 v)) d 32 = writeLE 32 v := AffineFrame.read _ _ _ _ (width ..)

theorem pointRead (s : Stack) (x y : Nat) :
    get (point s x y) 0 32 = writeLE 32 x ∧ get (point s x y) 32 32 = writeLE 32 y := by
  rw [point_eq,apart _ _ _ _ _ (.inl (by decide)),hit,hit]
  exact ⟨rfl,rfl⟩

def beginCopy (s scratch : Stack) (dst x y : Nat) (key : Bytes) : CPU :=
  ⟨point scratch x y,put (fun _ => 0) 0 key,s,dst,fun _ => []⟩

/-- Status 2 represents the length branch at word 8. At word 507 the
decoder has instead returned 0 for success or 1 for an invalid point.
The last byte store in every path writes the result discriminant. -/
def transfer (s scratch : Stack) (dst x y : Nat) (key : Bytes) (status : Nat) : Stack × Stack :=
  if status = 2 then (put (put s (dst+1) [0]) dst [1],scratch)
  else if status = 0 then
    let r := execute (beginCopy s scratch dst x y key)
    (put r.dst dst [0],r.sp)
  else (put (put s (dst+1) [2]) dst [1],point scratch x y)

def run (s : Stack) (dst x y : Nat) (key : Bytes) (status : Nat) : Stack :=
  (transfer s (fun _ => 0) dst x y key status).1

def buffer (s : Stack) (dst x y : Nat) (key : Bytes) :=
  let t := put s (dst+72) key
  let t := put t (dst+8) (writeLE 32 x)
  put (put t (dst+40) (writeLE 32 y)) dst [0]

theorem copiedFields (s scratch : Stack) (dst x y : Nat) (key : Bytes) (len : key.length = 32) :
    (transfer s scratch dst x y key 0).1 = buffer s dst x y key := by
  let k := put (fun _ => 0) 0 key
  have h : get k 0 32 = key := AffineFrame.read _ _ _ _ len
  obtain ⟨x0,y0,k0⟩ := KeyStoreOps.fields (point scratch x y) k
  obtain ⟨a,b⟩ := pointRead scratch x y
  change put (execute (beginCopy s scratch dst x y key)).dst dst [0] = _
  rw [(KeyStoreOps.executed _).2]
  change put (copied (shuffled (point scratch x y) k) s dst) dst [0] = _
  rw [copied,x0,y0,k0,a,b,h]
  rfl

private theorem byte (s : Stack) (d : Nat) (v : UInt8) : put s d [v] d = v := by
  simp [put]

theorem success (s : Stack) (dst x y : Nat) (key : Bytes) (len : key.length = 32) :
    let t := run s dst x y key 0
    t dst = 0 ∧ get t (dst+8) 32 = writeLE 32 x ∧
    get t (dst+40) 32 = writeLE 32 y ∧ get t (dst+72) 32 = key := by
  have readKey (m : Stack) : get (put m (dst+72) key) (dst+72) 32 = key :=
    AffineFrame.read _ _ _ _ len
  rw [run,copiedFields _ _ _ _ _ _ len,buffer]
  simp (disch := simp only [List.length_singleton,width,len]; omega) only
    [byte,apart,hit,readKey,true_and]

theorem rejected (s : Stack) (dst x y : Nat) (key : Bytes) (status : Nat) (h : status ≠ 0) :
    let t := run s dst x y key status
    t dst = 1 ∧ t (dst+1) = (if status = 2 then 0 else 2) ∧
    ∀ i, i < dst ∨ dst+2 ≤ i → t i = s i := by
  have bad (v : UInt8) :
      let t := put (put s (dst+1) [v]) dst [1]
      t dst = 1 ∧ t (dst+1) = v ∧ ∀ i, i < dst ∨ dst+2 ≤ i → t i = s i := by
    refine ⟨byte ..,?_,?_⟩
    · rw [outside _ _ _ _ (.inr (by rw [List.length_singleton]; omega)),byte]
    · intro i hi
      rw [outside _ _ _ _ (by rw [List.length_singleton];omega),
        outside _ _ _ _ (by rw [List.length_singleton];omega)]
  by_cases e : status = 2
  · simp only [run,transfer,e,↓reduceIte]
    exact bad 0
  · simp only [run,transfer,e,h,↓reduceIte]
    exact bad 2

theorem preserved (s : Stack) (dst x y : Nat) (key : Bytes) (len : key.length = 32)
    (i : Nat) (out : i < dst ∨ dst < i ∧ i < dst+8 ∨ dst+104 ≤ i) :
    run s dst x y key 0 i = s i := by
  rw [run,copiedFields _ _ _ _ _ _ len,buffer]
  simp (disch := simp only [List.length_singleton,width,len]; omega) only [outside]

/-- The initial STPs occupy offsets 272 through 335. X29 points to the
last pair, and the four LDPs use these same offsets in reverse order. -/
structure Registers where
  x28_27 : ReturnSave.Row
  x22_21 : ReturnSave.Row
  x20_19 : ReturnSave.Row
  fp_lr : ReturnSave.Row

def save (s : Stack) (r : Registers) :=
  let m := ReturnSave.store s 272 r.x28_27
  let m := ReturnSave.store m 288 r.x22_21
  let m := ReturnSave.store m 304 r.x20_19
  ReturnSave.store m 320 r.fp_lr

def restore (s : Stack) : Registers :=
  let fp := ReturnSave.load s 320
  let a := ReturnSave.load s 304
  let b := ReturnSave.load s 288
  let c := ReturnSave.load s 272
  ⟨c,b,a,fp⟩

theorem roundtrip (s : Stack) (r : Registers) : restore (save s r) = r := by
  simp (disch := omega) only [restore,save,ReturnSave.stored,ReturnSave.disjoint]

theorem high (s scratch : Stack) (dst x y : Nat) (key : Bytes) (status i : Nat) (hi : 272 ≤ i) :
    (transfer s scratch dst x y key status).2 i = scratch i := by
  have fixed : point scratch x y i = scratch i := by
    rw [point_eq,outside _ _ _ _ (.inr (by rw [width]; omega)),
      outside _ _ _ _ (.inr (by rw [width]; omega))]
  unfold transfer
  split
  · rfl
  split
  · dsimp only
    rw [(KeyStoreOps.executed _).1,KeyStoreOps.untouched _ _ _ hi]
    exact fixed
  · exact fixed

theorem restored (s scratch : Stack) (dst x y : Nat) (key : Bytes) (status : Nat)
    (r : Registers) :
    restore (transfer s (save scratch r) dst x y key status).2 = r := by
  have same (p : Nat) (hp : 272 ≤ p) :
      get (transfer s (save scratch r) dst x y key status).2 p 8 = get (save scratch r) p 8 := by
    apply List.map_congr_left
    intro i _
    exact high _ _ _ _ _ _ _ _ (by omega)
  refine Eq.trans ?_ (roundtrip scratch r)
  simp (disch := omega) only [restore,ReturnSave.load,ChallengeStack.word,same]

def Checked : Prop :=
  KeyStoreOps.Linked ∧
  (∀ s scratch dst x y (key : Bytes), key.length = 32 →
    (transfer s scratch dst x y key 0).1 = buffer s dst x y key) ∧
  (∀ s dst x y (key : Bytes), key.length = 32 → ∀ i, i < dst ∨ dst < i ∧ i < dst+8 ∨ dst+104 ≤ i →
    run s dst x y key 0 i = s i) ∧
  (∀ s dst x y key status, status ≠ 0 →
    let t := run s dst x y key status
    t dst = 1 ∧ t (dst+1) = (if status = 2 then 0 else 2) ∧
    ∀ i, i < dst ∨ dst+2 ≤ i → t i = s i) ∧
  ∀ s scratch dst x y key status r,
    restore (transfer s (save scratch r) dst x y key status).2 = r

theorem checked : Checked :=
  ⟨KeyStoreOps.sites,copiedFields,preserved,rejected,restored⟩

end Fastpq.Security.KeyStore
