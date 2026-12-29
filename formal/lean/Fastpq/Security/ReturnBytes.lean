import Fastpq.Security.BodyDecision

/-! Byte semantics of the success return in verify_bound.

The work record and the row root are in their stack slots before
PC 1095. That call copies 72 bytes after the root. PC 1101 copies
the resulting 104 bytes after the return tag. The STR XZR at PC 1103
initializes all eight tag bytes. This models the normal memcpy contract
on separate, nonwrapping ranges, with explicit readable and writable
rights. An absent byte is uninitialized. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerifiedDeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(

namespace Fastpq.Security.ReturnBytes
open DecoderRefinement (bytesOf writeLE)
open VerifierReport (Work)
set_option maxHeartbeats 1200000

abbrev Memory := Nat → Option UInt8

def Has (m : Memory) (p : Nat) (bs : List UInt8) : Prop :=
  ∀ i b, bs[i]? = some b → m (p+i) = some b

def Apart (a n b k : Nat) : Prop := a + n ≤ b ∨ b + k ≤ a

structure Separated (work payload out : Nat) : Prop where
  workPayload : Apart work 72 payload 104
  workOut : Apart work 72 out 112
  payloadOut : Apart payload 104 out 112

def copy (m : Memory) (src dst n : Nat) : Memory :=
  fun p => if dst ≤ p ∧ p < dst+n then m (src+(p-dst)) else m p

def tag (m : Memory) (out : Nat) : Memory :=
  fun p => if out ≤ p ∧ p < out+8 then some 0 else m p

def run (m : Memory) (work payload out : Nat) : Memory :=
  tag (copy (copy m work (payload+32) 72) payload (out+8) 104) out

private theorem hit {α : Type} {p : Prop} [Decidable p] {a b : α} (h : p) :
    (if p then a else b) = a := by simp [h]

private theorem miss {α : Type} {p : Prop} [Decidable p] {a b : α} (h : ¬p) :
    (if p then a else b) = b := by simp [h]

theorem has_append {m : Memory} {p : Nat} {xs ys : List UInt8}
    (x : Has m p xs) (y : Has m (p+xs.length) ys) : Has m p (xs ++ ys) := by
  intro i b h
  by_cases hi : i < xs.length
  · rw [List.getElem?_append_left hi] at h
    exact x i b h
  · rw [List.getElem?_append_right (Nat.le_of_not_lt hi)] at h
    rw [show p + i = p + xs.length + (i - xs.length) by omega]
    exact y _ b h

theorem copied {m : Memory} {src n : Nat} (dst : Nat) {xs : List UInt8}
    (h : Has m src xs) (len : xs.length = n) : Has (copy m src dst n) dst xs := by
  intro i b hi
  have lt := (List.getElem?_eq_some_iff.mp hi).choose
  rw [copy,hit (by omega),Nat.add_sub_cancel_left]
  exact h i b hi

theorem copy_frame {m : Memory} {src dst n p : Nat} {xs : List UInt8}
    (h : Has m p xs) (sep : Apart p xs.length dst n) : Has (copy m src dst n) p xs := by
  intro i b hi
  have lt := (List.getElem?_eq_some_iff.mp hi).choose
  unfold Apart at sep
  rw [copy,miss (by omega)]
  exact h i b hi

theorem frame (m : Memory) (work payload out p : Nat)
    (outsideWorkCopy : p < payload+32 ∨ payload+104 ≤ p)
    (outsideResult : p < out ∨ out+112 ≤ p) : run m work payload out p = m p := by
  rw [run,tag,miss (by omega),copy,miss (by omega),copy,miss (by omega)]

theorem work_unchanged (m : Memory) (work payload out : Nat)
    (sep : Separated work payload out) (i : Nat) (hi : i < 72) :
    run m work payload out (work+i) = m (work+i) := by
  obtain ⟨a,b,_⟩ := sep
  unfold Apart at a b
  apply frame <;> omega

theorem width (ws : List Nat) : (bytesOf ws).length = 8 * ws.length := by
  induction ws with
  | nil => rfl
  | cons w ws ih =>
    change (writeLE 8 w ++ bytesOf ws).length = _
    rw [List.length_append,ih,List.length_cons,show (writeLE 8 w).length = 8 from rfl]
    omega

def data (root : Nat) (w : Work) := bytesOf (Codegen.limbs root ++ Codegen.counters w)

theorem data_length (root : Nat) (w : Work) : (data root w).length = 104 := by
  rw [data,width]
  rfl

theorem assembled (m : Memory) (work payload root : Nat) (w : Work)
    (roots : Has m payload (bytesOf (Codegen.limbs root)))
    (counts : Has m work (bytesOf (Codegen.counters w))) :
    Has (copy m work (payload+32) 72) payload (data root w) := by
  have r : (bytesOf (Codegen.limbs root)).length = 32 := by rw [width]; rfl
  have c : (bytesOf (Codegen.counters w)).length = 72 := by rw [width]; rfl
  rw [data,bytesOf,List.flatMap_append]
  apply has_append
  · apply copy_frame roots
    exact Or.inl (Nat.add_le_add_left (Nat.le_of_eq r) payload)
  · change Has _ (payload+(bytesOf (Codegen.limbs root)).length) _
    rw [r]
    exact copied _ counts c

theorem tagged {m : Memory} {out : Nat} {xs : List UInt8}
    (h : Has m (out+8) xs) : Has (tag m out) out (writeLE 8 0 ++ xs) := by
  apply has_append
  · intro i b hi
    have lt := (List.getElem?_eq_some_iff.mp hi).choose
    change i < 8 at lt
    have zero : b = 0 := by
      have z : writeLE 8 0 = List.replicate 8 (0 : UInt8) := rfl
      rw [z,List.getElem?_replicate,hit lt] at hi
      exact (Option.some.inj hi).symm
    rw [tag,hit (by omega),zero]
  · change Has _ (out+8) _
    intro i b hi
    rw [tag,miss (by omega)]
    exact h i b hi

variable {E : Type}

theorem result (raw : E → Fin 13 → Nat) (m : Memory) (work payload out root : Nat) (w : Work)
    (sep : Separated work payload out)
    (roots : Has m payload (bytesOf (Codegen.limbs root)))
    (counts : Has m work (bytesOf (Codegen.counters w))) :
    Has (run m work payload out) out (bytesOf (Codegen.pack raw (.ok (root,w)))) ∧
    Has (run m work payload out) payload (data root w) ∧
    Has (run m work payload out) work (bytesOf (Codegen.counters w)) := by
  have tmp := assembled m work payload root w roots counts
  have len := data_length root w
  refine ⟨tagged (copied (out+8) tmp len),?_,?_⟩
  · have dis := sep.payloadOut
    unfold Apart at dis
    intro i b h
    have lt := (List.getElem?_eq_some_iff.mp h).choose
    rw [run,tag,miss (by omega),copy,miss (by omega)]
    exact tmp i b h
  · intro i b h
    have lt := (List.getElem?_eq_some_iff.mp h).choose
    rw [width] at lt
    change i < 72 at lt
    rw [work_unchanged m work payload out sep i lt]
    exact counts i b h

theorem exact_bytes (raw : E → Fin 13 → Nat) (m : Memory) (work payload out root : Nat) (w : Work)
    (sep : Separated work payload out)
    (roots : Has m payload (bytesOf (Codegen.limbs root)))
    (counts : Has m work (bytesOf (Codegen.counters w))) :
    Has (run m work payload out) out (bytesOf (Codegen.pack raw (.ok (root,w)))) :=
  (result raw m work payload out root w sep roots counts).1

/-- Static access rights of this invocation. A shared byte can be read.
Only an exclusively owned byte is writable. -/
inductive Right where
  | unmapped | shared | exclusive
  deriving DecidableEq

abbrev Rights := Nat → Right

def Readable (r : Rights) (p n : Nat) := ∀ i : Fin n, r (p+i.val) ≠ .unmapped

def Writable (r : Rights) (p n : Nat) := ∀ i : Fin n, r (p+i.val) = .exclusive

def Initialized (m : Memory) (p n : Nat) := ∀ i : Fin n, (m (p+i.val)).isSome = true

/-- Reads require mapped memory and writes require private memory.
The result and the tail of the temporary need no initial contents. -/
def Access (r : Rights) (work payload out : Nat) :=
  (0 < work ∧ work+72 ≤ 2^64) ∧ (0 < payload ∧ payload+104 ≤ 2^64) ∧
  (0 < out ∧ out+112 ≤ 2^64) ∧ Readable r work 72 ∧ Readable r payload 104 ∧
  Writable r (payload+32) 72 ∧ Writable r out 112

instance (a n b k : Nat) : Decidable (Apart a n b k) := by unfold Apart; infer_instance

instance (work payload out : Nat) : Decidable (Separated work payload out) :=
  decidable_of_iff (Apart work 72 payload 104 ∧ Apart work 72 out 112 ∧ Apart payload 104 out 112)
    ⟨fun ⟨a,b,c⟩ => ⟨a,b,c⟩, fun ⟨a,b,c⟩ => ⟨a,b,c⟩⟩

instance (r : Rights) (work payload out : Nat) : Decidable (Access r work payload out) := by
  unfold Access Readable Writable
  infer_instance

instance (m : Memory) (p n : Nat) : Decidable (Initialized m p n) := by
  unfold Initialized
  infer_instance

/-- The second source is checked after the first copy, so none of the
newly written bytes needs to be initialized on entry. -/
def checked (r : Rights) (m : Memory) (work payload out : Nat) : Option Memory :=
  if Separated work payload out ∧ Access r work payload out ∧ Initialized m work 72 then
    let t := copy m work (payload+32) 72
    if Initialized t payload 104 then some (tag (copy t payload (out+8) 104) out) else none
  else none

theorem initialized (m : Memory) (p n : Nat) {bs : List UInt8} (h : Has m p bs)
    (size : bs.length = n) : Initialized m p n := by
  intro i
  have lt : i.val < bs.length := by omega
  rw [h _ _ (List.getElem?_eq_getElem lt)]
  rfl

theorem ready (m : Memory) (work payload : Nat) :
    Initialized (copy m work (payload+32) 72) payload 104 ↔
      Initialized m payload 32 ∧ Initialized m work 72 := by
  constructor
  · intro h
    constructor
    · intro i
      have l := h ⟨i.val,by omega⟩
      dsimp only [copy] at l
      rw [miss (by omega)] at l
      exact l
    · intro i
      have l := h ⟨32+i.val,by omega⟩
      dsimp only [copy] at l
      rw [hit (by omega),show payload+(32+i.val)-(payload+32) = i.val by omega] at l
      exact l
  · rintro ⟨r,w⟩ i
    by_cases small : i.val < 32
    · rw [copy,miss (by omega)]
      exact r ⟨i.val,small⟩
    · rw [copy,hit (by omega)]
      exact w ⟨_,by omega⟩

theorem checked_iff (r : Rights) (m m' : Memory) (work payload out : Nat) :
    checked r m work payload out = some m' ↔
      Separated work payload out ∧ Access r work payload out ∧
      Initialized m work 72 ∧ Initialized m payload 32 ∧ run m work payload out = m' := by
  unfold checked
  split
  · rename_i h
    dsimp only
    split
    · rename_i live
      exact ⟨fun e => ⟨h.1,h.2.1,h.2.2,((ready _ _ _).mp live).1,Option.some.inj e⟩,
        fun a => congrArg some a.2.2.2.2⟩
    · rename_i notLive
      exact ⟨fun e => by contradiction,
        fun a => (notLive ((ready _ _ _).mpr ⟨a.2.2.2.1,h.2.2⟩)).elim⟩
  · rename_i notAllowed
    exact ⟨fun e => by contradiction,fun a => (notAllowed ⟨a.1,a.2.1,a.2.2.1⟩).elim⟩

theorem checked_run (r : Rights) (m : Memory) (work payload out root : Nat) (w : Work)
    (sep : Separated work payload out) (access : Access r work payload out)
    (roots : Has m payload (bytesOf (Codegen.limbs root)))
    (counts : Has m work (bytesOf (Codegen.counters w))) :
    checked r m work payload out = some (run m work payload out) := by
  apply (checked_iff _ _ _ _ _ _).mpr
  exact ⟨sep,access,initialized _ _ _ counts (by rw [width]; rfl),
    initialized _ _ _ roots (by rw [width]; rfl),rfl⟩

/-- Bytewise load fails on the first absent byte. -/
def load (m : Memory) : Nat → Nat → Option (List UInt8)
  | _, 0 => some []
  | p, n+1 => do
    let b ← m p
    let bs ← load m (p+1) n
    return b :: bs

theorem load_has (m : Memory) (p : Nat) (bs : List UInt8) :
    load m p bs.length = some bs ↔ Has m p bs := by
  induction bs generalizing p with
  | nil => simp [load,Has]
  | cons b bs ih =>
    have aux : Has m p (b::bs) ↔ m p = some b ∧ Has m (p+1) bs := by
      constructor
      · intro h
        refine ⟨h 0 b rfl,?_⟩
        intro i c hi
        rw [show p+1+i = p+(i+1) by omega]
        exact h (i+1) c hi
      · rintro ⟨first,rest⟩ (_|i) c hi
        · simp at hi
          exact hi ▸ first
        · rw [show p+(i+1) = p+1+i by omega]
          exact rest i c hi
    rw [aux,← ih,List.length_cons,load]
    cases m p <;> cases load m (p+1) bs.length <;> simp

theorem words_exact (ws : List Nat) (bounded : ∀ x ∈ ws, x < 2^64) :
    DecoderRefinement.words (bytesOf ws) = ws := by
  have tape : ws ∈ Sampling.rawTapes ws.length := by
    induction ws with
    | nil => exact .head _
    | cons a xs ih =>
      rw [List.length_cons,Sampling.rawTapes,Sampling.tapes]
      exact List.mem_flatMap.mpr ⟨a,List.mem_range.mpr (bounded _ (.head _)),
        List.mem_map.mpr ⟨xs,ih (fun x hx => bounded x (.tail _ hx)),rfl⟩⟩
  exact (DecoderRefinement.to_bytes tape).2

theorem packed_words (raw : E → Fin 13 → Nat) (root : Nat) (w : Work)
    (small : ∀ x ∈ Codegen.counters w, x < 2^64) :
    DecoderRefinement.words (bytesOf (Codegen.pack raw (.ok (root,w)))) =
      Codegen.pack raw (.ok (root,w)) := by
  apply words_exact
  intro x h
  rw [Codegen.pack] at h
  rcases List.mem_cons.mp h with rfl|rest
  · decide
  rcases List.mem_append.mp rest with limb|counter
  · simp only [Codegen.limbs,List.mem_cons,List.not_mem_nil] at limb
    rcases limb with rfl|rfl|rfl|rfl|no
    all_goals first | exact Nat.mod_lt _ (by decide) | contradiction
  · exact small _ counter

def readResult (m : Memory) (out : Nat) : Option (Nat × Work) := do
  let bs ← load m out 112
  Codegen.unpack (DecoderRefinement.words bs)

/-- The initialized return buffer decodes to the original root and
all nine work counters when the supplied numbers fit their fields. -/
theorem recover (m : Memory) (work payload out root : Nat) (w : Work)
    (sep : Separated work payload out)
    (roots : Has m payload (bytesOf (Codegen.limbs root)))
    (counts : Has m work (bytesOf (Codegen.counters w)))
    (rootFits : root < 256^32) (small : ∀ x ∈ Codegen.counters w, x < 2^64) :
    readResult (run m work payload out) out = some (root,w) := by
  let raw : Unit → Fin 13 → Nat := fun _ _ => 0
  have h := (load_has _ _ _).mpr (exact_bytes raw m work payload out root w sep roots counts)
  rw [width] at h
  change load _ out 112 = _ at h
  rw [readResult,h]
  change Codegen.unpack (DecoderRefinement.words _) = _
  rw [packed_words raw root w small]
  exact Codegen.recover raw root w rootFits

/-- The add-immediates at PCs 1067–1068 and 1086–1087 select two
adjacent stack objects. It suffices to keep the result separate from
the stack through the end of the second one. -/
theorem stack_separated (sp out : Nat) (outside : Apart sp 8776 out 112) :
    Separated (sp+8600) (sp+8672) out := by
  unfold Apart at outside
  constructor <;> unfold Apart <;> omega

/-- PC 1096 reloads the temporary pointer from SP+88. PCs 1097 and
1102 reload the result pointer from SP+808, including after the second
copy. Both saved words retain all eight bytes at each call boundary. -/
theorem pointers (m : Memory) (sp out : Nat) (outside : Apart sp 8776 out 112)
    (k i : Nat) (slot : k = 88 ∨ k = 808) (lt : i < 8) :
    let first := copy m (sp+8600) (sp+8672+32) 72
    let second := copy first (sp+8672) (out+8) 104
    first (sp+k+i) = m (sp+k+i) ∧ second (sp+k+i) = m (sp+k+i) ∧
      run m (sp+8600) (sp+8672) out (sp+k+i) = m (sp+k+i) := by
  unfold Apart at outside
  dsimp only
  refine ⟨?_,?_,frame _ _ _ _ _ (by omega) (by omega)⟩
  · rw [copy,miss (by omega)]
  · rw [copy,miss (by omega),copy,miss (by omega)]

end Fastpq.Security.ReturnBytes
