import Sumeragi.QuorumArithmetic

/-! Local QC formation from verified or locally signed votes in the Core's
per-phase, per-view signer slots. Signatures and aggregate signatures are
opaque identities. The bitmap is represented by its set signer indices. -/
namespace Sumeragi.VotePool

inductive Kind where | prepare | commit
  deriving DecidableEq, Repr

@[ext] structure Fields where
  kind : Kind
  instanceId : Nat
  epoch : Nat
  height : UInt64
  view : UInt64
  value : Sumeragi.Value
  deriving DecidableEq, Repr

structure Vote where
  fields : Fields
  signer : Nat
  sig : Nat
  deriving DecidableEq, Repr

abbrev Pool := Kind → UInt64 → Nat → Option Vote
def empty : Pool := fun _ _ _ => none

/-- Project the Rust BTreeMap of fixed-length vectors. Absent rows and slots
have the same lookup result. Validator indices are unsigned naturals here. -/
def put (n : Nat) (p : Pool) (x : Vote) : Pool := fun k w i =>
  if x.signer < n ∧ k = x.fields.kind ∧ w = x.fields.view ∧ i = x.signer then some x else p k w i

def matching (n : Nat) (p : Pool) (x : Vote) :=
  ((List.range n).filterMap (p x.fields.kind x.fields.view)).filter (fun v => v.fields.value == x.fields.value)

def quorum (n : Nat) := n - (n - 1) / 3

theorem quorumCompiled {n : Nat} (fits : n < 2^64) :
    ArithmeticPrograms.quorum.eval [n] = some (quorum n) := QuorumArithmetic.quorumChecked n fits

private def signerLE (a b : Vote) : Bool := a.signer ≤ b.signer

/-- Matching slots are already visited in increasing index order. The fast
path has exactly the result of sorting, including for arbitrary direct inputs. -/
def sorted (votes : List Vote) := if votes.Pairwise (fun a b => signerLE a b = true) then votes
  else votes.mergeSort signerLE

private theorem sorted_eq (votes : List Vote) : sorted votes = votes.mergeSort signerLE := by
  unfold sorted
  split
  · rename_i ordered
    exact (List.mergeSort_of_pairwise ordered).symm
  · rfl

abbrev Aggregate := List Nat → Option Nat

/-- Only the actual shares of this burst, sorted by the contributing keys'
committee indices, need to aggregate successfully. -/
def CanAggregate (agg : Aggregate) (vs : List Vote) := ∃ sig, agg ((sorted vs).map Vote.sig) = some sig

private theorem uniqueSigner {vs : List Vote} (unique : (vs.map Vote.signer).Nodup)
    {x y : Vote} (hx : x ∈ vs) (hy : y ∈ vs) (same : x.signer = y.signer) : x = y := by
  induction vs with
  | nil => contradiction
  | cons v vs ih =>
    obtain ⟨absent,tail⟩ := List.nodup_cons.mp unique
    rcases List.mem_cons.mp hx with first | tailX <;> rcases List.mem_cons.mp hy with second | tailY
    · exact first.trans second.symm
    · exact False.elim (absent (List.mem_map.mpr ⟨y,tailY,same.symm.trans (congrArg Vote.signer first)⟩))
    · exact False.elim (absent (List.mem_map.mpr ⟨x,tailX,same.trans (congrArg Vote.signer second)⟩))
    · exact ih tail tailX tailY

theorem sortedPerm {xs ys : List Vote} (perm : xs.Perm ys) (unique : (ys.map Vote.signer).Nodup) :
    sorted xs = sorted ys := by
  have order (vs : List Vote) : (sorted vs).Pairwise (fun a b => signerLE a b = true) := by
    rw [sorted_eq]
    apply List.pairwise_mergeSort
    · intro a b c; simp [signerLE]; omega
    · intro a b; simp [signerLE]; omega
  have kept (vs : List Vote) : (sorted vs).Perm vs := sorted_eq vs ▸ List.mergeSort_perm _ _
  apply List.Perm.eq_of_pairwise (le := fun a b => signerLE a b = true) _ (order xs) (order ys)
    ((kept xs).trans (perm.trans (kept ys).symm))
  intro x y hx hy xy yx
  apply uniqueSigner unique (perm.mem_iff.mp ((kept xs).mem_iff.mp hx)) ((kept ys).mem_iff.mp hy)
  simp [signerLE] at xy yx
  omega

