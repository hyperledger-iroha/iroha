import FastpqGrantRendering

/-! Bounds for the Base58 and I105 writers in GrantRendering.
The caller-provided workspaces and the initial String capacity are
different bounds. Each Horner step can only append to the used prefix,
so the final bound also covers each intermediate carry spill.
TODO: relate these list lengths to compiled buffer addresses, allocator
success and sink behavior. -/

-- Rust: crates/iroha_data_model/src/base58.rs::pub(crate) const fn max_encoded_len(
-- Rust: crates/iroha_data_model/src/base58.rs::pub(crate) fn encode_into(
-- Rust: crates/iroha_data_model/src/asset/id.rs::impl fmt::Display for AssetDefinitionId {
-- Rust: crates/iroha_data_model/src/account/commitment.rs::fn base105_digits(
-- Rust: crates/iroha_data_model/src/account/commitment.rs::pub fn to_i105(
-- Rust: crates/iroha_data_model/src/account/address.rs::pub fn write_i105_sentinel(

namespace Fastpq.Security.GrantCapacity
open GrantRendering
open DecoderRefinement (little)
open TransactionAuth (Account)
open TransferWire (Definition)

set_option maxHeartbeats 800000
set_option maxRecDepth 5000

/-- A used prefix cannot have a redundant high zero digit. -/
def Normal (b : Nat) : List Nat → Prop
  | [] => True
  | x :: xs => 0 < value b (x :: xs) ∧ Normal b xs

private theorem spill_normal (b : Nat) (hb : 1 < b) (n : Nat) :
    Normal b (spill b hb n) := by
  induction n using Nat.strongRecOn with
  | ind n ih =>
    have eq : value b (spill b hb n) = n := by
      simpa [push,value] using (push_spec b 1 hb [] n).1
    rw [spill] at eq ⊢
    split
    · trivial
    · rename_i h
      simp only [h,↓reduceDIte] at eq
      exact ⟨eq.symm ▸ Nat.pos_of_ne_zero h,ih _ (Nat.div_lt_self (Nat.pos_of_ne_zero h) hb)⟩

private theorem push_normal (b f : Nat) (hb : 1 < b) (hf : 0 < f)
    (xs : List Nat) (h : Normal b xs) (c : Nat) : Normal b (push b f hb xs c) := by
  induction xs generalizing c with
  | nil => exact spill_normal ..
  | cons x xs ih =>
    have pos : 0 < value b (push b f hb (x :: xs) c) := by
      rw [(push_spec ..).1]
      exact Nat.add_pos_left (Nat.mul_pos h.1 hf) _
    exact ⟨pos,ih h.2 _⟩

theorem normal (b f : Nat) (hb : 1 < b) (hf : 0 < f) (xs : List Nat) :
    Normal b (convert b f hb xs) := by
  induction xs with
  | nil => trivial
  | cons x xs ih =>
    have e : convert b f hb (x :: xs) = push b f hb (convert b f hb xs) x := by simp [convert]
    rw [e]
    exact push_normal b f hb hf _ ih x

theorem length_le {b n : Nat} {xs : List Nat} (h : Normal b xs)
    (lt : value b xs < b^n) : xs.length ≤ n := by
  induction n generalizing xs with
  | zero =>
    cases xs with
    | nil => exact Nat.le_refl _
    | cons x xs =>
      have p := h.1
      rw [Nat.pow_zero] at lt
      omega
  | succ n ih =>
    cases xs with
    | nil => exact Nat.zero_le _
    | cons x xs =>
      rw [value,Nat.pow_succ,Nat.mul_comm (b^n)] at lt
      exact Nat.succ_le_succ (ih h.2
        (Nat.lt_of_mul_lt_mul_left (Nat.lt_of_le_of_lt (Nat.le_add_left ..) lt)))

private theorem push_grows (b f : Nat) (hb : 1 < b) (xs : List Nat) (n : Nat) :
    xs.length ≤ (push b f hb xs n).length := by
  induction xs generalizing n with
  | nil => exact Nat.zero_le _
  | cons x xs ih => exact Nat.succ_le_succ (ih _)

/-- At any word boundary, including before the first word, the used
workspace is at most its final size. -/
theorem intermediate (b f : Nat) (hb : 1 < b) (xs : List Nat) (i : Nat) :
    ((xs.reverse.take i).foldl (push b f hb) []).length ≤ (convert b f hb xs).length := by
  have grows (ys ds : List Nat) : ds.length ≤ (ys.foldl (push b f hb) ds).length := by
    induction ys generalizing ds with
    | nil => exact Nat.le_refl _
    | cons y ys ih => exact Nat.le_trans (push_grows b f hb ds y) (ih _)
  have h := grows (xs.reverse.drop i) ((xs.reverse.take i).foldl (push b f hb) [])
  rw [← List.foldl_append,List.take_append_drop] at h
  exact h

private theorem byte_bound (xs : List UInt8) : little xs < 256^xs.length := by
  induction xs with
  | nil => simp [little]
  | cons x xs ih =>
    have hx : x.toNat < 256 := x.toNat_lt
    rw [little,List.length_cons,Nat.pow_succ]
    omega

def zeros (xs : List UInt8) := (xs.takeWhile (· == 0)).length

private theorem significant (xs : List UInt8) :
    zeros xs ≤ xs.length ∧ little xs.reverse < 256^(xs.length - zeros xs) := by
  have endZero (ys : List UInt8) : little (ys ++ [0]) = little ys := by
    induction ys <;> simp [little, *]
  induction xs with
  | nil => simp [zeros,little]
  | cons x xs ih =>
    by_cases e : x = 0
    · subst x
      have h : zeros (0 :: xs) = zeros xs + 1 := by simp [zeros]
      rw [List.reverse_cons,endZero,h,List.length_cons,Nat.add_sub_add_right]
      exact ⟨Nat.succ_le_succ ih.1,ih.2⟩
    · have h : zeros (x :: xs) = 0 := by simp [zeros,e]
      rw [h,Nat.sub_zero]
      exact ⟨Nat.zero_le _,by simpa only [List.length_reverse] using byte_bound (x :: xs).reverse⟩

def maxEncoded (n : Nat) := n + (n+1)/2

private theorem base58_power (n : Nat) : 256^n ≤ 58^(maxEncoded n) := by
  induction n using Nat.strongRecOn with
  | ind n ih =>
    match n with
    | 0 => decide
    | 1 => decide
    | n+2 =>
      have h : maxEncoded (n+2) = maxEncoded n + 3 := by unfold maxEncoded; omega
      rw [h,Nat.pow_add,Nat.pow_add]
      exact Nat.mul_le_mul (ih n (by omega)) (by decide)

def digits58 (xs : List UInt8) :=
  convert 58 256 (by decide) (xs.reverse.map UInt8.toNat)

theorem base58_bound (xs : List UInt8) :
    (base58 xs).length ≤ maxEncoded xs.length ∧
    ∀ i, ((xs.map UInt8.toNat |>.take i).foldl (push 58 256 (by decide)) []).length ≤
      maxEncoded xs.length := by
  have e : (base58 xs).length = zeros xs + (digits58 xs).length := by
    simp [base58,emit,strip,zeros,digits58]
  have eq (ys : List UInt8) : value 256 (ys.map UInt8.toNat) = little ys := by
    induction ys <;> simp [value,little, *]
  obtain ⟨z,lt⟩ := significant xs
  have fit : (digits58 xs).length ≤ maxEncoded (xs.length - zeros xs) := by
    apply length_le (normal _ _ _ (by decide) _)
    rw [(convert_spec ..).1,eq]
    exact Nat.lt_of_lt_of_le lt (base58_power _)
  refine ⟨by unfold maxEncoded at *; omega,?_⟩
  intro i
  have h := intermediate 58 256 (by decide) (xs.reverse.map UInt8.toNat) i
  rw [← List.map_reverse,List.reverse_reverse] at h
  exact Nat.le_trans h (Nat.le_trans fit (by unfold maxEncoded; omega))

theorem definition_bound (p : Parameters) (d : Definition) :
    (definition p d).length ≤ 32 := by
  have h := (base58_bound (payload p d)).1
  rw [show (payload p d).length = 21 by simp [payload]] at h
  rw [definition,List.length_map]
  exact h

private theorem chunk (xs : List UInt8) (h : 4 ≤ xs.length) :
    ∃ a b c d rest, xs = a :: b :: c :: d :: rest := by
  cases xs with
  | nil => simp at h
  | cons a xs =>
    cases xs with
    | nil => simp at h
    | cons b xs =>
      cases xs with
      | nil => simp at h
      | cons c xs =>
        cases xs with
        | nil => simp at h
        | cons d xs => exact ⟨_,_,_,_,_,rfl⟩

/-- The reversed chunks spell a two-byte head, then twelve full words.
Every carry passed to the grouped digit loop fits in u32. -/
theorem word_fit (xs : List UInt8) (size : xs.length = 50) :
    ∃ head tail, (words xs.reverse).reverse = head :: tail ∧
      head < 2^16 ∧ tail.length = 12 ∧ Bounded (2^32) tail := by
  suffices h : ∀ (n : Nat) (ys : List UInt8), ys.length = 4*n+2 →
      ∃ first rest, (words ys).reverse = first :: rest ∧
        first < 2^16 ∧ rest.length = n ∧ Bounded (2^32) rest by
    exact h 12 _ (by simp [size])
  intro n
  induction n with
  | zero =>
    intro ys hy
    have hlt : little ys < 2^16 := by
      have e := byte_bound ys
      rw [hy] at e
      exact e
    refine ⟨little ys,[],?_,hlt,rfl,by simp [Bounded]⟩
    match ys with
    | [a,b] => rfl
    | [] | [_] | _ :: _ :: _ :: _ => simp at hy
  | succ n ih =>
    intro ys hy
    obtain ⟨a,b,c,d,t,rfl⟩ := chunk ys (by omega)
    simp only [List.length_cons] at hy
    obtain ⟨first,rest,eq,lt,len,bd⟩ := ih t (by omega)
    refine ⟨first,rest ++ [little [a,b,c,d]],?_,lt,by simp [len],?_⟩
    · simp [words,eq]
    · intro i mem
      rcases List.mem_append.mp mem with m|m
      · exact bd _ m
      · rw [List.mem_singleton.mp m]
        have ht := byte_bound [a,b,c,d]
        rw [show [a,b,c,d].length = 4 by rfl,show 256^4 = 2^32 by decide] at ht
        exact ht

def groups (xs : List UInt8) :=
  convert (105^4) (2^32) (by decide) (words xs.reverse)

theorem groups_bound (xs : List UInt8) (size : xs.length = 50) :
    (groups xs).length ≤ 15 ∧ Bounded (105^4) (groups xs) ∧
    ∀ i, (((words xs.reverse).reverse.take i).foldl
      (push (105^4) (2^32) (by decide)) []).length ≤ 64 / 4 := by
  have fit : (groups xs).length ≤ 15 := by
    apply length_le (normal _ _ _ (by decide) _)
    rw [(convert_spec ..).1,words_eq]
    refine Nat.lt_of_lt_of_le (byte_bound _) ?_
    rw [List.length_reverse,size]
    decide
  exact ⟨fit,(convert_spec ..).2,fun i => Nat.le_trans
    (intermediate _ _ _ (words xs.reverse) i) (Nat.le_trans fit (by decide))⟩

private theorem high_pos (b x : Nat) (ds : List Nat) (h : Normal b (ds ++ [x])) :
    0 < x := by
  induction ds with
  | nil => simpa [value] using h.1
  | cons d ds ih => exact ih h.2

private theorem high_normal (b : Nat) (pos : 0 < b) (x : Nat) (h : 0 < x) (ds : List Nat) :
    Normal b (ds ++ [x]) := by
  suffices h : 0 < value b (ds ++ [x]) ∧ Normal b (ds ++ [x]) from h.2
  induction ds with
  | nil => simp [Normal,value,h]
  | cons d ds ih =>
    have nz : 0 < value b ((d :: ds) ++ [x]) := by
      rw [List.cons_append,value,Nat.add_comm]
      exact Nat.add_pos_left (Nat.mul_pos pos ih.1) d
    exact ⟨nz,nz,ih.2⟩

private theorem block_head (g : Nat) (lo : 0 < g) (hi : g < 105^4) :
    ∃ x xs, (block g).reverse.dropWhile (· == 0) = x :: xs ∧ 0 < x := by
  change ∃ x xs, [(g/105/105/105)%105,(g/105/105)%105,(g/105)%105,g%105].dropWhile
    (· == 0) = x :: xs ∧ 0 < x
  simp only [List.dropWhile_cons,beq_iff_eq]
  split
  · split
    · split
      · split
        · omega
        · exact ⟨_,_,rfl,by omega⟩
      · exact ⟨_,_,rfl,by omega⟩
    · exact ⟨_,_,rfl,by omega⟩
  · exact ⟨_,_,rfl,by omega⟩

private theorem strip_normal (gs : List Nat) (h : Normal (105^4) gs)
    (bound : Bounded (105^4) gs) :
    Normal 105 (strip 4 (gs.flatMap block).reverse).reverse := by
  cases e : gs.reverse with
  | nil =>
    have emp : gs = [] := by simpa using congrArg List.reverse e
    subst gs
    trivial
  | cons g rs =>
    have un : gs = rs.reverse ++ [g] := by simpa using congrArg List.reverse e
    subst gs
    obtain ⟨x,xs,hx,hp⟩ := block_head g (high_pos _ _ _ h) (bound g (by simp))
    have strip_eq (ys : List Nat) :
        strip 4 ((block g).reverse ++ ys) = x :: (xs ++ ys) := by
      have len : (block g).reverse.length = 4 := by simp [block]
      rw [strip,← len,List.take_left,List.drop_left,hx]
      rfl
    simp only [List.flatMap_append,List.flatMap_cons,List.flatMap_nil,List.append_nil,
      List.reverse_append,strip_eq,List.reverse_cons]
    exact high_normal 105 (by decide) _ hp _

private theorem base105_power {n : Nat} (le : n ≤ 50) :
    256^n ≤ 105^(n+10) := by
  refine Nat.le_of_mul_le_mul_right ?_ (show 0 < 105^(50-n) from Nat.pow_pos (by decide))
  calc
    _ ≤ 256^n * 256^(50-n) := Nat.mul_le_mul_left _ (Nat.pow_le_pow_left (by decide) _)
    _ = 256^50 := by rw [← Nat.pow_add,show n + (50-n) = 50 by omega]
    _ ≤ 105^60 := by decide
    _ = _ := by rw [← Nat.pow_add,show n+10 + (50-n) = 60 by omega]

private theorem pad (b n : Nat) (ds : List Nat) :
    value b (ds ++ List.replicate n 0) = value b ds := by
  induction ds with
  | nil =>
    rw [List.nil_append,value]
    induction n <;> simp [List.replicate_succ,value, *]
  | cons d ds ih => simp [value,ih]

theorem base105_bound (xs : List UInt8) (size : xs.length = 50) :
    (base105 xs).length ≤ 60 := by
  let ds := strip 4 ((groups xs).flatMap block).reverse
  have h : Normal 105 ds.reverse :=
    strip_normal _ (normal _ _ _ (by decide) _) (groups_bound xs size).2.1
  have e : base105 xs = List.replicate (zeros xs) 0 ++ ds := rfl
  have v := (base105_eq xs).1
  rw [e,List.reverse_append,List.reverse_replicate,pad] at v
  obtain ⟨z,lt⟩ := significant xs
  have fit := length_le h (v ▸ Nat.lt_of_lt_of_le lt
    (base105_power (n := xs.length - zeros xs) (by omega)) :
    value 105 ds.reverse < 105^(xs.length - zeros xs + 10))
  rw [List.length_reverse] at fit
  rw [e,List.length_append,List.length_replicate]
  omega

private theorem byte_size (cs : List Char) (n : Nat) (ok : ∀ c ∈ cs, c.utf8Size ≤ n) :
    (String.ofList cs).utf8ByteSize ≤ n * cs.length := by
  induction cs with
  | nil => simp
  | cons c cs ih =>
    rw [String.ofList_cons,String.utf8ByteSize_append,String.utf8ByteSize_singleton,
      List.length_cons,Nat.mul_succ,Nat.add_comm]
    exact Nat.add_le_add (ih (fun x h => ok x (List.mem_cons_of_mem _ h))) (ok c (by simp))

private theorem symbols (ds : List Nat) (b n : Nat) (h : Bounded b ds)
    (sizes : (List.range b).all (fun i => decide ((glyph i).utf8Size ≤ n)) = true) :
    (String.ofList (ds.map glyph)).utf8ByteSize ≤ n * ds.length := by
  have ok : ∀ c ∈ ds.map glyph, c.utf8Size ≤ n := by
    intro c mem
    obtain ⟨i,hi,rfl⟩ := List.mem_map.mp mem
    exact of_decide_eq_true (List.all_eq_true.mp sizes i (List.mem_range.mpr (h i hi)))
  simpa only [List.length_map] using byte_size _ n ok

theorem sentinel_size (chain : UInt16) :
    (String.ofList (sentinel chain)).utf8ByteSize ≤ 6 := by
  unfold sentinel
  split
  · decide +kernel
  split
  · decide +kernel
  split
  · decide +kernel
  have len : chain.toNat.repr.toList.length ≤ 5 := by
    rw [String.length_toList,Nat.length_repr_le_iff (by decide)]
    exact Nat.lt_trans chain.toNat_lt (by decide)
  apply Nat.le_trans (byte_size _ 1 ?_)
  · rw [List.length_cons]
    omega
  intro c mem
  rcases List.mem_cons.mp mem with rfl|d
  · decide
  rw [Nat.toList_repr] at d
  have hd := Nat.isDigit_of_mem_toDigits (by decide) (by decide) d
  simp only [Char.isDigit,Bool.and_eq_true,decide_eq_true_eq] at hd
  exact Nat.le_of_eq (Char.utf8Size_eq_one_iff.mpr (UInt32.le_trans hd.2 (by decide)))

theorem definition_bytes (p : Parameters) (d : Definition) :
    (String.ofList (definition p d)).utf8ByteSize ≤ 32 := by
  have fit := definition_bound p d
  rw [definition,List.length_map] at fit
  exact Nat.le_trans (symbols _ 58 1 (base58_eq _).2 (by decide +kernel)) (by omega)

private theorem i105_sizes :
    (List.range 105).all (fun i => decide ((glyph i).utf8Size ≤ 3)) = true := by decide +kernel

theorem account_bytes (p : Parameters) (a : Account) :
    (String.ofList (account p a)).utf8ByteSize ≤ 6 + 3 * (60 + 6) := by
  have h := symbols _ _ _ (base105_eq a.toList).2 i105_sizes
  have fit := base105_bound a.toList (by simp)
  have check : Bounded 105 ((p.bech32m a).toList.map Fin.val) := by
    intro i mem
    obtain ⟨z,_,rfl⟩ := List.mem_map.mp mem
    exact Nat.lt_trans z.isLt (by decide)
  have bound := symbols _ _ _ check i105_sizes
  rw [List.length_map,Vector.length_toList] at bound
  rw [account,checkText,String.ofList_append,String.ofList_append,
    String.utf8ByteSize_append,String.utf8ByteSize_append]
  exact Nat.add_le_add (sentinel_size _) (by omega)

end Fastpq.Security.GrantCapacity
