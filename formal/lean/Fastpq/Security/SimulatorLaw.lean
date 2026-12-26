import Fastpq.Security.InteractiveTapes
import Fastpq.Security.HybridAbort

/-! Appendix C.6. Count successful tapes from the word-level decoder.
First separate raw quota exhaustion from the law of the accepted prefix.
Then count the second-stage query process by its remaining live residues.
No independence assumption is made between successive discoveries.
Finally count contiguous private RNG streams. Each call stops at its
first canonical word and leaves the next word for the next call. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_CANDIDATES:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_RAW_WORDS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_COUNT:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const LDE_ROWS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const TRACE_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUOTIENT_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const CONSTRAINTS:
-- Rust: crates/fastpq_isi/src/params.rs::const FASTPQ_REQUIRED_SECURITY_BITS_V1:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn new(limits: ReplayLimits)
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn with_shape(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample_base(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:

namespace Fastpq.Security.SimulatorLaw
open QuerySampler Sampling HybridAbort Tapes
noncomputable section
open scoped Classical

private theorem step (rate : Nat → Nat → Rat) (n u : Nat) (h : u ≤ n)
    (v a b : Rat) (out : Rat)
    (good : a = v*(1-tail rate n (n+1-u)))
    (bad : b = v*(1-tail rate n (n+1-(u+1))))
    (split : out = (1-rate n (n-u))*a + rate n (n-u)*b) :
    out = v*(1-tail rate (n+1) (n+1+1-(u+1))) := by
  rw [Nat.succ_sub_succ_eq_sub, show n+1-u = n-u+1 by omega, tail]
  rw [Nat.succ_sub_succ_eq_sub] at bad
  rw [show n+1-u = n-u+1 by omega] at good
  rw [split,good,bad]; grind

private theorem impossible (p r n u : Nat) (h : n < u) : copies p r n u = 0 := by
  induction n generalizing u with
  | zero => cases u with
    | zero => omega
    | succ => rfl
  | succ n ih =>
    cases u with
    | zero => omega
    | succ u => rw [copies, ih u (by omega), ih (u+1) (by omega)]; simp

/-- Size of the raw word alphabet. -/
def words : Nat := 2^64

/-- Number of out-of-range words in the raw alphabet. -/
def rejected : Nat := 4294967295

/-- Every successful canonical prefix has the same number of preimages.
Its total multiplicity gives exactly the rational raw-word tail recurrence. -/
theorem raw_count (n u : Nat) :
    (copies modulus rejected n u : Rat) * (modulus : Rat)^u =
      (words : Rat)^n * (1-tail raw n (n+1-u)) := by
  induction n generalizing u with
  | zero =>
    cases u with
    | zero => simp [copies,tail]; grind
    | succ => simp [copies,tail]; grind
  | succ n ih =>
    cases u with
    | zero =>
      rw [copies, show modulus+rejected = words by decide,
        tail_short _ (by omega), Rat.natCast_pow]
      simp; grind
    | succ u =>
      by_cases h : u ≤ n
      · have eq : (words:Rat)*(1-raw n (n-u)) = modulus := by
          unfold raw; decide +kernel
        have eq' : (words:Rat)*raw n (n-u) = rejected := by
          unfold raw; decide +kernel
        apply step raw n u h _ ((words:Rat)*(copies modulus rejected n u * (modulus:Rat)^u))
          ((words:Rat)*(copies modulus rejected n (u+1) * (modulus:Rat)^(u+1)))
        · rw [ih,Rat.pow_succ (words:Rat)]; grind
        · rw [ih,Rat.pow_succ (words:Rat)]; grind
        · rw [copies, Rat.natCast_add, Rat.natCast_mul,
            ← Rat.mul_assoc (1-_) (words:Rat), Rat.mul_comm _ (words:Rat),eq,
            ← Rat.mul_assoc (raw ..) (words:Rat), Rat.mul_comm _ (words:Rat),eq',
            Rat.pow_succ (modulus:Rat)]
          grind
      · rw [impossible _ _ _ _ (by omega), Nat.sub_eq_zero_of_le (by omega), tail]; simp; grind

private def eligible (live : Nat → Bool) (x : Nat) :=
  decide (x < limit) && live (x % domain)

private def remove (live : Nat → Bool) (i : Nat) := fun j => !(j == i) && live j

private theorem blocks (live : Nat → Bool) (r d : Nat) :
    (List.range (r*d)).countP (fun x => live (x % d)) =
      r * (List.range d).countP live := by
  induction r with
  | zero => simp
  | succ r ih =>
    rw [Nat.succ_mul, List.range_add, List.countP_append, ih, List.countP_map, Nat.succ_mul]
    congr 1
    apply List.countP_congr
    intro i hi
    simp [Nat.mul_add_mod_self_right,Nat.mod_eq_of_lt (List.mem_range.mp hi)]

private theorem eligible_cutoff (live : Nat → Bool) (n : Nat) :
    (List.range (n+1)).countP (fun x => decide (x < n) && live (x % domain)) =
      (List.range n).countP (fun x => live (x % domain)) := by
  rw [List.range_succ, List.countP_append]
  simp only [List.countP_cons, List.countP_nil, Nat.lt_irrefl, decide_false,
    Bool.false_and, Bool.false_eq_true, ↓reduceIte, Nat.add_zero]
  apply List.countP_congr
  intro i hi
  simp [List.mem_range.mp hi]

private theorem weight (live : Nat → Bool) :
    (List.range modulus).countP (eligible live) =
      2199023255040 * (List.range domain).countP live :=
  (eligible_cutoff live limit).trans (blocks live 2199023255040 domain)

private theorem removed (xs : List Nat) (nd : xs.Nodup) (live : Nat → Bool)
    (i : Nat) (hi : i ∈ xs) (active : live i) :
    xs.countP live = xs.countP (remove live i) + 1 := by
  induction xs with
  | nil => contradiction
  | cons x xs ih =>
    obtain ⟨out, nd⟩ := List.nodup_cons.mp nd
    rcases List.mem_cons.mp hi with rfl|hi
    · have eq : xs.countP (remove live i) = xs.countP live := by
        apply List.countP_congr
        intro j hj
        simp [remove,show j ≠ i by grind]
      simp [eq,remove,active]
    · have ne : x ≠ i := by grind
      have hr : remove live i x = live x := by simp [remove,ne]
      rw [List.countP_cons,List.countP_cons,hr,ih nd hi]; omega

private theorem count_split (xs : List Nat) (test : Nat → Bool) (f : Nat → Nat)
    (a b : Rat) (out : ∀ x ∈ xs, (f x : Rat) = if test x then a else b) :
    (tally xs f : Rat) = (xs.countP test : Rat)*a + ((xs.length:Rat)-xs.countP test)*b := by
  induction xs with
  | nil => simp; grind
  | cons x xs ih =>
    specialize ih (fun y hy => out y (.tail _ hy))
    rw [tally_cons, Rat.natCast_add, out x (.head _), ih, List.countP_cons,
      List.length_cons, Rat.natCast_add, Rat.natCast_add]
    cases test x <;> simp <;> grind

private def pick (u : Nat) (live : Nat → Bool) (xs : List Nat) : Option (List Nat) :=
  choose u (((xs.filter (· < limit)).map (· % domain)).filter live)

private def test (u : Nat) (live : Nat → Bool) (xs : List Nat) : Nat :=
  if (pick u live xs).isSome then 1 else 0

private theorem next (u : Nat) (live : Nat → Bool) (x : Nat) (xs : List Nat) :
    test (u+1) live (x::xs) =
      if eligible live x then test u (remove live (x%domain)) xs else test (u+1) live xs := by
  by_cases h : x < limit
  · cases act : live (x%domain)
    · simp [test,pick,eligible,h,act]
    · simp [test,pick,eligible,h,act,choose,List.filter_filter]; rfl
  · simp [test,pick,eligible,h]

private theorem length {n : Nat} {xs : List Nat} {l : List Nat}
    (hx : xs ∈ tapes l n) : xs.length = n := by
  induction n generalizing xs with
  | zero => simp [tapes] at hx; simp [hx]
  | succ n ih =>
    rw [tapes] at hx
    obtain ⟨_,_,mem⟩ := List.mem_flatMap.mp hx
    obtain ⟨_,h,rfl⟩ := List.mem_map.mp mem
    simp [ih h]

private theorem insufficient (u : Nat) (live : Nat → Bool) (xs : List Nat)
    (h : xs.length < u) : test u live xs = 0 := by
  have short (i : Nat) (ys : List Nat) (lt : ys.length < i) : choose i ys = none := by
    induction i generalizing ys with
    | zero => omega
    | succ i ih =>
      cases ys with
      | nil => rfl
      | cons y ys =>
        rw [choose,ih _ (Nat.lt_of_le_of_lt (List.length_filter_le _ _) (by simp at lt; omega))]
        rfl
  unfold test pick
  rw [short]
  · rfl
  apply Nat.lt_of_le_of_lt (List.length_filter_le _ _)
  rw [List.length_map]
  exact Nat.lt_of_le_of_lt (List.length_filter_le _ _) h

private theorem fraction {n u : Nat} (h : u ≤ n) (active : u+1 ≤ 77) (live : Nat → Bool)
    (size : (List.range domain).countP live + (77-(u+1)) = domain) :
    ((List.range modulus).countP (eligible live) : Rat) =
      (modulus:Rat)*(1-collision n (n-u)) := by
  rw [weight, Rat.natCast_mul, collision, show min 76 (77+(n-u)-(n+1)) = 77-(u+1) by omega]
  have eq := congrArg (fun x : Nat => (x:Rat)) size
  simp only [Rat.natCast_add] at eq
  have scale : (modulus:Rat)*(2199023255040/(modulus:Rat)) = (2199023255040:Nat) := by
    decide +kernel
  have comb : (2199023255040:Nat)*(domain:Rat) =
      (modulus:Rat)*(1-1/(modulus:Rat)) := by decide +kernel
  rw [repeatRate]
  have q := congrArg (fun x : Rat => ((2199023255040:Nat):Rat)*x) eq
  grind only

private def tallyPick (n u : Nat) (live : Nat → Bool) :=
  tally (tapes (List.range modulus) n) (test u live)

/-- In state (n,u), u more discoveries are required in n canonical draws.
Exactly 77−u positions have been removed, with one removal per discovery. -/
private theorem pick_count (n u : Nat) (live : Nat → Bool) (active : u ≤ 77)
    (size : (List.range domain).countP live + (77-u) = domain) :
    (tallyPick n u live : Rat) = (modulus:Rat)^n * (1-tail collision n (n+1-u)) := by
  induction n generalizing u live with
  | zero =>
    cases u with
    | zero => simp [tallyPick,test,pick,choose,tapes,tail]; grind
    | succ u => simp [tallyPick,test,pick,choose,tapes,tail]; grind
  | succ n ih =>
    cases u with
    | zero =>
      have yes : test 0 live = fun _ => 1 := by funext xs; simp [test,pick,choose]
      rw [tallyPick,yes,tally_const,tapes_length,List.length_range,Nat.mul_one,
        tail_short _ (by omega), Rat.natCast_pow]; grind
    | succ u =>
      by_cases h : u ≤ n
      · let good := (modulus:Rat)^n*(1-tail collision n (n+1-u))
        let bad := (modulus:Rat)^n*(1-tail collision n (n+1-(u+1)))
        apply step collision n u h _ ((modulus:Rat)*good) ((modulus:Rat)*bad)
        · unfold good; rw [Rat.pow_succ]; grind
        · unfold bad; rw [Rat.pow_succ]; grind
        · rw [tallyPick,tally_tapes]
          have cases' (x : Nat) (_ : x ∈ List.range modulus) :
              (tally (tapes (List.range modulus) n) (fun l => test (u+1) live (x::l)) : Rat) =
              if eligible live x then good else bad := by
            simp only [next]
            cases e : eligible live x with
            | false => exact ih (u+1) live active size
            | true =>
              have act := (Bool.and_eq_true_iff.mp e).2
              have dec := removed (List.range domain) List.nodup_range live (x % domain)
                (List.mem_range.mpr (Nat.mod_lt _ (by decide : 0 < domain))) act
              exact ih u _ (by omega) (by omega)
          rw [count_split _ _ _ good bad cases', fraction h active live size, List.length_range]
          grind only
      · have no : tallyPick (n+1) (u+1) live = 0 := by
          unfold tallyPick
          apply Eq.trans _ (show tally (tapes (List.range modulus) (n+1)) (fun _ => 0) = 0 by
            rw [tally_const,Nat.mul_zero])
          apply tally_congr
          intro xs hx
          exact insufficient _ _ _ (by rw [length hx]; omega)
        rw [no,Nat.sub_eq_zero_of_le (by omega),tail]; simp; grind

private theorem read_prefix {A : Type} (xs : List Nat) (u : Nat) (g : List Nat → Option A) :
    read modulus u xs g =
      if u ≤ (candidates xs).length then g ((candidates xs).take u) else none := by
  induction xs generalizing u g with
  | nil => cases u <;> simp [Tapes.read,candidates]
  | cons x xs ih =>
    cases u with
    | zero => simp [Tapes.read]
    | succ u =>
      by_cases h : x < modulus <;> simp [Tapes.read,h,ih,candidates]

def final (l : List Nat) := (pick 77 (fun _ => true) l).map (·.mergeSort)

theorem decoder {xs : List Nat} (len : xs.length = 93) :
    decode xs = read modulus 87 xs final := by
  rw [read_prefix]
  have filt (l : List Nat) : l.filter (fun _ => true) = l := List.filter_eq_self.mpr (by simp)
  simp only [decode,len,true_and,final,pick,positions,filt]

/-- Success under independent raw u64 words. Length checks are discharged
against the enumeration of n-word inputs. -/
def success {A : Type} (n : Nat) (g : List Nat → Option A) : Rat :=
  ((rawTapes n).countP (fun l => (g l).isSome) : Rat) / (words:Rat)^n

private theorem scaled {A : Type} (n u : Nat) (g : List Nat → Option A)
    (rate : Rat)
    (count : (((tapes (List.range modulus) u).filterMap g).length : Rat) =
      (modulus:Rat)^u * rate) :
    success n (fun xs => read modulus u xs g) = (1-tail raw n (n+1-u)) * rate := by
  have eq := multiplicity modulus rejected n u g (fun _ => True)
  rw [post_score _ (fun t => Tapes.read modulus u t g), post_score _ g,
    show modulus+rejected = 2^64 by decide] at eq
  simp only [show flag True = 1 by simp [flag],tally_const,Nat.mul_one] at eq
  rw [List.length_filterMap_eq_countP] at eq
  unfold success rawTapes
  rw [eq, Rat.natCast_mul, count, ← Rat.mul_assoc, raw_count, Rat.mul_assoc]
  have pos : 0 < (words:Rat)^n := Rat.pow_pos (by decide +kernel)
  rw [Rat.mul_comm, Rat.mul_div_cancel (by grind)]

private theorem final_count (n : Nat) :
    (((tapes (List.range modulus) n).filterMap final).length : Rat) =
      (modulus:Rat)^n * (1-tail collision n (n+1-77)) := by
  have p := pick_count n 77 (fun _ => true) (by decide) (by simp)
  rw [← p,List.length_filterMap_eq_countP,tallyPick]
  have eq (xs : List (List Nat)) :
      xs.countP (fun x => (final x).isSome) = tally xs (test 77 (fun _ => true)) := by
    induction xs with
    | nil => rfl
    | cons x xs ih =>
      rw [List.countP_cons,ih,tally_cons,Nat.add_comm]
      simp [test,final]
  rw [eq]

/-- Exact two-stage success law for the entire final 744-byte tape. -/
theorem query : success 93 decode = (1-quota 93)*(1-occupancy) := by
  have eq : success 93 decode = success 93 (fun xs => read modulus 87 xs final) := by
    unfold success
    apply congrArg (fun x : Nat => (x:Rat) / (words:Rat)^93)
    apply List.countP_congr
    intro xs hx
    rw [decoder (length hx)]
  rw [eq]
  exact scaled 93 87 final _ (final_count 87)

/-- A field draw succeeds as soon as the quota is reached. No test is made
on the unused suffix. This also covers one bounded private-coordinate draw. -/
theorem canonical {A : Type} (n u : Nat) (encode : List Nat → A) :
    success n (fun xs => read modulus u xs (fun l => some (encode l))) =
      1-tail raw n (n+1-u) := by
  have count : (((tapes (List.range modulus) u).filterMap
      (fun l => some (encode l))).length : Rat) = (modulus:Rat)^u * 1 := by
    rw [List.filterMap_eq_map',List.length_map,tapes_length,List.length_range,
      Rat.natCast_pow,Rat.mul_one]
  exact (scaled _ _ _ _ count).trans (Rat.mul_one _)

/-- Exact coordinate count and integer ceiling in the masked replay plan. -/
theorem plan : maskCount = 301*(2*77+8) + (77+1+2*65536)*4 ∧
    maskCount = 573362 ∧ Nat.log2 (maskCount-1)+1 = 20 ∧
    (128+(Nat.log2 (maskCount-1)+1)+31)/32 = 5 := by decide +kernel

def mask := success 5 (fun xs => read modulus 1 xs some)

theorem private_coordinate : mask = 1-reject^5 := by
  have count : mask = 1-tail raw 5 5 := canonical 5 1 id
  rw [count,show tail raw 5 5 = reject^5 by decide +kernel]

theorem alpha : success 3698 (Tapes.alpha id).decode = 1-quota 3698 :=
  canonical 3698 3692 id

theorem scalar : success 10 (Tapes.scalar id).decode = 1-quota 10 :=
  canonical 10 4 id

theorem ood : success 10 (Tapes.ood id).decode = (1-quota 10)*(1-baseOOD) := by
  have count : ((outcomes 4 (nonbase (id : List Nat → List Nat))).length : Rat) =
      (modulus:Rat)^4 * (1-baseOOD) := by
    rw [ood_size]; decide +kernel
  exact scaled 10 4 (nonbase id) _ count

/-- Product space of independent raw words. Tape 1 has no rejection.
The six ordinary short tapes are λ and the five folding challenges. -/
def attemptFailure : Rat :=
  1 - mask^maskCount * success 3698 (Tapes.alpha id).decode *
    success 10 (Tapes.ood id).decode * (success 10 (Tapes.scalar id).decode)^6 *
    success 93 decode

private theorem combine (m a b c d e : Rat) :
    1-m*a*(b*c)*b^6*(d*e) = 1-m*a*b^7*c*d*e := by
  rw [Rat.pow_succ b 6]
  grind

theorem sampling : attemptFailure = failure := by
  unfold attemptFailure
  rw [private_coordinate,alpha,ood,scalar,query,combine]
  rfl

theorem abort : attemptFailure < 1 / 2^139 := sampling ▸ HybridAbort.abort

private theorem one_limb (xs : List Nat) (i : Nat) :
    tally xs (fun x => flag ([x] = [i])) = xs.count i := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    rw [tally_cons,ih,List.count_cons,Nat.add_comm]
    by_cases h : x = i <;> simp [flag,h]

/-- Each possible private coordinate has the same number of raw preimages.
This accounts for all unused suffixes after the first acceptable u64. -/
theorem uniform_coordinate (i : Nat) (canonical : i < modulus) :
    (rawTapes 5).countP (fun xs => decide (read modulus 1 xs some = some [i])) =
      copies modulus rejected 5 1 := by
  have eq := multiplicity modulus rejected 5 1 some (fun ys => ys = [i])
  rw [show modulus + rejected = 2^64 by decide, post_score _ some, List.filterMap_some,
    tally_tapes (List.range modulus) 0] at eq
  have v : (fun x => tally (tapes (List.range modulus) 0) (fun l => flag (x::l = [i]))) =
      fun x => flag ([x] = [i]) := by
    funext x
    rw [show tapes (List.range modulus) 0 = [[]] from rfl,tally_cons,tally_nil,Nat.add_zero]
  rw [v,one_limb,List.nodup_range.count,if_pos (List.mem_range.mpr canonical),Nat.mul_one] at eq
  apply Eq.trans _ eq
  have t (xs : List (List Nat)) :
      xs.countP (fun l => decide (read modulus 1 l some = some [i])) =
        tally xs (fun l => score (fun ys => ys = [i]) (read modulus 1 l some)) := by
    induction xs with
    | nil => rfl
    | cons x xs ih =>
      rw [List.countP_cons,ih,tally_cons,Nat.add_comm]
      simp [score,flag]
  exact t _

/-- A decoder consuming a fixed number of independent raw words. -/
structure DrawBlock where
  width : Nat
  run : List Nat → Option (List Nat)

/-- The entire independent tape space, including words that an early
return leaves unread. Enumerating these words leaves equal-size fibers. -/
def space : List DrawBlock → List (List (List Nat))
  | [] => [[]]
  | x::xs => (rawTapes x.width).flatMap fun raw => (space xs).map (raw::·)

/-- The attempt succeeds exactly when all requested decoders succeed. -/
def check : List DrawBlock → List (List Nat) → Bool
  | [], [] => true
  | x::xs, l::ls => (x.run l).isSome && check xs ls
  | _, _ => false

def fullSuccess (xs : List DrawBlock) : Rat :=
  ((space xs).countP (check xs) : Rat) / ((space xs).length:Rat)

private theorem partition (x : DrawBlock) (xs : List DrawBlock) :
    (space (x::xs)).countP (check (x::xs)) =
      (rawTapes x.width).countP (fun l => (x.run l).isSome) * (space xs).countP (check xs) := by
  have split (ls : List (List Nat)) :
      tally ls (fun l => ((space xs).map (l::·)).countP (check (x::xs))) =
        ls.countP (fun l => (x.run l).isSome) * (space xs).countP (check xs) := by
    induction ls with
    | nil => simp
    | cons l ls ih =>
      rw [tally_cons,ih,List.countP_map,List.countP_cons,Nat.add_mul,Nat.add_comm]
      cases h : (x.run l).isSome <;> simp [Function.comp_def,check,h]
  rw [space,List.countP_flatMap]
  exact split _

private theorem ratio (a b c d : Rat) : a*b / (c*d) = a/c * (b/d) := by
  rw [Rat.div_def,Rat.div_def,Rat.div_def,Rat.inv_mul_rev]; grind

theorem independent (x : DrawBlock) (xs : List DrawBlock) :
    fullSuccess (x::xs) = success x.width x.run * fullSuccess xs := by
  have count : (space (x::xs)).length = (rawTapes x.width).length * (space xs).length := by
    rw [space,List.length_flatMap]
    simp only [List.length_map]
    exact tally_const _ _
  unfold fullSuccess success
  rw [partition,count,Sampling.size,Rat.natCast_mul,Rat.natCast_mul,Rat.natCast_pow,ratio]
  rfl

private theorem repeated (n : Nat) (x : DrawBlock) (xs : List DrawBlock) :
    fullSuccess (List.replicate n x ++ xs) = (success x.width x.run)^n * fullSuccess xs := by
  induction n with
  | zero => simp
  | succ n ih =>
    rw [List.replicate_succ,List.cons_append,independent,ih,Rat.pow_succ]
    grind

/-- The dummy precedes replay initialization. The remaining draws supply
the AIR coefficients, OOD point, batching scalar, folds and query subset. -/
def schedule (m b : Nat) : List DrawBlock :=
  ⟨4,fun _ => some []⟩ :: (List.replicate m ⟨5,fun xs => read modulus 1 xs some⟩ ++
    [⟨3698,(Tapes.alpha id).decode⟩, ⟨10,(Tapes.ood id).decode⟩] ++
    List.replicate b ⟨10,(Tapes.scalar id).decode⟩ ++ [⟨93,decode⟩])

private theorem dummy : success 4 (fun _ => some ([] : List Nat)) = 1 := by
  unfold success
  simp only [Option.isSome_some,List.countP_true,Sampling.size,Rat.natCast_pow]
  decide +kernel

private theorem empty : fullSuccess [] = 1 := by decide +kernel

private theorem layout (m b : Nat) :
    fullSuccess (schedule m b) =
      mask^m * success 3698 (Tapes.alpha id).decode *
        success 10 (Tapes.ood id).decode * (success 10 (Tapes.scalar id).decode)^b *
        success 93 decode := by
  simp only [schedule,List.append_assoc,List.cons_append,List.nil_append,
    repeated,independent,empty,dummy,Rat.mul_one,Rat.one_mul,mask,Rat.mul_assoc]

/-- Failure as an actual count over all preallocated independent raw tapes.
Discarding a suffix on the first failed block does not retry an attempt. -/
theorem independent_failure :
    1 - fullSuccess (schedule maskCount 6) = failure := by
  rw [layout]
  exact sampling

theorem independent_bound :
    1 - fullSuccess (schedule maskCount 6) < 1 / 2^139 := by
  rw [independent_failure]
  exact HybridAbort.abort

/-- The private RNG advances only to the first accepted word. Its *immediate*
suffix supplies the next coordinate, including any remaining attempts. -/
def sample : Nat → List Nat → Option (Nat × List Nat)
  | 0, _ => none
  | _+1, [] => none
  | a+1, x::xs => if x < modulus then some (x,xs) else sample a xs

def stream : Nat → List Nat → Option (List Nat)
  | 0, _ => some []
  | m+1, xs => do
    let (x,rest) ← sample 5 xs
    let ys ← stream m rest
    return x::ys

private def continueWith (f : Nat → List Nat → Nat) (a : Nat) (xs : List Nat) : Nat :=
  match sample a xs with
  | none => 0
  | some (x,rest) => f x rest

/-- If a continuation has a fixed weight on n words and ignores a longer
tail, the unread attempts contribute exactly the suffix multiplicity. -/
private theorem first_count (a n : Nat) (f : Nat → List Nat → Nat) (v : Nat → Nat)
    (flat : ∀ x q, tally (rawTapes (n+q)) (f x) = words^q * v x) :
    tally (rawTapes (a+n)) (continueWith f a) =
      copies modulus rejected a 1 * tally (List.range modulus) v := by
  induction a with
  | zero =>
    have none : continueWith f 0 = fun _ => 0 := by funext xs; rfl
    rw [none,tally_const,copies,Nat.zero_mul,Nat.mul_zero]
  | succ a ih =>
    rw [Nat.succ_add]
    unfold rawTapes
    rw [tally_tapes]
    let term := fun x => tally (rawTapes (a+n)) (fun xs => continueWith f (a+1) (x::xs))
    have good : tally (List.range modulus) term = words^a * tally (List.range modulus) v := by
      rw [← tally_scale]
      apply tally_congr
      intro x hx
      have e : (fun xs => continueWith f (a+1) (x::xs)) = f x := by
        funext xs
        simp [continueWith,sample,List.mem_range.mp hx]
      unfold term
      rw [e,Nat.add_comm a n]
      exact flat x a
    have bad : tally ((List.range rejected).map (modulus+·)) term =
        rejected * (copies modulus rejected a 1 * tally (List.range modulus) v) := by
      have e : (fun i => term (modulus+i)) = fun _ => tally (rawTapes (a+n)) (continueWith f a) := by
        funext i
        have eq : (fun xs => continueWith f (a+1) ((modulus+i)::xs)) = continueWith f a := by
          funext xs
          simp [continueWith,sample,show ¬modulus+i < modulus by omega]
        unfold term
        rw [eq]
      rw [tally_map,e,tally_const,List.length_range,ih]
    have split : tally (List.range (modulus+rejected)) term = _ :=
      (congrArg (fun xs => tally xs term) (List.range_add (n := modulus) (m := rejected))).trans
        (tally_append _ _ term)
    rw [good,bad] at split
    rw [copies, copies, Nat.add_mul, Nat.mul_assoc rejected]
    exact split

private def scoreStream (m : Nat) (v : List Nat → Nat) (xs : List Nat) :=
  ((stream m xs).map v).getD 0

private theorem consume (m : Nat) (v : List Nat → Nat) :
    scoreStream (m+1) v = continueWith (fun x => scoreStream m (fun ys => v (x::ys))) 5 := by
  funext xs
  simp only [scoreStream,continueWith,stream]
  cases sample 5 xs with
  | none => rfl
  | some pair =>
    obtain ⟨x,rest⟩ := pair
    simp
    cases stream m rest <;> rfl

/-- All successful vectors have equal weight for the actual sequential
consumption order, even for continuation scores that depend on every limb.
An arbitrary number of unused words may follow the maximum draw budget. -/
theorem stream_count (m n : Nat) (v : List Nat → Nat) :
    tally (rawTapes (5*m+n)) (fun xs => ((stream m xs).map v).getD 0) =
      words^n * (copies modulus rejected 5 1)^m * tally (tapes (List.range modulus) m) v := by
  change tally _ (scoreStream m v) = _
  induction m generalizing n v with
  | zero =>
    have eq : scoreStream 0 v = fun _ => v [] := by funext xs; rfl
    rw [eq,Nat.mul_zero,Nat.zero_add,tally_const,Sampling.size]
    simp [tapes,words]
  | succ m ih =>
    rw [consume,Nat.mul_succ,Nat.add_comm _ 5,Nat.add_assoc]
    let rest := fun x => tally (tapes (List.range modulus) m) (fun ys => v (x::ys))
    let c := words^n * (copies modulus rejected 5 1)^m
    have flat (x q : Nat) :
        tally (rawTapes (5*m+n+q)) (scoreStream m (fun ys => v (x::ys))) =
          words^q * (c * rest x) := by
      rw [Nat.add_assoc,ih,Nat.pow_add]
      unfold c rest
      grind only
    rw [first_count 5 (5*m+n) _ (fun x => c * rest x) flat, tally_scale,
      tally_tapes (List.range modulus),Nat.pow_succ]
    unfold c rest
    grind only

private theorem divide_pow (a b : Rat) (m : Nat) : a^m / b^m = (a/b)^m := by
  induction m with
  | zero => simp; decide +kernel
  | succ m ih =>
    rw [Rat.pow_succ a,Rat.pow_succ b,ratio,ih,Rat.pow_succ]

private theorem single_probability :
    (copies modulus rejected 5 1 : Rat)*(modulus:Rat) / (words:Rat)^5 = 1-reject^5 := by
  have count := raw_count 5 1
  rw [Rat.pow_one] at count
  rw [count]; decide +kernel

/-- The RNG consumes between one and five u64s per successful coordinate.
No assumption that it skips the remaining attempts is needed. -/
theorem stream_success (m : Nat) : success (5*m) (stream m) = (1-reject^5)^m := by
  have count := stream_count m 0 (fun _ => 1)
  have score (ls : List (List Nat)) :
      ls.countP (fun xs => (stream m xs).isSome) =
        tally ls (fun xs => ((stream m xs).map (fun _ => 1)).getD 0) := by
    induction ls with
    | nil => rfl
    | cons l ls ih =>
      rw [List.countP_cons,ih,tally_cons,Nat.add_comm]
      cases stream m l <;> simp
  rw [Nat.add_zero,tally_const,tapes_length,List.length_range,Nat.mul_one,Nat.pow_zero,
    Nat.one_mul,← Nat.mul_pow] at count
  rw [success,score,count,Rat.natCast_pow,Rat.natCast_mul]
  have pow (a : Rat) (j k : Nat) : a^(j*k) = (a^j)^k := by
    have add (i j : Nat) : a^(i+j) = a^i * a^j := by
      induction j with
      | zero => simp
      | succ j ih => rw [← Nat.add_assoc,Rat.pow_succ,ih,Rat.pow_succ a j,Rat.mul_assoc]
    induction k with
    | zero => simp
    | succ k ih => rw [Nat.mul_succ,add,ih,Rat.pow_succ]
  rw [pow _ 5 m,divide_pow,single_probability]

/-- The same schedule as the producer, with a single contiguous source
for all private draws. Only the first 5m words can ever be requested. -/
def streamSchedule (m b : Nat) : List DrawBlock :=
  ⟨4,fun _ => some []⟩ :: ⟨5*m,stream m⟩ ::
    ([⟨3698,(Tapes.alpha id).decode⟩, ⟨10,(Tapes.ood id).decode⟩] ++
      List.replicate b ⟨10,(Tapes.scalar id).decode⟩ ++ [⟨93,decode⟩])

theorem same_schedule (m b : Nat) :
    fullSuccess (streamSchedule m b) = fullSuccess (schedule m b) := by
  simp only [streamSchedule,schedule,List.append_assoc,independent,repeated,
    stream_success,← private_coordinate,mask]

theorem stream_failure :
    1 - fullSuccess (streamSchedule maskCount 6) = failure := by
  rw [same_schedule,independent_failure]

theorem stream_bound :
    1 - fullSuccess (streamSchedule maskCount 6) < 1 / 2^139 := by
  rw [stream_failure]
  exact HybridAbort.abort

end
end Fastpq.Security.SimulatorLaw
