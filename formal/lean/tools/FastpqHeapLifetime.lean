import FastpqSingleHeap
import FastpqHeapWrite

/-! A descriptor may live inside an allocated slice. If its allocation
survives the local frees and is still granted to the proof destructor,
those earlier calls execute unchanged with that permission removed.
This lets their existing frame theorems apply to bytes of live storage. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
namespace Fastpq.Security.HeapLifetime
open ReportDrop (Owners Resource Action consume consumed execute word series boundCalls)
open SingleHeap (derive restrictAt arc)
open DecodedReturn (Grants Trace)
open ReturnBytes (Memory)
open BodyArguments (boundSP)
set_option maxRecDepth 8192
set_option maxHeartbeats 1300000

/-- Separation is checked against the original heap, including the full
Arc allocation before its temporary counter permission is installed. -/
def Disjoint (h : Owners) :=
  ∀ p a q b, h.live p = some a → h.live q = some b → p ≠ q →
    ReturnBytes.Apart p a.size q b.size

private theorem commute (h : Owners) (p q : Nat) :
    consume (consume h p) q = consume (consume h q) p := by
  simp only [consume,Owners.mk.injEq]
  funext i
  by_cases left : i = p <;> by_cases right : i = q <;>
    simp [left,right]

private theorem different {h : Owners} {p q : Nat} {r : Resource}
    (live : (consume h q).live p = some r) : q ≠ p := by
  intro eq
  subst q
  rw [(consumed h p).1] at live
  cases live

/-- A step cannot have freed the surviving grant or used it as its
strong counter. Removing the grant changes only the final permissions. -/
theorem mask_step {h k : Owners} {m n : Memory} {target slot p : Nat}
    {a : Action} {r : Resource}
    (run : execute h m target slot a = some (k,n)) (live : k.live p = some r) :
    execute (consume h p) m target slot a = some (consume k p,n) := by
  cases a with
  | empty => cases run; rfl
  | free q size align =>
    rw [execute] at run
    split at run
    · rename_i grant
      cases run
      have same := ((consumed h p).2 _ (different live)).trans grant
      simp only [execute,same,↓reduceIte,commute h p q]
    · cases run
  | release q count =>
    rw [execute] at run
    split at run
    · rename_i granted
      cases run
      have same := ((consumed h p).2 _ (different live)).trans granted.2
      simp only [execute,granted.1,same,and_self,↓reduceIte,commute h p q]
    · cases run

theorem mask_series {sp : Nat} {calls : ReportDrop.Calls} {h k : Owners}
    {m n : Memory} {p : Nat} {r : Resource}
    (run : series sp calls h m = some (k,n)) (live : k.live p = some r) :
    series sp calls (consume h p) m = some (consume k p,n) := by
  induction calls generalizing h m with
  | nil => cases run; rfl
  | cons call calls ih =>
    obtain ⟨i,target,slot⟩ := call
    obtain ⟨⟨u,b⟩,step,tail⟩ := Option.bind_eq_some_iff.mp run
    have held : u.live p = some r := SingleHeap.monotone tail p r live
    obtain ⟨a,classified,done⟩ := Option.bind_eq_some_iff.mp step
    have same : ReportDrop.checked (consume h p) target (sp+slot) m =
        some (consume u p,b) := Option.bind_eq_some_iff.mpr ⟨a,classified,mask_step done held⟩
    rw [series,same]
    exact ih tail

/-- Only the Arc and a nonempty box are looked up by the binding
destructor. A dangling pointer for an empty box may equal p. -/
theorem mask_binding {h : Owners} {m z : Memory} {slot a b n p : Nat}
    (address : word m slot = some a) (payload : word m (a+16) = some b)
    (length : word m (a+24) = some n) (notArc : p ≠ a) (notBox : n = 0 ∨ p ≠ b)
    (ok : PrefixRelease.run h slot m = some z) :
    PrefixRelease.run (consume h p) slot m = some z := by
  have same (strong : Nat) :
      PrefixRelease.classify (consume h p) m a strong =
        PrefixRelease.classify h m a strong := by
    simp only [PrefixRelease.classify,show PrefixRelease.dataOffset = 16 from rfl,
      show a+16+8 = a+24 from rfl,payload,length,bind,Option.bind_some]
    rcases notBox with empty|other
    · simp only [empty,true_or]
    · simp only [(consumed h p).2 b (Ne.symm other)]
  unfold PrefixRelease.run at ok ⊢
  simp only [address,bind,Option.bind_some,(consumed h p).2 a (Ne.symm notArc),same] at ok ⊢
  exact ok

