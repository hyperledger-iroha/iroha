import FastpqTransitionTree
import FastpqFundedTrace

/-! Connect the chronological two-leg execution to the sparse touched
tree. All states are restricted to the exact set of touched paths, so
the surrounding ledger has no influence on the witness roots. -/
namespace Fastpq.Security.TransitionSerial
open FundedTape (Result Tape prepare)
open FundedHistory (paths initial finish)
open EffectExecution (State Entry execute)
open TransitionTree (Tree Roots Pair entry original get applyOne leaf run root oldest seed first derive)
open SourceAdmission (Hash)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

def digest (o : Result) (s : State) (p : UInt32) :=
  leaf ((o.table.raw p.toNat).getD []) (FundedLeaf.quantity (s p))

def Represents (o : Result) (ps : List UInt32) (a : Tree) (s : State) :=
  ∀ p, get 32 a p = if p ∈ ps then some (digest o s p) else none

variable {es : List Entry} {o : Result} {a : Tree} {s z : State}
    {ps : List UInt32} {t : Tape} {lim : FundedTape.Limits}

theorem earliest (o : Result) (es : List Entry) (s : State) (p : UInt32) :
    oldest (es.map (entry o)) p =
      if p ∈ paths es then some (digest o (initial es s) p) else none := by
  induction es with
  | nil => simp [oldest,paths]
  | cons e es ih =>
    rw [List.map_cons,oldest,ih,FundedHistory.initial]
    have ports : paths (e::es) = e.first.path :: e.second.path :: paths es := rfl
    rw [ports]
    by_cases left : p = e.first.path
    · subst p
      simp only [entry,original,List.mem_cons_self,ite_true,digest,FundedHistory.touch]
    · by_cases right : p = e.second.path
      · subst p
        simp [entry,original,digest,FundedHistory.touch,left]
      · simp [entry,original,digest,FundedHistory.touch,left,right]

theorem starts (o : Result) (ok : execute s es = some z) :
    Represents o (paths es) (seed 32 (first (es.map (entry o)))) s := by
  intro p
  rw [TransitionTree.first_value,earliest o es s,FundedHistory.first_touch ok]

theorem moves {r : EffectExecution.Row} (state : Represents o ps a s) (here : r.path ∈ ps)
    (read : s r.path = r.before) : ∃ b, applyOne a (original o r) = some b ∧
      Represents o ps b (EffectExecution.put s r) := by
  have found : get 32 a (original o r).path = some (original o r).before := by
    change get 32 a r.path = _
    rw [state]
    simp only [here,ite_true,digest,read,original]
  refine ⟨TransitionTree.put TransitionTree.join r.path (original o r).after 32 a,?_,?_⟩
  · simp only [applyOne,found,ite_true]
    rfl
  · intro p
    rw [TransitionTree.write,state]
    by_cases eq : p = r.path
    · subst p
      simp only [here,ite_true,digest,EffectExecution.put,original]
    · simp [digest,EffectExecution.put,eq]

theorem execute_tree (state : Represents o ps a s) (cover : ∀ p ∈ paths es, p ∈ ps)
    (ok : execute s es = some z) :
    ∃ b rs, run a (es.map (entry o)) = some (b,rs) ∧ Represents o ps b z := by
  induction es generalizing a s with
  | nil =>
    cases ok
    exact ⟨_,[],rfl,state⟩
  | cons e es ih =>
    change ∀ p ∈ e.first.path :: e.second.path :: paths es, p ∈ ps at cover
    have left := cover _ List.mem_cons_self
    have right := cover _ (List.mem_cons_of_mem _ List.mem_cons_self)
    have tail : ∀ p ∈ paths es, p ∈ ps :=
      fun p hp => cover _ (List.mem_cons_of_mem _ (List.mem_cons_of_mem _ hp))
    unfold execute at ok
    rw [List.foldlM_cons] at ok
    obtain ⟨m,step,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨_,one,two,rfl⟩ := EffectExecution.applied step
    obtain ⟨b,firstLeg,bstate⟩ := moves state left one
    obtain ⟨c,secondLeg,cstate⟩ := moves bstate right two
    obtain ⟨last,rs,rest,endState⟩ := ih cstate tail ok
    refine ⟨last,root 32 c :: rs,?_,endState⟩
    rw [List.map_cons,run]
    simp only [entry,firstLeg,secondLeg,Option.bind_eq_bind,Option.bind_some] at rest ⊢
    rw [rest]
    rfl

