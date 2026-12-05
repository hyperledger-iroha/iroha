import Sumeragi.RouteCertificate
import Sumeragi.QuorumArithmetic

/-! The native signer bitmap, between its raw bytes and the verifier's key list.
The boundary covers every byte string at a supported committee size. Conversion
to a validator index and addition of the bit offset are saturating u32
operations. An admitted width makes both exact. -/
namespace Sumeragi.CertificateBitmap

open RouteCertificate

abbrev Bytes := List UInt8

def wellFormed (n : Nat) (bs : Bytes) : Bool :=
  bs.length == (n+7)/8 &&
    match bs.getLast? with
    | some b => n % 8 == 0 || b.toNat >>> (n % 8) == 0
    | none => true

def get (bs : Bytes) (i : Nat) : Bool :=
  bs[i/8]?.any fun b => b.toNat.testBit (i%8)

theorem get_iff (bs : Bytes) (i : Nat) : get bs i = true ↔
    ∃ byte, bs[i/8]? = some byte ∧ (byte.toNat >>> (i%8)) &&& 1 = 1 := by
  cases read : bs[i/8]? <;> simp [get,read,Nat.and_one_is_mod,Nat.testBit_eq_decide_div_mod_eq,Nat.shiftRight_eq_div_pow]

private def position (byte bit : Nat) :=
  min (2^32-1) (min (2^32-1) (byte*8) + bit)

/-- The outer iterator enumerates bytes in order. The inner iterator enumerates
set bits from least to most significant and converts the byte offset to u32. -/
def ones (bs : Bytes) : List Nat :=
  (List.range bs.length).flatMap fun j =>
    ((List.range 8).filter (bs[j]!.toNat.testBit ·)).map (position j)

def countOnes (bs : Bytes) := (bs.map (fun b => b.toBitVec.cpop.toNat)).sum

private theorem popcount (b : UInt8) :
    ((List.range 8).filter b.toNat.testBit).length = b.toBitVec.cpop.toNat := by
  have tally (n acc : Nat) : b.toBitVec.cpopNatRec n acc =
      acc + ((List.range n).filter b.toNat.testBit).length := by
    induction n generalizing acc with
    | zero => simp [BitVec.cpopNatRec]
    | succ n ih =>
      rw [BitVec.cpopNatRec,ih,List.range_succ,List.filter_append,List.length_append]
      cases bit : b.toNat.testBit n <;> simp [BitVec.getLsbD,bit,Nat.add_assoc,Nat.add_comm]
  have cap := List.length_filter_le b.toNat.testBit (List.range 8)
  simp only [List.length_range] at cap
  rw [BitVec.cpop,BitVec.toNat_ofNat,tally 8 0,Nat.zero_add,Nat.mod_eq_of_lt (by omega : ((List.range 8).filter b.toNat.testBit).length < 2^8)]

theorem count (bs : Bytes) : (ones bs).length = countOnes bs := by
  have firstBytes (j : Nat) (bound : j ≤ bs.length) :
      ((List.range j).flatMap fun k => ((List.range 8).filter bs[k]!.toNat.testBit).map (position k)).length =
      ((bs.take j).map (fun b => b.toBitVec.cpop.toNat)).sum := by
    induction j with
    | zero => simp
    | succ j ih =>
      have inside : j < bs.length := by omega
      rw [List.range_succ (n := j),List.flatMap_append,List.length_append,ih (by omega)]
      rw [List.take_succ_eq_append_getElem (by omega : j < bs.length)]
      simp only [List.flatMap_cons,List.flatMap_nil,List.append_nil,List.length_map,getElem!_pos bs j inside,
        popcount,List.map_append,List.sum_append,List.map_cons,List.map_nil,List.sum_cons,List.sum_nil,Nat.add_zero]
  simpa [ones,countOnes] using firstBytes bs.length (Nat.le_refl _)

