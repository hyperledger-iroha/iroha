import FastpqDeployFileBytes

/-! Execution reads four bytes at the actual slid PC. A block fetch
fails on any absent permission, misalignment or truncated instruction.
Its normalized address is used only after the instruction fetch. -/
namespace Fastpq.Security.DeployFile
open DeployMach (image)
open WideStack (Stack get)
open DecoderRefinement (little writeLE)
open NoritoProof (Bytes)
set_option maxHeartbeats 620000
set_option maxRecDepth 16000

private theorem takeIf {c : Prop} [Decidable c] (hc : c) {α : Type} {x y : α} :
    (if c then x else y) = x := by simp [hc]

def fetch (m : Stack) (slide a : Nat) : Option Nat :=
  if image.text.initProt = 5 ∧ a%4 = 0 ∧ slide+image.text.vm ≤ a ∧
      a+4 ≤ slide+image.text.vm+image.text.size ∧ a+4 ≤ 2^64 then
    some (little (get m a 4))
  else none

def instructions (m : Stack) (slide a n : Nat) : Option (List Nat) :=
  (List.range n).mapM fun i => fetch m slide (a+4*i)

theorem slice {m : Stack} {a : Nat} {b : Bytes} (eq : get m a b.length = b)
    (i n : Nat) (hi : i+n ≤ b.length) :
    get m (a+i) n = (b.drop i).take n := by
  apply List.ext_getElem
  · simp only [WideStack.get,List.length_map,List.length_range,List.length_take,List.length_drop]
    omega
  intro k h _
  have hk : k < n := by simpa [WideStack.get] using h
  rw [List.getElem_take,List.getElem_drop]
  have r := congrArg (fun l : Bytes => l[i+k]?) eq
  change (get m a b.length)[i+k]? = b[i+k]? at r
  rw [List.getElem?_eq_getElem (show i+k < (get m a b.length).length from by
    simp only [WideStack.get,List.length_map,List.length_range]; omega)] at r
  simpa [WideStack.get,List.getElem?_eq_getElem (show i+k < b.length by omega),Nat.add_assoc] using r

theorem extraction (ws : List Nat) (i : Nat) (hi : i < ws.length) :
    ((encode ws).drop (4*i)).take 4 = writeLE 4 ws[i] := by
  induction ws generalizing i with
  | nil => contradiction
  | cons x t ih =>
    cases i with
    | zero => rfl
    | succ i =>
      change ((writeLE 4 x ++ encode t).drop (4*(i+1))).take 4 = _
      rw [show 4*(i+1) = (writeLE 4 x).length+4*i from by
        rw [show (writeLE 4 x).length = 4 from rfl]; omega,List.drop_length_add_append]
      exact ih i (by simpa using hi)


def Code (m : Stack) (slide : Nat) : Prop :=
  ∀ p ws, (p,ws) ∈ routines → get m (slide+p) (encode ws).length = encode ws

variable {m : Stack} {slide p : Nat} {ws : List Nat}
theorem Code.word (c : Code m slide) (page : slide%16384 = 0)
    (limit : slide+DeployMach.endVM ≤ 2^64)
    (h : (p,ws) ∈ routines) (i : Nat) (hi : i < ws.length) :
    fetch m slide (slide+p+4*i) = some ws[i] := by
  obtain ⟨⟨lo,high⟩,al,bound⟩ := codeFacts h
  have low : image.text.vm ≤ image.code.vm := by decide
  have top : image.code.vm+image.code.size ≤ image.text.vm+image.text.size := by decide
  have cap : image.text.vm+image.text.size ≤ DeployMach.endVM := by decide
  rw [fetch,takeIf ⟨rfl,by omega,by omega,by omega,by omega⟩,
    slice (c p ws h) _ _ (by rw [width];omega),extraction ws i hi,
    decode _ (bound _ (List.getElem_mem hi))]

theorem sequence {xs : List Nat} {a : Nat}
    (eq : ∀ i, (hi : i < xs.length) → fetch m slide (a+4*i) = some xs[i])
    (n : Nat) (hn : n ≤ xs.length) :
    instructions m slide a n = some (xs.take n) := by
  unfold instructions
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [List.range_succ,List.mapM_append,ih (by omega),
      List.take_succ_eq_append_getElem hn]
    simp only [List.mapM_cons,List.mapM_nil,eq n hn]
    rfl

theorem Code.program (c : Code m slide) (page : slide%16384 = 0)
    (limit : slide+DeployMach.endVM ≤ 2^64) (h : (p,ws) ∈ routines)
    (first count : Nat) (cap : first+count ≤ ws.length) :
    instructions m slide (slide+p+4*first) count = some ((ws.drop first).take count) := by
  apply sequence _ count (by rw [List.length_drop];omega)
  intro i hi
  rw [List.getElem_drop,show slide+p+4*first+4*i = slide+p+4*(first+i) by omega]
  exact c.word page limit h _ _

#print axioms slice
#print axioms extraction
#print axioms Code.word
#print axioms sequence
#print axioms Code.program
end Fastpq.Security.DeployFile