def Bound (o : Result) (r : Roots) (s z : State) :=
  let updates := o.rows.map (entry o)
  let a := seed 32 (first updates)
  Represents o (paths o.rows) a s ∧ root 32 a = r.oldRoot ∧
    ∃ b, Represents o (paths o.rows) b z ∧ root 32 b = r.newRoot ∧
      run a updates = some (b,r.intermediate ++ [r.newRoot]) ∧
      TransitionTree.Chain a updates b (r.intermediate ++ [r.newRoot])

/-- Typed execution implies the chronological old-leaf checks, including
overlapping ports. The implication uses equality of inputs to each hash. -/
theorem total (pass : prepare t lim = some o) (nz : t ≠ []) (ok : execute s o.rows = some z) :
    ∃ r, derive t o = some r ∧ Bound o r s z := by
  let updates := o.rows.map (entry o)
  have ne : updates ≠ [] := by
    have size := (FundedTape.indexed (FundedTape.prepared pass).2).1
    intro h
    have zero : o.rows.length = 0 := by
      simpa only [updates,List.length_map,List.length_nil] using congrArg List.length h
    exact nz (List.eq_nil_of_length_eq_zero (size.trans zero))
  let a := seed 32 (first updates)
  have init := starts o ok
  obtain ⟨b,rs,ran,last⟩ := execute_tree init (fun _ h => h) ok
  have seq := TransitionTree.chain (TransitionTree.seed_sound _ _) ran
  have endEq := TransitionTree.ending seq ne
  refine ⟨⟨root 32 a,rs.dropLast,root 32 b⟩,?_,init,rfl,b,last,rfl,?_,?_⟩
  · rw [derive,TransitionTree.chronology pass,Option.bind_some]
    change TransitionTree.build updates = _
    unfold TransitionTree.build
    have good : (guard (!updates.isEmpty) : Option Unit) = some () := by
      simp [guard,ne]
    simp only [good,Option.bind_eq_bind,Option.bind_some]
    change run a updates = some (b,rs) at ran
    rw [ran]
    rfl
  · exact endEq.symm ▸ ran
  · exact endEq.symm ▸ seq

theorem serial {h : FundedHistory.History} (pass : prepare t lim = some o) (nz : t ≠ [])
    (order : FundedHistory.chronology (FundedTrace.trace o) = some h) (s : State) :
    ∃ r, derive t o = some r ∧ Bound o r (initial (FundedTrace.trace o) s) (finish h s) :=
  total pass nz ((FundedTrace.serial pass order).1 s).1

theorem position {a b z : Tree} {xs ys : List Pair} {rs ss : List Hash}
    (full : run a (xs ++ ys) = some (z,rs)) (part : run a xs = some (b,ss)) :
    (root 32 a :: rs)[xs.length]? = some (root 32 b) := by
  induction xs generalizing a rs ss with
  | nil => cases part; rfl
  | cons x xs ih =>
    rw [List.cons_append,run] at full
    rw [run] at part
    obtain ⟨m,left,full⟩ := Option.bind_eq_some_iff.mp full
    obtain ⟨next,right,full⟩ := Option.bind_eq_some_iff.mp full
    obtain ⟨⟨_,tail⟩,rest,full⟩ := Option.bind_eq_some_iff.mp full
    cases full
    simp only [left,right,Option.bind_eq_bind,Option.bind_some] at part
    obtain ⟨⟨_,_⟩,short,part⟩ := Option.bind_eq_some_iff.mp part
    cases part
    exact ih rest short

def timeline (r : Roots) := r.oldRoot :: (r.intermediate ++ [r.newRoot])

