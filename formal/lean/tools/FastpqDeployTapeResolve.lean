import FastpqDeployTapeInputs

/-! Resolve the retained quantity at a physical address by its tape, row
and field ordinal. The index includes only the active fields of the
allocated rows. The byte reader and the visit schedule supply all values,
requests and leases. Disjointness follows from the retained heap frames,
including when the same logical tape appears more than once.

The schedule remains an input. This construction does not infer callback
order or work replies from the linked executable. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl QuantityDestination {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectDestination {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::effects.push_reserved(effect.value);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger.push_reserved(effect.custody);
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn decode_payload_retained(
namespace Fastpq.Security.DeployTapeResolve
open DeployTapeAllocate (Supply Issued)
open DeployArchiveRead (Full Tape)
open DeployTapeInputs (Filled Schedule decode)
open DeployTapeDeposit (Outputs field arrays)
open DeployTapeStorage (Region Separate apart)
open DeployTapePrefix (base)
open DeployTapeRetained (Owned)
open FundedTape (Effect)
open NoritoProof (Bytes)
set_option maxHeartbeats 620000
set_option maxRecDepth 12288

structure Slot where
  i : Nat
  j : Nat
  e : Effect
  k : Fin 5

def slots (r : Full) : List Slot :=
  r.tapes.zipIdx.flatMap fun t => t.1.effects.zipIdx.flatMap fun e =>
    if base e.1.op < 440 then
      (List.finRange 5).map fun k => ⟨t.2,e.2,e.1,k⟩
    else []

def Slot.address (s : Slot) (u : Supply) := field u s.i s.j s.e s.k

def Slot.read (s : Slot) (raw : Bytes) (plan : Schedule) :=
  decode raw s.i s.j s.k (plan s.i s.j s.k)

def resolve (u : Supply) (r : Full) (raw : Bytes) (plan : Schedule) (a : Nat) : Option Owned :=
  ((slots r).find? fun s => s.address u == a).bind fun s => s.read raw plan

/-- Outputs is a total function. This zero-length placeholder only extends
the partial lookup outside its domain. The proofs below use the original
successful decoder result at every active address. -/
def outputs (u : Supply) (r : Full) (raw : Bytes) (plan : Schedule) : Outputs := fun a =>
  (resolve u r raw plan a).getD ⟨⟨u.entries.input,⟨8,0,0⟩,[]⟩,⟨0,0⟩⟩

def Success (r : Full) (raw : Bytes) (plan : Schedule) :=
  ∀ i t, r.tapes[i]? = some t → ∀ j e, t.effects[j]? = some e →
  ∀ k : Fin 5, base e.op < 440 → (decode raw i j k (plan i j k)).isSome = true

def passed (r : Full) (raw : Bytes) (plan : Schedule) :=
  (slots r).all fun s => (s.read raw plan).isSome

variable {u : Supply} {r : Full} {raw : Bytes} {plan : Schedule}
  {lim : DeployArchiveRecord.Limits} {g : Issued u r lim} {os : Outputs}
  {hist : DeployTapeLifetimes.Heap} {i j : Nat} {t : Tape} {e : Effect} {k : Fin 5}

theorem listed (hit : r.tapes[i]? = some t) (row : t.effects[j]? = some e)
    (on : base e.op < 440) (k : Fin 5) : (⟨i,j,e,k⟩ : Slot) ∈ slots r := by
  refine List.mem_flatMap.mpr ⟨(t,i),List.mk_mem_zipIdx_iff_getElem?.mpr hit,?_⟩
  refine List.mem_flatMap.mpr ⟨(e,j),List.mk_mem_zipIdx_iff_getElem?.mpr row,?_⟩
  simp only [on,↓reduceIte]
  exact List.mem_map.mpr ⟨k,List.mem_finRange _,rfl⟩

theorem indexed {s : Slot} (mem : s ∈ slots r) :
    ∃ t, r.tapes[s.i]? = some t ∧ t.effects[s.j]? = some s.e ∧ base s.e.op < 440 := by
  obtain ⟨⟨t,i⟩,hit,rest⟩ := List.mem_flatMap.mp mem
  obtain ⟨⟨e,j⟩,row,keep⟩ := List.mem_flatMap.mp rest
  by_cases on : base e.op < 440
  · simp only [on,↓reduceIte] at keep
    obtain ⟨k,_,rfl⟩ := List.mem_map.mp keep
    exact ⟨t,List.mk_mem_zipIdx_iff_getElem?.mp hit,List.mk_mem_zipIdx_iff_getElem?.mp row,on⟩
  · simp [on] at keep

theorem passed_iff : passed r raw plan = true ↔ Success r raw plan := by
  rw [passed,List.all_eq_true]
  constructor
  · intro all i t hit j e row k on
    exact all _ (listed hit row on k)
  · intro ok s mem
    obtain ⟨t,hit,row,on⟩ := indexed mem
    exact ok _ t hit _ _ row _ on

def buffers (u : Supply) (r : Full) : List Region :=
  r.tapes.zipIdx.map fun p => DeployTapeLoop.buffer (u.effects p.2).backing.base p.1.effects

theorem disjoint (sep : Separate (arrays g os)) : (buffers u r).Pairwise apart := by
  have pw := sep.1
  exact (List.pairwise_cons.mp (List.pairwise_cons.mp
    (List.pairwise_cons.mp (List.pairwise_cons.mp pw).2).2).2).2

private theorem ordered {t' : Tape} {i' : Nat} (pw : (buffers u r).Pairwise apart)
    (hit : r.tapes[i]? = some t) (hit' : r.tapes[i']? = some t') (lt : i < i') :
    (u.effects i).backing.base + 512*t.effects.length ≤ (u.effects i').backing.base ∨
    (u.effects i').backing.base + 512*t'.effects.length ≤ (u.effects i).backing.base := by
  have atIndex {n : Nat} {v : Tape} (h : r.tapes[n]? = some v) :
      (buffers u r)[n]? = some (DeployTapeLoop.buffer (u.effects n).backing.base v.effects) := by
    simp only [buffers,List.getElem?_map,List.getElem?_zipIdx,h,Option.map_some,Nat.zero_add]
  obtain ⟨hi,l⟩ := List.getElem?_eq_some_iff.mp (atIndex hit)
  obtain ⟨hj,m⟩ := List.getElem?_eq_some_iff.mp (atIndex hit')
  have eq := List.pairwise_iff_getElem.mp pw i i' hi hj lt
  rw [l,m] at eq
  exact eq

/-- Distinct indices cannot name the same address. This uses the buffer's
position in the array list, so even identical contents cannot alias. -/
theorem unique (pw : (buffers u r).Pairwise apart) {x y : Slot}
    (left : x ∈ slots r) (right : y ∈ slots r) (eq : x.address u = y.address u) : x = y := by
  rcases x with ⟨i,j,e,k⟩
  rcases y with ⟨i',j',e',k'⟩
  obtain ⟨t,hit,row,on⟩ := indexed left
  obtain ⟨t',hit',row',on'⟩ := indexed right
  change r.tapes[i]? = some t at hit
  change r.tapes[i']? = some t' at hit'
  change t.effects[j]? = some e at row
  change t'.effects[j']? = some e' at row'
  change base e.op < 440 at on
  change base e'.op < 440 at on'
  change field u i j e k = field u i' j' e' k' at eq
  unfold field at eq
  have lo := (DeployTapePrefix.bounded k.isLt on).2
  have hi := (DeployTapePrefix.bounded k'.isLt on').2
  obtain ⟨lt,_⟩ := List.getElem?_eq_some_iff.mp row
  obtain ⟨lt',_⟩ := List.getElem?_eq_some_iff.mp row'
  have same : i = i' := by
    rcases Nat.lt_trichotomy i i' with below | equal | above
    · have p := ordered pw hit hit' below
      omega
    · exact equal
    · have p := ordered pw hit' hit above
      omega
  subst i'
  cases Option.some.inj (hit.symm.trans hit')
  have sameRow : j = j' := by omega
  subst j'
  cases Option.some.inj (row.symm.trans row')
  have sameSlot : k = k' := Fin.ext (by omega)
  subst k'
  rfl

theorem located (pw : (buffers u r).Pairwise apart) {s : Slot} (mem : s ∈ slots r) :
    resolve u r raw plan (s.address u) = s.read raw plan := by
  unfold resolve
  cases found : (slots r).find? (fun p => p.address u == s.address u) with
  | none => exact False.elim ((List.find?_eq_none.mp found) s mem (by simp))
  | some p =>
    have same := List.find?_some found
    have h := unique pw (List.mem_of_find?_eq_some found) mem (eq_of_beq same)
    cases h
    rfl

theorem exactAt (pw : (buffers u r).Pairwise apart) (ok : Success r raw plan)
    (hit : r.tapes[i]? = some t) (row : t.effects[j]? = some e)
    (k : Fin 5) (on : base e.op < 440) :
    resolve u r raw plan (field u i j e k) = some (outputs u r raw plan (field u i j e k)) := by
  have h : resolve u r raw plan (field u i j e k) = decode raw i j k (plan i j k) :=
    located pw (listed hit row on k)
  obtain ⟨o,dec⟩ := Option.isSome_iff_exists.mp (ok i t hit j e row k on)
  simp only [outputs,h,dec,Option.getD_some]

theorem ofSeparate (sep : Separate (arrays g os)) (ok : Success r raw plan) :
    Filled u r (outputs u r raw plan) raw plan := by
  intro i t hit j e row k on
  have h : resolve u r raw plan (field u i j e k) = decode raw i j k (plan i j k) :=
    located (disjoint sep) (listed hit row on k)
  exact h.symm.trans (exactAt (disjoint sep) ok hit row k on)

theorem filled (steps : DeployTapeDeposit.History g os hist) (ok : Success r raw plan) :
    Filled u r (outputs u r raw plan) raw plan :=
  ofSeparate (DeployTapeLifetimes.separate steps.reach steps.owners) ok

theorem necessary (done : Filled u r os raw plan) : Success r raw plan := by
  intro i t hit j e row k on
  rw [done i t hit j e row k on]
  rfl

theorem accepted (steps : DeployTapeDeposit.History g os hist) :
    passed r raw plan = true ↔ Filled u r (outputs u r raw plan) raw plan :=
  ⟨fun h => filled steps (passed_iff.mp h),fun h => passed_iff.mpr (necessary h)⟩

#print axioms listed
#print axioms indexed
#print axioms passed_iff
#print axioms disjoint
#print axioms unique
#print axioms located
#print axioms exactAt
#print axioms ofSeparate
#print axioms filled
#print axioms necessary
#print axioms accepted
end Fastpq.Security.DeployTapeResolve
