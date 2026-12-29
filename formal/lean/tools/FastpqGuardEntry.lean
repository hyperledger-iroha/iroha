import FastpqGuardInvoke
import FastpqGuardHandoff
import FastpqSignatureExit

/-! The validator's RET supplies both the status and the bytes for the
rest of verify_borrowed. The comparisons after the call use the restored
registers. The statement quantifies over every diagnostic response. -/
namespace Fastpq.Security.GuardEntry
open GuardBuffer (Effects)
open WideStack (Stack)
open ScalarMachine (Caller)
open GuardInvoke (Returned)
open GuardBorrow (frame)
open IteratorMapping (Process)
open SignatureInput (decodePoint verifyEd)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 300000

/-- Restore the live slice arguments from X19–X23. X1 has already
passed the 32-byte comparison. No caller-saved value is needed for the
three slices after the validator returns. -/
def forward (a : Caller) (regs : GuardSave.Bank) : Caller :=
  {a with reg := fun i =>
    if i = 0 then regs 22 else if i = 1 then 32 else if i = 2 then regs 21
    else if i = 3 then regs 23 else if i = 4 then regs 20 else if i = 5 then regs 19
    else a.reg i}

theorem forwarded (a : Caller) (slide : Nat) (x : UInt64) (k : a.reg 1 = 32) :
    forward a (GuardInvoke.last (frame a) slide (GuardBorrow.registers a slide) x) = a := by
  have eq : ∀ (f : Nat → UInt64), f = a.reg → {a with reg := f} = a :=
    fun f h => by rw [h]
  apply eq
  funext i
  repeat' first | split | subst i | exact k.symm | rfl

def next (m : Process) (slide : Nat) (a : Caller) (depth : 2848 ≤ a.sp)
    (scratch : Stack) (other : Nat → UInt64) (lr : UInt64) (r : Returned) :=
  (GuardBranch.resume (r.cpu.reg 0) == 16) &&
    (SignatureExit.entry m slide (forward a r.cpu.reg) depth r.cpu.mem scratch other lr).any BorrowedCall.success

def entry (m : Process) (slide : Nat) (e : Effects) (a : Caller) (depth : 2848 ≤ a.sp)
    (s scratch : Stack) (other : Nat → UInt64) (lr : UInt64) :=
  (GuardInvoke.call m slide e a s).any (next m slide a depth scratch other lr)

variable {m : Process} {slide : Nat} {a : Caller} {s : Stack} {sig key : Bytes} {msg : Hash}

private theorem anyOf {f : Returned → Bool} {v : Option Returned} {r : Returned}
    (h : v = some r) : v.any f = f r := by rw [h];rfl