structure QC where
  fields : Fields
  signers : List Nat
  signature : Nat
  deriving DecidableEq, Repr

/-- At the set-index abstraction of a fresh n-bit bitmap, the per-input
duplicate/range tests are precisely distinct signer indices all below n. -/
def Fits (n : Nat) (vs : List Vote) (f : Fields) : Prop :=
  vs.length = quorum n ∧ (vs.map Vote.signer).Nodup ∧ ∀ v ∈ vs, v.fields = f ∧ v.signer < n

private inductive SignedField where | kind | instanceId | epoch | height | view | blockHash | result
private def signedFields : List SignedField := [.kind,.instanceId,.epoch,.height,.view,.blockHash,.result]
private def SignedField.check (a b : Fields) : SignedField → Bool
  | .kind => a.kind == b.kind
  | .instanceId => a.instanceId == b.instanceId
  | .epoch => a.epoch == b.epoch
  | .height => a.height == b.height
  | .view => a.view == b.view
  | .blockHash => a.value.blockHash == b.value.blockHash
  | .result => a.value.result == b.value.result
private def SignedField.rust : SignedField → String
  | .kind => "kind" | .instanceId => "instance" | .epoch => "epoch" | .height => "height"
  | .view => "view" | .blockHash => "block_hash" | .result => "result"

private theorem fieldsEq (a b : Fields) : signedFields.all (SignedField.check a b) = true ↔ a = b := by
  cases a with | mk ak ai ae ah aw av =>
    cases b with | mk bk bi be bh bw bv =>
      cases av; cases bv; simp [signedFields,SignedField.check,Fields.mk.injEq,Sumeragi.Value.mk.injEq]

instance (n : Nat) (vs : List Vote) (f : Fields) : Decidable (Fits n vs f) :=
  decidable_of_iff (vs.length = quorum n ∧ (vs.map Vote.signer).Nodup ∧
    ∀ v ∈ vs, signedFields.all (SignedField.check v.fields f) = true ∧ v.signer < n)
    (by simp only [Fits,fieldsEq])

def formQC (n : Nat) (agg : Aggregate) (vs : List Vote) : Option QC := do
  let first ← vs.head?
  if Fits n vs first.fields then
    let ordered := sorted vs
    let signature ← agg (ordered.map Vote.sig)
    return ⟨first.fields, ordered.map Vote.signer, signature⟩
  else none

def blocked (high : Option UInt64) (x : Vote) :=
  x.fields.kind == .prepare && high.any (· ≥ x.fields.view)

def tryForm (n : Nat) (p : Pool) (high : Option UInt64) (agg : Aggregate) (x : Vote) :=
  let vs := matching n p x
  if blocked high x || vs.length < quorum n then none else formQC n agg (vs.take (quorum n))

structure Site where
  height : UInt64
  view : UInt64
  stage : UInt8
  mine : Option Nat
  proxy : Nat
  high : Option UInt64
  awaiting : Bool := false
  halted : Bool := false

def sameHeight (s : Site) (before : UInt64) := s.height == before && !s.awaiting && !s.halted

def signersInView (n : Nat) (p : Pool) (w : UInt64) (mine : Option Nat) :=
  (List.range n).countP (fun i => some i != mine && ((p .prepare w i).isSome || (p .commit w i).isSome))

def contagion (n : Nat) (p : Pool) (s : Site) (x : Vote) : Bool :=
  x.fields.view == s.view && s.stage < 2 && s.mine != some s.proxy &&
    signersInView n p s.view s.mine > (n - 1) / 3