private theorem flatten (bs : Bytes) (bound : bs.length ≤ 128) :
    ones bs = (List.range (bs.length*8)).filter (get bs) := by
  have firstBytes (n : Nat) (inside : n ≤ bs.length) :
      ((List.range n).flatMap fun k => ((List.range 8).filter bs[k]!.toNat.testBit).map (position k)) =
        (List.range (n*8)).filter (get bs) := by
    induction n with
    | zero => simp
    | succ n ih =>
      have ok : n < bs.length := by omega
      rw [List.range_succ (n := n),List.flatMap_append,ih (by omega),Nat.succ_mul,List.range_add,List.filter_append,
        List.filter_map]
      simp only [List.flatMap_cons,List.flatMap_nil,List.append_nil,List.append_cancel_left_eq]
      have select : (List.range 8).filter bs[n]!.toNat.testBit =
          (List.range 8).filter (get bs ∘ (n*8 + ·)) := by
        apply List.filter_congr
        intro i mem
        have lt := List.mem_range.mp mem
        have div : (n*8+i)/8 = n := by omega
        have mod : (n*8+i)%8 = i := by omega
        simp [get,div,mod,ok]
      rw [← select,List.map_inj_left]
      intro i mem
      have lt := List.mem_range.mp (List.mem_filter.mp mem).1
      simp [position,Nat.min_eq_right (by omega : n*8 ≤ 2^32-1),
        Nat.min_eq_right (by omega : n*8+i ≤ 2^32-1)]
  exact firstBytes _ (Nat.le_refl _)

private theorem noSpare {n bs} (wf : wellFormed n bs = true) {i : Nat}
    (outside : n ≤ i) (inside : i < bs.length*8) : get bs i = false := by
  obtain ⟨width,last⟩ := Bool.and_eq_true_iff.mp wf
  have len := beq_iff_eq.mp width
  have rem : n % 8 ≠ 0 := by omega
  have index : i/8 = bs.length-1 := by omega
  have j : i/8 < bs.length := by omega
  have r : n%8 ≤ i%8 := by omega
  rw [List.getLast?_eq_getElem?,← index,List.getElem?_eq_getElem j] at last
  have zero : bs[i/8].toNat >>> (n%8) = 0 := by simpa [rem] using last
  have high : bs[i/8].toNat.testBit (i%8) = false := by
    have obs := congrArg (fun (k : Nat) => k.testBit (i%8 - n%8)) zero
    simpa [Nat.testBit_shiftRight, Nat.add_sub_of_le r] using obs
  simp [get,j,high]

/-- No spare bit can become a signer. The flattened byte traversal contains
exactly the selected positions in the committee's canonical order. -/
theorem indices {n bs} (bound : n ≤ 1024) (wf : wellFormed n bs = true) :
    ones bs = (List.range n).filter (get bs) := by
  have width := beq_iff_eq.mp (Bool.and_eq_true_iff.mp wf).1
  have size : bs.length ≤ 128 := by omega
  rw [flatten bs size]
  have split : bs.length*8 = n + (bs.length*8-n) := by omega
  rw [split,List.range_add,List.filter_append]
  suffices ((List.range (bs.length*8-n)).map (n+·)).filter (get bs) = [] by simp [this]
  apply List.filter_eq_nil_iff.mpr
  intro i mem
  obtain ⟨k,hk,rfl⟩ := List.mem_map.mp mem
  have := List.mem_range.mp hk
  simp [noSpare wf (show n ≤ n+k by omega) (by omega)]

theorem membership {n bs} (bound : n ≤ 1024) (wf : wellFormed n bs = true) (i : Nat) :
    i ∈ ones bs ↔ i < n ∧ get bs i = true := by simp [indices bound wf]

theorem canonical {n bs} (bound : n ≤ 1024) (wf : wellFormed n bs = true) :
    ones bs = (List.range n).filter (ones bs).contains := by
  rw [indices bound wf]
  apply List.filter_congr
  intro i mem
  simp [List.mem_range.mp mem]

/-- Two well-formed encodings at the same committee size describe the same
signer set only when every raw byte agrees, including the terminal padding. -/
theorem encoding_unique {n xs ys} (bound : n ≤ 1024) (left : wellFormed n xs = true)
    (right : wellFormed n ys = true) (same : ∀ i, i ∈ ones xs ↔ i ∈ ones ys) : xs = ys := by
  have len := (beq_iff_eq.mp (Bool.and_eq_true_iff.mp left).1).trans
    (beq_iff_eq.mp (Bool.and_eq_true_iff.mp right).1).symm
  apply List.ext_getElem len
  intro j hx hy
  apply UInt8.toNat_inj.mp
  apply Nat.eq_of_testBit_eq
  intro bit
  by_cases low : bit < 8
  · let i := j*8 + bit
    have eq : get xs i = get ys i := by
      by_cases member : i < n
      · simpa [membership bound left,membership bound right,member] using same i
      · rw [noSpare left (by omega) (by dsimp [i]; omega), noSpare right (by omega) (by dsimp [i]; omega)]
    have div : i / 8 = j := by dsimp [i]; omega
    have rem : i % 8 = bit := by dsimp [i]; omega
    simpa [get,div,rem,hx,hy] using eq
  · have pow : 256 ≤ 2^bit := Nat.pow_le_pow_right (by decide : 0 < 2) (by omega : 8 ≤ bit)
    rw [Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le xs[j].toNat_lt pow),
        Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le ys[j].toNat_lt pow)]

