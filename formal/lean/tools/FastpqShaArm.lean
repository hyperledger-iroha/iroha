import FastpqSignatureInput

/-! SHA-512 pairs in sha2 0.11.1, src/sha512/aarch64_sha3.rs.
The low lane is the first loaded word. The two SHA512H instructions
produce the earlier round in the high lane. All additions wrap at 64 bits.
The instruction meanings below are the interface to the ARM implementation.
TODO: connect the intrinsic operations to the compiled instruction stream. -/
namespace Fastpq.Security.ShaArm
open SignatureInput
open SignatureInput.Sha (State rot)
set_option maxRecDepth 4096

abbrev Pair := UInt64 × UInt64

def vadd (a b : Pair) : Pair := (a.1 + b.1, a.2 + b.2)

/-- EXT by eight bytes. -/
def ext1 (a b : Pair) : Pair := (a.2, b.1)

def choose (x y z : UInt64) :=
  (rot x 14 ^^^ rot x 18 ^^^ rot x 41) + ((x &&& y) ^^^ ((~~~x) &&& z))

def majority (x y z : UInt64) :=
  (rot x 28 ^^^ rot x 34 ^^^ rot x 39) + ((x &&& y) ^^^ (x &&& z) ^^^ (y &&& z))

def sha512h (d n m : Pair) : Pair :=
  let hi := d.2 + choose m.2 n.1 n.2
  (d.1 + choose (m.1 + hi) m.2 n.1, hi)

def sha512h2 (d n m : Pair) : Pair :=
  let hi := d.2 + majority m.1 m.2 n.1
  (d.1 + majority hi m.1 m.2, hi)

/-- The assignments to GH and CD for rounds 0 and 1. Subsequent pairs
rotate the operands and destinations without moving the other registers. -/
def mix (ab cd ef gh k w : Pair) : Pair × Pair :=
  let initial := vadd w k
  let sum := vadd (ext1 initial initial) gh
  let intermed := sha512h sum (ext1 ef gh) (ext1 cd ef)
  (sha512h2 intermed cd ab, vadd cd intermed)

structure Regs where
  ab : Pair
  cd : Pair
  ef : Pair
  gh : Pair

def load (s : State) : Regs := ⟨(s.a,s.b), (s.c,s.d), (s.e,s.f), (s.g,s.h)⟩

def store (r : Regs) : State :=
  ⟨r.ab.1,r.ab.2,r.cd.1,r.cd.2,r.ef.1,r.ef.2,r.gh.1,r.gh.2⟩

def rounds (s : State) (k w : Pair) : State :=
  let r := load s
  let u := mix r.ab r.cd r.ef r.gh k w
  store ⟨u.1,r.ab,u.2,r.ef⟩

private theorem regroup (w k h x y z : UInt64) :
    w + k + h + choose x y z = choose x y z + k + w + h := by
  rw [UInt64.add_comm w k, UInt64.add_comm _ (choose x y z), ← UInt64.add_assoc, ← UInt64.add_assoc]

theorem rounds_eq (s : State) (k w : Pair) :
    rounds s k w = Sha.step (Sha.step s k.1 w.1) k.2 w.2 := by
  simp only [rounds,load,store,mix,vadd,ext1,sha512h,sha512h2,regroup]
  rfl

/-- Which of the four unrolled pairs is next. -/
inductive Phase where
  | p0 | p1 | p2 | p3

def successor : Phase → Phase
  | .p0 => .p1
  | .p1 => .p2
  | .p2 => .p3
  | .p3 => .p0

def layout (p : Phase) (s : State) : Regs :=
  let r := load s
  match p with
  | .p0 => r
  | .p1 => ⟨r.cd,r.ef,r.gh,r.ab⟩
  | .p2 => ⟨r.ef,r.gh,r.ab,r.cd⟩
  | .p3 => ⟨r.gh,r.ab,r.cd,r.ef⟩

