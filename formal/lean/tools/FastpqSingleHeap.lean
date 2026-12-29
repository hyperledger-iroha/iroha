import FastpqDecodedReturn

/-! Derive all three views of the live allocations from one table. Only
the transcript may use the temporary strong-counter permission. The
binding can use the original grant after that permission is consumed.
The proof destructor sees neither the Arc nor its boxed payload, even
when another owner keeps them alive. -/
namespace Fastpq.Security.SingleHeap
open ReportDrop (Owners Resource consume word series boundCalls)
open BodyArguments (boundSP resultSlot)
open ReturnBytes (Memory)
open DecodedReturn (Grants Clear)
set_option maxRecDepth 1024
set_option maxHeartbeats 1200000

def restrictAt (h : Owners) (p : Nat) (b : Resource) : Owners :=
  ⟨fun i => if i = p then some b else h.live i⟩

def arc := Resource.allocation PrefixRelease.size PrefixRelease.alignment

def next (u : Owners) (b n : Nat) := if n = 0 then u else consume u b

/-- A nonempty prefix must still own its bytes after the four local
frees. No extra ownership table is supplied at a later call. -/
def derive (h : Owners) (m : Memory) : Option Grants := do
  let p ← word m ReturnCleanup.arcSlot
  if h.live p = some arc then
    let body := restrictAt h p .strongCounter
    let u ← series boundSP boundCalls body m
    if u.1.live p = none ∧ word u.2 PrefixRelease.slot = some p then
      let b ← word u.2 (p+16)
      let n ← word u.2 (p+24)
      if n = 0 ∨ u.1.live b = some (.allocation n 1) then
        return ⟨body,restrictAt u.1 p arc,next u.1 b n⟩
      else none
    else none
  else none

def Sub (small large : Owners) :=
  ∀ i r, small.live i = some r → large.live i = some r

theorem monotone {sp cs h m u} (ok : series sp cs h m = some u) : Sub u.1 h := by
  have erased (l : Owners) (p : Nat) : Sub (consume l p) l := by
    intro i r got
    simp only [consume] at got
    split at got
    · cases got
    · assumption
  induction cs generalizing h m with
  | nil => cases ok; exact fun _ _ hit => hit
  | cons c cs ih =>
    obtain ⟨i,t,off⟩ := c
    obtain ⟨⟨k,n⟩,head,tail⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨act,_,exec⟩ := Option.bind_eq_some_iff.mp head
    have step : Sub k h := by
      cases act with
      | empty => cases exec; exact fun _ _ hit => hit
      | free p b a =>
        simp only [ReportDrop.execute] at exec
        split at exec
        · cases exec; exact erased _ _
        · cases exec
      | release p strong =>
        simp only [ReportDrop.execute] at exec
        split at exec
        · cases exec; exact erased _ _
        · cases exec
    exact fun x r hit => step x r (ih tail x r hit)

theorem views {h m g} (ok : derive h m = some g) :
    ∃ p u b n, word m ReturnCleanup.arcSlot = some p ∧ h.live p = some arc ∧
      g.body = restrictAt h p .strongCounter ∧
      series boundSP boundCalls g.body m = some u ∧ u.1.live p = none ∧
      word u.2 PrefixRelease.slot = some p ∧ word u.2 (p+16) = some b ∧
      word u.2 (p+24) = some n ∧ (n = 0 ∨ u.1.live b = some (.allocation n 1)) ∧
      g.binding = restrictAt u.1 p arc ∧ g.proof = next u.1 b n := by
  obtain ⟨p,ptr,left⟩ := Option.bind_eq_some_iff.mp ok
  split at left
  · rename_i owner
    obtain ⟨u,localDone,later⟩ := Option.bind_eq_some_iff.mp left
    split at later
    · rename_i used
      obtain ⟨b,box,tail⟩ := Option.bind_eq_some_iff.mp later
      obtain ⟨n,size,last⟩ := Option.bind_eq_some_iff.mp tail
      split at last
      · rename_i payload
        cases last
        exact ⟨p,u,b,n,ptr,owner,rfl,localDone,used.1,used.2,box,size,payload,rfl,rfl⟩
      · cases last
    · cases later
  · cases left