theorem returned (h : GuardDalekLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (e : Effects) (b : KeyMachine.Before a s sig key msg.toList)
    (scratch : Stack) (other : Nat → UInt64) (lr : UInt64) :
    entry m slide e a b.depth s scratch other lr =
      (GuardDecision.strict key &&
       (SignatureExit.entry m slide a b.depth (GuardInvoke.memory e slide a s key)
         scratch other lr).any BorrowedCall.success) := by
  have read := (GuardBorrow.preserved b (GuardBorrow.saved a s b.depth)).keyBytes
  have go := GuardInvoke.returns h v e b.depth b.keyLength b.keyOutside read
  unfold entry
  refine Eq.trans (anyOf go) ?_
  simp only [next,(GuardInvoke.registersBack _ _ _ _).1,GuardStatus.proceeds,
    forwarded a slide _ b.keyLength]

theorem fromInput (h : GuardDalekLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (e : Effects) (b : KeyMachine.Before a s sig key msg.toList)
    (scratch : Stack) (other : Nat → UInt64) (lr : UInt64) :
    entry m slide e a b.depth s scratch other lr = verifyEd key msg sig := by
  refine Eq.trans (returned h v e b scratch other lr) ?_
  cases ok : decodePoint key with
  | none =>
    have bad : GuardDecision.strict key = false := by
      simp [Bool.eq_false_iff,GuardDecision.point,ok]
    rw [bad,Bool.false_and,verifyEd,ok]
    rfl
  | some p =>
    have pass := (GuardDecision.point key).mpr ⟨p,ok⟩
    rw [pass,Bool.true_and]
    exact SignatureExit.fromInput h.1.1 v ok (GuardInvoke.retained e slide b) _ _ _

theorem refusedLength (h : GuardDalekLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (e : Effects) (a : Caller) (depth : 2848 ≤ a.sp) (s scratch : Stack)
    (other : Nat → UInt64) (lr : UInt64) (bad : (a.reg 3).toNat ≠ 64) :
    a.reg 1 = 32 → BorrowedKey.outside a 0 32 →
    entry m slide e a depth s scratch other lr = false := by
  intro length sep
  have go := GuardInvoke.returns (s := s) h v e depth length sep rfl
  unfold entry
  refine Eq.trans (anyOf go) ?_
  simp only [next,forwarded a slide _ length,SignatureExit.rejectedLength h.1.1 v _ _ _ _ _ _ bad]
  exact Bool.and_false _

def native (m : Process) (slide : Nat) (e : Effects) (s : Stack)
    (key : Bytes) (msg : Hash) (sig : Bytes) :=
  if key.length = 32 ∧ sig.length < 2^64 then
    entry m slide e (SignatureExit.forLength sig.length.toUInt64) (by
      change 2848 ≤ 65536
      decide) (ChallengeInputs.place s sig key msg.toList) s (fun _ => 0) 0
  else false

theorem native_eq (h : GuardDalekLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (e : Effects) (s : Stack) (key : Bytes) (msg : Hash) (sig : Bytes) :
    native m slide e s key msg sig = verifyEd key msg sig := by
  by_cases k : key.length = 32
  · by_cases n : sig.length = 64
    · have b := SignatureExit.layout s sig key msg.toList n k (by simp)
      simp only [native,k,n,show 64 < 2^64 by decide,and_self,↓reduceIte]
      exact fromInput h v e b s (fun _ => 0) 0
    · have no : verifyEd key msg sig = false := by
        cases ok : decodePoint key <;> simp [verifyEd,ok,n]
      rw [no,native]
      split
      · rename_i fit
        refine refusedLength h v _ _ _ _ _ _ _ ?_ rfl (Or.inl ?_)
        · change sig.length % 2^64 ≠ 64
          rw [Nat.mod_eq_of_lt fit.2]
          exact n
        · change 4160+32 ≤ 65536-2848
          decide
      · rfl
  · have absent : decodePoint key = none := by
      cases ok : decodePoint key with
      | none => rfl
      | some p => exact absurd (SignatureInput.strict ok).1 k
    simp only [native,k,false_and,↓reduceIte,verifyEd,absent]
    rfl

theorem wrongKey (m : Process) (slide : Nat) (e : Effects) (a : Caller) (depth : 2848 ≤ a.sp)
    (s scratch : Stack) (other : Nat → UInt64) (lr : UInt64) (bad : a.reg 1 ≠ 32) :
    entry m slide e a depth s scratch other lr = false := by
  have skip : GuardInvoke.intact m slide a = false := by
    simp [GuardInvoke.intact,GuardBranch.start_eq,bad]
  simp only [entry,GuardInvoke.call,skip,Bool.false_eq_true,↓reduceIte,Option.any_none]

theorem afterKey {m : Process} {slide : Nat} (h : GuardDalekLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (e : Effects) (s : Stack) {key : Bytes}
    (msg : Hash) (sig : Bytes) {p} (ok : SignatureInput.decodePoint key = some p) :
    native m slide e s key msg sig =
      (SignatureExit.native m slide s key msg sig).any BorrowedCall.success :=
  (native_eq h v e s key msg sig).trans (SignatureExit.native_eq h.1.1 v s msg sig ok).symm

structure Checked (m : Process) (slide : Nat) : Prop where
  keys : GuardKeys.Checked
  strictCode : GuardStrict.Checked
  handoff : GuardHandoff.Checked
  branches : GuardBranch.Checked
  saves : GuardSave.Checked
  dalek : GuardDalek.Checked m slide
  call : ∀ a s, GuardBorrow.call a s slide = some ⟨BorrowedKey.base a,slide+GuardText.validateEntry,
    GuardBorrow.registers a slide,BorrowedKey.save a s⟩
  frame : ∀ a : Caller, 2848 ≤ a.sp → GuardBorrow.Ready a slide
  reload : ∀ sp r x, let z := GuardInvoke.last sp slide r x
    z 0 = x ∧ GuardSave.saved z = GuardSave.saved r ∧ z 21 = r 21 ∧ z 22 = r 22 ∧ z 23 = r 23
  status : ∀ e bank sp ptr s, GuardBorrow.Outside sp ptr →
    GuardTrace.run e GuardDalek.small bank sp ptr s =
      some (GuardTrace.finish e bank sp ptr s (GuardStatus.expected e sp (WideStack.get s ptr 32)).calls,
        GuardStatus.expected e sp (WideStack.get s ptr 32))
  refused : ∀ e (a : Caller) depth s scratch other lr, a.reg 1 ≠ 32 →
    entry m slide e a depth s scratch other lr = false
  accepted : ∀ e s key msg sig p, SignatureInput.decodePoint key = some p →
    native m slide e s key msg sig = (SignatureExit.native m slide s key msg sig).any BorrowedCall.success
  decision : ∀ e s key msg sig, native m slide e s key msg sig = SignatureInput.verifyEd key msg sig

theorem checked {m : Process} {slide : Nat} (h : GuardDalekLink.Mapped m slide)
    (v : ScalarLink.Valid slide) : Checked m slide :=
  ⟨GuardKeys.checked,GuardStrict.checked,GuardHandoff.checked,GuardBranch.checked,GuardSave.checked,GuardDalek.checked h v,
    fun a s => GuardBorrow.called a s slide,fun a d => GuardBorrow.ready a slide d v,
    fun sp => GuardInvoke.registersBack sp slide,GuardStatus.executed,wrongKey m slide,
    fun e s _ msg sig _ => afterKey h v e s msg sig,native_eq h v⟩

end Fastpq.Security.GuardEntry
