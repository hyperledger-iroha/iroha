import FastpqGroupCalls
import FastpqGroupDecoded
import FastpqGroupAffine
import FastpqGroupWindows
import FastpqInvMachine

/-! Carry both scalars and the decoded key of one signature into the
linked field computation. The table and the scalar slots share a stack.
GroupEquation relates the signed-window sum to the binary scalar loop.
InvMachine supplies the reciprocal to the final two field products. -/
namespace Fastpq.Security.GroupPath
open GroupPointBase (Extended Bounded view)
open GroupRecode (Stream)
open GroupLookup (Stack)
open GroupOps (State)
open IteratorMapping (Process)
open SignatureInput (Point order opposite decodePoint compress)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

/-- The output at SP+160 after the top digit and 63 lower digits. -/
def accumulator (s : Stack) := GroupWindows.loaded (GroupWindows.run s 63)

def projected (m : Process) (slide : Nat) (s : Stack) (regs : State) (p : Point)
    (k t : Nat) : Option Point :=
  (GroupRecode.execute m slide s k t).bind fun u =>
    (GroupBuild.execute m slide u (GroupArithmetic.initial regs p)).bind fun table =>
      (GroupWindows.execute m slide table).bind (InvMachine.complete m slide regs)

private theorem follow {a b c : Stack} {x : Option Stack}
    {f g : Stack → Option Stack} {j : Stack → Option Point} {pt : Point} {q : Bytes}
    (h : x = some a) (k : f a = some b) (l : g b = some c)
    (final : j c = some pt) (res : compress pt = q) :
    (x.bind (fun d => (f d).bind (fun e => (g e).bind j))).map compress = some q := by
  rw [h,Option.bind_some,k,Option.bind_some,l,Option.bind_some,final,Option.map_some,res]

private theorem outputOf {v w : Point} (regs : State) (cv : GroupCurve.Canonical v) (eq : v = w) :
    compress (GroupArithmetic.result regs v) = compress w :=
  (GroupArithmetic.encoded regs v cv).trans (congrArg compress eq)

theorem output {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) {s u table : Stack} {regs : State} {p : Point} {k t : Nat}
    (spill : GroupRecode.execute m slide s k t = some u)
    (calls : GroupBuild.execute m slide u (GroupArithmetic.initial regs (opposite p)) = some table)
    (bounded : Bounded (accumulator table))
    (eq : view (accumulator table) = GroupWindows.formula table 63) :
    (projected m slide s regs (opposite p) k t).map compress =
      some (compress (GroupWindows.formula table 63)) := by
  exact follow (f := fun a => GroupBuild.execute m slide a (GroupArithmetic.initial regs (opposite p)))
    (g := GroupWindows.execute m slide)
    (j := InvMachine.complete m slide regs)
    spill calls (GroupWindows.fetch h v table)
    (InvMachine.output h v regs (GroupWindows.run table 63) bounded)
    (outputOf regs (GroupCurve.view_canonical (accumulator table)) eq)

structure Receipt (m : Process) (slide : Nat) (s : Stack) (regs : State)
    (p : Point) (k t : Nat) (u table : Stack) : Prop where
  spill : GroupRecode.execute m slide s k t = some u
  calls : GroupBuild.execute m slide u (GroupArithmetic.initial regs (opposite p)) = some table
  built : GroupBuild.Constructed u table (GroupArithmetic.initial regs (opposite p))
  seed : view (GroupArithmetic.initial regs (opposite p)) = opposite p
  challenge : Stream table false k
  scalar : Stream table true t
  selects : ∀ i, i < 64 → GroupVariable.Window m slide table i
  rows : ∀ i, i < 8 → GroupAffine.Same (view (GroupVariable.row table i))
    (GroupBuild.reference (opposite p) i)
  stable : GroupWindows.Stable table (GroupWindows.run table 63)
  bounded : Bounded (accumulator table)
  formula : view (accumulator table) = GroupWindows.formula table 63
  output : (projected m slide s regs (opposite p) k t).map compress =
    some (compress (GroupWindows.formula table 63))

theorem submitted {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) {key : Bytes} {p : Point} (ok : decodePoint key = some p)
    (k t : Nat) (hk : k < order) (ht : t < order) (s : Stack) (regs : State) :
    ∃ u table, Receipt m slide s regs p k t u table := by
  obtain ⟨u,spill,_,kstream,tstream,_⟩ := GroupRecode.checked m slide h v s k t hk ht
  let first := GroupArithmetic.initial regs (opposite p)
  let table := GroupBuild.build u first
  obtain ⟨fit,seed⟩ := GroupArithmetic.key ok regs
  have rel : GroupDouble.Relations (view first) := by
    unfold first
    rw [seed]
    exact (GroupDecoded.decoded ok).2.2
  have calls := GroupBuild.fetch h v u first
  have built := GroupBuild.constructed u first fit
  have ks := GroupBuild.stream u first false k kstream
  have ts := GroupBuild.stream u first true t tstream
  obtain ⟨read,bounded,formula⟩ := GroupWindows.result table k t built.1 ks ts
  change accumulator table = _ at read
  have eq := (congrArg view read).trans formula
  have fitOut := (congrArg Bounded read).mpr bounded
  refine ⟨u,table,spill,calls,built,seed,ks,ts,
    GroupVariable.fromStream h v ks built.1,?_,(GroupWindows.history table 63 (by decide)).1,
    fitOut,eq,output h v spill calls fitOut eq⟩
  · intro i hi
    have row := (built.2.2.2 i hi).1
    have same := GroupAffine.rows first fit rel i hi
    exact (congr (congrArg GroupAffine.Same (congrArg view row.symm))
      (congrArg (fun x => GroupBuild.reference x i) seed)).mp same

structure Checked (m : Process) (slide : Nat) : Prop where
  calls : GroupCalls.Checked m slide
  decoded : GroupDecoded.Checked
  scaling : GroupAffine.Checked
  windows : GroupWindows.Checked
  inversion : InvMachine.Checked m slide

theorem checked {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) : Checked m slide :=
  ⟨GroupCalls.checked h v,GroupDecoded.checked,GroupAffine.checked,GroupWindows.checked,
    InvMachine.checked h v⟩

end Fastpq.Security.GroupPath