def packet (c : Committee) (fields : VotePreimage.Fields) (bs : Bytes) (sig digest : Nat) : Packet :=
  ⟨fields,ones bs,sig,digest,wellFormed c.members.length bs⟩

/-- The exact option-valued key traversal performed by Committee::keys_of. -/
def lookup (c : Committee) (bs : Bytes) : Option (List Nat) := do
  if wellFormed c.members.length bs then (ones bs).mapM (fun i => c.members[i]?) else none

theorem lookup_eq (c : Committee) (bound : c.members.length ≤ 1024) (fields bs sig digest) :
    lookup c bs = if wellFormed c.members.length bs then some (keys c (packet c fields bs sig digest)) else none := by
  cases wf : wellFormed c.members.length bs with
  | false => simp [lookup,wf]
  | true => simpa [lookup,wf,packet] using keysOf c (packet c fields bs sig digest) (canonical bound wf)

def verify (c : Committee) (d : VotePoolAgreement.Domain) (agg : Aggregate)
    (fields : VotePreimage.Fields) (bs : Bytes) (sig : Nat) :=
  (VoteAuthentication.project fields).instanceId == d.instanceId &&
  (VoteAuthentication.project fields).epoch == d.epoch &&
  (lookup c bs).any (fun ks => ks.length == c.q && agg ks (VotePreimage.encode fields) sig)

/-- Factor the original QC verifier through raw bitmap validation and native
committee lookup. Arbitrary malformed encodings are refused before aggregation. -/
theorem refines (c : Committee) (bound : c.members.length ≤ 1024) (d agg fields bs sig digest) :
    verify c d agg fields bs sig = RouteCertificate.verify c d agg (packet c fields bs sig digest) := by
  rw [verify,lookup_eq c bound fields bs sig digest]
  cases wf : wellFormed c.members.length bs with
  | false => simp [RouteCertificate.verify,packet,Packet.qc,wf]
  | true =>
    have shape := canonical bound wf
    simp only [RouteCertificate.verify,packet,Packet.qc,wf,if_true,Bool.and_true,Option.any_some]
    rw [show ((ones bs) == (List.range c.members.length).filter (ones bs).contains) = true from beq_iff_eq.mpr shape]
    simp [Bool.and_assoc]

theorem checked {c : Committee} {d : VotePoolAgreement.Domain} {h : History c} {fields bs sig digest agg log}
    (bound : c.members.length ≤ 1024) (origin : Original agg log) (recorded : VoteAuthentication.Recorded h d log)
    (height : fields.height = d.height) (ok : verify c d agg fields bs sig = true) :
    Authenticated h d (packet c fields bs sig digest).qc :=
  RouteCertificate.checked origin recorded height ((refines c bound d agg fields bs sig digest).symm ▸ ok)

/-- The quorum check on returned public keys counts exactly the raw one bits. -/
theorem lookup_size {c : Committee} {bs : Bytes} {ks : List Nat} (ok : lookup c bs = some ks) :
    ks.length = countOnes bs := by
  unfold lookup at ok
  split at ok
  · have length_of_walk (pos result : List Nat)
        (hit : pos.mapM (fun i => c.members[i]?) = some result) : result.length = pos.length := by
      induction pos generalizing result with
      | nil => simpa using congrArg (Option.map List.length) hit.symm
      | cons i tail ih =>
        cases found : c.members[i]? with
        | none => simp [List.mapM_cons,found] at hit
        | some key =>
          cases more : tail.mapM (fun j => c.members[j]?) with
          | none => simp [List.mapM_cons,found,more] at hit
          | some rest =>
            simp [List.mapM_cons,found,more] at hit
            subst result
            simp [ih rest more]
    exact (length_of_walk _ _ ok).trans (count bs)
  · contradiction

