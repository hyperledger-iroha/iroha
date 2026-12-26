import Iroha.Isi.Finance.RwaTypes

/-! Both merge passes are represented in order. The first checks the original parent records.
The second debits each distinct parent. A depleted parent stays present. The child has empty
default controls, zero held quantity, and the submitting authority as owner. -/
namespace Iroha.Isi.Finance.Rwa.Merge

structure Args where
  parents : List Ref
  reference : String
  status : Option String
  metadata : Fields

/-- A default used only behind the failing missing-row guard. -/
def emptyLot : Lot := ⟨0,⟨none⟩,"",none,[],[],{},default,false,0⟩
def row (s : Tables) (id : Id) : Lot := (s.rows id).getD emptyLot

def sum (ps : List Ref) : Nat := (ps.map (·.quantity.val)).sum

def parentGuards (s : Tables) (z : Authz) (a : AccountId) (seen : List Id)
    (domain : Option Nat) (spec : Option NumericSpec) (acc : Nat) (p : Ref) : Guards :=
  let r := row s p.id
  [(!seen.contains p.id,.policy),(decide (0 < p.quantity.val),.policy),
   ((s.rows p.id).isSome,.notFound), (authorized z a r,.unauthorized),(thawed z a r,.policy),
   (domain.all (· == p.id.domain),.policy), (spec.all (· == r.spec),.spec),
   (r.spec.admits p.quantity,.spec)] ++ availability r p.quantity ++
   [(representable (acc+p.quantity),.arithmetic)]

def scan (s : Tables) (z : Authz) (a : AccountId) (seen : List Id) (d : Option Nat)
    (sp : Option NumericSpec) (acc : Nat) : List Ref → Guards
  | [] => []
  | p :: ps => parentGuards s z a seen d sp acc p ++
      scan s z a (p.id::seen) (d.or (some p.id.domain))
        (sp.or (some (row s p.id).spec)) (acc+p.quantity) ps

theorem scan_each (s : Tables) (z : Authz) (a : AccountId) (ps : List Ref)
    (seen d sp acc) (h : Passed (scan s z a seen d sp acc ps)) :
    ∀ p ∈ ps, (s.rows p.id).isSome = true ∧ authorized z a (row s p.id) = true ∧
      thawed z a (row s p.id) = true ∧ p.quantity.val ≤ (row s p.id).quantity - (row s p.id).held ∧
      p.id ∉ seen := by
  induction ps generalizing seen d sp acc with
  | nil => simp
  | cons x xs ih =>
    have hg : Passed (parentGuards s z a seen d sp acc x) :=
      fun g hm => h g (List.mem_append_left _ hm)
    have tail := ih (x.id::seen) (d.or (some x.id.domain))
      (sp.or (some (row s x.id).spec)) (acc+x.quantity)
      (fun g hm => h g (List.mem_append_right _ hm))
    intro p hp
    rcases List.mem_cons.mp hp with rfl | hm
    · have hf := hg (!seen.contains p.id,.policy) (by simp [parentGuards])
      refine ⟨hg ((s.rows p.id).isSome, .notFound) ?_, hg (authorized z a (row s p.id), .unauthorized) ?_,
        hg (thawed z a (row s p.id), .policy) ?_,
        of_decide_eq_true (hg (decide (p.quantity.val ≤ (row s p.id).quantity - (row s p.id).held), .policy) ?_), ?_⟩
      all_goals first | simpa using hf | simp [parentGuards,availability]
    · obtain ⟨ex,au,th,b,hn⟩ := tail _ hm
      exact ⟨ex,au,th,b,fun hh => hn (List.mem_cons_of_mem _ hh)⟩

