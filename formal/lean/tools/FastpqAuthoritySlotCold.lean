import FastpqAuthorityBinding

/-! Follow the original pointer into mapped DATA, across the rebase
run and eager stores and through the first 157 lazy writes. As in
DeployBind.helpers, the key fact is the first 278 consecutive stores
in the rebase run. Apply delayedValue to that run as well. -/
namespace Fastpq.Security.AuthorityNative.Slot
open WideStack (Stack get)
open DecoderRefinement (little writeLE)
open DeployMach (image)
open DeployFile (place)
open DeployMachFix (Resolver trace pinned deferred eager scanned relocate write)
open DeployTapeRebase (execute writes interval span bounded)
open DeployTapeRebase.Linked (constants part15 bytes15_0 span15_0)
open DeployBind (before prefixAt delayedValue)
set_option maxRecDepth 32768
set_option maxHeartbeats 2100000

variable {s : Nat} {disk : Stack}

private theorem skip {c : Prop} [Decidable c] (hc : ¬c) {α : Type} {x y : α} :
    (if c then x else y) = y := by simp [hc]

theorem mapped (disk initial : Stack) (s : Nat) :
    get (place disk s image initial) (s+0x117e8c4e8) 8 = Binding.original disk := by
  unfold Binding.original WideStack.get
  apply List.map_congr_left
  intro j h
  have bound := List.mem_range.mp h
  have lo : image.data.vm ≤ 0x117e8c4e8 := by decide
  have hi : 0x117e8c4e8+8 ≤ image.data.vm+image.data.size := by decide
  have gap : image.data.vm+image.data.size ≤ image.linkEdit.vm := by decide
  have len : image.data.size ≤ image.data.span := by decide
  rw [place,DeployFile.segment,skip (by omega),DeployFile.segment,
    DeployStrictExit.selected ⟨by omega,by omega⟩]
  dsimp only
  rw [DeployStrictExit.selected (by omega)]
  exact congrArg disk (by omega)

private def rest := writes 250 (bytes15_0 / 16777216) 0x117e8c8b0

private theorem leading : part15.addresses = deferred ++ rest ∧
    ∀ x ∈ rest, 0x117e8c8b0 ≤ x := by
  have tail : span 250 (bytes15_0 / 16777216) 0x117e8c8b0 = some 0x117ed2220 := span15_0
  refine ⟨?_,fun x hx => ((bounded tail).2 x hx).1⟩
  change ((List.range 278).map fun i => 0x117e8c000+i*8) ++ rest = _
  unfold deferred
  exact congrArg (fun xs => xs ++ rest) (List.map_congr_left fun i _ => by rw [Nat.mul_comm])

private theorem joined (s : Nat) (m : Stack) (r : Resolver) (xs ys : List Nat) :
    trace s m r (xs ++ ys) = trace s (trace s m r xs) r ys := List.foldl_append

private theorem kept (s : Nat) (m : Stack) (r : Resolver)
    {xs : List Nat} (away : ∀ x ∈ xs, x+8 ≤ 0x117e8c4e8 ∨ 0x117e8c4e8+8 ≤ x) :
    get (trace s m r xs) (s+0x117e8c4e8) 8 = get m (s+0x117e8c4e8) 8 := by
  induction xs generalizing m with
  | nil => rfl
  | cons x xs ih =>
    have sep := away x (List.mem_cons_self ..)
    change get (trace s (write s r m x) r xs) _ _ = _
    rw [ih _ (fun y hy => away y (List.mem_cons_of_mem _ hy))]
    exact AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega)

private theorem untouched (s : Nat) (m : Stack) (r : Resolver) :
    get (trace s m r (pinned.later.take 157)) (s+0x117e8c4e8) 8 = get m (s+0x117e8c4e8) 8 := by
  have eq := delayedValue scanned s m r 157 157 (by decide)
  rw [show DeployBind.slot 157 = 0x117e8c4e8 from rfl,skip (by decide)] at eq
  exact eq

theorem written (s : Nat) (m : Stack) (r : Resolver) :
    get (trace s m r deferred) (s+0x117e8c4e8) 8 =
      writeLE 8 (r (s+0x117e8c4e8) (trace s m r (pinned.later.take 157))).toNat := by
  have eq := delayedValue scanned s m r pinned.later.length 157 (by decide)
  rw [List.take_length,show DeployBind.slot 157 = 0x117e8c4e8 from rfl,
    DeployStrictExit.selected (by decide)] at eq
  exact eq

private theorem rebased (s : Nat) (m : Stack) (r : Resolver) :
    get (before pinned s m r) (s+0x117e8c4e8) 8 =
      writeLE 8 (little (get m (s+0x117e8c4e8) 8) + s).toUInt64.toNat := by
  have left : execute constants.code 0x117980000 =
      some (0x117e88b40,constants.addresses) := constants.valid
  have one : ∀ x ∈ constants.addresses, x+8 ≤ 0x117e8c4e8 ∨ 0x117e8c4e8+8 ≤ x := by
    intro x hx
    have := (interval left).2 x hx
    omega
  have two : ∀ x ∈ rest, x+8 ≤ 0x117e8c4e8 ∨ 0x117e8c4e8+8 ≤ x := by
    intro x hx
    have := leading.2 x hx
    omega
  have three : ∀ x ∈ eager, x+8 ≤ 0x117e8c4e8 ∨ 0x117e8c4e8+8 ≤ x := by decide +kernel
  change get (trace s (trace s m (relocate s)
    (constants.addresses ++ part15.addresses)) r eager) _ _ = _
  rw [kept _ _ _ three,leading.1,joined,joined,kept _ _ _ two,written,relocate,
    untouched,kept _ _ _ one]

def prior (disk : Stack) (s : Nat) (initial : Stack) (r : Resolver) : Stack :=
  prefixAt pinned s (place disk s image initial) r 157

theorem cold (ok : Binding.check disk = true) (fit : s+DeployMach.endVM ≤ 2^64)
    (initial : Stack) (r : Resolver) :
    get (prior disk s initial r) (s+0x117e8c4e8) 8 = writeLE 8 (s+0x11209ebf0) := by
  change s+0x118d08000 ≤ 2^64 at fit
  rw [prior,prefixAt,untouched,rebased,mapped,Binding.raw ok,Nat.add_comm 0x11209ebf0 s,
    GuardPowerBytes.repr (by omega)]

#print axioms mapped
#print axioms written
#print axioms cold
end Fastpq.Security.AuthorityNative.Slot
