import FastpqGrantLookup

/-! Recover the exact permission components from the two address writers.
The digit workspace is little-endian. The account writer consumes a short big-
endian head followed by 32-bit words and uses groups of four I105 digits.
Checksums are arbitrary functions of the required widths, so the recovery
argument has no collision premise. The decoders are proof projections for
GrantLookup.classify, not the public address validators.
TODO: relate these natural-number loops to compiled slice operations, their
capacities, the active discriminant read and the JSON sink. -/

-- Rust: crates/iroha_data_model/src/base58.rs::pub(crate) fn encode_into(
-- Rust: crates/iroha_data_model/src/asset/id.rs::fn address_payload(
-- Rust: crates/iroha_data_model/src/account/commitment.rs::fn base105_digits(
-- Rust: crates/iroha_data_model/src/account/commitment.rs::pub fn visit_i105<
-- Rust: crates/iroha_data_model/src/account/address.rs::pub fn write_i105_sentinel(
-- Rust: crates/iroha_data_model/src/account/address.rs::const fn i105_symbols(

namespace Fastpq.Security.GrantRendering
open TransactionAuth (Account actorId)
open TransferWire (Definition fixed)
open DecoderRefinement (little writeLE)
open GrantLookup (Text Render Good Key Reads)

set_option maxRecDepth 5000
set_option maxHeartbeats 800000

def value (b : Nat) : List Nat → Nat
  | [] => 0
  | x :: xs => x + b * value b xs

def Bounded (b : Nat) (xs : List Nat) := ∀ x ∈ xs, x < b

private theorem bounded_cons {b x : Nat} {xs : List Nat} :
    Bounded b (x :: xs) ↔ x < b ∧ Bounded b xs := by simp [Bounded]

def spill (b : Nat) (hb : 1 < b) (n : Nat) : List Nat :=
  if _h : n = 0 then [] else n % b :: spill b hb (n / b)
termination_by n
decreasing_by exact Nat.div_lt_self (Nat.pos_of_ne_zero _h) hb

private theorem spill_spec (b : Nat) (hb : 1 < b) (n : Nat) :
    value b (spill b hb n) = n ∧ Bounded b (spill b hb n) := by
  induction n using Nat.strongRecOn with
  | ind n ih =>
    rw [spill]
    split
    · subst n
      simp [value,Bounded]
    · rename_i ne
      obtain ⟨eq,lt⟩ := ih (n/b) (Nat.div_lt_self (Nat.pos_of_ne_zero ne) hb)
      rw [value,eq,Nat.mod_add_div,bounded_cons]
      exact ⟨rfl,Nat.mod_lt _ (by omega),lt⟩

def push (b factor : Nat) (hb : 1 < b) : List Nat → Nat → List Nat
  | [],c => spill b hb c
  | x :: xs,c =>
    let v := x * factor + c
    v % b :: push b factor hb xs (v / b)

theorem push_spec (b f : Nat) (hb : 1 < b) (xs : List Nat) (c : Nat) :
    value b (push b f hb xs c) = value b xs * f + c ∧ Bounded b (push b f hb xs c) := by
  induction xs generalizing c with
  | nil => simpa [push,value] using spill_spec b hb c
  | cons x xs ih =>
    obtain ⟨eq,lt⟩ := ih ((x*f+c)/b)
    simp only [push,value,eq,bounded_cons]
    refine ⟨?_,Nat.mod_lt _ (by omega),lt⟩
    rw [Nat.add_mul,Nat.mul_add,Nat.mul_assoc]
    have h := Nat.mod_add_div (x*f+c) b
    omega

/-- The multiplication, carry addition, quotient and digit narrowing at
each inner iteration fit the corresponding Rust widths. In the I105 loop
the low 32 bits are clear before the incoming word is combined. -/
theorem digit_step (x c : Nat) (digit : x < 58) (carry : c < 256) :
    let v := x * 256 + c
    v < 2^64 ∧ v % 58 < 2^8 ∧ v / 58 < 256 := by
  dsimp
  omega

theorem group_step (x c : Nat) (group : x < 105^4) (carry : c < 2^32) :
    let v := x * 2^32 + c
    v < 2^64 ∧ v % (105^4) < 2^32 ∧ v / (105^4) < 2^32 ∧ v % (2^32) = c := by
  dsimp
  omega

/-- A word list in low-first order. Consume the most significant word first. -/
def convert (b f : Nat) (hb : 1 < b) (words : List Nat) :=
  words.reverse.foldl (push b f hb) []

theorem convert_spec (b f : Nat) (hb : 1 < b) (xs : List Nat) :
    value b (convert b f hb xs) = value f xs ∧ Bounded b (convert b f hb xs) := by
  induction xs with
  | nil => simp [convert,value,Bounded]
  | cons x xs ih =>
    change value b (convert b f hb (x :: xs)) = _ ∧ _
    have h : convert b f hb (x :: xs) = push b f hb (convert b f hb xs) x := by
      simp [convert]
    rw [h,value,← ih.1,Nat.mul_comm f,Nat.add_comm x]
    exact push_spec ..

private theorem asBytes (xs : List UInt8) :
    value 256 (xs.map UInt8.toNat) = little xs := by
  induction xs <;> simp [little,value, *]

private theorem recover (xs : List UInt8) :
    writeLE xs.length (little xs) = xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have hx : x.toNat < 256 := x.toNat_lt
    rw [List.length_cons,little,writeLE,
      show (x.toNat + 256 * little xs)/256 = little xs by omega,ih]
    congr 1
    rw [Nat.toUInt8,← UInt8.toNat_inj,UInt8.toNat_ofNat']
    omega

def words : List UInt8 → List Nat
  | [] => []
  | a :: b :: c :: d :: rest => little [a,b,c,d] :: words rest
  | xs => [little xs]

theorem words_eq (xs : List UInt8) : value (2^32) (words xs) = little xs := by
  induction xs using words.induct <;> simp [words,value,little, *] <;> omega

def block (n : Nat) :=
  [n%105,(n/105)%105,(n/105/105)%105,(n/105/105/105)%105]

private theorem expand (xs : List Nat) (h : Bounded (105^4) xs) :
    value 105 (xs.flatMap block) = value (105^4) xs ∧ Bounded 105 (xs.flatMap block) := by
  induction xs with
  | nil => simp [value,Bounded]
  | cons x xs ih =>
    obtain ⟨lt,hs⟩ := bounded_cons.mp h
    obtain ⟨eq,bd⟩ := ih hs
    simp only [List.flatMap_cons,block,List.cons_append,List.nil_append,value,eq,bounded_cons]
    exact ⟨by omega,by omega,by omega,by omega,by omega,bd⟩

private theorem zeros (b n : Nat) (xs : List Nat) :
    value b (xs ++ List.replicate n 0) = value b xs := by
  induction xs with
  | nil =>
    rw [List.nil_append,value]
    induction n <;> simp [List.replicate_succ,value, *]
  | cons x xs ih => simp [value,ih]

private theorem trim (b : Nat) (xs : List Nat) :
    value b (xs.dropWhile (· == 0)).reverse = value b xs.reverse := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.dropWhile_cons]
    split
    · rename_i h
      have z : x = 0 := by simpa using h
      subst x
      rw [ih,List.reverse_cons]
      exact (zeros b 1 xs.reverse).symm
    · rfl

private theorem prefixed {b : Nat} (pre : List Nat) {x y : List Nat}
    (eq : value b x = value b y) :
    value b (pre ++ x) = value b (pre ++ y) := by
  induction pre <;> simp [value, *]

/-- Skip zeroes only inside the highest block. Base58 has no such block. -/
def strip (width : Nat) (ds : List Nat) :=
  (ds.take width).dropWhile (· == 0) ++ ds.drop width

private theorem strip_eq (b width : Nat) (ds : List Nat) :
    value b (strip width ds).reverse = value b ds.reverse := by
  rw [strip,List.reverse_append,prefixed _ (trim b (ds.take width)),
    ← List.reverse_append,List.take_append_drop]

/-- Leading zero bytes have a separate zero symbol. The numerical
projection discards padding, then writes the original fixed byte width. -/
def emit (width : Nat) (xs : List UInt8) (ds : List Nat) :=
  List.replicate (xs.takeWhile (· == 0)).length 0 ++ strip width ds.reverse

private theorem emit_spec {b : Nat} (pos : 0 < b) (width : Nat) (xs : List UInt8)
    (ds : List Nat) (bound : Bounded b ds) :
    value b (emit width xs ds).reverse = value b ds ∧ Bounded b (emit width xs ds) := by
  constructor
  · rw [emit,List.reverse_append,List.reverse_replicate,zeros,strip_eq,List.reverse_reverse]
  · intro x h
    rcases List.mem_append.mp h with h | h
    · have z := (List.mem_replicate.mp h).2
      exact z ▸ pos
    · apply bound x
      apply List.mem_reverse.mp
      rcases List.mem_append.mp h with h | h
      · exact List.take_subset _ _ (List.dropWhile_subset _ h)
      · exact List.drop_subset _ _ h

def base58 (xs : List UInt8) :=
  emit 0 xs (convert 58 256 (by decide) (xs.reverse.map UInt8.toNat))

def base105 (xs : List UInt8) :=
  emit 4 xs ((convert (105^4) (2^32) (by decide) (words xs.reverse)).flatMap block)

theorem base58_eq (xs : List UInt8) :
    value 58 (base58 xs).reverse = little xs.reverse ∧ Bounded 58 (base58 xs) := by
  obtain ⟨v,h⟩ := convert_spec 58 256 (by decide) (xs.reverse.map UInt8.toNat)
  rw [asBytes] at v
  exact ⟨(emit_spec (by decide) 0 xs _ h).1.trans v,(emit_spec (by decide) 0 xs _ h).2⟩

theorem base105_eq (xs : List UInt8) :
    value 105 (base105 xs).reverse = little xs.reverse ∧ Bounded 105 (base105 xs) := by
  obtain ⟨v,h⟩ := convert_spec (105^4) (2^32) (by decide) (words xs.reverse)
  obtain ⟨e,bd⟩ := expand _ h
  rw [words_eq] at v
  exact ⟨(emit_spec (by decide) 4 xs _ bd).1.trans (e.trans v),(emit_spec (by decide) 4 xs _ bd).2⟩

/-- The first 58 symbols are the entire asset alphabet. -/
def alphabet : Text :=
  ['1','2','3','4','5','6','7','8','9','A','B','C','D','E','F',
   'G','H','J','K','L','M','N','P','Q','R','S','T','U','V','W',
   'X','Y','Z','a','b','c','d','e','f','g','h','i','j','k','m',
   'n','o','p','q','r','s','t','u','v','w','x','y','z','ｲ','ﾛ',
   'ﾊ','ﾆ','ﾎ','ﾍ','ﾄ','ﾁ','ﾘ','ﾇ','ﾙ','ｦ','ﾜ','ｶ','ﾖ','ﾀ','ﾚ',
   'ｿ','ﾂ','ﾈ','ﾅ','ﾗ','ﾑ','ｳ','ヰ','ﾉ','ｵ','ｸ','ﾔ','ﾏ','ｹ','ﾌ',
   'ｺ','ｴ','ﾃ','ｱ','ｻ','ｷ','ﾕ','ﾒ','ﾐ','ｼ','ヱ','ﾋ','ﾓ','ｾ','ｽ']

private theorem alphabet_len : alphabet.length = 105 := by decide +kernel
private theorem alphabet_safe : '#' ∉ alphabet := by decide +kernel

private theorem index (s : Text) (h : s.Nodup) (i : Nat) (hi : i < s.length) :
    s.idxOf s[i] = i := by
  induction s generalizing i with
  | nil => simp at hi
  | cons c cs ih =>
    obtain ⟨ne,nd⟩ := List.nodup_cons.mp h
    cases i with
    | zero => simp
    | succ i =>
      have ok : i < cs.length := Nat.lt_of_succ_lt_succ hi
      have diff : c ≠ cs[i] := fun eq => ne (eq ▸ List.getElem_mem ok)
      have miss : (c == cs[i]) = false := by simp [diff]
      rw [List.getElem_cons_succ,List.idxOf_cons,miss,ih nd i ok]
      rfl

def glyph (i : Nat) : Char := alphabet[i]?.getD '1'

private theorem glyph_mem (i : Nat) (h : i < 105) : glyph i ∈ alphabet := by
  have hi : i < alphabet.length := by rwa [alphabet_len]
  rw [glyph,List.getElem?_eq_getElem hi]
  exact List.getElem_mem hi

private theorem glyph_read (i : Nat) (h : i < 105) : alphabet.idxOf (glyph i) = i := by
  have hi : i < alphabet.length := by rwa [alphabet_len]
  rw [glyph,List.getElem?_eq_getElem hi]
  exact index alphabet (by decide +kernel) i hi

private theorem read_text (xs : List Nat) (h : Bounded 105 xs) :
    (xs.map glyph).map alphabet.idxOf = xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    obtain ⟨lt,bd⟩ := bounded_cons.mp h
    rw [List.map_cons,List.map_cons,glyph_read x lt,ih bd]

private theorem no_sep (xs : List Nat) (h : Bounded 105 xs) : '#' ∉ xs.map glyph := by
  intro mem
  obtain ⟨i,hi,eq⟩ := List.mem_map.mp mem
  exact alphabet_safe (eq ▸ glyph_mem i (h i hi))

def sentinel (chain : UInt16) : Text :=
  if chain = 0x02f1 then "sora".toList
  else if chain = 0x0171 then "test".toList
  else if chain = 0 then "dev".toList
  else 'n' :: chain.toNat.repr.toList

private theorem sentinel_safe (chain : UInt16) : '#' ∉ sentinel chain := by
  unfold sentinel
  split
  · decide
  split
  · decide
  split
  · decide
  intro mem
  have d : '#' ∈ chain.toNat.repr.toList := (List.mem_cons.mp mem).resolve_left (by decide)
  rw [Nat.toList_repr] at d
  exact (by decide : '#'.isDigit ≠ true)
    (Nat.isDigit_of_mem_toDigits (b := 10) (n := chain.toNat) (by decide) (by decide) d)

structure Parameters where
  chain : UInt16
  checksum : List UInt8 → Vector UInt8 4
  bech32m : Account → Vector (Fin 32) 6

def payload (p : Parameters) (d : Definition) :=
  let xs := (1 : UInt8) :: d.toList
  xs ++ (p.checksum xs).toList

def definition (p : Parameters) (d : Definition) : Text :=
  (base58 (payload p d)).map glyph

def checkText (p : Parameters) (a : Account) :=
  ((p.bech32m a).toList.map Fin.val).map glyph

def account (p : Parameters) (a : Account) : Text :=
  sentinel p.chain ++ ((base105 a.toList).map glyph ++ checkText p a)

private def bytes (n b : Nat) (s : Text) :=
  (writeLE n (value b (s.map alphabet.idxOf).reverse)).reverse

private theorem bytes_eq {n b} (xs : List UInt8) (ds : List Nat)
    (hn : xs.length = n) (hb : b ≤ 105)
    (h : value b ds.reverse = little xs.reverse ∧ Bounded b ds) :
    bytes n b (ds.map glyph) = xs := by
  have len : xs.reverse.length = n := by simpa
  rw [bytes,read_text ds (fun i mem => Nat.lt_of_lt_of_le (h.2 i mem) hb),
    h.1,← len,recover,List.reverse_reverse]

def readDef (s : Text) : Option Definition :=
  some (fixed 16 (((bytes 21 58 s).drop 1).take 16))

def readAccount (p : Parameters) (s : Text) : Option Account :=
  let tail := s.drop (sentinel p.chain).length
  some (fixed 50 (bytes 50 105 (tail.take (tail.length - 6))))

theorem def_roundtrip (p : Parameters) (d : Definition) :
    readDef (definition p d) = some d := by
  have hn : (payload p d).length = 21 := by simp [payload]
  rw [readDef,definition,bytes_eq _ _ hn (by decide) (base58_eq _)]
  change some (fixed 16 ((d.toList ++ _).take 16)) = _
  have ht (tail : List UInt8) : (d.toList ++ tail).take 16 = d.toList := by
    simp
  rw [ht,TransferWire.fixed_eq]

theorem account_roundtrip (p : Parameters) (a : Account) :
    readAccount p (account p a) = some a := by
  have trimCheck (s : Text) :
      (s ++ checkText p a).take ((s ++ checkText p a).length - 6) = s := by
    have len : (checkText p a).length = 6 := by simp [checkText]
    rw [List.length_append,len,Nat.add_sub_cancel,List.take_left]
  simp only [readAccount,account,List.drop_left,trimCheck]
  rw [bytes_eq _ _ (by simp) (by decide) (base105_eq _),TransferWire.fixed_eq]

def render (p : Parameters) : Render :=
  ⟨account p,definition p,readAccount p,readDef⟩

theorem good (p : Parameters) (k : Key) : Good (render p) k := by
  refine ⟨account_roundtrip ..,def_roundtrip ..,?_,?_⟩
  · change '#' ∉ account p k.account
    rw [account,List.mem_append,List.mem_append]
    refine not_or.mpr ⟨sentinel_safe _,not_or.mpr ⟨no_sep _ (base105_eq _).2,?_⟩⟩
    apply no_sep
    intro i h
    obtain ⟨d,_,rfl⟩ := List.mem_map.mp h
    exact Nat.lt_trans d.isLt (by decide)
  · change '#' ∉ definition p k.definition
    exact no_sep _ (fun i h => Nat.lt_trans ((base58_eq _).2 i h) (by decide))

theorem allowed_iff (p : Parameters) (w : Reads) (a : Account) (k : Key) :
    (GrantLookup.ensure (render p) w a k).pass = true ↔
    TransferPolicy.Allowed (GrantLookup.world (render p) w) (actorId a) k.project :=
  GrantLookup.allowed_iff (good p k) w a

end Fastpq.Security.GrantRendering