private theorem counter_off {h : Owners} {a i : Nat}
    (off : h.unowned i) (owned : h.live a = some arc) :
    (restrictAt h a .strongCounter).unowned i := by
  intro p b found
  simp only [restrictAt] at found
  split at found
  · cases found; subst p
    have outside : i < a ∨ a+448 ≤ i := off a _ owned
    change i < a ∨ a+8 ≤ i
    omega
  · exact off p b found

private theorem sub_off {h k : Owners} {i : Nat}
    (off : h.unowned i) (sub : SingleHeap.Sub k h) : k.unowned i :=
  fun p b hit => off _ _ (sub p b hit)

private theorem mask_restrict (h : Owners) (p a : Nat) (ne : p ≠ a) :
    consume (restrictAt h a .strongCounter) p =
      restrictAt (consume h p) a .strongCounter := by
  simp only [consume,restrictAt,Owners.mk.injEq]
  funext i
  by_cases eq : i = p
  · subst i; simp only [ne,↓reduceIte]
  · simp only [eq,↓reduceIte]

private theorem mask_sub {h k : Owners} (p : Nat) (sub : SingleHeap.Sub k h) :
    SingleHeap.Sub (consume k p) (consume h p) := by
  intro i r hit
  simp only [consume] at hit ⊢
  split at hit
  · cases hit
  · rename_i ne
    simpa only [ne,↓reduceIte] using sub i r hit

/-- Stack headers need no heap grant. The only local stack write ends
at boundSP+0x3b0, before every byte covered by the bound below. -/
theorem before_unowned {h : Owners} {m : Memory} {g : Grants} {u : Owners × Memory}
    {b : Memory} {i : Nat}
    (derived : derive h m = some g) (first : series boundSP boundCalls g.body m = some u)
    (second : PrefixRelease.run g.binding PrefixRelease.slot u.2 = some b)
    (above : boundSP+0x3b0 ≤ i) (off : h.unowned i) : b i = m i := by
  obtain ⟨_,_,_,_,_,owned,body,_⟩ := SingleHeap.views derived
  have bodyOff : g.body.unowned i := by rw [body]; exact counter_off off owned
  have same := (ReportDrop.bound_frame _ _ _ _ above bodyOff u.1 u.2 first).1
  exact (PrefixRelease.outside (sub_off off (SingleHeap.inherited derived).1) second).trans same

theorem before_frame {h : Owners} {m : Memory} {g : Grants} {u : Owners × Memory}
    {b : Memory} {p i : Nat} {r : Resource}
    (derived : derive h m = some g) (first : series boundSP boundCalls g.body m = some u)
    (second : PrefixRelease.run g.binding PrefixRelease.slot u.2 = some b)
    (sep : Disjoint h) (above : boundSP+0x3b0 ≤ i)
    (live : g.proof.live p = some r) (inside : p ≤ i ∧ i < p+r.size) : b i = m i := by
  obtain ⟨a,v,q,n,_,owned,body,run,used,address,payload,length,_,_,proof⟩ :=
    SingleHeap.views derived
  have eq : v = u := Option.some.inj (run.symm.trans first)
  subst v
  have original := (SingleHeap.inherited derived).2 p r live
  have keep : (n = 0 ∨ p ≠ q) ∧ u.1.live p = some r := by
    rw [proof] at live
    unfold SingleHeap.next at live
    split at live
    · exact ⟨.inl (by assumption),live⟩
    · simp only [consume] at live
      split at live
      · cases live
      · exact ⟨.inr (by assumption),live⟩
  have ne : p ≠ a := by
    intro bad
    have existsAt := keep.2
    rw [bad,used] at existsAt
    cases existsAt
  have off : (consume h p).unowned i := by
    intro j s hit
    simp only [consume] at hit
    split at hit
    · cases hit
    · rename_i diff
      have apart := sep p r j s original hit (Ne.symm diff)
      unfold ReturnBytes.Apart at apart
      omega
  have bodyOff : (consume g.body p).unowned i := by
    rw [body,mask_restrict _ _ _ ne]
    exact counter_off off (((consumed h p).2 _ (Ne.symm ne)).trans owned)
  have bindingOff := sub_off off (mask_sub p (SingleHeap.inherited derived).1)
  have localRun := mask_series (k := u.1) (n := u.2) first keep.2
  have bindingRun := mask_binding address payload length ne keep.1 second
  have same := (ReportDrop.bound_frame _ _ _ _ above bodyOff _ _ localRun).1
  exact (PrefixRelease.outside bindingOff bindingRun).trans same

