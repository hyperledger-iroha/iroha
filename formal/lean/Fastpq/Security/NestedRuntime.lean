import Fastpq.Security.NativeAdmission

/-! Serial nested callbacks for the q77 rounds vector. The two child
vectors execute on the same counters as the parent. A round is pushed
only after both child visits and the final field check. The child
walks charge their temporary allocations. The release list tracks the
typed backings transferred to the parent. It excludes span buffers
and the child decoder’s own partial output. Leaf decoder outcomes and allocator decisions are inputs,
indexed by their sites in the existing resource trace. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriGroup {
-- Rust: crates/norito/src/core.rs::fn plan(&self)
-- Rust: crates/norito/src/core.rs::fn read_sequence_source(
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core.rs::fn visit_sequence_plan<
-- Rust: crates/norito/src/core.rs::fn decode_canonical_value<
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>

namespace Fastpq.Security.NestedRuntime
open Fastpq.Security.Runtime Fastpq.Security.Runtime.Vec NativeAdmission
noncomputable section
set_option maxHeartbeats 900000

variable {α : Type} (read : Visits α) (alloc : Allocator) (ids : List Address)

abbrev Pair := NoritoScope.Vector × NoritoScope.Vector
abbrev Job (α : Type) := Pair × Option α
abbrev Owned (α : Type) := Pair × α

def schedule (span : Nat) (p : Pair) := vector span p.1 ++ vector span p.2

def actions (span : Nat) (js : List (Job α)) :=
  (js.map Prod.fst).flatMap (schedule span)

def complete (js : List (Job α)) := (js.map Prod.snd).all Option.isSome

theorem append (s : Store) (i : Nat) (xs ys : List Action) :
    walk read alloc i ids s (xs ++ ys) =
      let r := walk read alloc i ids s xs
      if r.1 then walk read alloc (i+xs.length) ids r.2 ys else r := by
  induction xs generalizing i s with
  | nil => simp [walk]
  | cons x xs ih =>
    rw [List.cons_append,walk,walk]
    cases advance read alloc i ids s x with
    | mk ok after => cases ok <;> simp [ih,Nat.add_assoc,Nat.add_comm 1]

inductive Stage where
  | groups | siblings | canonical | growth
  deriving DecidableEq

def children (span i : Nat) (s : Store) (p : Pair) : Option Stage × Store :=
  let gs := vector span p.1
  let g := walk read alloc i ids s gs
  if g.1 then
    let b := walk read alloc (i+gs.length) ids g.2 (vector span p.2)
    if b.1 then (none,b.2) else (some .siblings,b.2)
  else (some .groups,g.2)

theorem children_exact (span i : Nat) (s : Store) (p : Pair) :
    walk read alloc i ids s (schedule span p) =
      let r := children read alloc ids span i s p
      (r.1.isNone,r.2) := by
  rw [schedule,append,children]
  cases walk read alloc i ids s (vector span p.1) with
  | mk ok next =>
    cases ok
    · rfl
    · simp only [↓reduceIte]
      cases walk read alloc (i+(vector span p.1).length) ids next (vector span p.2) with
      | mk last out => cases last <;> rfl

def release (v : NoritoScope.Vector) :=
  Storage.deallocate (capacity v.widths.length v.storage) v.storage

def both (p : Pair) := [release p.1,release p.2]

/-- A failed sibling has not handed over a vector. The group vector
is already owned by the partly decoded round. A trailing field check
can reject after both vectors have been built. -/
def pending (stage : Stage) (p : Pair) : List Nat :=
  match stage with
  | .groups => []
  | .siblings => [release p.1]
  | .canonical | .growth => both p

structure Report (α : Type) where
  stage : Option Stage
  after : Store
  moved : List (Option (Owned α))
  dropped : List (Option (Owned α))
  released : List Nat

def Report.result (r : Report α) := (r.stage.isNone,r.after)

def abort (cap stride : Nat) (stage : Stage) (s : Store) (p : Pair)
    (buf : Storage.Buffer (Owned α)) : Report α :=
  let dropped := Storage.slice buf
  ⟨some stage,s,[],dropped,pending stage p ++
    (dropped.filterMap id).flatMap (fun v => both v.1) ++ [Storage.deallocate cap stride]⟩

def visit (span cap stride : Nat) :
    List (Job α) → Nat → Store → Storage.Buffer (Owned α) → Report α
  | [], _, s, buf => ⟨none,s,Storage.slice buf,[],[]⟩
  | (p,answer) :: js, i, s, buf =>
    let r := children read alloc ids span i s p
    match r.1 with
    | some stage => abort cap stride stage r.2 p buf
    | none =>
      match answer with
      | none => abort cap stride .canonical r.2 p buf
      | some x =>
        match Storage.push cap buf (p,x) with
        | none => abort cap stride .growth r.2 p buf
        | some b => visit span cap stride js (i+(schedule span p).length) r.2 b

theorem visit_iff (span cap stride : Nat) (js : List (Job α)) (i : Nat) (s out : Store)
    (done : List (Owned α)) (room : done.length + js.length ≤ cap) :
    (visit read alloc ids span cap stride js i s (Storage.image done)).result = (true,out) ↔
      walk read alloc i ids s (actions span js) = (true,out) ∧ complete js = true := by
  induction js generalizing i s done with
  | nil => simp [visit,Report.result,actions,complete,walk]
  | cons j js ih =>
    obtain ⟨p,answer⟩ := j
    have act : actions span ((p,answer) :: js) = schedule span p ++ actions span js := rfl
    have all : complete ((p,answer) :: js) = (answer.isSome && complete js) := rfl
    rw [visit.eq_def,act,all,append,children_exact]
    dsimp only
    simp only [List.length_cons] at room
    cases children read alloc ids span i s p with
    | mk status after =>
      cases status with
      | some stage => simp [Report.result,abort]
      | none =>
        cases answer with
        | none => simp [Report.result,abort]
        | some x =>
          have step := Storage.push_exact cap done (p,x) (by omega)
          simp only [step,Option.isNone_none,Option.isSome_some,↓reduceIte,Bool.true_and]
          exact ih _ _ _ (by simp; omega)

def pair (l : NoritoScope.Layout) (r : ProofArrays.FriRound) : Pair :=
  (NoritoScope.vector NoritoProof.group r.groups l.group 4 6,
   NoritoScope.vector NoritoProof.digest r.siblings l.digest 4 5)

def jobs (i : Nat) (l : NoritoScope.Layout) (rs : List ProofArrays.FriRound) : List (Job α) :=
  (rs.map (pair l)).zip (fields read i rs.length)

theorem jobs_exact (i : Nat) (l : NoritoScope.Layout) (rs : List ProofArrays.FriRound) :
    (jobs read i l rs).length = rs.length ∧
    actions l.span (jobs read i l rs) =
      (rs.flatMap (NoritoScope.roundPlan l)).flatMap (vector l.span) ∧
    complete (jobs read i l rs) = completes read i (.storage rs.length l.round) := by
  have len : (rs.map (pair l)).length = (fields read i rs.length).length := by
    simp [fields]
  refine ⟨by simp [jobs,List.length_zip,fields],?_,?_⟩
  · rw [actions,jobs,List.map_fst_zip (Nat.le_of_eq len),List.flatMap_map,List.flatMap_assoc]
    simp [schedule,pair,NoritoScope.roundPlan]
  · rw [complete,jobs,List.map_snd_zip (Nat.le_of_eq len.symm)]
    rfl

/-- The destination reservation is before every round callback.
The terminal vector is reached only after all rounds return. -/
def middle (i : Nat) (s : Store) (l : NoritoScope.Layout)
    (rs : List ProofArrays.FriRound) (last : List Action) : Bool × Store :=
  let n := rs.length
  let r := step (alloc i) ids s (.storage n l.round)
  if r.1 then
    let js := jobs read i l rs
    let v := visit read alloc ids l.span (capacity n l.round) l.round js (i+1)
      r.2 (Storage.image [])
    if v.result.1 then
      walk read alloc (i+1+(actions l.span js).length) ids v.result.2 last
    else v.result
  else r

private theorem then_iff (r : Bool × Store) (k : Store → Bool × Store) (out : Store) :
    (if r.1 then k r.2 else r) = (true,out) ↔
      ∃ m, r = (true,m) ∧ k m = (true,out) := by
  obtain ⟨b,s⟩ := r
  cases b <;> simp

theorem middle_iff (i : Nat) (s out : Store) (l : NoritoScope.Layout)
    (rs : List ProofArrays.FriRound) (last : List Action) :
    middle read alloc ids i s l rs last = (true,out) ↔
      walk read alloc i ids s (.storage rs.length l.round ::
        ((rs.flatMap (NoritoScope.roundPlan l)).flatMap (vector l.span) ++ last)) = (true,out) := by
  obtain ⟨len,act,all⟩ := jobs_exact read i l rs
  rw [middle,walk,advance_eq,← act]
  dsimp only
  cases eq : step (alloc i) ids s (.storage rs.length l.round) with
  | mk ok next =>
    cases ok with
    | false => simp
    | true =>
      have bound : rs.length < 2^64 := by
        apply Classical.byContradiction
        intro h
        simp [step,representable,h] at eq
      have room : ([] : List (Owned α)).length + (jobs read i l rs).length ≤
          capacity rs.length l.round := by
        rw [List.length_nil,Nat.zero_add,len]
        by_cases empty : rs.length = 0
        · simp [empty]
        · have := no_regrowth _ l.round bound (rs.length-1) (by omega)
          omega
      let js := jobs read i l rs
      let v := visit read alloc ids l.span (capacity rs.length l.round) l.round js (i+1)
        next (Storage.image [])
      let k := fun s => walk read alloc (i+1+(actions l.span js).length) ids s last
      have nested (m : Store) : v.result = (true,m) ↔
          walk read alloc (i+1) ids next (actions l.span js) = (true,m) ∧
          completes read i (.storage rs.length l.round) = true := by
        rw [← all]
        exact visit_iff _ _ _ _ _ _ _ _ _ _ _ room
      simp only [↓reduceIte,Bool.true_and]
      rw [then_iff v.result k out]
      simp only [nested]
      cases h : completes read i (.storage rs.length l.round)
      · simp
      · simp only [↓reduceIte,and_true,append]
        exact (then_iff _ k _).symm

def front (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) : List Action :=
  let v := NoritoScope.vector NoritoProof.friRound d.rounds l.round 2 3
  let n := d.rounds.length
  [.check { NoritoScope.zero with field := (NoritoProof.payload.put d).length, depth := 1 }] ++
    ([NoritoScope.vector NoritoProof.digest d.friRoots l.digest 2 3,
      NoritoScope.fixed 301 32 l.fp 4, NoritoScope.fixed 301 32 l.fp 4,
      NoritoScope.fixed 2 32 l.fp 4, NoritoScope.vector NoritoProof.row d.rows l.row 2 4,
      NoritoScope.vector NoritoProof.quotient d.quotients l.pair 2 4,
      NoritoScope.vector NoritoProof.digest d.rowSiblings l.digest 2 3,
      NoritoScope.vector NoritoProof.digest d.pairSiblings l.digest 2 3].flatMap (vector l.span)) ++
    [.check ⟨n,0,n,0,v.peak⟩,.check (NoritoScope.reserve n),.storage n l.span] ++
    v.widths.map (fun w => .check (NoritoScope.reserve w))

def terminal (l : NoritoScope.Layout) := vector l.span (NoritoScope.fixed 128 32 l.fp 3)

theorem requests_eq (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) :
    requests l d = front l d ++ (.storage d.rounds.length l.round ::
      ((d.rounds.flatMap (NoritoScope.roundPlan l)).flatMap (vector l.span) ++ terminal l)) := by
  simp only [requests,NoritoScope.plan,List.flatMap_append,List.flatMap_cons,List.flatMap_nil,
    front,terminal,List.append_nil,List.append_assoc,List.cons_append,List.nil_append]
  simp only [vector,NoritoScope.vector,List.length_map,List.append_assoc,List.cons_append,
    List.nil_append]

def decode (s : Store) (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) : Bool × Store :=
  let r := walk read alloc 0 ids s (front l d)
  if r.1 then middle read alloc ids (front l d).length r.2 l d.rounds (terminal l)
  else r

theorem decode_iff (s out : Store) (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) :
    decode read alloc ids s l d = (true,out) ↔
      walk read alloc 0 ids s (requests l d) = (true,out) := by
  rw [decode,requests_eq,append]
  cases walk read alloc 0 ids s (front l d) with
  | mk ok after =>
    cases ok <;> simp [middle_iff]

def reserve (t : Thread) (n allocation start : Nat)
    (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) : Bool × Thread :=
  let t' := enterDecode t n allocation
  let r := decode read alloc (layers t'.scope.head start) t'.store l d
  (r.1,restore t.scope { t' with store := r.2 })

theorem reserve_iff (t : Thread) (n allocation start : Nat)
    (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) :
    (reserve read alloc t n allocation start l d).1 = true ↔
    (NativeAdmission.reserve read alloc t n allocation start (requests l d)).1 = true := by
  have yes (r : Bool × Store) : r.1 = true ↔ ∃ out, r = (true,out) := by cases r; simp
  dsimp only [reserve,NativeAdmission.reserve]
  rw [yes,yes]
  simp only [decode_iff]

/-- Each completed round contributes one owned value in its input position. -/
def owners (js : List (Job α)) : List (Owned α) :=
  js.filterMap fun (p,a) => a.map (fun x => (p,x))

theorem owner_count (js : List (Job α)) (ok : complete js = true) :
    (owners js).length = js.length := by
  induction js with
  | nil => rfl
  | cons j js ih =>
    obtain ⟨p,a⟩ := j
    cases a with
    | none => simp [complete] at ok
    | some x =>
      have h : complete js = true := by simpa [complete] using ok
      rw [show owners ((p,some x) :: js) = (p,x) :: owners js from rfl]
      simp [ih h]

/-- First child refusal, or both children succeeded but the round did
not pass its final field check. No later callback contributes a charge. -/
def Stops (span i : Nat) (s after : Store) (j : Job α) (stage : Stage) : Prop :=
  let gs := vector span j.1.1
  let bs := vector span j.1.2
  (stage = .groups ∧ walk read alloc i ids s gs = (false,after)) ∨
  ∃ m, walk read alloc i ids s gs = (true,m) ∧
    ((stage = .siblings ∧ walk read alloc (i+gs.length) ids m bs = (false,after)) ∨
     (stage = .canonical ∧ walk read alloc (i+gs.length) ids m bs = (true,after) ∧ j.2 = none))

private theorem stopped (span i : Nat) (s after : Store) (j : Job α) (stage : Stage)
    (bad : children read alloc ids span i s j.1 = (some stage,after) ∨
      (children read alloc ids span i s j.1 = (none,after) ∧ stage = .canonical ∧ j.2 = none)) :
    Stops read alloc ids span i s after j stage := by
  unfold Stops
  dsimp only
  cases h : walk read alloc i ids s (vector span j.1.1) with
  | mk ok next =>
    cases ok with
    | false =>
      simp [children,h] at bad
      exact Or.inl ⟨bad.1.symm,by rw [bad.2]⟩
    | true =>
      refine Or.inr ⟨next,rfl,?_⟩
      cases k : walk read alloc (i+(vector span j.1.1).length) ids next (vector span j.1.2) with
      | mk success last =>
        cases success <;> simp [children,h,k] at bad ⊢ <;> grind

/-- Decomposition of any failure, including a refusal deep inside the
second child. The earlier rounds completed. The failing callback sees
their exact post-state and the remaining rounds never run. -/
theorem failure (span cap stride : Nat) (js : List (Job α)) (i : Nat) (s : Store)
    (done : List (Owned α)) (room : done.length + js.length ≤ cap) (stage : Stage)
    (bad : (visit read alloc ids span cap stride js i s (Storage.image done)).stage = some stage) :
    ∃ pre j tail m after, js = pre ++ j :: tail ∧ complete pre = true ∧
      walk read alloc i ids s (actions span pre) = (true,m) ∧
      Stops read alloc ids span (i+(actions span pre).length) m after j stage ∧
      visit read alloc ids span cap stride js i s (Storage.image done) =
        abort cap stride stage after j.1 (Storage.image (done ++ owners pre)) := by
  induction js generalizing i s done with
  | nil => simp [visit] at bad
  | cons j js ih =>
    obtain ⟨p,answer⟩ := j
    rw [visit.eq_def] at bad ⊢
    dsimp only at bad ⊢
    simp only [List.length_cons] at room
    cases h : children read alloc ids span i s p with
    | mk status after =>
      rw [h] at bad
      cases status with
      | some stage' =>
        have eq : stage' = stage := Option.some.inj bad
        subst stage'
        refine ⟨[],(p,answer),js,s,after,rfl,rfl,rfl,?_,?_⟩
        · exact stopped _ _ _ span i _ _ (p,answer) stage (Or.inl h)
        · simp [owners]
      | none =>
        cases answer with
        | none =>
          have eq : Stage.canonical = stage := Option.some.inj bad
          subst stage
          refine ⟨[],(p,none),js,s,after,rfl,rfl,rfl,?_,?_⟩
          · exact stopped _ _ _ span i _ _ (p,none) _ (Or.inr ⟨h,rfl,rfl⟩)
          · simp [owners]
        | some x =>
          have step := Storage.push_exact cap done (p,x) (by omega)
          simp only [step] at bad ⊢
          obtain ⟨pre,j,tail,m,last,eq,all,paid,failed,clean⟩ :=
            ih _ _ _ (by simp; omega) bad
          refine ⟨(p,some x) :: pre,j,tail,m,last,by rw [eq]; rfl,all,?_,?_,?_⟩
          · change walk read alloc i ids s (schedule span p ++ actions span pre) = _
            rw [append,children_exact,h]
            exact paid
          · change Stops _ _ _ _ (i+(schedule span p ++ actions span pre).length) _ _ _ _
            rw [List.length_append,← Nat.add_assoc]
            exact failed
          · rw [clean,show owners ((p,some x) :: pre) = (p,x) :: owners pre from rfl]
            simp

theorem cleanup (cap stride : Nat) (stage : Stage) (s : Store) (p : Pair)
    (done : List (Owned α)) :
    let r := abort cap stride stage s p (Storage.image done)
    r.after = s ∧ r.moved = [] ∧ r.dropped = done.map some ∧
      r.released = pending stage p ++ done.flatMap (fun v => both v.1) ++ [cap*stride] := by
  simp [abort,Storage.slice_exact,Storage.release_exact,List.filterMap_map]

/-- Specialization to the actual rounds reservation. There is no
extra capacity premise. The allocator's success gives room for every
push. On refusal even the terminal vector remains unvisited. -/
theorem parent_failure (i : Nat) (s post : Store) (l : NoritoScope.Layout)
    (rs : List ProofArrays.FriRound) (stage : Stage)
    (reserved : step (alloc i) ids s (.storage rs.length l.round) = (true,post)) :
    let cap := capacity rs.length l.round
    let js := jobs read i l rs
    let v := visit read alloc ids l.span cap l.round js (i+1) post (Storage.image [])
    v.stage = some stage →
    ∃ pre j tail m, js = pre ++ j :: tail ∧ complete pre = true ∧
      walk read alloc (i+1) ids post (actions l.span pre) = (true,m) ∧
      Stops read alloc ids l.span (i+1+(actions l.span pre).length) m v.after j stage ∧
      middle read alloc ids i s l rs (terminal l) = (false,v.after) ∧
      v.moved = [] ∧ v.dropped = (owners pre).map some ∧
      v.released = pending stage j.1 ++
        (owners pre).flatMap (fun x => both x.1) ++ [cap*l.round] := by
  intro cap js v bad
  have bound : rs.length < 2^64 := by
    apply Classical.byContradiction
    intro h
    simp [step,representable,h] at reserved
  have room : ([] : List (Owned α)).length + js.length ≤ cap := by
    rw [List.length_nil,Nat.zero_add,show js.length = rs.length from (jobs_exact read i l rs).1]
    by_cases empty : rs.length = 0
    · simp [empty]
    · have := no_regrowth _ l.round bound (rs.length-1) (by omega)
      unfold cap
      omega
  obtain ⟨pre,j,tail,m,after,eq,all,paid,failed,abortEq⟩ :=
    failure read alloc ids l.span cap l.round js (i+1) post [] room stage bad
  have stopped : middle read alloc ids i s l rs (terminal l) = (false,v.after) := by
    unfold middle
    dsimp only
    rw [reserved]
    simp only [↓reduceIte]
    change (if v.result.1 then _ else v.result) = _
    simp [Report.result,bad]
  refine ⟨pre,j,tail,m,eq,all,paid,?_,stopped,?_⟩
  · change v = _ at abortEq
    rw [abortEq]
    exact failed
  · change v = _ at abortEq
    rw [abortEq,List.nil_append]
    exact (cleanup cap l.round stage after j.1 (owners pre)).2

/-- A completed parent contains precisely the successful child pairs in
input order. Their backing allocations move with their slots. -/
theorem success (span cap stride : Nat) (js : List (Job α)) (i : Nat) (s out : Store)
    (done : List (Owned α)) (room : done.length + js.length ≤ cap)
    (paid : walk read alloc i ids s (actions span js) = (true,out))
    (ok : complete js = true) :
    visit read alloc ids span cap stride js i s (Storage.image done) =
      ⟨none,out,(done ++ owners js).map some,[],[]⟩ := by
  induction js generalizing i s done with
  | nil =>
    have eq : s = out := congrArg Prod.snd paid
    simp [visit,eq,owners,Storage.slice_exact]
  | cons j js ih =>
    obtain ⟨p,a⟩ := j
    cases a with
    | none => simp [complete] at ok
    | some x =>
      change walk read alloc i ids s (schedule span p ++ actions span js) = _ at paid
      rw [append,children_exact] at paid
      rw [visit.eq_def]
      dsimp only
      cases h : children read alloc ids span i s p with
      | mk status after =>
        rw [h] at paid
        cases status with
        | some => simp at paid
        | none =>
          simp only [List.length_cons] at room
          have pushed := Storage.push_exact cap done (p,x) (by omega)
          simp only [pushed]
          rw [ih _ after (done ++ [(p,x)]) (by simp; omega) paid ok,
            show owners ((p,some x) :: js) = (p,x) :: owners js from rfl]
          simp

/-- The active scope is restored even on a failed child. -/
theorem restored (t : Thread) (n allocation start : Nat)
    (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) :
    (reserve read alloc t n allocation start l d).2.scope = t.scope := rfl

/-- Byte-level acceptance for the nested resource walk. -/
theorem admission (t : Thread) (l : NoritoScope.Layout) (archive start : Nat)
    (metered : Bool) (s : NoritoScope.Submission) (d : ProofArrays.DeepProof) :
    (s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
      NoritoProof.limits s.policy.proof d = true) ∧
      s.bytes.length - 40 ≤ archive ∧
      (reserve read alloc t s.bytes.length s.policy.allocation start l d).1 = true ↔
    NoritoScope.decode (environment t l archive metered) s = some d ∧
      available alloc 0 (requests l d) = true ∧ finished read 0 (requests l d) = true := by
  rw [reserve_iff,NativeAdmission.reserve_iff]
  have spec := Vec.admission alloc t l archive start metered s d
  constructor
  · rintro ⟨wire,bound,walked,done⟩
    obtain ⟨decoded,mem⟩ := spec.mp ⟨wire,bound,walked⟩
    exact ⟨decoded,mem,done⟩
  · rintro ⟨decoded,mem,done⟩
    obtain ⟨wire,bound,walked⟩ := spec.mpr ⟨decoded,mem⟩
    exact ⟨wire,bound,walked,done⟩

/-- One synthetic round with a single arity-four group and a single sibling.
The parent callback fails its final consumption check at site zero.
A tighter budget stops earlier, inside the sibling. -/
def sample (limit : Nat) : Option (Option Stage × UInt64 × UInt64 × List Nat) :=
  let p : Pair := (NoritoScope.fixed 1 103 496 6,NoritoScope.fixed 1 32 32 5)
  let read : Visits Unit := fun i _ => if i = 0 then none else some ()
  let start : Store := fun _ => cell ⟨1,1024,2,limit,6⟩
  let paid := step (fun _ => true) [0] start (.storage 1 48)
  if paid.1 then
    let r := visit read (fun _ _ => true) [0] 16 (capacity 1 48) 48 [(p,read 0 0)]
      1 paid.2 (Storage.image [])
    some (r.stage,(r.after 0).bytes.used,(r.after 0).elements.used,r.released)
  else none

theorem sibling_refusal : sample 681 = some (some .siblings,681,2,[1984,192]) := by rfl

theorem final_refusal : sample 745 = some (some .canonical,745,2,[1984,128,192]) := by rfl

end
end Fastpq.Security.NestedRuntime
