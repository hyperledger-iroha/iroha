import FastpqHeapStack

/-! Build the one-table permissions from the addresses and sizes of
retained allocations. We place the heap above the modeled stack. The
ABI layout checks for individual descriptors remain in HeapPlan.Valid.
An empty vector needs no grant and its dangling pointer may be shared. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofPlan {
namespace Fastpq.Security.HeapGrants
open DecodedHeap (Request released retire)
open ReportDrop (Resource Owners)
open HeapWrite (alloc Before)
open BodyArguments (entrySP proofSlot)
open ReturnBytes (Memory)
open HeapPlan (Item fields task atField base children outer groups siblings)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

def Fresh (q r : Request) := 0 < q.bytes → 0 < r.bytes →
  ReturnBytes.Apart q.header.pointer q.bytes r.header.pointer r.bytes

def Safe (qs : List Request) :=
  (∀ q ∈ qs, 0 < q.bytes → entrySP ≤ q.header.pointer) ∧ qs.Pairwise Fresh

instance (q r : Request) : Decidable (Fresh q r) := by unfold Fresh; infer_instance
instance (qs : List Request) : Decidable (Safe qs) := by unfold Safe; infer_instance

variable {qs xs ys : List Request}

theorem Safe.left (ok : Safe (xs ++ ys)) : Safe xs :=
  ⟨fun q mem => ok.1 q (List.mem_append_left _ mem),(List.pairwise_append.mp ok.2).1⟩

theorem Safe.right (ok : Safe (xs ++ ys)) : Safe ys :=
  ⟨fun q mem => ok.1 q (List.mem_append_right _ mem),(List.pairwise_append.mp ok.2).2.1⟩

theorem Safe.cross (ok : Safe (xs ++ ys)) (x : Request) (hx : x ∈ xs)
    (y : Request) (hy : y ∈ ys) : Fresh x y :=
  (List.pairwise_append.mp ok.2).2.2 x hx y hy

theorem Safe.tail {q : Request} (ok : Safe (q::qs)) : Safe qs :=
  ⟨fun r mem => ok.1 r (.tail _ mem),(List.pairwise_cons.mp ok.2).2⟩

theorem Fresh.ne {q r : Request} (apart : Fresh q r) (a : 0 < q.bytes) (b : 0 < r.bytes) :
    q.header.pointer ≠ r.header.pointer := by
  have sep := apart a b
  unfold ReturnBytes.Apart at sep
  omega

theorem Safe.nodup (ok : Safe qs) : (released qs).Nodup := by
  induction qs with
  | nil => simp [released]
  | cons q qs ih =>
    rw [released]
    split
    · exact ih ok.tail
    · refine List.nodup_cons.mpr ⟨?_,ih ok.tail⟩
      intro hit
      obtain ⟨r,mem,pos,eq⟩ := (HeapWrite.released_iff _ _).mp hit
      exact ((List.pairwise_cons.mp ok.2).1 _ mem).ne (by omega) pos eq.symm

theorem Safe.live (ok : Safe qs) (q : Request) (mem : q ∈ qs) (size : 0 < q.bytes) :
    (alloc qs).live q.header.pointer = some (.allocation q.bytes q.alignment) :=
  HeapWrite.alloc_live _ ok.nodup _ mem size

theorem Safe.owns (ok : Safe qs) (p : Nat) (b : Resource) :
    (alloc qs).live p = some b ↔
      ∃ q ∈ qs, 0 < q.bytes ∧ q.header.pointer = p ∧ b = .allocation q.bytes q.alignment := by
  constructor
  · intro got
    have hit : p ∈ released qs := by
      apply Classical.byContradiction
      intro miss
      rw [(HeapWrite.alloc_none _ _).mpr miss] at got
      cases got
    obtain ⟨q,mem,pos,rfl⟩ := (HeapWrite.released_iff _ _).mp hit
    exact ⟨q,mem,pos,rfl,Option.some.inj (got.symm.trans (ok.live q mem pos))⟩
  · rintro ⟨q,mem,pos,rfl,rfl⟩
    exact ok.live q mem pos

theorem Safe.apart (ok : Safe qs) : HeapLifetime.Disjoint (alloc qs) := by
  intro p a r b ha hb ne
  obtain ⟨x,mx,px,rfl,rfl⟩ := (ok.owns _ _).mp ha
  obtain ⟨y,my,py,rfl,rfl⟩ := (ok.owns _ _).mp hb
  have separate : Fresh x y := by
    clear ha hb px py
    induction qs with
    | nil => cases mx
    | cons q qs ih =>
      have sep := (List.pairwise_cons.mp ok.2).1
      rcases List.mem_cons.mp mx with rfl|hx <;> rcases List.mem_cons.mp my with rfl|hy
      · exact (ne rfl).elim
      · exact sep _ hy
      · exact fun a b => Or.symm (sep _ hx b a)
      · exact ih ok.tail hx hy
  exact separate px py

theorem Safe.low (ok : Safe qs) (i : Nat) (lt : i < entrySP) : (alloc qs).unowned i :=
  HeapWrite.alloc_unowned _ _ fun q mem pos => .inl (Nat.lt_of_lt_of_le lt (ok.1 q mem pos))

theorem Safe.stack (ok : Safe qs) : HeapStack.Clear (alloc qs) :=
  fun i _ hi => ok.low i (Nat.lt_of_lt_of_le hi (by decide : proofSlot+1096 ≤ entrySP))

theorem Safe.clear (ok : Safe qs) : ReturnCleanup.Clear (alloc qs) :=
  fun i hp => ok.low i (ReportExit.protected_range hp).2

/-- A descriptor is on the stack or is contained in an allocation
whose release occurs later. -/
private def Contains (owner q : Request) :=
  owner.header.pointer ≤ q.slot ∧ q.slot+24 ≤ owner.header.pointer+owner.bytes

private def Supported : List Request → Prop
  | [] => True
  | q::qs => (q.slot+24 ≤ entrySP ∨ ∃ r ∈ qs, Contains r q) ∧ Supported qs

private theorem append_supported (l : Supported xs) (r : Supported ys) :
    Supported (xs ++ ys) := by
  induction xs with
  | nil => exact r
  | cons q qs ih =>
    refine ⟨?_,ih l.2⟩
    rcases l.1 with lo|⟨p,mem,inP⟩
    · exact .inl lo
    · exact .inr ⟨p,List.mem_append_left _ mem,inP⟩

private theorem supported_mem (s : Supported qs) (q : Request) (mem : q ∈ qs) :
    q.slot+24 ≤ entrySP ∨ ∃ r ∈ qs, Contains r q := by
  induction qs with
  | nil => cases mem
  | cons r qs ih =>
    have lift : (q.slot+24 ≤ entrySP ∨ ∃ p ∈ qs, Contains p q) →
        (q.slot+24 ≤ entrySP ∨ ∃ p ∈ r::qs, Contains p q) := by
      rintro (lo|⟨p,mp,hp⟩)
      · exact .inl lo
      · exact .inr ⟨p,.tail _ mp,hp⟩
    apply lift
    rcases List.mem_cons.mp mem with rfl|later
    · exact s.1
    · exact ih s.2 later

private theorem ordered (ok : Safe qs) (s : Supported qs) : qs.Pairwise Before := by
  induction qs with
  | nil => exact .nil
  | cons q qs ih =>
    refine List.pairwise_cons.mpr ⟨?_,ih ok.tail s.2⟩
    intro r mem positive
    rcases supported_mem s.2 r mem with lo|⟨p,mp,inside⟩
    · exact .inr (Nat.le_trans lo (ok.1 _ (.head _) positive))
    · unfold Contains at inside
      have sep := (List.pairwise_cons.mp ok.2).1 p mp positive (by omega)
      unfold ReturnBytes.Apart at sep ⊢
      omega

private theorem family (p : Request) (low : p.slot+24 ≤ entrySP)
    (owned : ∀ q ∈ qs, Contains p q) : Supported (qs ++ [p]) := by
  induction qs with
  | nil => exact ⟨.inl low,trivial⟩
  | cons q qs ih =>
    exact ⟨.inr ⟨p,List.mem_append_right _ (.head _),owned q (.head _)⟩,
      ih (fun r mem => owned r (.tail _ mem))⟩

private theorem supported_items (items : List Item)
    (bounded : ∀ x ∈ items, (task x).field.offset+24 ≤ 1096) :
    Supported (HeapPlan.requests (base proofSlot) items) := by
  induction items with
  | nil => trivial
  | cons x xs ih =>
    refine append_supported (xs := fields (base proofSlot) x)
      (ys := HeapPlan.requests (base proofSlot) xs) ?_ (ih fun y mem => bounded y (.tail _ mem))
    have edge : proofSlot+1096 ≤ entrySP := by decide
    have endOfField := bounded x (.head _)
    cases x with
    | vector f h =>
      change f.offset+24 ≤ 1096 at endOfField
      exact ⟨.inl (by change proofSlot+f.offset+24 ≤ entrySP; omega),trivial⟩
    | rounds p parts =>
      rw [fields]
      apply family _ (by change proofSlot+192+24 ≤ entrySP; decide)
      intro q mem
      obtain ⟨_,row,which⟩ := List.mem_flatten.mp mem
      obtain ⟨j,rfl⟩ := List.mem_ofFn.mp row
      simp only [children,List.mem_cons,List.not_mem_nil,or_false] at which
      rcases which with rfl|rfl <;>
        simp only [Contains,atField,base,outer,groups,siblings,Request.bytes] <;> omega

/-- The compiled schedule places both child Vec releases of each
FriRound before the parent slice. Stack slots need no parent. -/
theorem order {a d} (ok : Safe (HeapBridge.dst a d)) :
    (HeapBridge.dst a d).Pairwise Before := by
  apply ordered ok
  apply supported_items
  intro x mem
  have t : task x ∈ DecodedRecipe.proof ++ DecodedRecipe.plans := by
    rw [← HeapBuild.program a d]
    exact List.mem_map.mpr ⟨_,mem,rfl⟩
  exact (of_decide_eq_true (List.all_eq_true.mp DecodedRecipe.covered.2.2.2 _ t)).2.1

theorem Fresh.symm {q r : Request} (h : Fresh q r) : Fresh r q :=
  fun a b => Or.symm (h b a)

theorem Safe.perm (ok : Safe xs) (permutation : xs.Perm ys) : Safe ys :=
  ⟨fun q mem => ok.1 q (permutation.mem_iff.mpr mem),
    (permutation.pairwise_iff Fresh.symm).mp ok.2⟩

private theorem same_owners {h k : Owners}
    (eq : ∀ p b, h.live p = some b ↔ k.live p = some b) : h = k := by
  suffices h.live = k.live by
    cases h; cases k
    exact Owners.mk.injEq .. |>.mpr this
  funext p
  cases a : h.live p with
  | some r => exact ((eq p r).mp a).symm
  | none =>
    cases b : k.live p with
    | none => rfl
    | some r => exact a.symm.trans ((eq p r).mpr b)

/-- Allocation order may differ from the order of destruction. -/
theorem Safe.alloc_perm (ok : Safe xs) (permutation : xs.Perm ys) : alloc xs = alloc ys := by
  apply same_owners
  intro p b
  rw [ok.owns,(ok.perm permutation).owns]
  simp only [permutation.mem_iff]

/-- Adding new allocations leaves every prior grant intact. -/
theorem Safe.extend (ok : Safe (xs ++ ys)) :
    SingleHeap.Sub (alloc xs) (alloc (xs ++ ys)) := by
  intro p b live
  obtain ⟨q,mem,rest⟩ := (ok.left.owns _ _).mp live
  exact (ok.owns p b).mpr ⟨q,List.mem_append_left _ mem,rest⟩

theorem Safe.unused (ok : Safe (xs ++ ys)) (q : Request) (mem : q ∈ ys)
    (pos : 0 < q.bytes) : (alloc xs).live q.header.pointer = none := by
  apply (HeapWrite.alloc_none _ _).mpr
  intro hit
  obtain ⟨r,hr,positive,eq⟩ := (HeapWrite.released_iff _ _).mp hit
  exact (ok.cross r hr q mem).ne positive pos eq

/-- After retiring the first part of a table, the complement is exactly
the surviving table. All bytes of every survivor are unchanged. -/
theorem Safe.retired (ok : Safe (xs ++ ys)) {m : Memory} {t : DecodedHeap.State}
    (done : retire (alloc (xs ++ ys),m) xs = some t) :
    t.1 = alloc ys ∧
    ∀ q ∈ ys, ∀ i, i < q.bytes → t.2 (q.header.pointer+i) = m (q.header.pointer+i) := by
  constructor
  · apply same_owners
    intro p b
    rw [DecodedHeap.remaining _ _ _ done]
    change (if p ∈ released xs then none else (alloc (xs ++ ys)).live p) = some b ↔ _
    constructor
    · intro live
      split at live
      · cases live
      · rename_i absent
        obtain ⟨q,mem,pos,rfl,eq⟩ := (ok.owns _ _).mp live
        rcases List.mem_append.mp mem with earlier|later
        · exact (absent (HeapWrite.released_mem _ _ earlier pos)).elim
        · exact (ok.right.owns _ _).mpr ⟨q,later,pos,rfl,eq⟩
    · intro live
      obtain ⟨q,mem,pos,rfl,eq⟩ := (ok.right.owns _ _).mp live
      have missed := (HeapWrite.alloc_none _ _).mp (ok.unused q mem pos)
      simp only [missed,↓reduceIte]
      exact (ok.owns _ _).mpr ⟨q,List.mem_append_right _ mem,pos,rfl,eq⟩
  · intro q mem i hi
    exact HeapWrite.retire_frame _ _ _ done _ q.bytes
      (fun x hx pos => ok.cross x hx q mem pos (by omega)) i hi

/-- Insert one successful grant in the table. -/
def insert (h : Owners) (q : Request) :=
  if q.bytes = 0 then h
  else SingleHeap.restrictAt h q.header.pointer (.allocation q.bytes q.alignment)

theorem Safe.insert_eq {q : Request} (ok : Safe (qs ++ [q])) :
    insert (alloc qs) q = alloc (qs ++ [q]) := by
  rw [ok.alloc_perm (ys := [q] ++ qs) List.perm_append_comm]
  simp only [List.singleton_append,insert,alloc,SingleHeap.restrictAt]

/-- Each nonempty request describes a proposed backing allocation.
The allocator's response and the address in the request are inputs. -/
abbrev Response := Request → Bool

def Accept (g : Response) (prior : List Request) (q : Request) :=
  0 < q.bytes → g q = true ∧ entrySP ≤ q.header.pointer ∧ ∀ r ∈ prior, Fresh r q

def Admitted (g : Response) (qs : List Request) :=
  Safe qs ∧ ∀ q ∈ qs, 0 < q.bytes → g q = true

instance (g : Response) (prior : List Request) (q : Request) : Decidable (Accept g prior q) := by
  unfold Accept
  infer_instance

variable {g : Response}

theorem Admitted.left (ok : Admitted g (xs ++ ys)) : Admitted g xs :=
  ⟨ok.1.left,fun q mem => ok.2 q (List.mem_append_left _ mem)⟩

theorem Admitted.last {q : Request} (ok : Admitted g (qs ++ [q])) : Accept g qs q := by
  intro pos
  have mem : q ∈ qs ++ [q] := List.mem_append_right _ (.head _)
  exact ⟨ok.2 _ mem pos,ok.1.1 _ mem pos,fun r hr => ok.1.cross r hr q (.head _)⟩

theorem Admitted.add {q : Request} (ok : Admitted g qs) (step : Accept g qs q) :
    Admitted g (qs ++ [q]) := by
  refine ⟨⟨?_,List.pairwise_append.mpr ⟨ok.1.2,by simp,?_⟩⟩,?_⟩
  · intro r mem pos
    rcases List.mem_append.mp mem with prior|last
    · exact ok.1.1 r prior pos
    · obtain rfl := List.mem_singleton.mp last
      exact (step pos).2.1
  · intro x hx y hy
    obtain rfl := List.mem_singleton.mp hy
    exact fun first second => (step second).2.2 x hx first second
  · intro r mem pos
    rcases List.mem_append.mp mem with prior|last
    · exact ok.2 r prior pos
    · obtain rfl := List.mem_singleton.mp last
      exact (step pos).1

inductive Outcome where
  | ready (h : Owners)
  | stopped (h : Owners) (failed : Request)

/-- Replay the retention requests in construction order. A refusal
exposes the table at the failure site, before unwinding the prefix. -/
def issue (g : Response) (prior : List Request) (h : Owners) : List Request → Outcome
  | [] => .ready h
  | q::tail =>
    if Accept g prior q then issue g (prior ++ [q]) (insert h q) tail
    else .stopped h q

def run (g : Response) (qs : List Request) := issue g [] (alloc []) qs

theorem evolution (g : Response) (prior rest : List Request) (ok : Admitted g prior) :
    (Admitted g (prior ++ rest) ∧
      issue g prior (alloc prior) rest = .ready (alloc (prior ++ rest))) ∨
    ∃ xs q tail, rest = xs ++ q::tail ∧ Admitted g (prior ++ xs) ∧
      ¬ Accept g (prior ++ xs) q ∧
      issue g prior (alloc prior) rest = .stopped (alloc (prior ++ xs)) q := by
  induction rest generalizing prior with
  | nil => exact .inl (by simpa only [List.append_nil,issue,and_true] using ok)
  | cons q rest ih =>
    rw [issue]
    split
    · rename_i yes
      have added := ok.add yes
      rw [added.1.insert_eq]
      rcases ih _ added with done | ⟨xs,r,tail,eq,props⟩
      · left
        simpa only [List.append_assoc,List.singleton_append] using done
      · refine .inr ⟨q::xs,r,tail,by rw [eq]; rfl,?_⟩
        simpa only [List.append_assoc,List.singleton_append] using props
    · rename_i no
      exact .inr ⟨[],q,rest,rfl,by simpa only [List.append_nil] using ok,
        by simpa only [List.append_nil] using no,by rw [List.append_nil]⟩

private theorem start (g : Response) : Admitted g [] := by simp [Admitted,Safe]

theorem complete (g : Response) (qs : List Request) :
    (Admitted g qs ∧ run g qs = .ready (alloc qs)) ∨
    ∃ xs q tail, qs = xs ++ q::tail ∧ Admitted g xs ∧ ¬ Accept g xs q ∧
      run g qs = .stopped (alloc xs) q := by
  simpa only [run,List.nil_append] using evolution g [] qs (start g)

theorem ready_iff (g : Response) (qs : List Request) (h : Owners) :
    run g qs = .ready h ↔ Admitted g qs ∧ h = alloc qs := by
  rcases complete g qs with ⟨ok,result⟩|⟨xs,q,tail,rfl,_,fail,result⟩
  · rw [result,Outcome.ready.injEq,eq_comm]
    exact ⟨fun eq => ⟨ok,eq⟩,fun pair => pair.2⟩
  · rw [result]
    constructor
    · intro bad; cases bad
    · rintro ⟨all,_⟩
      have first : Admitted g ((xs ++ [q]) ++ tail) := by
        simpa only [List.append_assoc,List.singleton_append] using all
      exact (fail first.left.last).elim

/-- A producer can grant the rounds slice first. A permutation to
destruction order preserves its allocation and the whole live table. -/
theorem issued {h : Owners} (ok : run g xs = .ready h) (perm : xs.Perm ys) :
    Safe ys ∧ h = alloc ys := by
  obtain ⟨admitted,eq⟩ := (ready_iff _ _ _).mp ok
  exact ⟨admitted.1.perm perm,eq.trans (admitted.1.alloc_perm perm)⟩

end Fastpq.Security.HeapGrants