theorem frame {h : Owners} {m : Memory} {g : Grants} {z : Trace} {p i : Nat} {r : Resource}
    (derived : derive h m = some g) (done : DecodedReturn.trace g m = some z)
    (sep : Disjoint h) (above : boundSP+0x3b0 ≤ i)
    (live : g.proof.live p = some r) (inside : p ≤ i ∧ i < p+r.size) :
    z.bindingExit i = m i := by
  obtain ⟨first,_,second,_⟩ := DecodedReturn.traced done
  exact before_frame derived first second sep above live inside

theorem unowned {h : Owners} {m : Memory} {g : Grants} {z : Trace} {i : Nat}
    (derived : derive h m = some g) (done : DecodedReturn.trace g m = some z)
    (above : boundSP+0x3b0 ≤ i) (off : h.unowned i) :
    z.bindingExit i = m i := by
  obtain ⟨first,_,second,_⟩ := DecodedReturn.traced done
  exact before_unowned derived first second above off

/-- A later successful release is itself evidence that the allocation
survived both earlier drops. This includes spare backing capacity. -/
theorem released_frame {h : Owners} {m : Memory} {g : Grants} {z : Trace} {i : Nat}
    (derived : derive h m = some g) (done : DecodedReturn.trace g m = some z)
    (sep : Disjoint h) (above : boundSP+0x3b0 ≤ i)
    (owner : DecodedHeap.Request) (mem : owner ∈ z.requests)
    (inside : owner.header.pointer ≤ i ∧ i < owner.header.pointer+owner.bytes) :
    z.bindingExit i = m i := by
  have last := (DecodedReturn.traced done).2.2.2.2
  have grants := ((HeapWrite.retire_iff _ _).mp ⟨_,last⟩).2.1
  have live : g.proof.live owner.header.pointer =
      some (.allocation owner.bytes owner.alignment) := grants owner mem (by omega)
  exact frame derived done sep above live inside

/-- A child descriptor inside its parent's allocation was already
present in the input memory, before either cleanup pass. -/
theorem descriptor {h : Owners} {m : Memory} {g : Grants} {z : Trace}
    (derived : derive h m = some g) (done : DecodedReturn.trace g m = some z)
    (sep : Disjoint h) (child parent : DecodedHeap.Request)
    (read : child ∈ z.requests) (allocated : parent ∈ z.requests)
    (above : boundSP+0x3b0 ≤ child.slot)
    (inside : parent.header.pointer ≤ child.slot ∧ child.slot+24 ≤ parent.header.pointer+parent.bytes) :
    DecodedHeap.header m child.slot = some child.header := by
  have last := (DecodedReturn.traced done).2.2.2.2
  have start := ((HeapWrite.retire_iff _ _).mp ⟨_,last⟩).1 child read
  obtain ⟨fits,bytes⟩ := (HeapWrite.header_iff _ _).mp start
  refine (HeapWrite.header_iff _ _).mpr ⟨fits,?_⟩
  intro i b hi
  have lt := (List.getElem?_eq_some_iff.mp hi).choose
  rw [HeapWrite.width] at lt
  rw [← released_frame (i := child.slot+i) derived done sep (by omega)
    parent allocated (by omega)]
  exact bytes i b hi

end Fastpq.Security.HeapLifetime
