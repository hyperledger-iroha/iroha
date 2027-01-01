import FastpqDeployRelinkTarget

/-! At a successful link the word fixed by each row is still there in
the final list. In particular, the low half of each address is the
instruction immediately following the ADRP for the same symbol. -/
namespace Fastpq.Security.DeployRelink

private theorem ensured {p : Prop} [Decidable p] {u : Unit}
    (ok : (guard p : Option Unit) = some u) : p := by
  by_cases h : p
  · exact h
  · simp [guard,h] at ok

private def Applied (entry : Nat) (targets : Nat → Option Nat) (ws out : List Nat)
    (r : Nat × Nat) : Prop :=
  ScalarLink.source + 4 * index r = r.1 ∧
  ∃ dst old w, targets (r.2 % 2^24) = some dst ∧ ws[index r]? = some old ∧
    out[index r]? = some w ∧
    encode (entry + 4 * index r) dst (r.2 / 2^24) (r.2 % 2^24) old = some w

variable {entry : Nat} {targets : Nat → Option Nat} {rows : List (Nat × Nat)}
    {ws out : List Nat}

/-- Descending, aligned section offsets keep subsequent patches away
from this site. Conversely, earlier patches preserve each later input. -/
private theorem tracking (ordered : rows.Pairwise fun r t => r.1 > t.1)
    (done : rows.foldlM (patch entry targets) ws = some out) :
    (∀ i, i ∉ rows.map index → out[i]? = ws[i]?) ∧
      ∀ r ∈ rows, Applied entry targets ws out r := by
  induction rows generalizing ws with
  | nil =>
    change some ws = some out at done
    cases done
    exact ⟨fun _ _ => rfl,by simp⟩
  | cons r rs ih =>
    obtain ⟨less,ord⟩ := List.pairwise_cons.mp ordered
    rw [List.foldlM_cons] at done
    obtain ⟨t,step,next⟩ := Option.bind_eq_some_iff.mp done
    simp only [patch,bind,Option.bind_eq_some_iff,pure,Option.some.injEq] at step
    obtain ⟨_,ok,old,read,dst,addr,w,enc,rfl⟩ := step
    obtain ⟨stable,later⟩ := ih ord next
    have site : ScalarLink.source + 4 * index r = r.1 := by
      obtain ⟨start,_,aligned⟩ := ensured ok
      unfold index ScalarLink.source
      unfold ScalarLink.source at start
      omega
    have apart (q : Nat × Nat) (mem : q ∈ rs) : index q ≠ index r := by
      intro eq
      have p := (later q mem).1
      rw [eq,site] at p
      exact (Nat.ne_of_gt (less q mem)) p
    constructor
    · intro i skip
      simp only [List.map_cons,List.mem_cons,not_or] at skip
      exact (stable i skip.2).trans (List.getElem?_set_ne (Ne.symm skip.1))
    · intro q mem
      rcases List.mem_cons.mp mem with rfl | rest
      · refine ⟨site,dst,old,w,addr,read,?_,enc⟩
        have other : index q ∉ rs.map index := by
          intro hit
          obtain ⟨u,hu,e⟩ := List.mem_map.mp hit
          exact apart u hu e
        rw [stable _ other,List.getElem?_set_self (List.getElem?_eq_some_iff.mp read).choose]
      · obtain ⟨p,d,u,v,found,get,put,encodeEq⟩ := later q rest
        rw [List.getElem?_set_ne (Ne.symm (apart q rest))] at get
        exact ⟨p,d,u,v,found,get,put,encodeEq⟩

