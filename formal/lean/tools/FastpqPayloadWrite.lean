import FastpqPayloadFields
import FastpqPayloadPrefix
import FastpqPayloadCount

/-! A successful list of measured fields gives the writes observed by
the hash owner. A failed child discards all output, including any prefix
already sent to the owner. This describes the return value, without
asserting that earlier writes have no effects. -/
namespace Fastpq.Security.PayloadStream
open NoritoProof (Bytes)
open ExactWriter (Stop)
open CompactFields (Sized pack wrap)
open SourceAdmission (Hash)
open PaymentDigest (payment)
set_option maxHeartbeats 1100000
set_option maxRecDepth 13000

def send : List Child → Except Stop (List Bytes)
  | [] => .ok []
  | c::cs =>
    match accept c with
    | .error e => .error e
    | .ok n =>
      match send cs with
      | .error e => .error e
      | .ok rest => .ok («prefix» n :: (c.writes ++ rest))

def finish (cs : List Child) : Except Stop (Nat × Hash) :=
  match send cs with
  | .error e => .error e
  | .ok chunks => .ok (consume chunks)

/-- No successful result after a refused measurement, a failed child
or an exact-length violation, even when earlier fields were complete.
An earlier failure has precedence. -/
theorem refused (left right : List Child) {c : Child} {e : Stop} (bad : accept c = .error e) :
    ∃ reason, finish (left ++ c::right) = .error reason := by
  suffices h : ∃ reason, send (left ++ c::right) = .error reason by
    obtain ⟨reason,h⟩ := h
    exact ⟨reason,by rw [finish,h]⟩
  induction left with
  | nil => exact ⟨e,by rw [List.nil_append,send,bad]⟩
  | cons x xs ih =>
    obtain ⟨f,h⟩ := ih
    cases a : accept x with
    | error stop => exact ⟨stop,by rw [List.cons_append,send,a]⟩
    | ok n => exact ⟨f,by simp only [List.cons_append,send,a,h]⟩

/-- Actual second-pass bytes determine the result. A matching length
alone does not identify a child with the intended field. -/
theorem emitted {cs : List Child} {ws : List Bytes} (done : send cs = .ok ws) :
    ws.flatten = pack (cs.map (fun c => c.writes.flatten)) ∧
    ∀ c ∈ cs, c.measure = .ok c.writes.flatten.length ∧ c.status = .ok () ∧
      c.writes.flatten.length < 2^64 := by
  induction cs generalizing ws with
  | nil => cases done; exact ⟨rfl,by simp⟩
  | cons c cs ih =>
    rw [send] at done
    cases a : accept c with
    | error f => rw [a] at done;contradiction
    | ok n =>
      obtain ⟨m,fit,st,len⟩ := accepted.mp a
      subst n
      rw [a] at done
      cases b : send cs with
      | error e => simp only [b] at done;contradiction
      | ok rest =>
        simp only [b,Except.ok.injEq] at done
        subst ws
        obtain ⟨bytes,good⟩ := ih b
        refine ⟨?_,?_⟩
        · rw [List.flatten_cons,List.flatten_append,bytes,prefix_eq fit]
          simp only [pack,List.map_cons,List.flatMap_cons,wrap,List.append_assoc]
        · intro x hx
          rcases List.mem_cons.mp hx with rfl | inTail
          · exact ⟨m,st,fit⟩
          · exact good x inTail

/-- A cut schedule for each successive child of the typed payload. -/
abbrev Cuts := Nat → List Nat

def plan (schedule : Cuts) : Nat → List Bytes → List Child
  | _, [] => []
  | i, b::bs => measuredChild (schedule i) b :: plan schedule (i+1) bs

theorem scheduled (schedule : Cuts) (i : Nat) {bs : List Bytes} (fits : Sized bs) :
    ∃ ws, send (plan schedule i bs) = .ok ws ∧ ws.flatten = pack bs := by
  induction bs generalizing i with
  | nil => exact ⟨[],rfl,rfl⟩
  | cons b bs ih =>
    have width := fits b (by simp)
    obtain ⟨rest,next,_⟩ := ih (i+1) (fun c h => fits c (List.mem_cons_of_mem _ h))
    have go : send (plan schedule i (b::bs)) =
        .ok («prefix» b.length :: (fragment (schedule i) b ++ rest)) := by
      rw [plan,send,measured_ok _ width]
      simp only [next,measuredChild]
    refine ⟨_,go,?_⟩
    rw [(emitted go).1]
    suffices h : ∀ (ys : List Bytes) (n : Nat),
        (plan schedule n ys).map (fun c => c.writes.flatten) = ys by rw [h]
    intro ys
    induction ys with
    | nil => intro n;rfl
    | cons y ys recEq => intro n; simp only [plan,List.map_cons,measuredChild,joined,recEq]

theorem framed (schedule : Cuts) (bs : List Bytes) (fits : (pack bs).length < 2^64) :
    finish (plan schedule 0 bs) = .ok ((pack bs).length,HashWriter.oneShot payment (pack bs)) := by
  have all : Sized bs := by
    intro b hb
    induction bs with
    | nil => cases hb
    | cons x xs ih =>
      simp only [pack,List.flatMap_cons,wrap,List.length_append] at fits
      rcases List.mem_cons.mp hb with rfl | inTail
      · omega
      · exact ih (by unfold pack;omega) inTail
  obtain ⟨ws,go,eq⟩ := scheduled schedule 0 all
  rw [finish,go]
  exact congrArg Except.ok ((consumed ws (by rw [eq];exact fits)).trans (by rw [eq]))

#print axioms refused
#print axioms emitted
#print axioms scheduled
#print axioms framed
end Fastpq.Security.PayloadStream
