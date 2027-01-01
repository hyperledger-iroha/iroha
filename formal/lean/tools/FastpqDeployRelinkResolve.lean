import FastpqDeployRelinkRows
import FastpqDeployRelinkSlide

/-! Recover referenced symbol values from the relocated words and the
relocation rows. No candidate symbol placement enters the decoder.
Agreement is required across all observations of the same symbol. -/
namespace Fastpq.Security.DeployRelink

def symbol (r : Nat × Nat) := r.2 % 2^24

local instance (w : Nat) : Decidable (useFields w) := by
  unfold useFields
  infer_instance

private def readPair (entry : Nat) (rows : List (Nat × Nat)) (out : List Nat)
    (r : Nat × Nat) : Option Nat := do
  let hi ← out[index r]?
  let lo ← out[index r + 1]?
  if (r.1 + 4, 0x4c * 2^24 + symbol r) ∈ rows ∧
      hi / 2^31 = 1 ∧ hi / 2^24 % 32 = 16 ∧ hi % 32 = lo / 32 % 32 ∧ useFields lo then
    return effective (entry + 4 * index r) hi lo
  else none

/-- PAGEOFF12 refers back to its preceding ADRP. Recover the address
using the PC of that ADRP even across a 4 KiB page boundary. -/
private def observe (entry : Nat) (rows : List (Nat × Nat)) (out : List Nat)
    (r : Nat × Nat) : Option Nat :=
  match r.2 / 2^24 with
  | 0x2d => do
    let w ← out[index r]?
    if w / 2^26 = 37 then return GuardControl.target (entry + 4 * index r) w
    else none
  | 0x3d => readPair entry rows out r
  | 0x4c =>
    let t := (r.1 - 4, 0x3d * 2^24 + symbol r)
    if t ∈ rows then readPair entry rows out t else none
  | _ => none

/-- Only referenced symbols have values. Refuse unreadable words,
missing partners and disagreements instead of preferring one site. -/
def recover (entry : Nat) (rows : List (Nat × Nat)) (out : List Nat)
    (i : Nat) : Option Nat :=
  match rows.filter (fun r => symbol r == i) with
  | [] => none
  | r :: rs => do
    let d ← observe entry rows out r
    if rs.all (fun q => observe entry rows out q == some d) then return d
    else none

variable {entry : Nat} {targets : Nat → Option Nat} {rows : List (Nat × Nat)}
    {ws out : List Nat}

private theorem pairRead (h : Targets entry targets rows out) {r : Nat × Nat}
    (mem : r ∈ rows) (kind : r.2 / 2^24 = 0x3d) :
    ∃ d, targets (symbol r) = some d ∧ readPair entry rows out r = some d := by
  obtain ⟨pair,d,hi,lo,dest,u,v,top,op,reg,use,addr⟩ := h.pair r mem kind
  refine ⟨d,dest,?_⟩
  simp only [readPair,u,v,bind,Option.bind_some,symbol,pair,top,op,reg,use,
    and_self,↓reduceIte,addr]
  rfl

private theorem observed (h : Targets entry targets rows out) {r : Nat × Nat}
    (mem : r ∈ rows) :
    ∃ d, targets (symbol r) = some d ∧ observe entry rows out r = some d := by
  rcases h.covered r mem with call | high | ⟨low,t,hit,adjacent,upper⟩
  · obtain ⟨d,w,dest,read,op,addr⟩ := h.branch r mem call
    refine ⟨d,dest,?_⟩
    rw [observe,call]
    simp only [read,bind,Option.bind_some,op,↓reduceIte,addr]
    rfl
  · rw [observe,high]
    exact pairRead h mem high
  · have kind : t.2 / 2^24 = 0x3d := by rw [upper]; omega
    have same : symbol t = symbol r := by unfold symbol; rw [upper]; omega
    have eq : (r.1 - 4, 0x3d * 2^24 + symbol r) = t :=
      Prod.ext (by dsimp only; omega) upper.symm
    obtain ⟨d,dest,read⟩ := pairRead h hit kind
    refine ⟨d,same ▸ dest,?_⟩
    rw [observe,low]
    simp only [eq,hit,↓reduceIte,read]