theorem scan_distinct (s : Tables) (z : Authz) (a : AccountId) (ps : List Ref)
    (seen d sp acc) (h : Passed (scan s z a seen d sp acc ps)) : (ps.map Ref.id).Nodup := by
  induction ps generalizing seen d sp acc with
  | nil => exact List.nodup_nil
  | cons x xs ih =>
    have ht : Passed (scan s z a (x.id::seen) (d.or (some x.id.domain))
        (sp.or (some (row s x.id).spec)) (acc+x.quantity) xs) :=
      fun g hm => h g (List.mem_append_right _ hm)
    refine List.nodup_cons.mpr ⟨?_,ih _ _ _ _ ht⟩
    intro hm
    obtain ⟨p,hp,e⟩ := List.mem_map.mp hm
    exact (scan_each _ _ _ _ _ _ _ _ ht p hp).2.2.2.2 (by simp [e])

def domain (ps : List Ref) := (ps.head?.map (·.id.domain)).getD 0
def spec (s : Tables) (ps : List Ref) : NumericSpec :=
  (ps.head?.map (fun p => (row s p.id).spec)).getD ⟨none⟩

def parentAmounts (ps : List Ref) := ps.map (fun p => (p.id,p.quantity.val))

/-- Guarded by pairwise distinct parent IDs. Each second-pass read therefore observes its
original row, unaffected by earlier debits. The mutable-row lookup aliases that same entry. -/
def guards (s : Tables) (z : Authz) (a : AccountId) (x : Args) : Guards :=
  [(!x.parents.isEmpty,.policy)] ++ scan s z a [] none none 0 x.parents ++
    [((spec s x.parents).admits (sum x.parents),.spec), (s.domain (domain x.parents),.notFound)] ++
    generatedGuards s (domain x.parents) .merge ++ x.parents.flatMap (fun p =>
    [((s.rows p.id).isSome,.notFound), (subOK (row s p.id).quantity p.quantity,.arithmetic)])

def debited (s : Tables) (ps : List Ref) : Tables :=
  {s with rows := fun k =>
    match (parentAmounts ps).lookup k with
    | none => s.rows k
    | some q => (s.rows k).map fun r => {r with quantity := r.quantity-q}}

def child (s : Tables) (a : AccountId) (x : Args) : Lot :=
  ⟨sum x.parents,spec s x.parents,x.reference,x.status,x.metadata,x.parents,{},a,false,0⟩

def afterState (s : Tables) (a : AccountId) (x : Args) :=
  (debited s.next x.parents).insertFresh (s.generated (domain x.parents) .merge) (child s a x)

def exec (a : AccountId) (x : Args) : Prog Tables Unit := do
  let w ← view
  checks (guards w.fam w.authz a x)
  setFam (afterState w.fam a x)

