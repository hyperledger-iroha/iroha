import Fastpq.Security.MaskLawEndpoint

/-! Private randomness in Appendix C. The sampler consumes a single RNG
stream in storage order. A finite input ends at the first unavailable
word. The counting theorems use independent uniform u64 words and enough
space for all attempts. Array allocation precedes this program. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample_base(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn with_shape(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn new(limits: ReplayLimits)
-- Rust: crates/fastpq_prover/src/field.rs::fn new(coefficients:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const TRACE_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUOTIENT_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_isi/src/params.rs::const FASTPQ_REQUIRED_SECURITY_BITS_V1:

namespace Fastpq.Security.EntropyProgram
open Std Lean.Grind QuerySampler FixedView HybridAbort SimulatorLaw
open ProverCoins (parse unpack population)
open MaskLawSchedule (Observation Challenges Answer challenges honest simulator)
attribute [local instance] Semiring.natCast

abbrev Tape := List Nat
abbrev Reader (X : Type) := Tape → Option (X × Tape)

structure Buffers where
  trace : Tape
  quotient : List Tape
  composition : List Tape

-- Begin Rust sampling program
def traceSize := 301 * (2 * 77 + 8)
def quotientSize := 77 + 1
def compositionSize := 2 * 65536
def coordinates := traceSize + (quotientSize + compositionSize) * 4
def coordinateLog := (coordinates - 1).log2 + 1
def attempts := (128 + coordinateLog + 31) / 32

def base : Nat → Reader Nat
  | 0, _ => none
  | _+1, [] => none
  | a+1, x::xs => if x < 18446744069414584321 then some (x,xs) else base a xs

def fill {X : Type} (read : Reader X) : Nat → Reader (List X)
  | 0, raw => some ([],raw)
  | n+1, raw => do
    let (x,rest) ← read raw
    let (xs,rest) ← fill read n rest
    return (x::xs,rest)

def quartic : Reader Tape := fun raw => do
  let (xs,rest) ← fill (base attempts) 4 raw
  if xs.all (fun x => x < 18446744069414584321) then some (xs,rest) else none

def buffers (tr q c : Nat) : Reader Buffers := fun raw => do
  let (t,rest) ← fill (base attempts) tr raw
  let (qc,rest) ← fill quartic (q+c) rest
  return (⟨t,qc.take q,qc.drop q⟩,rest)

def sample := buffers traceSize quotientSize compositionSize
-- End Rust sampling program

/-- The checked operations all fit even on the 32-bit usize profile. -/
theorem dimensions :
    coordinates = maskCount ∧ coordinates = 573362 ∧ coordinateLog = 20 ∧ attempts = 5 ∧
    5*coordinates < 2^32 ∧ coordinates*8 < 2^31 := by decide +kernel

theorem base_eq (n : Nat) (raw : Tape) : base n raw = SimulatorLaw.sample n raw := by
  induction n generalizing raw with
  | zero => rfl
  | succ n ih =>
    cases raw with
    | nil => rfl
    | cons x xs =>
      rw [base,SimulatorLaw.sample,ih]
      rfl

private theorem canonical {a x : Nat} {raw rest : Tape}
    (h : base a raw = some (x,rest)) : x < modulus := by
  induction a generalizing raw with
  | zero => contradiction
  | succ a ih =>
    cases raw with
    | nil => contradiction
    | cons y ys =>
      rw [base] at h
      split at h
      · cases h; exact ‹x < 18446744069414584321›
      · exact ih h

private theorem filled {X : Type} {read : Reader X} {n : Nat}
    {raw rest : Tape} {xs : List X} (h : fill read n raw = some (xs,rest)) :
    xs.length = n ∧ ∀ x ∈ xs, ∃ r s, read r = some (x,s) := by
  induction n generalizing raw xs with
  | zero => rw [fill] at h; cases h; simp
  | succ n ih =>
    rw [fill] at h
    cases a : read raw with
    | none => simp [a] at h
    | some pair =>
      obtain ⟨x,r⟩ := pair
      cases b : fill read n r with
      | none => simp [a,b] at h
      | some pair =>
        obtain ⟨ys,t⟩ := pair
        simp only [a,b,bind,Option.bind,pure,Option.some.injEq,Prod.mk.injEq] at h
        obtain ⟨rfl,rfl⟩ := h
        obtain ⟨len,all⟩ := ih b
        refine ⟨by rw [List.length_cons,len],?_⟩
        intro y hy
        rcases List.mem_cons.mp hy with rfl|mem
        · exact ⟨_,_,a⟩
        · exact all _ mem

/-- Every call to F::new in the sampling loop succeeds. -/
theorem constructor {raw xs rest : Tape}
    (h : fill (base attempts) 4 raw = some (xs,rest)) :
    xs.length = 4 ∧ ∀ x ∈ xs, x < modulus := by
  obtain ⟨len,each⟩ := filled h
  refine ⟨len,?_⟩
  intro x hx
  obtain ⟨_,_,ok⟩ := each x hx
  exact canonical ok

theorem quartic_eq (raw : Tape) :
    quartic raw = fill (base attempts) 4 raw := by
  unfold quartic
  cases h : fill (base attempts) 4 raw with
  | none => rfl
  | some pair =>
    obtain ⟨xs,r⟩ := pair
    have ok : xs.all (fun x => decide (x < 18446744069414584321)) = true :=
      List.all_eq_true.mpr (fun _ hx => decide_eq_true ((constructor h).2 _ hx))
    simp only [bind,Option.bind,ok,if_true]

private theorem concat {X : Type} (read : Reader X) (m n : Nat) (raw : Tape) :
    fill read (m+n) raw = (do
      let (l,rest) ← fill read m raw
      let (r,rest) ← fill read n rest
      return (l++r,rest)) := by
  induction m generalizing raw with
  | zero =>
    rw [Nat.zero_add,fill]
    simp only [bind,Option.bind]
    cases fill read n raw <;> rfl
  | succ m ih =>
    rw [Nat.succ_add,fill,fill]
    cases read raw with
    | none => rfl
    | some pair =>
      obtain ⟨x,r⟩ := pair
      simp only [bind,Option.bind,ih]
      cases fill read m r with
      | none => rfl
      | some pair =>
        obtain ⟨xs,t⟩ := pair
        simp only [pure]
        cases fill read n t <;> rfl

private theorem chain (n : Nat) (raw : Tape) :
    (fill quartic n raw).map (fun (xs,t) => (xs.flatten,t)) =
      fill (base attempts) (n*4) raw := by
  induction n generalizing raw with
  | zero => rfl
  | succ n ih =>
    rw [fill,quartic_eq,Nat.succ_mul,Nat.add_comm,concat]
    cases fill (base attempts) 4 raw with
    | none => rfl
    | some pair =>
      obtain ⟨xs,r⟩ := pair
      simp only [bind,Option.bind,← ih]
      cases fill quartic n r <;> rfl

def Buffers.words (b : Buffers) : Tape := b.trace ++ (b.quotient ++ b.composition).flatten

/-- Concatenating the three output arrays yields the accepted coordinates
in draw order and leaves the exact same suffix of the RNG stream. -/
theorem flat (tr q c : Nat) (raw : Tape) :
    (buffers tr q c raw).map (fun (b,r) => (b.words,r)) =
      fill (base attempts) (tr+(q+c)*4) raw := by
  rw [buffers,concat]
  cases fill (base attempts) tr raw with
  | none => rfl
  | some pair =>
    obtain ⟨xs,r⟩ := pair
    simp only [bind,Option.bind,← chain]
    cases fill quartic (q+c) r with
    | none => rfl
    | some pair =>
      obtain ⟨ys,t⟩ := pair
      simp only [pure,Option.map_some,Buffers.words,List.take_append_drop]

/-- Forgetting the final cursor recovers the coordinate sampler. -/
theorem discard (n : Nat) (raw : Tape) :
    (fill (base attempts) n raw).map Prod.fst = stream n raw := by
  induction n generalizing raw with
  | zero => rfl
  | succ n ih =>
    have a : attempts = 5 := dimensions.2.2.2.1
    rw [fill,stream,base_eq]
    rw [← a]
    cases SimulatorLaw.sample attempts raw with
    | none => rfl
    | some pair =>
      obtain ⟨x,r⟩ := pair
      simp only [bind,Option.bind,← ih]
      cases fill (base attempts) n r <;> rfl

theorem stream_eq (raw : Tape) :
    (sample raw).map (fun p => p.1.words) = stream maskCount raw := by
  have h := congrArg (Option.map Prod.fst) (flat traceSize quotientSize compositionSize raw)
  rw [discard] at h
  rw [← dimensions.1]
  simpa only [Option.map_map,Function.comp_def,sample,coordinates] using h

/-- The three separately allocated slices have exactly the expected
lengths. Every extension element received four coordinates. -/
theorem layout {raw rest : Tape} {b : Buffers} (h : sample raw = some (b,rest)) :
    b.trace.length = 301*162 ∧ b.quotient.length = 78 ∧ b.composition.length = 131072 ∧
      ∀ xs ∈ b.quotient ++ b.composition, xs.length = 4 := by
  unfold sample buffers at h
  cases a : fill (base attempts) traceSize raw with
  | none => simp [a] at h
  | some pair =>
    obtain ⟨tr,r⟩ := pair
    cases c : fill quartic (quotientSize+compositionSize) r with
    | none => simp [a,c] at h
    | some pair =>
      obtain ⟨qc,t⟩ := pair
      simp only [a,c,bind,Option.bind,pure,Option.some.injEq,Prod.mk.injEq] at h
      obtain ⟨rfl,rfl⟩ := h
      obtain ⟨len,all⟩ := filled c
      refine ⟨(filled a).1,?_,?_,?_⟩
      · rw [List.length_take,len]; rfl
      · rw [List.length_drop,len]; rfl
      · rw [List.take_append_drop]
        intro xs hx
        obtain ⟨_,_,ok⟩ := all xs hx
        rw [quartic_eq] at ok
        exact (constructor ok).1

private theorem offset (rows : List Tape) (ok : ∀ xs ∈ rows, xs.length = 4)
    (i : Nat) (j : Fin 4) :
    rows.flatten[i*4+j.val]? = (rows[i]?.getD [])[j.val]? := by
  induction rows generalizing i with
  | nil => simp
  | cons xs rows ih =>
    have len := ok xs (.head _)
    rw [List.flatten_cons]
    cases i with
    | zero =>
      rw [List.getElem?_append_left (by omega)]
      simp
    | succ i =>
      rw [List.getElem?_append_right (by omega),len,
        show (i+1)*4+j.val-4 = i*4+j.val by omega]
      exact ih (fun a h => ok a (.tail _ h)) i

noncomputable section
variable {B K R I : Type} [Field B] [Field K]

/-- The three independent index spaces exposed by ReplayEntropy. -/
def Buffers.coins (b : Buffers) (g : K) : Coins B K :=
  ⟨fun j d => ProverCoins.base (parse (301*162) b.trace ⟨j.val*162+d.val,by omega⟩),
   fun i => ProverCoins.quartic g (parse 4 (b.quotient[i.val]?.getD [])),
   fun i => ProverCoins.quartic g (parse 4 (b.composition[i.val]?.getD []))⟩

theorem indexing (g : K) {raw rest : Tape} {b : Buffers} (h : sample raw = some (b,rest)) :
    b.coins (B := B) g = unpack g (parse maskCount b.words) := by
  obtain ⟨tr,q,_,four⟩ := layout h
  unfold Buffers.coins unpack
  congr 1
  · funext j d
    apply congrArg ProverCoins.base
    apply Fin.ext
    simp only [parse,ProverCoins.traceAt,Buffers.words]
    rw [List.getElem?_append_left (by omega)]
  · funext i
    apply congrArg (ProverCoins.quartic g)
    funext j
    apply Fin.ext
    simp only [parse,ProverCoins.quotientAt,Buffers.words]
    rw [List.getElem?_append_right (by omega),tr,
      show 301*162+i.val*4+j.val-301*162 = i.val*4+j.val by omega,
      offset _ four,List.getElem?_append_left (by omega)]
  · funext i
    apply congrArg (ProverCoins.quartic g)
    funext j
    apply Fin.ext
    simp only [parse,ProverCoins.compositionAt,Buffers.words]
    rw [List.getElem?_append_right (by omega),tr,
      show 301*162+78*4+i.val*4+j.val-301*162 = (78+i.val)*4+j.val by omega,
      offset _ four,List.getElem?_append_right (by omega),q,Nat.add_sub_cancel_left]

def draw (g : K) (raw : Tape) : Option (Coins B K) :=
  (sample raw).map (fun p => p.1.coins g)

/-- Pointwise, including early exhaustion and entropy-source failure. -/
theorem draw_eq (g : K) (raw : Tape) :
    draw (B := B) g raw = ProverCoins.draw g raw := by
  rw [draw,ProverCoins.draw,← stream_eq]
  cases h : sample raw with
  | none => rfl
  | some pair =>
    obtain ⟨b,r⟩ := pair
    exact congrArg some (indexing g h)

/-- On independent uniform u64 words, conditioning only on the return
of the three arrays gives the uniform law on the full product of pads. -/
theorem conditional (g : K) (n : Nat) (event : Coins B K → Bool) :
    let xs := (Sampling.rawTapes (5*maskCount+n)).filterMap (draw g)
    (xs.countP event:Rat) / (xs.length:Rat) =
      ((population g).countP event:Rat) / ((modulus^maskCount:Nat):Rat) := by
  rw [show draw (B := B) g = ProverCoins.draw g from funext (draw_eq g)]
  exact ProverCoins.conditional g n event

/-- Sample before decoding the public challenges. A failed private draw
returns no answer. The visible tapes are exactly the public blocks. -/
def run (g : K) (reply : Challenges g → Coins B K → Answer K) :
    RawExperiment.Raw → Observation K
  | dummy::raw::tapes => (dummy::tapes,
      (draw g raw).bind fun pad => (challenges g tapes).map (fun ch => reply ch pad))
  | _ => ([],none)

theorem run_eq (g : K) (reply : Challenges g → Coins B K → Answer K) :
    run g reply = MaskLawSchedule.run g reply := by
  funext xs
  rcases xs with _|⟨dummy,_|⟨raw,tapes⟩⟩
  · rfl
  · rfl
  · rw [run,MaskLawSchedule.run,draw_eq]
    cases ProverCoins.draw (B := B) g raw <;> cases challenges g tapes <;> rfl

theorem failure_probability (g : K) (reply : Challenges g → Coins B K → Answer K) :
    let raw := space (streamSchedule maskCount 6)
    1 - ((raw.countP (fun xs => (run g reply xs).2.isSome) : Rat) / (raw.length:Rat)) =
      HybridAbort.failure := by
  rw [run_eq]
  exact MaskLawSchedule.failure_probability g reply

variable [CommRing R] [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]

/-- Joint experiment with the unconditioned abort branch retained. -/
theorem scores (m : OpeningPrivacy.Map B K) (s : FieldSizes B K) (nd : s.extension.Nodup)
    {g : K} (root : g^4 = 7) (d : FixedAirInputs.PublicData K) (w : FixedAirInputs.Witness m d)
    (score : Observation K → R) :
    let raw := space (streamSchedule maskCount 6)
    Hybrid.total (raw.map (run g (honest m s root d w))) score =
      Hybrid.total (raw.map (run g (simulator m d))) score := by
  rw [run_eq,run_eq]
  exact MaskLawSchedule.scores m s nd root d w score

/-- The terminal report of RawExecution uses these exact private draws. -/
theorem source [LE R] (a : MaskLawEndpoint.Request B K R I)
    (w : MaskLawEndpoint.Witness a) (i : I) :
    run a.generator (honest a.m a.sizes a.root (a.statement i) (w i)) =
      MaskLawEndpoint.source a w i := run_eq _ _

end
end Fastpq.Security.EntropyProgram
