import FastpqGuardStatus

/-! Execute verify_borrowed through the first return. The same byte
array passes through both prologues, the live validator path and RET.
Compare X0 only after the epilogue has reloaded X30. -/
namespace Fastpq.Security.GuardInvoke
open ScalarMachine (Caller)
open GuardBorrow (frame registers continuation)
open GuardSave (Bank CPU set saved)
open GuardBuffer (Effects)
open GuardStatus (expected)
open WideStack (Stack get)
open NoritoProof (Bytes)
open IteratorMapping (Process)
set_option maxRecDepth 16384
set_option maxHeartbeats 95000

structure Returned where
  cpu : CPU
  calls : List Nat

def exit (slide : Nat) (h : CPU) (t : Stack × GuardBranch.Result) :=
  (GuardSave.leave t.1 h.sp slide (set h.reg 0 t.2.status)).map fun done =>
    Returned.mk done t.2.calls

abbrev Body := Nat → Nat → Stack → Option (Stack × GuardBranch.Result)

def withBody (step : Body) (slide sp : Nat) (s : Stack) (r : Bank) : Option Returned :=
  (GuardSave.enter s sp slide r).bind fun h =>
    (step h.sp (h.reg 19).toNat h.mem).bind (exit slide h)

def perform (e : Effects) (slide sp : Nat) (s : Stack) (r : Bank) :=
  withBody (GuardTrace.run e GuardDalek.small (GuardSave.active r sp slide)) slide sp s r

def output (e : Effects) (slide sp : Nat) (s : Stack) (r : Bank) (key : Bytes) :=
  GuardTrace.finish e (GuardSave.active r sp slide) sp (r 0).toNat
    (GuardSave.save s sp (saved r)) (expected e sp key).calls

def last (sp slide : Nat) (r : Bank) (x : UInt64) :=
  GuardSave.reload (set (GuardSave.active r sp slide) 0 x) (saved r)

theorem registersBack (sp slide : Nat) (r : Bank) (x : UInt64) :
    let z := last sp slide r x
    z 0 = x ∧ saved z = saved r ∧ z 21 = r 21 ∧ z 22 = r 22 ∧ z 23 = r 23 := by
  exact ⟨rfl,rfl,rfl,rfl,rfl⟩

private theorem bindSome {α β : Type} {x : Option α} {a : α} {b : β}
    {f : α → Option β} (first : x = some a) (next : f a = some b) :
    x.bind f = some b := by rw [first];exact next

private theorem mapSome {α β : Type} {x : Option α} {a : α} (f : α → β)
    (h : x = some a) : x.map f = some (f a) := by rw [h];rfl

private theorem compose (step : Body) (slide sp : Nat) (s : Stack) (r : Bank)
    (ret : GuardBranch.Result) (t : Stack)
    (mid : step sp (r 0).toNat (GuardSave.save s sp (saved r)) =
      some (t,ret))
    (kept : GuardSave.restore t sp = saved r) :
    withBody step slide sp s r = some ⟨⟨sp+400,(r 30).toNat,last sp slide r ret.status,t⟩,ret.calls⟩ := by
  unfold withBody
  refine bindSome (GuardSave.entered s sp slide r) ?_
  refine bindSome mid ?_
  have back := GuardSave.left t sp slide (set (GuardSave.active r sp slide) 0 ret.status)
  rw [kept] at back
  exact mapSome (fun done => Returned.mk done ret.calls) back