/-- Stage escalation can reenter the reducer and change the pool or height.
The callback supplies its actual post-state; a changed height ends this call.
The output identifies only the outer formation call, before QC consumption. -/
def insert (n : Nat) (agg : Aggregate) (raiseStage : Pool → Site → Pool × Site)
    (s : Site) (p : Pool) (x : Vote) : Pool × Option QC :=
  if (p x.fields.kind x.fields.view x.signer).isSome then (p, none) else
  let added := put n p x
  if contagion n added s x then
    let (after, site) := raiseStage added s
    (after, if sameHeight site s.height then tryForm n after site.high agg x else none)
  else (added, tryForm n added s.high agg x)

theorem occupied {n agg raiseStage s p x old}
    (held : p x.fields.kind x.fields.view x.signer = some old) :
    insert n agg raiseStage s p x = (p, none) := by simp [insert, held]

def Custody (n : Nat) (p : Pool) (valid : Vote → Prop) : Prop :=
  ∀ k w i v, p k w i = some v →
    v.fields.kind = k ∧ v.fields.view = w ∧ v.signer = i ∧ i < n ∧ valid v

theorem emptyCustody (n : Nat) (valid : Vote → Prop) : Custody n empty valid := by simp [Custody, empty]

theorem putCustody {n p valid x} (prior : Custody n p valid) (verified : valid x) :
    Custody n (put n p x) valid := by
  intro k w i v held
  simp only [put] at held
  split at held
  · rename_i yes
    obtain ⟨bound,rfl,rfl,rfl⟩ := yes
    cases held
    exact ⟨rfl,rfl,rfl,bound,verified⟩
  · exact prior k w i v held

theorem insertCustody {n agg raiseStage s p valid x}
    (prior : Custody n p valid) (verified : valid x)
    (raised : ∀ p s, Custody n p valid → Custody n (raiseStage p s).1 valid) :
    Custody n (insert n agg raiseStage s p x).1 valid := by
  cases full : (p x.fields.kind x.fields.view x.signer).isSome <;>
    cases stage : contagion n (put n p x) s x <;> simp [insert, full, stage]
  all_goals first | exact prior | exact putCustody prior verified | exact raised _ _ (putCustody prior verified)

theorem formExact {n agg vs qc} (formed : formQC n agg vs = some qc) :
    Fits n vs qc.fields ∧ qc.signers = (sorted vs).map Vote.signer ∧
    agg ((sorted vs).map Vote.sig) = some qc.signature := by
  cases head : vs.head? with
  | none => simp [formQC, head] at formed
  | some first =>
    by_cases fit : Fits n vs first.fields
    · cases sig : agg ((sorted vs).map Vote.sig) with
      | none => simp [formQC, head, sig] at formed
      | some a =>
        simp [formQC, head, fit, sig] at formed
        subst qc
        exact ⟨fit,rfl,rfl⟩
    · simp [formQC, head, fit] at formed

private theorem tryFormInputs {n p high agg x qc} (formed : tryForm n p high agg x = some qc) :
    formQC n agg ((matching n p x).take (quorum n)) = some qc := by
  simp only [tryForm] at formed
  split at formed
  · contradiction
  · exact formed

def Exact (n : Nat) (p : Pool) (valid : Vote → Prop) (agg : Aggregate) (x : Vote) (qc : QC) : Prop :=
  let vs := (matching n p x).take (quorum n)
  qc.signers.length = quorum n ∧ qc.signers.Nodup ∧
    qc.signers = (sorted vs).map Vote.signer ∧ agg ((sorted vs).map Vote.sig) = some qc.signature ∧
    ∀ i ∈ qc.signers, ∃ v ∈ vs, p x.fields.kind x.fields.view i = some v ∧ valid v ∧
      v.signer = i ∧ i < n ∧ v.fields = qc.fields ∧ v.fields.kind = x.fields.kind ∧
      v.fields.view = x.fields.view ∧ v.fields.value = x.fields.value

