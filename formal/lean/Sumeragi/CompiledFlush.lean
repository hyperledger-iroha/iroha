import Sumeragi.CompiledFlushProgram
import Sumeragi.CompiledDispatch

/-! The pending queue, body map and output vector have their ordinary
sequential collection semantics. The hash representation preserves equality.
The accessor, continuations, field reads and moved action operands come from
production MIR. These theorems concern normal execution. -/
namespace Sumeragi.CompiledFlush
open CommitInstall

theorem head_nil (s : Store) : head s [] = .stop .drained [] s := rfl

/-- With exclusive access, the pop sees the previously observed front and
remove sees the previously observed body. Neither fallback can fire. -/
theorem head_cons (s : Store) (e : Entry) (es : List Entry) :
    head s (e :: es) =
      match s e.blockHash with
      | none => .stop .missing (e :: es) s
      | some b => if matchesHeader e b then .emit ⟨b,e.qc⟩ es (erase s e.blockHash)
                  else .stop .inconsistent (e :: es) s := by
  cases found : s e.blockHash with
  | none => simp [head,found]
  | some b =>
    cases ok : matchesHeader e b with
    | true =>
      obtain ⟨height,parent⟩ := matchesHeader_iff.mp ok
      simp [head,found,ok,height,parent]
    | false =>
      have diff : ¬ (b.height = e.height ∧ b.parent = e.parent) := by
        intro same
        have := matchesHeader_iff.mpr same
        simp_all
      by_cases h : b.height = e.height
      · by_cases p : b.parent.blockHash = e.parent.blockHash
        · have r : b.parent.result ≠ e.parent.result := by
            intro r
            apply diff
            exact ⟨h, by cases hb : b.parent; cases he : e.parent; simp_all⟩
          simp [head,found,ok,h,p,r]
        · simp [head,found,ok,h,p]
      · simp [head,found,ok,h]

private theorem decreases {s es a tail s'} (h : head s es = .emit a tail s') :
    tail.length < es.length := by
  cases es with
  | nil => simp [head_nil] at h
  | cons e es =>
    rw [head_cons] at h
    cases found : s e.blockHash with
    | none => simp [found] at h
    | some b =>
      cases ok : matchesHeader e b <;> simp [found,ok] at h
      obtain ⟨_,rfl,_⟩ := h
      simp

/-- Iterate exactly the normal MIR back-edge. Its remaining FIFO is strictly
shorter even for repeated hashes and inconsistent histories. -/
def run (s : Store) (es : List Entry) : Result :=
  match _h : head s es with
  | .stop reason pending blocks => ⟨[],pending,blocks,reason⟩
  | .emit a tail blocks =>
    let next := run blocks tail
    {next with emitted := a :: next.emitted}
termination_by es.length
decreasing_by exact decreases _h

theorem refines (s : Store) (es : List Entry) : run s es = flush s es := by
  induction es generalizing s with
  | nil => rw [run,head_nil]; rfl
  | cons e es ih =>
    have step := head_cons s e es
    cases found : s e.blockHash with
    | none =>
      simp only [found] at step
      rw [run,step]
      simp [flush,found]
    | some b =>
      cases ok : matchesHeader e b <;> simp [found,ok] at step <;>
        rw [run,step] <;> simp [flush,found,ok,ih]

/-- A mismatched front retains the entire queue and store. The compiled
halt handler appends the reason exactly once to the existing action vector. -/
theorem haltAtMismatch {s : Store} {e : Entry} {es : List Entry} {b : Body}
    (found : s e.blockHash = some b) (bad : matchesHeader e b = false)
    (reason : ρ) (wrap : ρ → α) (old : Option ρ) (pending : List α) :
    head s (e :: es) = .stop .inconsistent (e :: es) s ∧
    CompiledDispatch.record wrap reason ⟨old,pending⟩ =
      match old with
      | none => ⟨some reason,pending ++ [wrap reason]⟩
      | some first => ⟨some first,pending⟩ := by
  constructor
  · simp [head_cons,found,bad]
  · cases old <;> rfl

theorem safety (s : Store) (es : List Entry) :
    ∃ pre : List (Entry × Body),
      es = pre.map Prod.fst ++ (run s es).pending ∧
      (run s es).emitted = pre.map applyPair ∧
      ∀ e b, (e,b) ∈ pre → s e.blockHash = some b ∧ matchesHeader e b = true := by
  rw [refines]
  exact flushSafety s es

theorem progress (s : Store) (pairs : List (Entry × Body)) (tail : List Entry)
    (ready : Ready s pairs) :
    run s (pairs.map Prod.fst ++ tail) =
      let rest := run (consume s pairs) tail
      {rest with emitted := pairs.map applyPair ++ rest.emitted} := by
  simp only [refines]
  exact flushProgress s pairs tail ready

end Sumeragi.CompiledFlush