def issue (p : Phase) (r : Regs) (k w : Pair) : Regs :=
  match p with
  | .p0 =>
    let u := mix r.ab r.cd r.ef r.gh k w
    {r with gh := u.1, cd := u.2}
  | .p1 =>
    let u := mix r.gh r.ab r.cd r.ef k w
    {r with ef := u.1, ab := u.2}
  | .p2 =>
    let u := mix r.ef r.gh r.ab r.cd k w
    {r with cd := u.1, gh := u.2}
  | .p3 =>
    let u := mix r.cd r.ef r.gh r.ab k w
    {r with ab := u.1, ef := u.2}

theorem issue_eq (p : Phase) (s : State) (k w : Pair) :
    issue p (layout p s) k w =
      layout (successor p) (Sha.step (Sha.step s k.1 w.1) k.2 w.2) := by
  rw [← rounds_eq]
  cases p <;> rfl

def feed (r orig : Regs) : Regs :=
  ⟨vadd r.ab orig.ab, vadd r.cd orig.cd, vadd r.ef orig.ef, vadd r.gh orig.gh⟩

def words (s : State) := [s.a,s.b,s.c,s.d,s.e,s.f,s.g,s.h]

theorem feed_eq (s : State) :
    words (store (feed (layout .p0 s) (load Sha.iv))) = Sha.sums s := by
  simp only [feed,layout,store,load,words,vadd,Sha.sums,UInt64.add_comm]

def sigma0 (x : UInt64) := rot x 1 ^^^ rot x 8 ^^^ (x >>> 7)
def sigma1 (x : UInt64) := rot x 19 ^^^ rot x 61 ^^^ (x >>> 6)

def su0 (d n : Pair) : Pair := (d.1 + sigma0 d.2, d.2 + sigma0 n.1)
def su1 (d n m : Pair) : Pair := (d.1 + m.1 + sigma1 n.1, d.2 + m.2 + sigma1 n.2)

def update (s0 s1 s7 s4 s5 : Pair) : Pair :=
  su1 (su0 s0 s1) s7 (ext1 s4 s5)

def pairAt (w : Array UInt64) (i : Nat) : Pair := (w[i]!, w[i+1]!)

def next (w : Array UInt64) (i : Nat) : Pair :=
  update (pairAt w i) (pairAt w (i+2)) (pairAt w (i+14))
    (pairAt w (i+8)) (pairAt w (i+10))

private theorem kept (w : Array UInt64) (x : UInt64) (j : Nat) (h : j < w.size) :
    (w.push x)[j]! = w[j]! := by
  rw [getElem!_pos _ _ (by simp; omega),Array.getElem_push_lt h,getElem!_pos w j h]

theorem next_eq (w : Array UInt64) (i : Nat) (size : w.size = i+16) :
    let p := next w i
    (w.push p.1).push p.2 = Sha.expand (Sha.expand w i) (i+1) := by
  unfold Sha.expand
  rw [kept w _ (i+1) (by omega),kept w _ (i+1+1) (by omega),
    kept w _ (i+1+9) (by omega),kept w _ (i+1+14) (by omega)]
  rfl

private theorem dropped (w : Array UInt64) (i j : Nat) (h : i+j < w.size) :
    (w.toList.drop i).toArray[j]! = w[i+j]! := by
  rw [getElem!_pos _ _ (by simp; omega),List.getElem_toArray,List.getElem_drop,
    Array.getElem_toList,getElem!_pos w _ h]

theorem next_drop (w : Array UInt64) (i : Nat) (size : w.size = i+16) :
    next (w.toList.drop i).toArray 0 = next w i := by
  simp only [next,pairAt,Nat.zero_add]
  rw [dropped w i 0 (by omega),dropped w i 1 (by omega),dropped w i 2 (by omega),
      dropped w i 3 (by omega),dropped w i 14 (by omega),dropped w i 15 (by omega),
      dropped w i 8 (by omega),dropped w i 9 (by omega),dropped w i 10 (by omega),
      dropped w i 11 (by omega)]
  rfl