theorem tryFormExact {n p valid high agg x qc} (held : Custody n p valid)
    (formed : tryForm n p high agg x = some qc) : Exact n p valid agg x qc := by
  obtain ⟨⟨len,unique,fields⟩,signers,aggs⟩ := formExact (tryFormInputs formed)
  dsimp only [Exact]
  let vs := (matching n p x).take (quorum n)
  have perm : (sorted vs).Perm vs := sorted_eq vs ▸ List.mergeSort_perm _ _
  refine ⟨by rw [signers, List.length_map, perm.length_eq]; exact len,
    signers ▸ (perm.map Vote.signer).nodup_iff.mpr unique, signers, aggs, ?_⟩
  intro i member
  rw [signers] at member
  obtain ⟨v,inSorted,rfl⟩ := List.mem_map.mp member
  have selected := perm.mem_iff.mp inSorted
  have m := List.mem_of_mem_take selected
  obtain ⟨inSlots,same⟩ := List.mem_filter.mp m
  obtain ⟨j,_,slot⟩ := List.mem_filterMap.mp inSlots
  obtain ⟨kind,view,idx,bound,valid'⟩ := held _ _ _ _ slot
  exact ⟨v, selected, idx ▸ slot, valid', rfl, idx ▸ bound, (fields v selected).1,
    kind,view, beq_iff_eq.mp same⟩

/-- Any certificate returned by this call to pool_insert uses genuine inputs
retained by that call, including after the stage callback. Authentication is
inherited from the pool's verified or local-signer custody. -/
theorem insertExact {n agg raiseStage s p valid x qc} (prior : Custody n p valid) (verified : valid x)
    (raised : ∀ p s, Custody n p valid → Custody n (raiseStage p s).1 valid)
    (formed : (insert n agg raiseStage s p x).2 = some qc) :
    Exact n (insert n agg raiseStage s p x).1 valid agg x qc := by
  have after := insertCustody (agg := agg) (s := s) prior verified raised
  cases full : (p x.fields.kind x.fields.view x.signer).isSome <;>
    cases stage : contagion n (put n p x) s x <;> simp [insert,full,stage] at formed after ⊢
  · exact tryFormExact after formed
  · exact tryFormExact after formed.2

/-- At one authenticated instance, epoch and current height, the certificate
also agrees with the triggering vote when truncation omits that signer. -/
theorem Exact.triggerFields {n p valid agg x qc} (formed : Exact n p valid agg x qc) (members : 0 < n)
    (domain : ∀ v, valid v → v.fields.instanceId = x.fields.instanceId ∧
      v.fields.epoch = x.fields.epoch ∧ v.fields.height = x.fields.height) : qc.fields = x.fields := by
  obtain ⟨size,_,_,_,coverage⟩ := formed
  have positive : 0 < quorum n := by unfold quorum; omega
  obtain ⟨i,selected⟩ := List.exists_mem_of_length_pos (size ▸ positive)
  obtain ⟨v,_,_,original,_,_,fields,k,w,value⟩ := coverage i selected
  obtain ⟨inst,e,h⟩ := domain v original
  rw [← fields]
  exact Fields.ext k inst e h w value

private theorem filterMapAway (read : Nat → Option Vote) (x : Vote) (js : List Nat)
    (miss : x.signer ∉ js) :
    js.filterMap (fun i => if i = x.signer then some x else read i) = js.filterMap read := by
  induction js with
  | nil => rfl
  | cons j js ih =>
    simp only [List.mem_cons,not_or] at miss
    cases h : read j <;> simp [Ne.symm miss.1, h, ih miss.2]

/-- Inserting one in-range fresh index adds exactly that vote to the
matching list, regardless of arrival order and all other pooled values. -/
theorem matchingPut {n p x} (bound : x.signer < n)
    (fresh : p x.fields.kind x.fields.view x.signer = none) :
    (matching n (put n p x) x).Perm (x :: matching n p x) := by
  let read := p x.fields.kind x.fields.view
  let changed := fun i => if i = x.signer then some x else read i
  have pm := List.perm_cons_erase (List.mem_range.mpr bound)
  have new := pm.filterMap changed
  have old := pm.filterMap read
  have away := filterMapAway read x ((List.range n).erase x.signer) List.nodup_range.not_mem_erase
  simp only [List.filterMap_cons, changed, away] at new
  simp only [List.filterMap_cons, read, fresh] at old
  have combined := (new.trans (old.symm.cons x)).filter (fun v => v.fields.value == x.fields.value)
  have row : put n p x x.fields.kind x.fields.view = changed := by funext i; simp [put,bound,changed,read]
  simpa [matching,row,read] using combined