theorem run (e : Effects) (slide sp : Nat) (s : Stack) (r : Bank) (key : Bytes)
    (sep : GuardBorrow.Outside sp (r 0).toNat) (read : get s (r 0).toNat 32 = key) :
    perform e slide sp s r =
      some ⟨⟨sp+400,(r 30).toNat,last sp slide r (expected e sp key).status,
        output e slide sp s r key⟩,(expected e sp key).calls⟩ := by
  have k := (GuardSave.key s sp (saved r) (r 0).toNat
    (by unfold GuardBorrow.Outside at sep; omega)).trans read
  have restored : GuardSave.restore (output e slide sp s r key) sp = saved r := by
    apply GuardSave.restore_eq s sp (saved r)
    intro i bound
    exact GuardTrace.kept e (GuardSave.active r sp slide) sp (r 0).toNat (GuardSave.save s sp (saved r))
      (expected e sp key).calls i (Or.inr bound)

  have done := GuardStatus.executed e (GuardSave.active r sp slide) sp (r 0).toNat (GuardSave.save s sp (saved r)) sep
  rw [k] at done
  exact compose (GuardTrace.run e GuardDalek.small (GuardSave.active r sp slide)) slide sp s r
    (expected e sp key) (output e slide sp s r key) done restored

theorem other (e : Effects) (slide sp : Nat) (s : Stack) (r : Bank) (key : Bytes)
    (i : Nat) (h : i < sp-2176 ∨ sp+400 ≤ i) :
    output e slide sp s r key i = s i := by
  exact (GuardTrace.kept e (GuardSave.active r sp slide) sp (r 0).toNat (GuardSave.save s sp (saved r))
    (expected e sp key).calls i (by omega)).trans (GuardSave.outside _ _ _ _ (by omega))

def intact (m : Process) (slide : Nat) (a : Caller) :=
  (ContextLink.words m (slide+BorrowedLink.entry) 66 == some BorrowedLink.borrowed) &&
  GuardBranch.start (a.reg 1) == 2 && GuardImage.check m slide && GuardDalek.check m slide

def call (m : Process) (slide : Nat) (e : Effects) (a : Caller) (s : Stack) :
    Option Returned :=
  if intact m slide a then
    (GuardBorrow.call a s slide).bind fun h => perform e slide (h.sp-400) h.mem h.reg
  else none

def memory (e : Effects) (slide : Nat) (a : Caller) (s : Stack) (key : Bytes) :=
  output e slide (frame a) (BorrowedKey.save a s) (registers a slide) key

variable {m : Process} {slide : Nat} {a : Caller} {s : Stack} {sig key msg : Bytes}

theorem checkedImage (h : GuardDalekLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (length : a.reg 1 = 32) : intact m slide a = true := by
  simp only [intact,(BorrowedLink.code h.1.1 v).1,length,GuardBranch.start_valid,
    GuardImage.ready h.1 v,GuardDalek.ready h v,beq_self_eq_true,Bool.true_and]

private theorem whenReady {α : Type} {b : Bool} (h : b = true) {x : Option α} {y : α}
    (ok : x = some y) : (if b then x else none) = some y := by rw [h];exact ok

theorem returns (h : GuardDalekLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (e : Effects) (depth : 2848 ≤ a.sp) (length : a.reg 1 = 32)
    (outside : BorrowedKey.outside a 0 32)
    (read : get (BorrowedKey.save a s) (a.reg 0).toNat 32 = key) :
    call m slide e a s = some ⟨⟨BorrowedKey.base a,continuation slide,
      last (frame a) slide (registers a slide) (expected e (frame a) key).status,
      memory e slide a s key⟩,(expected e (frame a) key).calls⟩ := by
  have ret := (GuardBorrow.ready a slide depth v).1
  have fit : frame a+400 = BorrowedKey.base a := by
    have := depth
    unfold frame BorrowedKey.base
    omega
  have done := run e slide (frame a) (BorrowedKey.save a s) (registers a slide)
    key (GuardBorrow.address _ _ depth outside) read
  rw [ret,fit] at done
  unfold call
  refine whenReady (checkedImage h v length) ?_
  refine bindSome (GuardBorrow.called a s slide) ?_
  exact done

theorem retained (e : Effects) (slide : Nat) (b : KeyMachine.Before a s sig key msg) :
    KeyMachine.Before a (memory e slide a s key) sig key msg :=
  GuardBorrow.preserved b (GuardBorrow.joined _ _ _ b.depth (other e slide _ _ _ _))

end Fastpq.Security.GuardInvoke
