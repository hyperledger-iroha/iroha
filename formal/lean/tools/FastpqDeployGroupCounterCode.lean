import FastpqGroupFlow

/-! X19 is live from the MOVZ at G193 through CBNZ at G1097, including
all four leaf routines. The projection tracks register destinations on
successful instructions. It makes no assertion that a memory access succeeds. -/
namespace Fastpq.Security.DeployGroup.Counter
open GroupDecode (Events quiet free scan schedule)
open GroupFlow (callTarget backTarget)
set_option maxHeartbeats 1400000
set_option maxRecDepth 26000

/-- Refine the single-register load class to the scaled register offset
of G619 and G824. These loads cannot update their base register. -/
private def indexed (w : Nat) : Bool := w/2^21 != 0x7c3 || w/1024%64 == 30

/-- The three control sites, the limits of the linked body and every event
retained by the control projection. The four relocations have been normalized. -/
def code (ws : List Nat) : Prop :=
  ws.length = 5546 ∧ ((∀ w ∈ ws, w < 2^32) ∧ ws.all indexed = true) ∧
  scan 0 ws = schedule ∧
  ws[193]? = some 0xd2801f93 ∧ ws[613]? = some 0xd1001273 ∧ ws[1097]? = some 0xb5ffc393
  deriving Decidable

private theorem modes : GroupText.text.all indexed = true := by decide +kernel

theorem linked : code GroupText.text :=
  ⟨GroupReloc.sizes.1,⟨GroupReloc.widths.1,modes⟩,GroupDecode.projected,rfl,rfl,rfl⟩

variable {ws : List Nat} {pc w : Nat}

theorem sites (ok : code ws) :
    ws[193]? = some 0xd2801f93 ∧ ws[613]? = some 0xd1001273 ∧ ws[1097]? = some 0xb5ffc393 :=
  ok.2.2.2

/-- Normal steps between initialization, SUB and CBNZ, and the leaf routines. -/
def normal (i : Nat) : Prop :=
  (194 ≤ i ∧ i < 613) ∨ (614 ≤ i ∧ i < 1097) ∨ (2338 ≤ i ∧ i < 5546)
  deriving Decidable

/-- Destination numbers for the classes in GroupDecode.quiet and the
projected transfers. A non-writeback STP or STR has no register output.
LDP has two. BL only writes X30. Register 31 denotes either SP or XZR. -/
def destinations (w : Nat) : Option (List Nat) :=
  let t := w/2^21
  let op := w/2^25%16
  if t == 0x548 || t == 0x7c8 then some []
  else if t == 0x54a then some [w%32,w/1024%32]
  else if t == 0x7c3 || t == 0x7ca then if indexed w then some [w%32] else none
  else if op == 5 || op == 13 || op == 8 || op == 9 then some [w%32]
  else if w/2^26 == 0x25 then some [30]
  else if w == 0xd65f03c0 then some []
  else none

private def keeps (w : Nat) : Bool :=
  (destinations w).any fun ds => !(ds.contains 19)

private theorem free_ne (live : normal pc) {r : Nat} (ok : free pc r = true) : r ≠ 19 := by
  intro eq
  have h : pc < 1098 ∨ pc ≥ 2338 := by unfold normal at live; omega
  rcases h with h|h <;> simp [free,eq,h] at ok

/-- Both LDP destinations must be free even if one aliases a control
register only through its W view. A store's source is not a destination. -/
private theorem quiet_keeps (live : normal pc) (mode : indexed w = true)
    (q : quiet pc w = true) : keeps w = true := by
  unfold quiet at q
  dsimp only at q
  unfold keeps destinations
  dsimp only
  split at q
  · rename_i h
    simp [h]
  rename_i h1
  split at q
  · rename_i h
    simp [h]
  rename_i h2
  split at q
  · rename_i h
    obtain ⟨a,b⟩ := Bool.and_eq_true_iff.mp q
    simp [h1,h2,h,(free_ne live a).symm,(free_ne live b).symm]
  rename_i h3
  split at q
  · rename_i h
    simp [h1,h2,h3,h,mode,(free_ne live q).symm]
  rename_i h4
  split at q
  · rename_i h
    have ne : w%32 ≠ 19 := by
      split at q
      · rename_i zr
        have := beq_iff_eq.mp zr
        omega
      exact free_ne live q
    simp [h1,h2,h3,h4,h,ne.symm]
  contradiction