structure Targets (entry : Nat) (targets : Nat → Option Nat)
    (rows : List (Nat × Nat)) (out : List Nat) : Prop where
  covered : ∀ r ∈ rows, r.2 / 2^24 = 0x2d ∨ r.2 / 2^24 = 0x3d ∨
    (r.2 / 2^24 = 0x4c ∧ ∃ t ∈ rows, t.1 + 4 = r.1 ∧ t.2 = 0x3d * 2^24 + r.2 % 2^24)
  branch : ∀ r ∈ rows, r.2 / 2^24 = 0x2d →
    ∃ dst w, targets (r.2 % 2^24) = some dst ∧ out[index r]? = some w ∧
      w / 2^26 = 37 ∧ GuardControl.target (entry + 4 * index r) w = dst
  pair : ∀ r ∈ rows, r.2 / 2^24 = 0x3d →
    (r.1 + 4, 0x4c * 2^24 + r.2 % 2^24) ∈ rows ∧
    ∃ dst hi lo, targets (r.2 % 2^24) = some dst ∧ out[index r]? = some hi ∧
      out[index r + 1]? = some lo ∧ hi / 2^31 = 1 ∧ hi / 2^24 % 32 = 16 ∧
      hi % 32 = lo / 32 % 32 ∧ useFields lo ∧ effective (entry + 4 * index r) hi lo = dst

/-- Expand the paired-row guard at the chosen site. -/
private def matchRow (xs : List (Nat × Nat)) (r : Nat × Nat) (kind : Nat) : Bool :=
  let sym := r.2 % 2^24
  match kind with
  | 0x3d => xs.contains (r.1 + 4, 0x4c * 2^24 + sym)
  | 0x4c => xs.any fun t => t.1 + 4 == r.1 && t.2 == 0x3d * 2^24 + sym
  | 0x2d => true
  | _ => false

theorem decoded (h : linkAt entry targets ws rows = some out) :
    Targets entry targets rows out := by
  simp only [linkAt,bind,Option.bind_eq_some_iff] at h
  obtain ⟨_,_,_,_,_,ordered,_,paired,done⟩ := h
  have applied := (tracking (ensured ordered) done).2
  have matchesAt (r : Nat × Nat) (mem : r ∈ rows) :
      matchRow rows r (r.2 / 2^24) = true :=
    List.all_eq_true.mp (ensured paired) r mem
  constructor
  · intro r mem
    have test := matchesAt r mem
    unfold matchRow at test
    dsimp only at test
    split at test
    · exact .inr (.inl (by assumption))
    · obtain ⟨t,found,ok⟩ := List.any_eq_true.mp test
      simp only [Bool.and_eq_true,beq_iff_eq] at ok
      exact .inr (.inr ⟨by assumption,t,found,ok⟩)
    · exact .inl (by assumption)
    · cases test
  · intro r mem kind
    obtain ⟨_,dst,_,w,hit,_,get,enc⟩ := applied r mem
    rw [kind] at enc
    exact ⟨dst,w,hit,get,branchTarget enc⟩
  · intro r mem kind
    have test := matchesAt r mem
    rw [kind] at test
    let t := (r.1 + 4, 0x4c * 2^24 + r.2 % 2^24)
    have found : t ∈ rows := List.contains_iff_mem.mp test
    obtain ⟨p,dst,u,hi,hit,_,readHi,a⟩ := applied r mem
    obtain ⟨q,d,v,lo,addr,_,readLo,b⟩ := applied t found
    have next : index t = index r + 1 := by
      change ScalarLink.source + 4 * index t = r.1 + 4 at q
      omega
    have sym : t.2 % 2^24 = r.2 % 2^24 := by
      unfold t
      dsimp only
      omega
    have off : t.2 / 2^24 = 0x4c := by
      unfold t
      dsimp only
      omega
    rw [sym,hit] at addr
    cases addr
    rw [kind] at a
    rw [off,sym] at b
    rw [next] at readLo
    obtain ⟨top,op,rd,_⟩ := pageTarget a
    obtain ⟨low,rn,_⟩ := offsetTarget b
    exact ⟨found,dst,hi,lo,hit,readHi,readLo,top,op,rd.trans rn.symm,low,pairTarget a b⟩

#print axioms decoded
end Fastpq.Security.DeployRelink