/-- The native exact-key-count check returns a bitmap whose population
matches rustc's compiled quorum and the count of its selected committee keys. -/
theorem verifiedCount {c : Committee} {d agg fields bs sig} (bound : c.members.length ≤ 1024)
    (ok : verify c d agg fields bs sig = true) :
    wellFormed c.members.length bs = true ∧
    ArithmeticPrograms.quorum.eval [c.members.length] = some (countOnes bs) ∧
    c.members.countP (fun key => (ones bs).contains (c.members.idxOf key)) = countOnes bs := by
  cases read : lookup c bs with
  | none => simp [verify,read] at ok
  | some ks =>
    have wf : wellFormed c.members.length bs = true := by
      unfold lookup at read
      split at read <;> simp_all
    have actual := lookup_size read
    have hit : ks.length = c.q := ((Bool.and_eq_true_iff.mp
      (show ks.length == c.q && agg ks (VotePreimage.encode fields) sig = true from by
        simpa [verify,read,Bool.and_eq_true] using (Bool.and_eq_true_iff.mp ok).2)).1 |> beq_iff_eq.mp)
    have expected := (QuorumArithmetic.thresholds c (by omega)).2.1
    have keysEq := (lookup_eq c bound fields bs sig 0)
    rw [wf,if_pos rfl,read,Option.some.injEq] at keysEq
    refine ⟨wf,expected.trans (congrArg some (hit.symm.trans actual)),?_⟩
    rw [List.countP_eq_length_filter]
    exact (congrArg List.length keysEq).symm.trans actual

/-- The honest intersection is present at the same physical bit in both
accepted certificates, even when their aggregate verification or round differs. -/
theorem honestBit {c : Committee} {d₁ a₁ f₁ b₁ s₁ d₂ a₂ f₂ b₂ s₂} (bound : c.members.length ≤ 1024)
    (left : verify c d₁ a₁ f₁ b₁ s₁ = true) (right : verify c d₂ a₂ f₂ b₂ s₂ = true) :
    ∃ key ∈ c.members, get b₁ (c.members.idxOf key) = true ∧
      get b₂ (c.members.idxOf key) = true ∧ c.Honest key := by
  obtain ⟨wf₁,threshold₁,members₁⟩ := verifiedCount bound left
  obtain ⟨wf₂,threshold₂,members₂⟩ := verifiedCount bound right
  rw [← members₁] at threshold₁
  rw [← members₂] at threshold₂
  obtain ⟨key,member,first,second,honest⟩ := QuorumArithmetic.honestIntersection c (by omega) _ _ threshold₁ threshold₂
  exact ⟨key,member,((membership bound wf₁ _).mp (List.contains_iff_mem.mp first)).2,
    ((membership bound wf₂ _).mp (List.contains_iff_mem.mp second)).2,honest⟩

-- The eighth and ninth validator positions straddle a byte boundary.
example : wellFormed 9 [0x81,1] = true ∧ ones [0x81,1] = [0,7,8] ∧ countOnes [0x81,1] = 3 := by decide +kernel
example : wellFormed 9 [0x81,2] = false ∧ wellFormed 9 [0x81] = false ∧
    wellFormed 8 [0x80,0] = false ∧ wellFormed 8 [0xff] = true := by decide +kernel
example : wellFormed 1024 (List.replicate 127 0 ++ [0x80]) = true ∧
    ones (List.replicate 127 0 ++ [0x80]) = [1023] := by decide +kernel

def rustRules : List (String × String) := [
  ("bitmapGet", r#"pub fn get(&self, index: ValidatorIndex) -> bool {
        let index = usize_of(index);
        self.0
            .get(index / 8)
            .is_some_and(|byte| (byte >> (index % 8)) & 1 == 1)
    }"#),
  ("bitmapCount", r#"pub fn count_ones(&self) -> usize {
        self.0.iter().map(|byte| byte.count_ones() as usize).sum()
    }"#),
  ("bitmapWidth", r#"pub fn is_well_formed(&self, n: usize) -> bool {
        if self.0.len() != n.div_ceil(8) {
            return false;
        }
        match self.0.last() {
            Some(last) if !n.is_multiple_of(8) => last >> (n % 8) == 0,
            _ => true,
        }
    }"#),
  ("bitmapIndices", r#"pub fn ones(&self) -> impl Iterator<Item = ValidatorIndex> + '_ {
        self.0.iter().enumerate().flat_map(|(byte_index, byte)| {
            (0..8u32)
                .filter(move |bit| (byte >> bit) & 1 == 1)
                .map(move |bit| index_of(byte_index * 8).saturating_add(bit))
        })
    }"#),
  ("bitmapIndexOf", r#"pub(crate) fn index_of(position: usize) -> ValidatorIndex {
    ValidatorIndex::try_from(position).unwrap_or(ValidatorIndex::MAX)
}"#)
]

end Sumeragi.CertificateBitmap
