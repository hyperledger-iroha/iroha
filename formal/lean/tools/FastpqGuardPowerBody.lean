import FastpqGuardPowerSteps

/-! Run all 117 body words. Only the first copy can use the entry X0.
The other copies cannot overlap the temporary at offset 400. -/
namespace Fastpq.Security.GuardPowerSteps
open StrictField (Fp)
open GuardPower (Op input output Frame body)
open GuardSave (Bank CPU)
open GuardPowerBytes
set_option maxHeartbeats 220000
set_option maxRecDepth 16384

def span : List Op → Nat
  | [] => 0
  | op::ops => size op + span ops

def allowed (first : Bool) (op : Op) : Bool :=
  GuardPower.safe op && match op with
  | .copy p => p != 400 && (p != input || first)
  | _ => true

def legal : Bool → List Op → Bool
  | _,[] => true
  | b,o::os => allowed b o && legal false os

theorem schedule : legal true body = true ∧ span body = 4*117 := by decide +kernel

variable {a : Area} {s t : CPU} {f g : Frame Fp}

theorem one (targets : Targets) (h : Live a s) (m : Matches a f s.mem) (op : Op)
    (b : Bool) (ok : allowed b op = true) (x0 : b = true → (s.reg 0).toNat = a.src)
    (fits : s.pc+size op < 2^64) (done : exec f op = some g) :
    ∃ t, step targets s op = some t ∧ Result a s t g (size op) := by
  cases op with
  | copy p =>
    simp only [allowed,GuardPower.safe,GuardPower.slot,Bool.and_eq_true,Bool.or_eq_true,
      beq_iff_eq,bne_iff_ne,decide_eq_true_eq] at ok
    have cp : Cell p := ok.1.elim (fun e => .inr (.inl e)) Or.inl
    exact copied targets h m p cp ok.2.1 (fun q => x0 (ok.2.2.resolve_left (by simp [q]))) done
  | mul d i j =>
    simp only [allowed,GuardPower.safe,GuardPower.slot,Bool.and_eq_true,Bool.or_eq_true,
      beq_iff_eq,bne_iff_ne,decide_eq_true_eq,and_true] at ok
    obtain ⟨⟨⟨⟨wd,li⟩,r⟩,_⟩,_⟩ := ok
    have cj : Cell j := r.elim Or.inl (fun e => .inr (.inl e))
    exact multiplied targets h m d i j wd (.inl li) cj fits done
  | sq d i n =>
    simp only [allowed,GuardPower.safe,GuardPower.slot,Bool.and_eq_true,
      beq_iff_eq,bne_iff_ne,decide_eq_true_eq,and_true] at ok
    obtain ⟨⟨⟨⟨ld,li⟩,_⟩,pos⟩,bound⟩ := ok
    exact squared targets h m d i n (.inl ld) (.inl li) pos bound fits done

theorem sequence (targets : Targets) (h : Live a s) (m : Matches a f s.mem) (ops : List Op)
    (b : Bool) (ok : legal b ops = true) (x0 : b = true → (s.reg 0).toNat = a.src)
    (fits : s.pc+span ops < 2^64) (done : ops.foldlM exec f = some g) :
    ∃ t, ops.foldlM (step targets) s = some t ∧ Result a s t g (span ops) := by
  induction ops generalizing s f b with
  | nil =>
    change some f = some g at done
    cases done
    exact ⟨s,rfl,h.sp,rfl,fun _ _ _ => rfl,m,fun _ _ => rfl⟩
  | cons op ops ih =>
    rw [List.foldlM_cons] at done
    obtain ⟨mid,head,tail⟩ := Option.bind_eq_some_iff.mp done
    rw [legal,Bool.and_eq_true] at ok
    rw [span] at fits
    obtain ⟨u,first,v⟩ := one targets h m op b ok.1 x0 (by omega) head
    obtain ⟨t,rest,w⟩ := ih (v.live h) v.mem false ok.2 (by simp)
      (by rw [v.pc];omega) tail
    refine ⟨t,?_,w.sp,?_,?_,w.mem,v.fixed.trans w.fixed⟩
    · rw [List.foldlM_cons,first];exact rest
    · rw [w.pc,v.pc,span,Nat.add_assoc]
    · exact fun i lo ne => (w.reg i lo ne).trans (v.reg i lo ne)

theorem computed (targets : Targets) (h : Live a s) (x : Fp) (m : Matches a (start x) s.mem)
    (x0 : (s.reg 0).toNat = a.src) (fits : s.pc+4*117 < 2^64) :
    ∃ t, body.foldlM (step targets) s = some t ∧ t.sp = a.base ∧ t.pc = s.pc+4*117 ∧
      Kept s.reg t.reg ∧ Fixed a s.mem t.mem ∧
      WideStack.get t.mem a.dst 40 = GuardPre.bytes (GuardPower.run x) := by
  have ev : GuardPower.eval GuardSquare.run GuardProduct.run x = some (GuardPower.run x) := by
    simp only [GuardPower.run,GuardPower.initialized,Option.get_some]
  unfold GuardPower.eval at ev
  obtain ⟨g,done,out⟩ := Option.bind_eq_some_iff.mp ev
  obtain ⟨t,run,v⟩ := sequence targets h m body true schedule.1 (fun _ => x0)
    (by rw [schedule.2];exact fits) done
  exact ⟨t,run,v.sp,by rw [v.pc,schedule.2],v.reg,v.fixed,v.mem output (.inr (.inr rfl)) _ out⟩

#print axioms schedule
#print axioms sequence
#print axioms computed
end Fastpq.Security.GuardPowerSteps