/-- The root at each ordinal commits to the state after exactly that
prefix. The same list of touched paths is used throughout the batch. -/
theorem at_prefix {r : Roots} {xs ys : List Entry} {m : State}
    (bound : Bound o r s z) (eq : o.rows = xs ++ ys) (part : execute s xs = some m) :
    ∃ b, Represents o (paths o.rows) b m ∧ (timeline r)[xs.length]? = some (root 32 b) := by
  obtain ⟨init,start,b,_,_,ran,_⟩ := bound
  have cover : ∀ p ∈ paths xs, p ∈ paths o.rows := by
    intro p h
    rw [eq,paths,List.flatMap_append]
    exact List.mem_append_left _ h
  obtain ⟨mid,rs,short,state⟩ := execute_tree init cover part
  refine ⟨mid,state,?_⟩
  generalize ha : seed 32 (first (o.rows.map (entry o))) = a at ran short start
  rw [eq,List.map_append] at ran
  have idx := position ran short
  rw [List.length_map,start] at idx
  exact idx

open DecoderRefinement (little writeLE)
open FundedLeaf (limbs)

/-- Inverse public-leaf conversion in materialize.rs::digest. -/
def limbBytes (d : SmtFixedRows.Digest) : Hash :=
  Vector.ofFn fun i : Fin 32 =>
    (writeLE 4 (d ⟨i.val/4,by omega⟩).toNat)[i.val%4]'(by rw [CompactFields.width];omega)

def readDigest (d : SmtFixedRows.Digest) : Option Hash :=
  let h := limbBytes d
  if SourceAdmission.marked h then some (HashWriter.mark h) else none

private theorem block (h : Hash) (i : Fin 8) :
    writeLE 4 (limbs h i).toNat = (h.toList.drop (4*i.val)).take 4 := by
  obtain ⟨back,lt⟩ := CompactFields.write_little ((h.toList.drop (4*i.val)).take 4)
  rw [FundedLeaf.limb_width] at back lt
  rw [limbs,Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt (show _ < 2^32 from lt)]
  exact back

theorem roundtrip (h : Hash) : limbBytes (limbs h) = h := by
  apply Vector.ext
  intro i hi
  simp only [limbBytes,Vector.getElem_ofFn,block,List.getElem_take,List.getElem_drop,
    Vector.getElem_toList]
  congr 1
  omega

theorem read_marked (h : Hash) : readDigest (limbs (HashWriter.mark h)) = some (HashWriter.mark h) := by
  have ok : SourceAdmission.marked (HashWriter.mark h) = true := by
    rw [SourceAdmission.marked_iff,HashWriter.mark,Vector.getElem_set_self,UInt8.toNat_or,
      Nat.or_mod_two_eq_one]
    exact Or.inr rfl
  simp only [readDigest,roundtrip,ok,ite_true]
  simp only [HashWriter.mark,Vector.getElem_set_self,
    UInt8.or_assoc,UInt8.or_self,Vector.set_set]

def readUpdate (u : SmtFixedRows.Update) : Option TransitionTree.Update := do
  let before ← readDigest u.oldLeaf
  let after ← readDigest u.newLeaf
  return ⟨u.path,before,after⟩

theorem leaf_digest (key v : NoritoProof.Bytes) :
    readDigest (limbs (leaf key v)) = some (leaf key v) := read_marked _

theorem read_original (o : Result) (r : EffectExecution.Row) :
    readUpdate (original o r).publicData = some (original o r) := by
  simp only [original,TransitionTree.Update.publicData,readUpdate,leaf_digest]
  rfl

theorem from_public {i : Nat} {e u p} (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (row : o.rows[i]? = some u) (read : TransitionTree.pair t o i = some p) :
    readUpdate (EffectExecution.pair (FundedDictionary.commitment o.table) u 0) = some p.1 ∧
    readUpdate (EffectExecution.pair (FundedDictionary.commitment o.table) u 1) = some p.2 := by
  obtain ⟨firstLeg,secondLeg⟩ := TransitionTree.public_pair pass hit row read
  rw [← firstLeg,← secondLeg]
  rw [TransitionTree.exact_pair pass hit row] at read
  cases read
  exact ⟨read_original o u.first,read_original o u.second⟩

end Fastpq.Security.TransitionSerial