theorem ok (a x) (w w' : World Tables) :
    (exec a x).run w = .ok ((),w') ↔ Passed (guards w.fam w.authz a x) ∧
      w' = {w with fam := afterState w.fam a x} := by isi_ok [exec,checks_ok]

theorem effect (a x) : (exec a x).Within Effects.tables := by unfold exec; effects [checks_within]

theorem validated {s z a x} (hg : Passed (guards s z a x)) :
    Passed (scan s z a [] none none 0 x.parents) :=
  fun g hm => hg g (by simp only [guards,List.mem_append]; exact Or.inl (Or.inl (Or.inl (Or.inr hm))))

theorem authority (a x) {w w' : World Tables} (h : (exec a x).run w = .ok ((),w')) :
    ∀ p ∈ x.parents, authorized w.authz a (row w.fam p.id) = true ∧
      thawed w.authz a (row w.fam p.id) = true := by
  intro p hp
  have hs := scan_each _ _ _ _ _ _ _ _ (validated ((ok _ _ _ _).1 h).1) p hp
  exact ⟨hs.2.1,hs.2.2.1⟩

theorem lookup_contribution {ps : List Ref} {id q} (h : (parentAmounts ps).lookup id = some q) :
    ∃ p ∈ ps, p.id = id ∧ p.quantity.val = q := by
  induction ps with
  | nil => cases h
  | cons x xs ih =>
    simp only [parentAmounts,List.map_cons,List.lookup_cons] at h
    split at h
    next he =>
      cases h
      exact ⟨x,List.mem_cons_self,by first | exact eq_of_beq he | exact (eq_of_beq he).symm,rfl⟩
    next he =>
      obtain ⟨p,hp,hi,hq⟩ := ih h
      exact ⟨p,List.mem_cons_of_mem _ hp,hi,hq⟩

theorem all_contribute {ps : List Ref} (hn : (ps.map Ref.id).Nodup) :
    ∀ p ∈ ps, (parentAmounts ps).lookup p.id = some p.quantity.val := by
  induction ps with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨notin,hn'⟩ := List.nodup_cons.mp hn
    intro p hp
    rcases List.mem_cons.mp hp with rfl | hm
    · simp [parentAmounts]
    · have he : p.id ≠ x.id := fun e => notin (e ▸ List.mem_map_of_mem hm)
      simp only [parentAmounts,List.map_cons,List.lookup_cons]
      split
      next h => exact False.elim (he (by first | exact eq_of_beq h | exact (eq_of_beq h).symm))
      next => exact ih hn' p hm

theorem covered (a x) {w w' : World Tables} (h : (exec a x).run w = .ok ((),w'))
    (hc : HeldCovered w.fam) : HeldCovered w'.fam := by
  obtain ⟨hg,rfl⟩ := (ok _ _ _ _).1 h
  apply HeldCovered.insertFresh _ _ _ (Nat.zero_le _)
  intro k r hr
  cases hq : (parentAmounts x.parents).lookup k with
  | none => exact hc k r (by simpa [debited,hq,Tables.next] using hr)
  | some q =>
    obtain ⟨p,hp,rfl,rfl⟩ := lookup_contribution hq
    have hv := scan_each _ _ _ _ _ _ _ _ (validated hg) p hp
    cases he : w.fam.rows p.id with
    | none => simp [debited,hq,Tables.next,he] at hr
    | some old =>
      simp [debited,hq,Tables.next,he] at hr
      subst r
      have h₁ := hc _ _ he
      have h₂ := hv.2.2.2.1
      simp [row,he] at h₂
      change old.held ≤ old.quantity-p.quantity.val
      omega

theorem conservation (a x) {w w' : World Tables} (h : (exec a x).run w = .ok ((),w')) :
    let id := w.fam.generated (domain x.parents) .merge
    w'.fam.rows id = some (child w.fam a x) ∧ (child w.fam a x).quantity = sum x.parents ∧
    (x.parents.map Ref.id).Nodup ∧ ∀ p ∈ x.parents,
      ∃ r r', w.fam.rows p.id = some r ∧ w'.fam.rows p.id = some r' ∧
        r'.quantity+p.quantity.val = r.quantity ∧ r'.held = r.held := by
  obtain ⟨hg,rfl⟩ := (ok _ _ _ _).1 h
  have hs := validated hg
  have hn := scan_distinct _ _ _ _ _ _ _ _ hs
  refine ⟨by simp [afterState, Tables.insertFresh,Tables.write,put],rfl,hn,?_⟩
  intro p hp
  have hv := scan_each _ _ _ _ _ _ _ _ hs p hp
  have hf := hg (((w.fam.rows (w.fam.generated (domain x.parents) .merge)).isNone),.alreadyExists)
    (by simp [guards,generatedGuards])
  cases he : w.fam.rows p.id with
  | none => simp [he] at hv
  | some r =>
    have hdiff : p.id ≠ w.fam.generated (domain x.parents) .merge := by
      intro h
      rw [← h, he] at hf
      cases hf
    have bound := hv.2.2.2.1
    simp [row,he] at bound
    refine ⟨r,{r with quantity := r.quantity-p.quantity.val},rfl,?_,Nat.sub_add_cancel (by omega),rfl⟩
    simp [afterState,Tables.insertFresh,Tables.write,put,hdiff,debited,all_contribute hn _ hp,Tables.next,he]

end Iroha.Isi.Finance.Rwa.Merge
