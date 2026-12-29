import FastpqShaArm
import FastpqShaSoft
import FastpqShaBlock

/-! Full arm64 SHA-512 compression and the Ed25519 transcript.
The first eight pairs consume the loaded words. Each subsequent pair
overwrites the oldest schedule register before using it. The inductive
invariant follows the eight message registers and four state registers,
including the change in their roles after each instruction pair. -/
namespace Fastpq.Security.ShaEngine
open SignatureInput ShaArm
open ShaSoft (fold extend extended extend_more)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 1600000

def advance (p : Phase) : Nat → Phase
  | 0 => p
  | n+1 => advance (successor p) n

def first (p : Phase) (r : Regs) : List UInt64 → List UInt64 → Option Regs
  | [],[] => some r
  | a::b::ks,x::y::ws => first (successor p) (issue p r (a,b) (x,y)) ks ws
  | _,_ => none

theorem initial_pairs (n : Nat) (p : Phase) (s : Sha.State) (ks ws : List UInt64)
    (keys : ks.length = 2*n) (size : ws.length = 2*n) :
    first p (layout p s) ks ws =
      some (layout (advance p n) ((ks.zip ws).foldl fold s)) := by
  induction n generalizing ks ws s p with
  | zero =>
    have k : ks = [] := List.eq_nil_of_length_eq_zero (by omega)
    have w : ws = [] := List.eq_nil_of_length_eq_zero (by omega)
    rw [k,w]; rfl
  | succ n ih =>
    obtain _|⟨a,_|⟨b,ks⟩⟩ := ks <;> simp only [List.length_cons,List.length_nil] at keys
    · omega
    · omega
    obtain _|⟨x,_|⟨y,ws⟩⟩ := ws <;> simp only [List.length_cons,List.length_nil] at size
    · omega
    · omega
    rw [first,issue_eq,advance,List.zip_cons_cons,List.zip_cons_cons,
      List.foldl_cons,List.foldl_cons]
    exact ih _ _ _ _ (by omega) (by omega)

def later (p : Phase) (r : Regs) (head : Fin 8) (msg : Ring) : List UInt64 → Option Regs
  | [] => some r
  | [_] => none
  | a::b::ks =>
    let new := commit head msg
    later (successor p) (issue p r (a,b) (new head)) (head+1) new ks

def window (w : Array UInt64) (i : Nat) := (w.toList.drop i).toArray

theorem rotate (w : Array UInt64) (i : Nat) (size : w.size = i+16) (head : Fin 8) :
    let new := commit head (slots head (window w i))
    new head = ShaArm.next w i ∧
    new = slots (head+1) (window (Sha.expand (Sha.expand w i) (i+1)) (i+2)) := by
  have same : (window w i).size = 16 := by simp [window,size]
  have shift := commit_eq head (window w i) same
  dsimp only [window] at shift ⊢
  rw [next_drop w i size] at shift
  obtain ⟨hit,turn⟩ := shift
  refine ⟨hit,?_⟩
  rw [turn,← next_eq w i size,Array.toList_push,Array.toList_push,List.append_assoc,
    List.drop_append_of_le_length (by simp; omega),List.drop_drop]
  rfl

theorem emitted (w : Array UInt64) (i n : Nat) (size : w.size = i+16) :
    let q := ShaArm.next w i
    (extend w i (n+2)).toList.drop (i+16) =
      q.1 :: q.2 :: (extend (Sha.expand (Sha.expand w i) (i+1)) (i+2) n).toList.drop (i+2+16) := by
  obtain ⟨rest,h⟩ := extended (Sha.expand (Sha.expand w i) (i+1)) (i+2) n
  dsimp only
  rw [extend_more,extend_more,h,← next_eq w i size,Array.toList_push,Array.toList_push,
      List.append_assoc,List.append_assoc,List.drop_append,List.drop_append (l₁ := w.toList)]
  have len : w.toList.length = i+16 := Array.length_toList.trans size
  rw [List.drop_eq_nil_of_le (by omega : w.toList.length ≤ i+16),
      List.drop_eq_nil_of_le (by omega : w.toList.length ≤ i+2+16),len,Nat.sub_self,
      show i+2+16-(i+16)=2 by omega]
  rfl

theorem scheduled_pairs (n : Nat) (p : Phase) (s : Sha.State) (ks : List UInt64)
    (w : Array UInt64) (i : Nat) (head : Fin 8)
    (keys : ks.length = 2*n) (size : w.size = i+16) :
    later p (layout p s) head (slots head (window w i)) ks =
      some (layout (advance p n)
        ((ks.zip ((extend w i (2*n)).toList.drop (i+16))).foldl fold s)) := by
  induction n generalizing i w ks s p head with
  | zero =>
    have k : ks = [] := List.eq_nil_of_length_eq_zero (by omega)
    rw [k]; rfl
  | succ n ih =>
    obtain _|⟨a,_|⟨b,ks⟩⟩ := ks <;> simp only [List.length_cons,List.length_nil] at keys
    · omega
    · omega
    obtain ⟨used,updated⟩ := rotate w i size head
    rw [later,used,updated,issue_eq,advance,show 2*n.succ = 2*n+2 by omega,
      emitted w i (2*n) size,List.zip_cons_cons,List.zip_cons_cons,List.foldl_cons,List.foldl_cons]
    exact ih _ _ _ _ _ _ (by omega) (by simp [Sha.expand,size])