theorem inherited {h m g} (ok : derive h m = some g) :
    Sub g.binding h ∧ Sub g.proof h := by
  obtain ⟨p,u,b,n,_,owned,body,first,used,_,_,_,_,bind,proof⟩ := views ok
  have survivors : Sub u.1 h := by
    intro i r got
    have ne : i ≠ p := by intro eq; rw [eq,used] at got; cases got
    have call := monotone first i r got
    simpa only [body,restrictAt,ne,↓reduceIte] using call
  rw [bind,proof]
  constructor
  · intro i r got
    simp only [restrictAt] at got
    split at got
    · cases got; subst i; exact owned
    · exact survivors _ _ got
  · intro i r got
    unfold next at got
    split at got
    · exact survivors _ _ got
    · simp only [consume] at got
      split at got
      · cases got
      · exact survivors _ _ got

theorem clear {h m g} (ok : derive h m = some g) (off : ReturnCleanup.Clear h) : Clear g := by
  have keep {l : Owners} (sub : Sub l h) : ReturnCleanup.Clear l :=
    fun i hp p r got => off i hp p r (sub _ _ got)
  refine ⟨?_,keep (inherited ok).1,keep (inherited ok).2⟩
  obtain ⟨p,_,_,_,_,owned,body,_⟩ := views ok
  rw [body]
  intro i hp q r got
  simp only [restrictAt] at got
  split at got
  · cases got; subst q
    have large : i < p ∨ p+448 ≤ i := off i hp _ _ owned
    change i < p ∨ p+8 ≤ i
    omega
  · exact off i hp _ _ got

theorem excluded {h m g z} (ok : derive h m = some g)
    (done : DecodedReturn.trace g m = some z) :
    ∃ p b n, word m ReturnCleanup.arcSlot = some p ∧
      word z.localExit.2 (p+16) = some b ∧ word z.localExit.2 (p+24) = some n ∧
      ∀ i ∈ DecodedHeap.released z.requests,
        i ≠ p ∧ (n = 0 ∨ i ≠ b) ∧ (z.localExit.1.live i).isSome = true ∧
          (h.live i).isSome = true := by
  obtain ⟨p,u,b,n,ptr,_,_,first,used,_,box,size,_,_,proof⟩ := views ok
  obtain ⟨localDone,_,_,_,last⟩ := DecodedReturn.traced done
  have eq : u = z.localExit := Option.some.inj (first.symm.trans localDone)
  subst u
  refine ⟨p,b,n,ptr,box,size,?_⟩
  intro i mem
  obtain ⟨r,got⟩ := Option.isSome_iff_exists.mp ((DecodedHeap.unique _ _ _ last).2 i mem)
  have original := (inherited ok).2 _ _ got
  change g.proof.live i = some r at got
  rw [proof] at got
  have keep : (n = 0 ∨ i ≠ b) ∧ z.localExit.1.live i = some r := by
    unfold next at got
    split at got
    · exact ⟨.inl (by assumption),got⟩
    · simp only [consume] at got
      split at got
      · cases got
      · exact ⟨.inr (by assumption),got⟩
  refine ⟨?_,keep.1,Option.isSome_iff_exists.mpr ⟨r,keep.2⟩,
    Option.isSome_iff_exists.mpr ⟨r,original⟩⟩
  intro same
  have hit := keep.2
  rw [same,used] at hit
  cases hit

def run (k : ReportExit.Context) (h : Owners) (env : ReportObserver.Environment) (m : Memory) :=
  (derive h m).bind fun g => DecodedReturn.chain k g env m

theorem returned {k : ReportExit.Context} {m h} (env : ReportObserver.Environment)
    (ready : ReportExit.Ready k m) (off : ReturnCleanup.Clear h)
    (out : ReportExit.outside k.out.toNat) :
    run k h env m = (derive h m).bind fun g =>
      (DecodedReturn.trace g m).bind fun _ => ReturnBytes.readResult m resultSlot := by
  have congrBind {α β : Type} (x : Option α) (f g : α → Option β)
      (eq : ∀ a, x = some a → f a = g a) : x.bind f = x.bind g := by
    cases x with
    | none => rfl
    | some a => exact eq a rfl
  have select {α β : Type} (x : Option α) (v : Option β) :
      (if x.isSome then v else none) = x.bind (fun _ => v) := by
    cases x <;> rfl
  unfold run
  apply congrBind
  intro g ok
  exact (DecodedReturn.chain_eq env ready (clear ok off) out).trans (select _ _)

end Fastpq.Security.SingleHeap
