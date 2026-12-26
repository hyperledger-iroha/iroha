import Fastpq.Security.InteractiveLines

/-! Appendix C.2–C.3. The fixed-tape decoder from bytes to public messages.
`scripts/formal/fastpq_decoder_refinement.py --check` matches the Rust token
trees and regenerates the specialized rules. The semantics use successful
allocation and the API contracts of Rust slices, iterators, little-endian
loads and sorted binary search. The XOF is upstream of the byte input. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_COUNT:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_CANDIDATES:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_RAW_WORDS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const CONSTRAINTS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const LDE_ROWS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const MAX_RAW_TAPE_BYTES:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn new(ordinal:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn from_bytes(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/poseidon.rs::const MODULUS: u64
-- Rust: crates/fastpq_isi/src/poseidon.rs::const FIELD_MODULUS:

namespace Fastpq.Security.DecoderRefinement
open QuerySampler

/-- A load of an eight-byte slice, with the least significant byte first. -/
def little : List UInt8 → Nat
  | [] => 0
  | x :: xs => x.toNat + 256 * little xs

def chunks : Nat → List UInt8 → List Nat
  | 0, _ => []
  | n+1, bytes => little (bytes.take 8) :: chunks n (bytes.drop 8)

def words (bytes : List UInt8) := chunks (bytes.length / 8) bytes

/-- First possible insertion point on a miss in an ascending list. -/
def slot (x : Nat) : List Nat → Nat
  | [] => 0
  | a :: xs => if x < a then 0 else slot x xs + 1

/-- An exact quota of successive `next()` calls on the accepted iterator. -/
def pull : Nat → List Nat → Option (List Nat)
  | 0, _ => some []
  | _+1, [] => none
  | n+1, x::xs => (pull n xs).map (x :: ·)

inductive Result where
  | invalidRound
  | length
  | exhausted
  | baseOod
  | dummy
  | fields (xs : List (List Nat))
  | queries (xs : List Nat)
  deriving DecidableEq, Repr

-- Begin translated decoder.
def extent : Nat → Nat
  | 1 => 32
  | 2 => (923 * 4 + 6) * 8
  | 10 => (87 + 6) * 8
  | _ => 80

def accepted (xs : List Nat) := xs.filter (· < 18446744069414584321)

def scan (acc : List Nat) : List Nat → Option (List Nat)
  | [] => none
  | c :: cs =>
    if c ≥ 18446744069414584321 - 18446744069414584321 % 8388608 then scan acc cs
    else
      let x := c % 8388608
      if x ≥ 2^32 then none
      else
        let next := if x ∈ acc then acc else acc.insertIdx (slot x acc) x
        if next.length = 77 then some next else scan next cs

def fields : Nat → List Nat → Option (List (List Nat))
  | 0, _ => some []
  | n+1, xs => do
    let limbs ← pull 4 xs
    let rest ← fields n (xs.drop 4)
    return limbs :: rest

def run (i : Nat) (bytes : List UInt8) : Result :=
  if ¬ (i ≥ 1 ∧ i ≤ 10) then .invalidRound
  else if bytes.length ≠ extent i then .length
  else if i = 1 then .dummy
  else
    let stream := accepted (words bytes)
    if i = 10 then
      ((pull 87 stream).bind (scan [])).elim .exhausted .queries
    else
      match fields (if i = 2 then 923 else 1) stream with
      | none => .exhausted
      | some out =>
        if i = 3 ∧ (out.headD []).tail.all (· == 0) then .baseOod
        else .fields out
-- End translated decoder.

/-- The contract for a missing key identifies this insertion index uniquely. -/
theorem slot_spec (x : Nat) (xs : List Nat) (order : xs.Pairwise (· < ·)) (miss : x ∉ xs) :
    slot x xs ≤ xs.length ∧
    (xs.insertIdx (slot x xs) x).Pairwise (· < ·) ∧
    (xs.insertIdx (slot x xs) x).Perm (x :: xs) := by
  induction xs with
  | nil => simp [slot]
  | cons a xs ih =>
    have ord := List.pairwise_cons.mp order
    simp only [List.mem_cons,not_or] at miss
    obtain ⟨le,sorted,perm⟩ := ih ord.2 miss.2
    rw [slot]
    split
    next h =>
      refine ⟨Nat.zero_le _,List.pairwise_cons.mpr ⟨?_,order⟩,.refl _⟩
      intro b hb
      rcases List.mem_cons.mp hb with rfl|mem
      · exact h
      · exact Nat.lt_trans h (ord.1 b mem)
    next h =>
      refine ⟨Nat.succ_le_succ le,List.pairwise_cons.mpr ⟨?_,sorted⟩,
        (List.Perm.cons a perm).trans (List.Perm.swap x a xs)⟩
      intro b hb
      rcases List.mem_cons.mp (perm.subset hb) with rfl|mem
      · omega
      · exact ord.1 b mem

/-- Any valid miss result of Rust's binary search gives the same slot.
The implementation may choose any search order. -/
theorem slot_unique {x i : Nat} {xs : List Nat} (inside : i ≤ xs.length)
    (sorted : (xs.insertIdx i x).Pairwise (· < ·)) : i = slot x xs := by
  induction xs generalizing i with
  | nil =>
    simp at inside
    exact inside
  | cons a xs ih =>
    rw [slot]
    cases i with
    | zero =>
      have h := (List.pairwise_cons.mp sorted).1 a (.head _)
      rw [if_pos h]
    | succ i =>
      have le : i ≤ xs.length := Nat.le_of_succ_le_succ inside
      have s := List.pairwise_cons.mp sorted
      have h : a < x := s.1 x ((List.mem_insertIdx le).mpr (Or.inl rfl))
      rw [if_neg (Nat.not_lt.mpr (Nat.le_of_lt h)),ih le s.2]

private theorem same_sort {as bs : List Nat} (p : as.Perm bs) : as.mergeSort = bs.mergeSort := by
  have sorted (xs : List Nat) : xs.mergeSort.Pairwise (· ≤ ·) := by
    simpa using List.pairwise_mergeSort (le := fun a b : Nat => decide (a ≤ b))
      (by simp; omega) (by simp; omega) xs
  exact List.Perm.eq_of_pairwise (by intros; omega) (sorted as) (sorted bs)
    ((List.mergeSort_perm as _).trans (p.trans (List.mergeSort_perm bs _).symm))

def unseen (acc cs : List Nat) :=
  ((cs.filter (· < limit)).map (· % domain)).filter (fun x => decide (x ∉ acc))

private theorem finish (xs : List Nat) (order : xs.Pairwise (· < ·)) : xs.mergeSort = xs := by
  apply List.mergeSort_of_pairwise
  exact order.imp (fun h => decide_eq_true (Nat.le_of_lt h))

theorem scan_eq (acc cs : List Nat) (order : acc.Pairwise (· < ·)) (room : acc.length < 77) :
    scan acc cs = (choose (77-acc.length) (unseen acc cs)).map
      (fun xs => (xs ++ acc).mergeSort) := by
  induction cs generalizing acc with
  | nil =>
    obtain ⟨n,e⟩ : ∃ n, 77-acc.length = n+1 := ⟨76-acc.length,by omega⟩
    rw [e]; simp [scan,unseen,choose]
  | cons c cs ih =>
    rw [scan]
    change (if c ≥ limit then _ else _) = _
    split
    next h =>
      rw [ih acc order room]
      simp [unseen, Nat.not_lt.mpr h]
    next h =>
      let x := c % domain
      have bound : x < domain := Nat.mod_lt _ (by decide)
      have fit : ¬ x ≥ 2^32 := Nat.not_le.mpr (Nat.lt_trans bound (by decide))
      have front : unseen acc (c::cs) =
          if x ∈ acc then unseen acc cs else x :: unseen acc cs := by
        by_cases mem : x ∈ acc <;> simp [unseen, Nat.lt_of_not_ge h, ← show x = c % domain from rfl,mem]
      rw [front]
      change (if x ≥ 2^32 then _ else _) = _
      rw [if_neg fit]
      simp only [← show x = c % 8388608 from rfl]
      by_cases hit : x ∈ acc
      · simp only [if_pos hit, if_neg (Nat.ne_of_lt room)]
        exact ih acc order room
      · let next := acc.insertIdx (slot x acc) x
        obtain ⟨le,sorted,perm⟩ := slot_spec x acc order hit
        have len : next.length = acc.length+1 := perm.length_eq
        have step : 77-acc.length = 77-next.length+1 := by omega
        have remain : ((unseen acc cs).filter (fun y => !(y == x))) = unseen next cs := by
          unfold unseen
          rw [List.filter_filter]
          apply List.filter_congr
          intro y _
          by_cases e : y = x <;> simp [next,List.mem_insertIdx le,e]
        have reorder (xs : List Nat) :
            (x :: xs ++ acc).mergeSort = (xs ++ next).mergeSort := by
          apply same_sort
          exact (List.perm_middle.symm.trans (perm.symm.append_left xs))
        simp only [if_neg hit]
        rw [step,choose,remain,Option.map_map]
        change (if next.length = 77 then some next else scan next cs) =
          (choose (77-next.length) (unseen next cs)).map (fun ys => (x::ys ++ acc).mergeSort)
        split
        next eq =>
          rw [Nat.sub_eq_zero_of_le (by omega : 77 ≤ next.length),choose,Option.map_some,
              reorder,List.nil_append,finish _ sorted]
        next ne =>
          rw [ih next sorted (by omega)]
          congr 1
          funext ys
          exact (reorder ys).symm

private theorem pull_eq (n : Nat) (xs : List Nat) :
    pull n xs = if n ≤ xs.length then some (xs.take n) else none := by
  induction n generalizing xs with
  | zero => simp [pull]
  | succ n ih =>
    cases xs with
    | nil => simp [pull]
    | cons a xs =>
      rw [pull,ih]
      split <;> simp_all

/-- The Rust loop acquires all candidates before starting the distinct-position scan. -/
theorem positions_eq (raw : List Nat) (len : raw.length = 93) :
    (pull 87 (accepted raw)).bind (scan []) = QuerySampler.decode raw := by
  simp only [pull_eq,QuerySampler.decode,show accepted = candidates by rfl,len,true_and]
  split
  · rw [Option.bind_some,scan_eq [] _ (by simp) (by decide)]
    have all (xs : List Nat) : xs.filter (fun _ => true) = xs :=
      List.filter_eq_self.mpr (fun _ _ => rfl)
    simp [unseen,positions,all]
  · rfl

private theorem read_eq {A : Type} (n : Nat) (raw : List Nat) (g : List Nat → Option A) :
    Tapes.read Game.p n raw g = (pull n (accepted raw)).bind g := by
  induction raw generalizing n g with
  | nil => cases n <;> rfl
  | cons a raw ih =>
    cases n with
    | zero => rfl
    | succ n =>
      rw [Tapes.read]
      change _ = (pull _ (List.filter (fun x => decide (x < Game.p)) (a :: raw))).bind g
      rw [List.filter_cons]
      by_cases good : a < Game.p
      · simp only [if_pos good, decide_eq_true good, ↓reduceIte,pull]
        rw [ih]
        change _ = ((pull n (accepted raw)).map (a :: ·)).bind g
        cases pull n (accepted raw) <;> rfl
      · simp only [if_neg good, decide_eq_false good, Bool.false_eq_true, ↓reduceIte]
        exact ih _ _

private theorem field_loop (n : Nat) (xs : List Nat) :
    fields n xs = if 4*n ≤ xs.length then some (List.ofFn (Tapes.groupLimbs id n xs))
    else none := by
  induction n generalizing xs with
  | zero => simp [fields]
  | succ n ih =>
    rw [fields,pull_eq,ih]
    by_cases four : 4 ≤ xs.length
    · simp only [if_pos four,List.length_drop,(show 4*n ≤ xs.length - 4 ↔
        4*(n+1) ≤ xs.length by omega)]
      split
      · rw [Tapes.groupLimbs,List.ofFn_succ]; rfl
      · rfl
    · rw [if_neg four,if_neg (show ¬4*(n+1) ≤ xs.length by omega)]
      rfl

private theorem grouping (n : Nat) (xs : List Nat) :
    Tapes.groupLimbs id n (xs.take (4*n)) = Tapes.groupLimbs id n xs := by
  induction n generalizing xs with
  | zero => rfl
  | succ n ih =>
    rw [Tapes.groupLimbs,Tapes.groupLimbs,List.take_take,List.drop_take,
      Nat.min_eq_left (show 4 ≤ 4*(n+1) by omega),show 4*(n+1)-4 = 4*n by omega,ih]

/-- The nested four-limb loop preserves coefficient order and fails on a short group. -/
theorem vector_eq (n : Nat) (raw : List Nat) :
    fields n (accepted raw) = ((Tapes.vectorDraw id n).decode raw).map List.ofFn := by
  change _ = (Tapes.read Game.p (4*n) raw
    (fun xs => some (Tapes.groupLimbs id n xs))).map List.ofFn
  rw [field_loop,read_eq,pull_eq]
  split
  · rw [Option.bind_some,Option.map_some,grouping]
  · rfl

theorem scalar_eq (raw : List Nat) :
    fields 1 (accepted raw) = ((Tapes.scalar id).decode raw).map (fun x => [x]) := by
  change _ = (Tapes.read Game.p 4 raw some).map (fun x => [x])
  rw [read_eq,fields,fields]
  cases pull 4 (accepted raw) <;> rfl

theorem ood_eq (raw : List Nat) :
    (match fields 1 (accepted raw) with
     | some out => if (out.headD []).tail.all (· == 0) then none else some out
     | none => none) = ((Tapes.ood id).decode raw).map (fun x => [x]) := by
  change _ = (Tapes.read Game.p 4 raw (Tapes.nonbase id)).map (fun x => [x])
  rw [read_eq,fields,fields]
  cases pull 4 (accepted raw) with
  | none => rfl
  | some x => simp [Tapes.nonbase]; split <;> rfl

private theorem chunks_length (n : Nat) (bs : List UInt8) :
    (chunks n bs).length = n := by
  induction n generalizing bs <;> simp [chunks, *]

private theorem little_bound (bs : List UInt8) : little bs < 256 ^ bs.length := by
  induction bs with
  | nil => simp [little]
  | cons b bs ih =>
    have hb : b.toNat < 256 := b.toNat_lt
    rw [little,List.length_cons,Nat.pow_succ]
    omega

/-- Write a natural number as a fixed-length, little-endian byte string. -/
def writeLE : Nat → Nat → List UInt8
  | 0, _ => []
  | n+1, w => w.toUInt8 :: writeLE n (w / 256)

private theorem written (n w : Nat) : (writeLE n w).length = n := by
  induction n generalizing w <;> simp [writeLE, *]

private theorem load_store (n w : Nat) (hw : w < 256^n) : little (writeLE n w) = w := by
  induction n generalizing w with
  | zero => simp [little,writeLE]; simp at hw; omega
  | succ n ih =>
    rw [Nat.pow_succ] at hw
    rw [writeLE,little,ih _ (by omega), Nat.toUInt8,UInt8.toNat_ofNat']
    omega

private theorem store_load (bs : List UInt8) : writeLE bs.length (little bs) = bs := by
  induction bs with
  | nil => rfl
  | cons b bs ih =>
    have hb : b.toNat < 256 := b.toNat_lt
    rw [List.length_cons,little,writeLE, show (b.toNat + 256*little bs)/256 = little bs by omega,
      ih]
    congr 1
    apply UInt8.toNat_inj.mp
    rw [Nat.toUInt8,UInt8.toNat_ofNat']
    omega

def bytesOf (ws : List Nat) : List UInt8 := ws.flatMap (writeLE 8)

private theorem chunks_spec (n : Nat) (bs : List UInt8) (size : bs.length = 8*n) :
    chunks n bs ∈ Sampling.rawTapes n ∧ bytesOf (chunks n bs) = bs := by
  induction n generalizing bs with
  | zero =>
    have nil : bs = [] := List.eq_nil_of_length_eq_zero (by omega)
    simp [chunks,Sampling.rawTapes,Sampling.tapes,bytesOf,nil]
  | succ n ih =>
    have len : (bs.take 8).length = 8 := by
      rw [List.length_take]; omega
    obtain ⟨mem,inv⟩ := ih (bs.drop 8) (by rw [List.length_drop];omega)
    rw [chunks]
    constructor
    · have h := little_bound (bs.take 8)
      rw [len] at h
      exact List.mem_flatMap.mpr ⟨_, List.mem_range.mpr h,
        List.mem_map.mpr ⟨_,mem,rfl⟩⟩
    · have h := store_load (bs.take 8)
      rw [len] at h
      change writeLE 8 (little (bs.take 8)) ++ bytesOf (chunks n (bs.drop 8)) = bs
      rw [h,inv,List.take_append_drop]

/-- Every exact-length byte string yields a word tape and is uniquely
determined by that tape, including the rejected and unused suffix. -/
theorem from_bytes {bs : List UInt8} {n : Nat} (size : bs.length = 8*n) :
    words bs ∈ Sampling.rawTapes n ∧ bytesOf (words bs) = bs := by
  unfold words
  rw [show bs.length/8 = n by omega]
  exact chunks_spec n bs size

/-- Every word tape in the interactive sample space has a concrete encoding. -/
theorem to_bytes {ws : List Nat} {n : Nat} (h : ws ∈ Sampling.rawTapes n) :
    (bytesOf ws).length = 8*n ∧ words (bytesOf ws) = ws := by
  induction n generalizing ws with
  | zero =>
    simp [Sampling.rawTapes,Sampling.tapes] at h
    subst ws; exact ⟨rfl,rfl⟩
  | succ n ih =>
    obtain ⟨x,hx,m⟩ := List.mem_flatMap.mp h
    obtain ⟨ys,hy,rfl⟩ := List.mem_map.mp m
    obtain ⟨sz,eq⟩ := ih hy
    have len := written 8 x
    change (writeLE 8 x ++ bytesOf ys).length = _ ∧ words (writeLE 8 x ++ bytesOf ys) = _
    rw [List.length_append,len,sz]
    refine ⟨by omega,?_⟩
    unfold words at eq ⊢
    rw [sz,show 8*n/8 = n by omega] at eq
    rw [List.length_append,len,sz,show (8+8*n)/8 = n+1 by omega,chunks]
    have first : (writeLE 8 x ++ bytesOf ys).take 8 = writeLE 8 x := by
      exact len ▸ List.take_left (l₁ := writeLE 8 x) (l₂ := bytesOf ys)
    have rest : (writeLE 8 x ++ bytesOf ys).drop 8 = bytesOf ys := by
      exact len ▸ List.drop_left (l₁ := writeLE 8 x) (l₂ := bytesOf ys)
    rw [first,rest,eq,load_store 8 x (List.mem_range.mp hx)]

/-- The concrete oracle numbers a full tape as a single little-endian
natural. The round fixes its width, including any high-order zero bytes. -/
def label (ws : List Nat) := little (bytesOf ws)

theorem label_decode {n : Nat} {ws : List Nat} (h : ws ∈ Sampling.rawTapes n) :
    writeLE (8*n) (label ws) = bytesOf ws ∧ words (writeLE (8*n) (label ws)) = ws := by
  obtain ⟨len,raw⟩ := to_bytes h
  have inv := store_load (bytesOf ws)
  rw [len] at inv
  exact ⟨inv,(congrArg words inv).trans raw⟩

theorem label_range {n : Nat} {y : Nat} :
    y ∈ (Sampling.rawTapes n).map label ↔ y < 256^(8*n) := by
  constructor
  · intro mem
    obtain ⟨ws,h,rfl⟩ := List.mem_map.mp mem
    have b := little_bound (bytesOf ws)
    rw [(to_bytes h).1] at b
    exact b
  · intro small
    have enc := from_bytes (n := n) (written (8*n) y)
    exact List.mem_map.mpr ⟨_,enc.1,(congrArg little enc.2).trans (load_store (8*n) y small)⟩

def roundWords : Nat → Nat
  | 1 => 4
  | 2 => 3698
  | 10 => 93
  | _ => 10

theorem extent_eq (i : Nat) : extent i = 8 * roundWords i := by
  unfold extent roundWords
  split <;> rfl

/-- Draw semantics at the protocol boundary. Distinguish an exhausted
OOD tape from a complete scalar that failed the non-base test. -/
noncomputable def message (i : Nat) (raw : List Nat) : Result :=
  if i = 1 then .dummy
  else if i = 10 then (QuerySampler.decode raw).elim .exhausted .queries
  else if i = 2 then
    ((Tapes.coefficientDraw id).decode raw).elim .exhausted (fun x => .fields (List.ofFn x))
  else if i = 3 then
    ((Tapes.ood id).decode raw).elim
      (if ((Tapes.scalar id).decode raw).isSome then .baseOod else .exhausted)
      (fun x => .fields [x])
  else ((Tapes.scalar id).decode raw).elim .exhausted (fun x => .fields [x])

private theorem ood_result (raw : List Nat) :
    (match fields 1 (accepted raw) with
     | none => Result.exhausted
     | some out => if (out.headD []).tail.all (· == 0) then .baseOod else .fields out) =
    ((Tapes.ood id).decode raw).elim
      (if ((Tapes.scalar id).decode raw).isSome then .baseOod else .exhausted)
      (fun x => .fields [x]) := by
  change _ = (Tapes.read Game.p 4 raw (Tapes.nonbase id)).elim
    (if (Tapes.read Game.p 4 raw some).isSome then Result.baseOod else Result.exhausted)
      (fun x => Result.fields [x])
  rw [read_eq,read_eq,fields,fields]
  cases pull 4 (accepted raw) with
  | none => rfl
  | some x => simp [Tapes.nonbase]; split <;> rfl

private theorem alpha_result (n : Nat) (raw : List Nat) :
    (match fields n (accepted raw) with
     | none => Result.exhausted
     | some out => .fields out) =
    ((Tapes.vectorDraw id n).decode raw).elim .exhausted (fun x => .fields (List.ofFn x)) := by
  rw [vector_eq]
  cases (Tapes.vectorDraw id n).decode raw <;> rfl

/-- Equality for every ordinal and byte string. The length check precedes
decoding. On success, no sorting or flattening is needed to compare the
result with the corresponding vector, point, scalar or ordered query set. -/
theorem correspondence (i : Nat) (bs : List UInt8) :
    run i bs =
      if ¬ (1 ≤ i ∧ i ≤ 10) then .invalidRound
      else if bs.length ≠ 8 * roundWords i then .length
      else message i (words bs) := by
  rw [run,extent_eq]
  split
  · rfl
  split
  · rfl
  next size =>
    rw [message]
    split
    · rfl
    split
    next last =>
      subst i
      have len : (words bs).length = 93 := by
        rw [words,chunks_length,Classical.byContradiction size]; rfl
      simp only [positions_eq _ len]
    next =>
      split
      next second =>
        subst i
        simp only [show (2:Nat) ≠ 3 by decide,false_and,↓reduceIte]
        exact alpha_result 923 _
      next notSecond =>
        by_cases third : i = 3
        · subst i
          simp only [true_and,↓reduceIte]
          exact ood_result _
        · simp only [third,false_and,↓reduceIte,scalar_eq]
          cases (Tapes.scalar id).decode (words bs) <;> rfl

/-- Pull the byte-level correspondence back to every raw draw in the
proof's sample space, with no assumptions on success or on suffix words. -/
theorem on_tapes {i : Nat} (valid : 1 ≤ i ∧ i ≤ 10) {ws : List Nat}
    (h : ws ∈ Sampling.rawTapes (roundWords i)) :
    run i (bytesOf ws) = message i ws := by
  obtain ⟨sz,eq⟩ := to_bytes h
  simp [correspondence,valid,sz,eq]

end Fastpq.Security.DecoderRefinement