/-- The eight initial pairs and the four further groups of eight pairs
each restore the register order before the feed-forward additions. -/
def process (s : Sha.State) (w : Array UInt64) (ks : List UInt64) : Option Regs := do
  let r ← first .p0 (ShaArm.load s) (ks.take 16) w.toList
  later .p0 r 0 (slots 0 w) (ks.drop 16)

theorem process_eq (s : Sha.State) (w : Array UInt64) (ks : List UInt64)
    (size : w.size = 16) (count : ks.length = 80) :
    process s w ks =
    some (layout .p0 ((ks.zip (((List.range 64).foldl Sha.expand w).toList)).foldl fold s)) := by
  have keys : (ks.take 16).length = 16 := by rw [List.length_take,count]; rfl
  have more : (ks.drop 16).length = 64 := by rw [List.length_drop,count]
  have len := Array.length_toList.trans size
  have a := initial_pairs 8 .p0 s (ks.take 16) w.toList keys len
  rw [show advance .p0 8 = .p0 from rfl] at a
  let t := ((ks.take 16).zip w.toList).foldl fold s
  have b := scheduled_pairs 32 .p0 t (ks.drop 16) w 0 0 more size
  rw [show advance .p0 32 = .p0 from rfl,show window w 0 = w by simp [window]] at b
  unfold process
  change (first .p0 (layout .p0 s) (ks.take 16) w.toList).bind _ = _
  rw [a,Option.bind_some,b]
  obtain ⟨rest,eq⟩ := extended w 0 64
  have drop : (extend w 0 64).toList.drop 16 = rest := by
    rw [eq,← len,List.drop_left]
  have join : ks.zip (extend w 0 64).toList =
      (ks.take 16).zip w.toList ++ (ks.drop 16).zip rest := by
    rw [eq,← List.zip_append (keys.trans len.symm),List.take_append_drop]
  rw [List.range_eq_range']
  change some (layout .p0 (((ks.drop 16).zip ((extend w 0 64).toList.drop 16)).foldl fold t)) =
    some (layout .p0 ((ks.zip (extend w 0 64).toList).foldl fold s))
  rw [drop,join,List.foldl_append]

def arm (w : Array UInt64) : Option Bytes := do
  let r ← process Sha.iv w Sha.constants
  let out := ShaArm.store (feed r (ShaArm.load Sha.iv))
  return (words out).flatMap fun x => (writeLE 8 x.toNat).reverse

theorem arm_eq (raw : Bytes) : arm (Sha.initial raw) = some (Sha.digest raw) := by
  have prog := process_eq Sha.iv (Sha.initial raw) Sha.constants
    (by simp [Sha.initial]) (Sha.schedule_width raw).2
  change process _ _ _ = some (layout .p0 (Sha.rounds raw)) at prog
  unfold arm
  rw [prog]
  change some ((words (ShaArm.store (feed (layout .p0 (Sha.rounds raw)) (ShaArm.load Sha.iv)))).flatMap
    fun x => (writeLE 8 x.toNat).reverse) = _
  rw [feed_eq]
  rfl

/-- Both outcomes of sha3_hwcap::get on the little-endian arm64 target.
The flag selects a compression routine and does not affect padding. -/
def compress (sha3 : Bool) (block : Bytes) : Option Bytes :=
  let w := (ShaBlock.words block).toArray
  if sha3 then arm w else some (ShaSoft.block w)

theorem backend (sha3 : Bool) (raw : Bytes) :
    compress sha3 (Sha.pad raw) = some (Sha.digest raw) := by
  unfold compress
  rw [ShaBlock.loaded]
  cases sha3
  · exact congrArg some (ShaSoft.block_eq raw)
  · exact arm_eq raw

def hash (sha3 : Bool) (chunks : List Bytes) : Option Bytes := do
  let (block, _) ← ShaBlock.run chunks
  compress sha3 block

theorem streamed (sha3 : Bool) (chunks : List Bytes) (n : chunks.flatten.length = 96) :
    hash sha3 chunks = some (Sha.digest chunks.flatten) := by
  obtain ⟨b,h,_⟩ := ShaBlock.exact_block chunks n
  rw [hash,h]
  exact backend sha3 chunks.flatten

theorem same (chunks : List Bytes) (n : chunks.flatten.length = 96) :
    hash true chunks = hash false chunks := by
  rw [streamed true chunks n,streamed false chunks n]

end Fastpq.Security.ShaEngine