theorem recovered (h : Targets entry targets rows out) {i : Nat}
    (mem : i ∈ rows.map symbol) : recover entry rows out i = targets i := by
  unfold recover
  cases eq : rows.filter (fun r => symbol r == i) with
  | nil =>
    obtain ⟨r,hr,same⟩ := List.mem_map.mp mem
    exact (List.filter_eq_nil_iff.mp eq r hr (beq_iff_eq.mpr same)).elim
  | cons r rs =>
    have atSite (q : Nat × Nat) (site : q ∈ r :: rs) :
        ∃ d, targets i = some d ∧ observe entry rows out q = some d := by
      rw [← eq] at site
      obtain ⟨inRows,matchId⟩ := List.mem_filter.mp site
      rw [← beq_iff_eq.mp matchId]
      exact observed h inRows
    obtain ⟨d,dest,first⟩ := atSite r List.mem_cons_self
    have all : rs.all (fun q => observe entry rows out q == some d) = true := by
      apply List.all_eq_true.mpr
      intro q hq
      obtain ⟨v,same,read⟩ := atSite q (List.mem_cons_of_mem _ hq)
      exact beq_iff_eq.mpr (read.trans (same.symm.trans dest))
    simp only [bind,first,Option.bind_some,all,↓reduceIte,dest]
    rfl

/-- The object input need not be the same in the two successful links.
Agreement of the final words suffices on exactly the referenced domain. -/
theorem unique {x y : Nat → Option Nat}
    (a : Targets entry x rows out) (b : Targets entry y rows out)
    {i : Nat} (mem : i ∈ rows.map symbol) : x i = y i :=
  (recovered a mem).symm.trans (recovered b mem)

private theorem rerun {other : Nat → Option Nat}
    (h : rows.foldlM (patch entry targets) ws = some out)
    (same : ∀ r ∈ rows, other (symbol r) = targets (symbol r)) :
    rows.foldlM (patch entry other) ws = some out := by
  induction rows generalizing ws with
  | nil =>
    rw [List.foldlM_nil] at h ⊢
    exact h
  | cons r rs ih =>
    rw [List.foldlM_cons] at h ⊢
    obtain ⟨t,step,rest⟩ := Option.bind_eq_some_iff.mp h
    refine Option.bind_eq_some_iff.mpr ⟨t,?_,ih rest (fun q hq => same q (List.mem_cons_of_mem _ hq))⟩
    have e := same r List.mem_cons_self
    unfold symbol at e
    simp only [patch,e] at step ⊢
    exact step

theorem relinked (h : linkAt entry targets ws rows = some out) :
    linkAt entry (recover entry rows out) ws rows = some out := by
  have ht := decoded h
  simp only [linkAt,bind,Option.bind_eq_some_iff] at h ⊢
  obtain ⟨u,p,v,q,w,k,x,m,e⟩ := h
  exact ⟨u,p,v,q,w,k,x,m,rerun e fun r hr => recovered ht (List.mem_map_of_mem hr)⟩

theorem symbols : (records.map symbol).eraseDups = [79,80,72,73,19,18,17,16,20] := by rfl

private theorem support {i d : Nat} (ok : resolve i = some d) :
    i ∈ records.map symbol := by
  rw [← List.mem_eraseDups,symbols]
  unfold resolve at ok
  split at ok <;> cases ok <;> decide

theorem deployed {slide : Nat} (page : slide % 16384 = 0)
    (room : slide + 0x118d08000 ≤ 2^64) :
    recover (slide + DeployReloc.entry) records DeployReloc.body = shift slide resolve := by
  funext i
  by_cases mem : i ∈ records.map symbol
  · exact recovered (decoded (ws := object) (targets := shift slide resolve)
      (entry := slide + DeployReloc.entry) (slid page room)) mem
  · have no : records.filter (fun r => symbol r == i) = [] := by
      apply List.filter_eq_nil_iff.mpr
      intro r hr eq
      exact mem (List.mem_map.mpr ⟨r,hr,beq_iff_eq.mp eq⟩)
    rw [recover,no,shift]
    cases e : resolve i with
    | none => rfl
    | some d => exact (mem (support e)).elim

#print axioms recovered
#print axioms unique
#print axioms relinked
#print axioms symbols
#print axioms deployed
end Fastpq.Security.DeployRelink
