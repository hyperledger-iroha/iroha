import FastpqDeployEdgesLegal

/-! The census and its pointwise interpretation at every allowed slide.
Every instruction in the image has a result. All non-fallthrough results
occur in the table and every row is realized by the instruction there. -/
namespace Fastpq.Security.DeployEdges
set_option maxRecDepth 36000
set_option maxHeartbeats 1800000

private theorem shifted (r : Region) (s : Nat) (xs : List (Nat × Nat)) :
    xs.mapM (read r s) = (xs.mapM (read r 0)).map (List.map (Edge.shift s)) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have head : read r s x = (read r 0 x).map (Edge.shift s) := by
      unfold read
      rw [decode_shift]
      cases decode (r.pc 0 x.2) x.1 <;> rfl
    rw [List.mapM_cons,List.mapM_cons,head,ih]
    cases read r 0 x <;> cases xs.mapM (read r 0) <;> rfl

theorem census_eq (s : Nat) (r : Region) :
    census s r = some ((table r).map (Edge.shift s)) := by
  rw [census,shifted,← census,pinned]
  rfl

private theorem allRead {α β : Type} {xs : List α} {ys : List β} {f : α → Option β}
    (h : xs.mapM f = some ys) :
    (∀ x ∈ xs, ∃ y ∈ ys, f x = some y) ∧ (∀ y ∈ ys, ∃ x ∈ xs, f x = some y) := by
  induction xs generalizing ys with
  | nil =>
    have e : [] = ys := Option.some.inj h
    subst ys
    simp
  | cons a xs ih =>
    rw [List.mapM_cons] at h
    obtain ⟨b,hb,h⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨ys',hy,h⟩ := Option.bind_eq_some_iff.mp h
    have e : b::ys' = ys := Option.some.inj h
    subst ys
    obtain ⟨l,r⟩ := ih hy
    constructor
    · intro x hx
      rcases List.mem_cons.mp hx with rfl | hx
      · exact ⟨b,List.mem_cons_self,hb⟩
      obtain ⟨y,hy,h⟩ := l x hx
      exact ⟨y,List.mem_cons_of_mem _ hy,h⟩
    · intro y hy
      rcases List.mem_cons.mp hy with rfl | hy
      · exact ⟨a,List.mem_cons_self,hb⟩
      obtain ⟨x,hx,h⟩ := r y hy
      exact ⟨x,List.mem_cons_of_mem _ hx,h⟩

structure Closed (s : Nat) (r : Region) : Prop where
  ordered : census s r = some ((table r).map (Edge.shift s))
  text : ∀ i, i < r.count → Local s r (r.pc s i)
  sound : ∀ e ∈ (table r).map (Edge.shift s),
    e.site < r.count ∧ Legal s r e.site e.act ∧ e.act ≠ .next ∧
    ∃ w, r.words[e.site]? = some w ∧ decode (r.pc s e.site) w = some e.act
  complete : ∀ i w, r.words[i]? = some w →
    ∃ a, decode (r.pc s i) w = some a ∧ Legal s r i a ∧
      (a = .next ∧ w/2^26%8 ≠ 5 ∨ ⟨i,a⟩ ∈ (table r).map (Edge.shift s)) ∧
      (a = .ret → w = 0xd65f03c0)

theorem closed (r : Region) {s : Nat} (page : s%16384 = 0) (fit : s+DeployMach.endVM ≤ 2^64) :
    Closed s r := by
  have runs := census_eq s r
  unfold census at runs
  obtain ⟨l,h⟩ := allRead runs
  refine ⟨runs,fun _ i => code_pc page fit r i,?_,?_⟩
  · intro e he
    obtain ⟨i,v,n⟩ := table_legal page fit r he
    refine ⟨i,v,n,?_⟩
    obtain ⟨⟨w,j⟩,hw,readOk⟩ := h e he
    obtain ⟨a,ha,eq⟩ := Option.map_eq_some_iff.mp readOk
    subst e
    exact ⟨w,List.mem_zipIdx_iff_getElem?.mp (List.mem_filter.mp hw).1,ha⟩
  · intro i w hw
    by_cases next : normal w = true
    · have small := widths r w (List.mem_of_getElem? hw)
      have step : decode (r.pc s i) w = some .next := by
        simp only [decode,Nat.not_le_of_lt small,next,↓reduceIte]
      have more : i+1 < r.count := by
        have ii := (List.getElem?_eq_some_iff.mp hw).choose
        rw [size] at ii
        apply Classical.byContradiction
        intro bad
        have last := last_control r
        rw [show r.count-1 = i by omega,List.getElem!_of_getElem? hw,next] at last
        contradiction
      exact ⟨_,step,more,.inl ⟨rfl,fun major => direct_only major step⟩,nofun⟩
    · have mem : (w,i) ∈ candidates r := List.mem_filter.mpr
        ⟨List.mem_zipIdx_iff_getElem?.mpr hw,by simpa using next⟩
      obtain ⟨e,he,readOk⟩ := l (w,i) mem
      obtain ⟨a,ha,eq⟩ := Option.map_eq_some_iff.mp readOk
      subst e
      refine ⟨a,ha,(table_legal page fit r he).2.1,.inr he,?_⟩
      intro hret
      subst a
      exact ret_lr ha

#print axioms census_eq
#print axioms closed
end Fastpq.Security.DeployEdges