private theorem visible {i j : Nat} (atWord : ws[j]? = some w)
    (seen : quiet (i+j) w = false) : (i+j,w) ∈ scan i ws := by
  induction ws generalizing i j with
  | nil => contradiction
  | cons x xs ih =>
    cases j with
    | zero =>
      have eq : x = w := Option.some.inj atWord
      change quiet i w = false at seen
      simp [eq,scan,seen]
    | succ j =>
      rw [show i+j.succ = i+1+j by omega] at seen ⊢
      have mem := ih (i:=i+1) (j:=j) atWord seen
      rw [scan]
      split
      · exact mem
      exact List.mem_cons_of_mem _ mem

private theorem scheduled : ∀ e ∈ schedule, normal e.1 → keeps e.2 = true := by
  decide +kernel

/-- A successful instruction in either span or any leaf has a known
destination set excluding X19. This includes all events kept by scan. -/
theorem preserved (ok : code ws) (live : normal pc) (atWord : ws[pc]? = some w) :
    ∃ ds, destinations w = some ds ∧ 19 ∉ ds := by
  have safe : keeps w = true := by
    cases q : quiet pc w with
    | true => exact quiet_keeps live (List.all_eq_true.mp ok.2.1.2 _ (List.mem_of_getElem? atWord)) q
    | false =>
      have mem := visible (i:=0) atWord (by simpa using q)
      rw [Nat.zero_add,ok.2.2.1] at mem
      exact scheduled _ mem live
  cases d : destinations w <;> simp [keeps,d] at safe
  exact ⟨_,rfl,safe⟩

/-- BL sites from G194 through G1096. Each target is one of the four
checked leaf entries. The leaf check includes the matching RET X30. -/
def calls (xs : Events) : List (Nat × Nat) :=
  xs.filterMap fun (i,v) =>
    if normal i ∧ v/2^26 = 0x25 then some (i,callTarget i v) else none

theorem edges (ok : code ws) :
    calls (scan 0 ws) = [(612,4775),(616,3099),(1082,3099),(1086,4775),
      (1089,3099),(1092,2338),(1096,3766)] ∧
    GroupFlow.procedures (scan 0 ws) = some GroupFlow.bodies := by
  rw [ok.2.2.1]
  exact ⟨rfl,GroupFlow.helpers⟩

/-- MOVZ X19 with no shift, SUB X19,X19 with an unshifted immediate
and the backward 64-bit CBNZ X19, all at the sites checked above. -/
def start (mov : Nat) : Nat := mov/32%65536
def sub (w x : Nat) : Nat := (x+2^64-w/1024%4096)%2^64
def branch (w x : Nat) : Nat := if x%2^64 = 0 then 1098 else backTarget 1097 w

def count (j : Nat) : Nat := 4*(63-j)

theorem start_eq : start 0xd2801f93 = 252 := by decide

theorem sub_eq {i : Nat} (h : i < 63) : sub 0xd1001273 (4*(i+1)) = 4*i := by
  change (4*(i+1)+2^64-4)%2^64 = 4*i
  rw [show 4*(i+1)+2^64-4 = 4*i+2^64 by omega,Nat.add_mod_right,Nat.mod_eq_of_lt (by omega)]

theorem branch_eq {i : Nat} (h : i < 63) :
    branch 0xb5ffc393 (4*i) = if i = 0 then 1098 else 613 := by
  change (if 4*i%2^64 = 0 then 1098 else 613) = _
  rw [Nat.mod_eq_of_lt (by omega)]
  split <;> split <;> omega

theorem advance {j : Nat} (h : j < 63) :
    sub 0xd1001273 (count j) = count (j+1) ∧
    branch 0xb5ffc393 (count (j+1)) = if j = 62 then 1098 else 613 := by
  have lt : 62-j < 63 := by omega
  rw [count,count,show 63-j = 62-j+1 by omega,show 63-(j+1) = 62-j by omega,sub_eq lt,
    branch_eq lt]
  exact ⟨rfl,by split <;> split <;> omega⟩

#print axioms linked
#print axioms sites
#print axioms preserved
#print axioms edges
#print axioms start_eq
#print axioms sub_eq
#print axioms branch_eq
#print axioms advance
end Fastpq.Security.DeployGroup.Counter
