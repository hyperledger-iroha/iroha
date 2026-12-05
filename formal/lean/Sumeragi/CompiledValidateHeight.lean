import Sumeragi.CompiledValidateHeightProgram
import Sumeragi.CompiledPlanValidation
import Sumeragi.AppliedWindow

/-! Height validation on well-formed Rust values. The plan model uses natural
numbers for complete parameter and layout identities. The reversible adapter
below supplies one concrete identity for each native value, including fields
which the validator does not read. These identities are internal to the model. -/
namespace Sumeragi.CompiledValidateHeight

/-- The error for the first failing chain-parameter check. -/
def chainSpec (c : Chain) (budget : Nat) : Except Error Unit :=
  if c.blockTime.toNat > c.retry.toNat then .error .blockTime
  else if c.retry.toNat = 0 then .error .zeroRetry
  else if c.maxBlock.toNat + 264224 ≥ 2^32 ∨ c.maxBlock.toNat + 528448 > budget
    then .error .transport
  else .ok ()

/-- Bounds on signed layout dimensions and the largest allowed compact codeword. -/
def layoutSpec (l : Layout) : Except Error Unit :=
  if within (2,262144) l.row.toNat ∧ l.row.toNat % 2 = 0 ∧
     within (1,16) l.data.toNat ∧ within (1,16) l.parity.toNat ∧
     within (1,16777216) l.payload.toNat ∧ within (1,1024) l.chunks.toNat then
    match codecShape l l.payload.toNat with
    | .error e => .error e
    | .ok s => if s.chunks ≤ l.chunks.toNat ∧ s.encoded ≤ 33554432 then .ok () else .error .layout
  else .error .layout

/-- First chain error, then first layout error, then the cross-field payload limit. -/
def spec (h : Fields) (budget : UInt64) : Except Error Unit := do
  chainSpec h.chain budget.toNat
  layoutSpec h.layout
  if h.chain.maxBlock.toNat ≤ h.layout.payload.toNat then return ()
  else throw .payload

theorem chain_eq (c : Chain) (budget : Nat) : chain c budget = chainSpec c budget := by
  unfold chain chainSpec minimumFrame
  by_cases overflow : c.maxBlock.toNat + 264224 ≥ 2^32 <;> simp [overflow]

private theorem andBranch {α : Type} (p q : Prop) [Decidable p] [Decidable q] (a b : α) :
    (if p ∧ q then a else b) = (if p then if q then a else b else b) := by
  by_cases h : p <;> simp [h]

theorem layout_eq (l : Layout) : layout l = layoutSpec l := by
  cases made : codecShape l l.payload.toNat with
  | error e => simp only [layout,layoutSpec,made,andBranch]
  | ok s =>
    by_cases chunks : s.chunks ≤ l.chunks.toNat <;>
      by_cases bytes : s.encoded ≤ 33554432 <;>
      simp [layout,layoutSpec,made,andBranch,chunks,bytes,
        show (s.chunks > l.chunks.toNat) ↔ ¬s.chunks ≤ l.chunks.toNat by omega,
        show (s.encoded > 33554432) ↔ ¬s.encoded ≤ 33554432 by omega]

theorem run_eq (h : Fields) (budget : UInt64) : run h budget = spec h budget := by
  unfold run parts spec
  rw [chain_eq,layout_eq]
  cases chainSpec h.chain budget.toNat with
  | error e => rfl
  | ok u =>
    cases layoutSpec h.layout with
    | error e => rfl
    | ok v =>
      by_cases bound : h.chain.maxBlock.toNat ≤ h.layout.payload.toNat
      · simp [bind,Except.bind,bound,Nat.not_lt_of_ge bound]
        rfl
      · simp [bind,Except.bind,bound,Nat.lt_of_not_ge bound]
        rfl

private def pack : List UInt64 → Nat
  | [] => 0
  | w :: rest => w.toNat + 2^64 * pack rest