/-- Service a sequence of verified/local inputs until the first formed QC.
After a QC the reducer may change view/height, so stop the trace at that call. -/
def serviceAt (n : Nat) (agg : Aggregate) (raiseStage : Pool → Site → Pool × Site) (s : Site) :
    Nat → Pool → List Vote → Option (Nat × QC)
  | _, _, [] => none
  | handled, p, x :: xs =>
    let (next, qc) := insert n agg raiseStage s p x
    match qc with
    | some c => some (handled + 1, c)
    | none => serviceAt n agg raiseStage s (handled + 1) next xs

def service (n : Nat) (agg : Aggregate) (raiseStage : Pool → Site → Pool × Site) (s : Site)
    (p : Pool) (xs : List Vote) := (serviceAt n agg raiseStage s 0 p xs).map Prod.snd

private theorem makeQC {n agg vs f} (fit : Fits n vs f) (positive : 0 < quorum n)
    (available : CanAggregate agg vs) :
    ∃ qc, formQC n agg vs = some qc ∧ qc.fields = f := by
  obtain ⟨len,unique,fields⟩ := fit
  cases vs with
  | nil => simp at len; omega
  | cons first rest =>
    have h := (fields first (by simp)).1
    obtain ⟨a,ok⟩ := available
    refine ⟨⟨f,(sorted (first :: rest)).map Vote.signer,a⟩,?_,rfl⟩
    have fit' : Fits n (first :: rest) f := ⟨len,unique,fields⟩
    simp [formQC,h,fit',ok]

theorem noContagion {s : Site} (eligible : 2 ≤ s.stage ∨ s.mine = some s.proxy)
    (n : Nat) (p : Pool) (x : Vote) : contagion n p s x = false := by
  rcases eligible with late | proxy
  · simp [contagion,UInt8.not_lt.mpr late]
  · simp [contagion,proxy]

private theorem stableInsert {n agg raiseStage s p x} (stage : 2 ≤ s.stage ∨ s.mine = some s.proxy)
    (fresh : p x.fields.kind x.fields.view x.signer = none) :
    insert n agg raiseStage s p x = (put n p x, tryForm n (put n p x) s.high agg x) := by
  simp [insert,fresh,noContagion stage]

private theorem progressAux (n : Nat) (agg : Aggregate) (raiseStage : Pool → Site → Pool × Site)
    (s : Site) (template : Vote) (all : List Vote) (fit : Fits n all template.fields)
    (stage : 2 ≤ s.stage ∨ s.mine = some s.proxy) (active : blocked s.high template = false)
    (available : CanAggregate agg all)
    (todo : List Vote) (p : Pool) (seen : List Vote) (handled : Nat) (left : todo ≠ [])
    (scheduled : (todo ++ seen).Perm all) (retained : (matching n p template).Perm seen)
    (fresh : ∀ v ∈ todo, p v.fields.kind v.fields.view v.signer = none) :
    ∃ qc, serviceAt n agg raiseStage s handled p todo = some (handled + todo.length, qc) ∧
      qc.fields = template.fields := by
  induction todo generalizing p seen handled with
  | nil => contradiction
  | cons x rest ih =>
    have inAll : x ∈ all := scheduled.mem_iff.mp (by simp)
    obtain ⟨eq, bound⟩ := fit.2.2 x inAll
    have emptySlot := fresh x (by simp)
    have step := stableInsert (n := n) (agg := agg) (raiseStage := raiseStage) stage emptySlot
    have rowEq (pool : Pool) : matching n pool x = matching n pool template := by simp [matching, eq]
    have enabled : blocked s.high x = false := by simpa [blocked,eq] using active
    have grown := matchingPut bound emptySlot
    rw [rowEq p] at grown
    have next := grown.trans (retained.cons x)
    have moved : (rest ++ x :: seen).Perm all := List.perm_middle.trans scheduled
    have size := moved.length_eq
    have count := next.length_eq
    have total := fit.1
    cases rest with
    | nil =>
      have done : (matching n (put n p x) x).Perm all := next.trans (by simpa using moved)
      have len := done.length_eq.trans total
      have fits : Fits n (matching n (put n p x) x) template.fields :=
        ⟨len,(done.map Vote.signer).nodup_iff.mpr fit.2.1,
          fun v hv => fit.2.2 v (done.mem_iff.mp hv)⟩
      have enough : 0 < quorum n := by simp at size count; omega
      obtain ⟨qc,formed,same⟩ := makeQC fits enough (by simpa only [CanAggregate,sortedPerm done fit.2.1] using available)
      have takeAll := List.take_of_length_le (Nat.le_of_eq len)
      exact ⟨qc, by simp [serviceAt,step,tryForm,enabled,len,takeAll,formed], same⟩
    | cons y ys =>
      have short : (matching n (put n p x) x).length < quorum n := by
        simp at size count; omega
      have waits : tryForm n (put n p x) s.high agg x = none := by simp [tryForm,short]
      have distinct := (scheduled.map Vote.signer).nodup_iff.mpr fit.2.1
      have remainingFresh : ∀ v ∈ y :: ys,
          put n p x v.fields.kind v.fields.view v.signer = none := by
        intro v hv
        have other : v.signer ≠ x.signer := by
          intro same
          have occurs : x.signer ∈ ((y :: ys) ++ seen).map Vote.signer :=
            List.mem_map.mpr ⟨v, List.mem_append_left _ hv, same⟩
          exact (List.nodup_cons.mp distinct).1 occurs
        simp [put,other,fresh v (List.mem_cons_of_mem x hv)]
      rw [rowEq] at next
      obtain ⟨qc,rest,same⟩ := ih (put n p x) (x :: seen) (handled+1) (by simp) moved next remainingFresh
      have advance : handled + (x :: y :: ys).length = handled + 1 + (y :: ys).length := by simp; omega
      exact ⟨qc, by simpa only [serviceAt, step, waits,advance] using rest,same⟩

/-- A finite sequence of q distinct in-range votes for one complete tuple,
in any order, forms a QC on the last call. The pool starts empty, the height
and high-QC guard stay stable. The current proxy or a node at stage two or
higher forms without stage reentry. The backend accepts the aggregate. -/
theorem freshQuorumAt {n agg raiseStage s} (x : Vote) (rest : List Vote)
    (fit : Fits n (x :: rest) x.fields) (stage : 2 ≤ s.stage ∨ s.mine = some s.proxy) (active : blocked s.high x = false)
    (available : CanAggregate agg (x :: rest)) :
    ∃ qc, serviceAt n agg raiseStage s 0 empty (x :: rest) = some (quorum n, qc) ∧ qc.fields = x.fields := by
  simpa only [Nat.zero_add,fit.1] using
    progressAux n agg raiseStage s x (x :: rest) fit stage active available (x :: rest) empty [] 0
      (by simp) (by simp) (by simp [matching,empty]) (by simp [empty])

theorem freshQuorum {n agg raiseStage s} (x : Vote) (rest : List Vote)
    (fit : Fits n (x :: rest) x.fields) (stage : 2 ≤ s.stage ∨ s.mine = some s.proxy) (active : blocked s.high x = false)
    (available : CanAggregate agg (x :: rest)) :
    ∃ qc, service n agg raiseStage s empty (x :: rest) = some qc ∧ qc.fields = x.fields := by
  obtain ⟨qc,atQuorum,eq⟩ := freshQuorumAt (raiseStage := raiseStage) x rest fit stage active available
  exact ⟨qc, by simp [service,atQuorum],eq⟩

private def mismatchRust (field : SignedField) := "vote." ++ field.rust ++ " != first." ++ field.rust
private def qcFieldRust (field : SignedField) := field.rust ++ ": first." ++ field.rust ++ ","

def rustRules : List (String × String) := [
  ("poolGet", "pub(super) fn get(&self, kind: VoteKind, view: u64, signer: ValidatorIndex) -> Option<&Vote> {
    self.slots.get(&(view, kind)).and_then(|slots| slots.get(usize_of(signer))).and_then(Option::as_ref) }"),
  ("poolPut", "pub(super) fn insert(&mut self, vote: Vote) {
    let n = self.n; let slots = self.slots.entry((vote.view, vote.kind)).or_insert_with(|| vec![None; n]);
    if let Some(slot) = slots.get_mut(usize_of(vote.signer)) { *slot = Some(vote); } }"),
  ("poolMatching", "fn matching(&self, x: &Vote) -> Vec<&Vote> { self.slots.get(&(x.view, x.kind)).map(|slots| {
    slots.iter().flatten().filter(|vote| same_value(vote, x)).collect() }).unwrap_or_default() }"),
  ("poolSeen", "fn signers_in_view(&self, view: u64, except: Option<ValidatorIndex>) -> usize {
    let mut seen = vec![false; self.n]; for kind in [VoteKind::Prepare, VoteKind::Commit] {
    for vote in self.slots.get(&(view, kind)).into_iter().flatten().flatten() {
    if Some(vote.signer) != except && let Some(flag) = seen.get_mut(usize_of(vote.signer)) { *flag = true; } } }
    seen.into_iter().filter(|flag| *flag).count() }"),
  ("poolSameValue", "fn same_value(a: &Vote, b: &Vote) -> bool { a.value() == b.value() }"),
  ("poolSameHeight", "fn same_height(&self, h0: u64) -> bool { self.height == h0 && !self.awaiting && self.halted.is_none() }"),
  ("poolInsert", "pub(super) fn pool_insert(&mut self, x: &Vote) {
    if self.votes.get(x.kind, x.view, x.signer).is_some() { return; } self.votes.insert(x.clone());
    let h0 = self.height; let f = self.cfg.committee.f();
    if x.view == self.view && self.stage < 2 && self.my_index() != Some(self.rnd.proxy_tail())
    && self.votes.signers_in_view(self.view, self.my_index()) > f && !cfg!(sumeragi_mutation = \"ML4\") {
    self.raise_stage(2); if !self.same_height(h0) { return; } } self.try_form_qc(x); }"),
  ("poolTryForm", "fn try_form_qc(&mut self, x: &Vote) {
    if x.kind == VoteKind::Prepare && self.high_pqc.as_ref().is_some_and(|qc| qc.view >= x.view) { return; }
    let mut votes = self.votes.matching(x); let q = self.cfg.committee.q(); if votes.len() < q { return; }
    votes.truncate(q); let qc = match form_qc(&*self.crypto, self.n(), &votes) {
    Ok(qc) => qc, Err(crate::crypto::FormError::AggregationFailed(error)) => {
    self.local_fault(crate::api::LocalFault::AggregationFailed { kind: match x.kind {
    VoteKind::Prepare => crate::api::CertificateKind::Prepare, VoteKind::Commit => crate::api::CertificateKind::Commit,
    }, height: x.height, view: x.view, error, }); return; } Err(_) => return, };
    self.cache_cert_qc(&qc); match qc.kind { VoteKind::Prepare => self.on_qc(qc, PqcVia::Formed),
    VoteKind::Commit => self.commit_height(qc, Via::Formed), } }"),
  ("poolFormQC", "pub fn form_qc(crypto: &dyn Crypto, n: usize, votes: &[&Vote]) -> Result<Qc, FormError> {
    let first = votes.first().ok_or(FormError::TooFew)?; let q = crate::types::quorum(n);
    reject_if(votes.len() < q, FormError::TooFew)?; reject_if(votes.len() > q && !cfg!(sumeragi_mutation = \"MS41\"),
    FormError::TooMany,)?; let mut sorted: Vec<&Vote> = votes.to_vec(); sorted.sort_by_key(|vote| vote.signer);
    let mut signers = Bitmap::new(n); for vote in &sorted { reject_if(" ++
    String.intercalate " || " (signedFields.map mismatchRust) ++ ", FormError::Mismatch,)?;
    reject_if(signers.get(vote.signer) || !signers.set(vote.signer) || !signers.is_well_formed(n),
    FormError::BadSigner,)?; } let sigs: Vec<Signature> = sorted.iter().map(|vote| vote.sig.clone()).collect();
    Ok(Qc {" ++ String.join (signedFields.map qcFieldRust) ++ "signers, agg_sig: aggregate_certificate(crypto, &sigs)?, }) }"),
  ("poolAggregate", "fn aggregate_certificate(crypto: &dyn Crypto, sigs: &[Signature],) -> Result<AggregateSignature, FormError> {
    match crypto.aggregate(sigs) { Ok(signature) => Ok(signature), Err(error) => {
    #[cfg(sumeragi_mutation = \"MS55\")] { let _ = error; return Ok(AggregateSignature([0; crate::types::SIGNATURE_LEN])); }
    #[cfg(not(sumeragi_mutation = \"MS55\"))] Err(FormError::AggregationFailed(error)) } } }")]

private def witness (k : Kind) : Fields := ⟨k,17,8,41,7,⟨13,21⟩⟩
private def share (i : Nat) (f := witness .prepare) : Vote := ⟨f,i,5+i⟩
private def site : Site := {height := 41,view := 7,stage := 2,mine := some 0,proxy := 2,high := none}
private def unsupported : Aggregate := fun _ => none
private def backend : Aggregate := fun sigs => if sigs == [5,7,8] then some 101 else none
private def noRaise (p : Pool) (s : Site) := (p,s)
private def prepareQC : QC := ⟨witness .prepare,[0,2,3],101⟩

-- Four validators, a nonzero view, shuffled arrivals and a backend that checks
-- exact ascending signer order before accepting. Duplicate/equivocating shares
-- cannot displace the first retained signature or increase the slot count.
example : service 4 backend noRaise site empty [share 3,share 2,share 0] = some prepareQC ∧
    service 4 backend noRaise site empty [share 2,share 2,share 3] = none ∧
    service 4 backend noRaise site empty [share 2,share 2 {witness .prepare with value := ⟨13,55⟩},
      share 3,share 0] = some prepareQC ∧
    service 4 backend noRaise site empty [share 2,share 3,share 0 {witness .prepare with epoch := 9}] = none ∧
    service 4 backend noRaise site empty [share 2,share 3,share 0 {witness .prepare with instanceId := 4}] = none ∧
    service 4 backend noRaise site empty [share 2,share 3,share 0 (witness .commit)] = none ∧
    service 4 unsupported noRaise site empty [share 2,share 3,share 0] = none ∧
    service 4 backend noRaise {site with high := some 7} empty [share 2,share 3,share 0] = none ∧
    service 4 backend noRaise {site with high := some 8} empty ([3,2,0].map (fun i => share i (witness .commit))) =
      some ⟨witness .commit,[0,2,3],101⟩ := by decide +kernel

-- With four available shares a formation attempt aggregates the lowest three
-- slots. Direct formation still rejects a supersized list.
example :
    let p := [3,2,1,0].foldl (fun acc i => put 4 acc (share i)) empty
    tryForm 4 p none (fun sigs => if sigs == [5,6,7] then some 44 else none) (share 3) =
      some ⟨witness .prepare,[0,1,2],44⟩ ∧
    tryForm 4 p none unsupported (share 3) = none ∧
    formQC 4 backend [share 3,share 2,share 0,share 1] = none ∧
    formQC 4 backend [share 3,share 3,share 0] = none ∧
    formQC 4 backend [share 4,share 2,share 0] = none := by decide +kernel

-- The third distinct input would form the QC. In stage zero it first raises
-- the routing stage. A reentrant height change, awaiting state or halt ends
-- this invocation before the outer formation call.
example :
    let p := put 4 (put 4 empty (share 3)) (share 2)
    let s := {site with stage := 0}
    let raised := fun (after : Pool) (s : Site) => (after, {s with stage := 2})
    (insert 4 backend raised s p (share 0)).2 = some prepareQC ∧
    (insert 4 backend (fun after s => (after,{s with height := 42})) s p (share 0)).2 = none ∧
    (insert 4 backend (fun after s => (after,{s with awaiting := true})) s p (share 0)).2 = none ∧
    (insert 4 backend (fun after s => (after,{s with halted := true})) s p (share 0)).2 = none := by
  decide +kernel

end Sumeragi.VotePool
