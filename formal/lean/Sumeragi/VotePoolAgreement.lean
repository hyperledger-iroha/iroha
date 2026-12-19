import Sumeragi.VotePool

/-! Local QC formation projected onto the committee's distinct consensus keys
and the installed signing history. Authentication supplies individual original
events. The committee bitmap and certificate follow from the retained votes. -/
namespace Sumeragi.VotePoolAgreement
open VotePool

structure Domain where
  instanceId : Nat
  epoch : Nat
  height : UInt64

def Domain.matches (d : Domain) (f : Fields) : Prop :=
  f.instanceId = d.instanceId ∧ f.epoch = d.epoch ∧ f.height = d.height

def event (f : Fields) : Event :=
  match f.kind with
  | .prepare => .prepare f.view.toNat f.value
  | .commit => .commit f.view.toNat f.value

/-- The verification/local-signing interface interprets each valid share
under one installed committee at one height in its original key's history. -/
def Authenticated {c : Committee} (h : History c) (d : Domain) (valid : Vote → Prop) :=
  ∀ v, valid v → d.matches v.fields ∧
    ∃ key, c.members[v.signer]? = some key ∧ ∃ t, h.events key t = event v.fields

private def keys (c : Committee) (indices : List Nat) := indices.filterMap (fun i => c.members[i]?)

private theorem keysUnique (c : Committee) {indices : List Nat} (unique : indices.Nodup) :
    (keys c indices).Nodup := by
  apply unique.filterMap (fun i => c.members[i]?)
  intro i j diff a ki b kj eq
  obtain ⟨hi,rfl⟩ := List.getElem?_eq_some_iff.mp ki
  obtain ⟨hj,rfl⟩ := List.getElem?_eq_some_iff.mp kj
  have distinct := List.pairwise_iff_getElem.mp c.unique
  rcases Nat.lt_or_gt_of_ne diff with lt | gt
  · exact distinct _ _ hi hj lt eq
  · exact distinct _ _ hj hi gt eq.symm

private theorem keyCount (c : Committee) (indices : List Nat) (unique : indices.Nodup)
    (bounds : ∀ i ∈ indices, i < c.members.length) :
    c.members.countP (keys c indices).contains = indices.length := by
  let ks := keys c indices
  have inside : ∀ k ∈ ks, k ∈ c.members := by
    intro k member
    obtain ⟨_,_,found⟩ := List.mem_filterMap.mp member
    exact List.mem_of_getElem? found
  have equal : (c.members.filter ks.contains).Perm ks := by
    apply List.perm_iff_count.mpr
    intro k
    have filtered : (c.members.filter ks.contains).Nodup := c.unique.filter ks.contains
    have selected : ks.Nodup := keysUnique c unique
    rw [filtered.count, selected.count]
    by_cases member : k ∈ ks
    · simp [member,inside k member]
    · simp [member]
  rw [List.countP_eq_length_filter, equal.length_eq]
  exact List.filterMap_length_eq_length.mpr (by simpa using bounds)

/-- The exact signer-index bitmap yields a key quorum without assuming its
cardinality in the abstract safety history. Key identities may be arbitrary. -/
theorem certified {c : Committee} {h : History c} {d : Domain} {valid : Vote → Prop}
    {p agg x qc} (auth : Authenticated h d valid) (formed : Exact c.members.length p valid agg x qc) :
    d.matches qc.fields ∧ Certified h (event qc.fields) := by
  obtain ⟨size,unique,_,_,covered⟩ := formed
  have original (i : Nat) (m : i ∈ qc.signers) :
      i < c.members.length ∧ d.matches qc.fields ∧
      ∃ key, c.members[i]? = some key ∧ ∃ t, h.events key t = event qc.fields := by
    obtain ⟨v,_,_,good,slot,bound,tuple,_⟩ := covered i m
    have actual := auth v good
    rw [tuple,slot] at actual
    exact ⟨bound,actual⟩
  have count := keyCount c qc.signers unique (fun i m => (original i m).1)
  let q : Quorum c := ⟨(keys c qc.signers).contains, count.trans size⟩
  have positive : 0 < quorum c.members.length := by
    have := c.nonempty
    unfold quorum
    omega
  obtain ⟨i,m⟩ := List.exists_mem_of_length_pos (size ▸ positive)
  refine ⟨(original i m).2.1, q, ?_⟩
  intro key member
  have inKeys : key ∈ keys c qc.signers := List.contains_iff_mem.mp member.2
  obtain ⟨slot,pooled,keyAt⟩ := List.mem_filterMap.mp inKeys
  obtain ⟨key',eq,t,signed⟩ := (original slot pooled).2.2
  rw [keyAt] at eq
  exact ⟨t, Option.some.inj eq ▸ signed⟩

/-- A successful pool_insert is enough to invoke the certificate theorem.
Stage reentry must retain only valid votes in their proper committee slots. -/
theorem certifiedInsert {c : Committee} {h : History c} {d : Domain} {valid : Vote → Prop}
    {p agg x qc raiseStage s} (auth : Authenticated h d valid) (held : Custody c.members.length p valid)
    (verified : valid x) (reentry : ∀ p s, Custody c.members.length p valid →
      Custody c.members.length (raiseStage p s).1 valid)
    (formed : (insert c.members.length agg raiseStage s p x).2 = some qc) :
    d.matches qc.fields ∧ Certified h (event qc.fields) :=
  certified auth (insertExact held verified reentry formed)

theorem prepareQC {c : Committee} {h : History c} {d : Domain} {valid : Vote → Prop} {p agg x qc}
    (auth : Authenticated h d valid) (formed : Exact c.members.length p valid agg x qc)
    (phase : qc.fields.kind = .prepare) : PrepareQC h qc.fields.view.toNat qc.fields.value := by
  simpa [event,phase,PrepareQC] using (certified auth formed).2

theorem commitQC {c : Committee} {h : History c} {d : Domain} {valid : Vote → Prop} {p agg x qc}
    (auth : Authenticated h d valid) (formed : Exact c.members.length p valid agg x qc)
    (phase : qc.fields.kind = .commit) : CommitQC h qc.fields.view.toNat qc.fields.value := by
  simpa [event,phase,CommitQC] using (certified auth formed).2

/-- Independent local pools, aggregation backends, signer subsets and views
may form both QCs. The signing history and committee fault bound derive
agreement on the block hash and execution result for their common domain. -/
theorem commitAgreement {c : Committee} {h : History c} {d : Domain} (rules : HonestRules h)
    {v₁ v₂ : Vote → Prop} {p₁ p₂ a₁ a₂ x₁ x₂ qc₁ qc₂}
    (auth₁ : Authenticated h d v₁) (auth₂ : Authenticated h d v₂)
    (formed₁ : Exact c.members.length p₁ v₁ a₁ x₁ qc₁)
    (formed₂ : Exact c.members.length p₂ v₂ a₂ x₂ qc₂)
    (phase₁ : qc₁.fields.kind = .commit) (phase₂ : qc₂.fields.kind = .commit) :
    qc₁.fields.value = qc₂.fields.value :=
  Sumeragi.agreement rules (commitQC auth₁ formed₁ phase₁) (commitQC auth₂ formed₂ phase₂)

end Sumeragi.VotePoolAgreement