@[simp] private theorem word_zero (w : UInt64) (ws : List UInt64) :
    word (pack (w :: ws)) 0 = w := by
  apply UInt64.toNat_inj.mp
  simp [word,pack]

@[simp] private theorem word_succ (w : UInt64) (ws : List UInt64) (i : Nat) :
    word (pack (w :: ws)) (i+1) = word (pack ws) i := by
  simp [word,pack,Nat.add_mul_div_left _ _ (by decide : 0 < 2^64),Nat.div_eq_of_lt w.toNat_lt]

def encodeChain (c : Chain) : Nat :=
  pack [c.blockTime,c.retry,c.execution,c.applyTime,c.maxBlock.toUInt64,c.epochLength]

def encodeLayout (l : Layout) : Nat :=
  pack [l.row.toUInt64,l.data.toUInt64,l.parity.toUInt64,l.payload,l.chunks.toUInt64]

/-- Install the complete native parameter/layout identities in the ordinary projection. -/
def encode (c : AppliedNotice.Config) (h : Fields) : AppliedNotice.Config :=
  {c with epoch := {c.epoch with layout := encodeLayout h.layout}, params := encodeChain h.chain}

theorem fields_encode (c : AppliedNotice.Config) (h : Fields) : fields (encode c h) = h := by
  cases h with
  | mk l p =>
    cases l
    cases p
    simp [fields,encode,encodeChain,encodeLayout]

theorem atMax (c : AppliedNotice.Config) : validateHeight c (2^64-1) = valid c := by
  rfl

theorem encodedValidation (c : AppliedNotice.Config) (h : Fields) (budget : UInt64) :
    validateHeight (encode c h) budget = (spec h budget).isOk := by
  simp [validateHeight,fields_encode,run_eq]

/-- At the plan's maximum transport budget the u32 local-sync sum still has
to fit. The independent u64 minimum-frame comparison always succeeds. -/
theorem chainAtMax (c : Chain) :
    chain c (2^64-1) =
      (if c.blockTime.toNat > c.retry.toNat then .error .blockTime
       else if c.retry.toNat = 0 then .error .zeroRetry
       else if c.maxBlock.toNat + 264224 ≥ 2^32 then .error .transport else .ok ()) := by
  have bound := c.maxBlock.toNat_lt
  have room : ¬ (c.maxBlock.toNat + 528448 > 2^64-1) := by omega
  simp [chain_eq,chainSpec,room]

private def sample : Fields := ⟨⟨2,1,1,4,4⟩,⟨1,2,0,0,4,42⟩⟩

example : run sample 528452 = .ok () := by rfl
example : run sample 528451 = .error .transport := by rfl

/-- Exact scan of ready and pending writes with the compiled validator. -/
theorem planRun (w : AppliedNotice.Window) (hh : UInt64)
    (xs : Option (List (UInt64 × AppliedNotice.Slot))) :
    CompiledPlanValidation.validate validateHeight (· == ·) w hh xs =
      CompiledPlanValidation.run valid w hh xs := by
  rw [CompiledPlanValidation.validate_eq valid atMax (fun _ _ => rfl),
      CompiledPlanValidation.run_eq]

/-- Both directions of the window scheduling criterion, using the native
maximum-budget check on every candidate that carries a ready configuration. -/
theorem windowPlan (w : AppliedNotice.Window) (h : UInt64) (e : AppliedNotice.EpochId)
    (u : AppliedNotice.Update) (xs : List (UInt64 × AppliedNotice.Slot)) :
    CompiledPlanValidation.validate validateHeight (· == ·) w h (AppliedNotice.proposed w h e u) = some xs ↔
      AppliedWindow.Plan valid w h e u ∧ xs = AppliedWindow.writes h u := by
  rw [planRun,CompiledPlanValidation.run_eq]
  exact AppliedWindow.updates_iff

end Sumeragi.CompiledValidateHeight