/-- Register indices for the eight unrolled pairs. The oldest pair lives
at head and is overwritten only after all five reads. Wrapping the map
in a record forces each updated pair to be computed once on commit. -/
structure Ring where
  read : Fin 8 → Pair

instance : CoeFun Ring (fun _ => Fin 8 → Pair) := ⟨Ring.read⟩

def slots (head : Fin 8) (w : Array UInt64) : Ring :=
  ⟨fun j => pairAt w (2 * (j-head).val)⟩

def commit (head : Fin 8) (r : Ring) : Ring :=
  let q := update (r head) (r (head+1)) (r (head+7)) (r (head+4)) (r (head+5))
  ⟨fun j => if j = head then q else r j⟩

private def slide (w : Array UInt64) (q : Pair) : Array UInt64 :=
  (((w.push q.1).push q.2).toList.drop 2).toArray

private theorem distance : ∀ a n : Fin 8, a+n-a = n := by decide +kernel

private theorem last : ∀ a : Fin 8, (a-(a+1)).val = 7 := by decide +kernel

private theorem shift : ∀ a b : Fin 8, b ≠ a → (b-a).val = (b-(a+1)).val + 1 := by
  decide +kernel

private theorem result (head : Fin 8) (w : Array UInt64) :
    commit head (slots head w) head = next w 0 := by
  simp only [commit,↓reduceIte,slots,distance,Fin.sub_self]
  rfl

private theorem tail_pair (w : Array UInt64) (h : w.size = 16) (q : Pair) :
    pairAt (slide w q) 14 = q := by
  unfold slide pairAt
  have first : 2 + 14 = w.size := by omega
  have second : 2 + (14+1) = (w.push q.1).size := by simp [h]
  rw [dropped _ _ _ (by simp [h]),dropped _ _ _ (by simp [h]),first,second,
    kept _ _ _ (by simp),getElem!_pos _ _ (by simp),Array.getElem_push_eq,
    getElem!_pos _ _ (by simp),Array.getElem_push_eq]

private theorem older_pair (w : Array UInt64) (h : w.size = 16) (q : Pair)
    (i : Nat) (small : i < 13) :
    pairAt (slide w q) i = pairAt w (2+i) := by
  unfold slide pairAt
  rw [dropped _ _ _ (by simp; omega),dropped _ _ _ (by simp; omega),
    kept _ _ _ (by simp; omega),kept _ _ _ (by omega),
    kept _ _ _ (by simp; omega),kept _ _ _ (by omega)]
  rfl

private theorem slide_eq (w : Array UInt64) (h : w.size = 16) (q : Pair) :
    slide w q = ((w.toList.drop 2 ++ [q.1,q.2]).toArray) := by
  rw [slide,Array.toList_push,Array.toList_push,List.append_assoc,
    List.drop_append_of_le_length (by simp [h])]
  rfl

private theorem reads {a b : Ring} (f : ∀ i, a i = b i) : a = b :=
  congrArg Ring.mk (funext f)

theorem commit_eq (head : Fin 8) (w : Array UInt64) (h : w.size = 16) :
    let q := next w 0
    let r := commit head (slots head w)
    r head = q ∧ r = slots (head+1) ((w.toList.drop 2 ++ [q.1,q.2]).toArray) := by
  refine ⟨result head w, ?_⟩
  rw [← slide_eq w h]
  apply reads
  intro j
  by_cases isHead : j = head
  · rw [isHead,result]
    simp only [slots,last]
    exact (tail_pair w h _).symm
  · simp only [commit,isHead,↓reduceIte,slots,shift head j isHead]
    have len := (j-head).isLt
    rw [shift head j isHead] at len
    rw [older_pair w h _ _ (by omega)]
    congr 1
    omega

end Fastpq.Security.ShaArm
