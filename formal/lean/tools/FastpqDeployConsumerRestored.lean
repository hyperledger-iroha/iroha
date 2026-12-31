import FastpqDeployConsumerPoint
import FastpqDeployConsumerPop

/-! Use the saved pairs to return from the inlined constructor.
The three input addresses and the message length come from the original
call. X27 is the base of the unaligned copy area. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open SignatureInput (Point)
variable {c t' : CPU} {q : Point}

structure ForCopy (sp slide : Nat) (r : Bank) (q : Point) (t : CPU) : Prop where
  pc_eq : t.pc = pc slide 534
  stack : t.sp = sp+1216
  key : t.reg 25 = r 0
  sig : t.reg 24 = r 1
  msg : t.reg 23 = r 2
  len : t.reg 22 = r 3
  target : (t.reg 27).toNat = t.sp+112
  result : t.reg 19 = r 8
  point : get t.mem (t.sp+288) 64 = encoding q

theorem restored (h : Image disk b.mem sp slide) (args : Args k sig msg b.mem sp slide r)
    (out : Handoff k sig msg m sp slide r b) (post : Epilogue b c sp slide q) :
    ∃ t, DeployConsumerPop.run slide c = some t ∧ ForCopy sp slide r q t ∧
      Args k sig msg t.mem sp slide r ∧ Image disk t.mem sp slide := by
  obtain ⟨a,s,_,_,e⟩ := out.source
  have stk := s.stack
  have img := h.kept post.outside
  obtain ⟨t,exec,stack,pos,mem,res,_,_,_,keep⟩ := DeployConsumerPop.executed
    (base:=sp+1216) (r:=a.reg) img post.position (by rw [post.stack];omega) (by omega)
    (by rw [post.saves _ (by omega) (by omega),← stk];exact e.low)
    (by rw [post.saves _ (by omega) (by omega),← stk];exact e.high)
  have reg (i : Nat) (lo : 22 ≤ i) (hi : i ≤ 29) : t.reg i = b.reg i :=
    (keep _ (by omega) (by omega) (by omega) (by omega)).trans (post.regs _ lo hi)
  have live (i : Nat) (lo : 22 ≤ i) (hi : i ≤ 25) : t.reg i = a.reg i :=
    (reg _ lo (by omega)).trans (e.kept _ (by omega) (by omega) (by omega) (by omega) (by omega))
  refine ⟨t,exec,⟨?_,stack,?_,?_,?_,?_,?_,res.trans s.result,?_⟩,?_,?_⟩
  · rw [post.zero,selected rfl] at pos;exact pos
  · exact (live 25 (by decide) (by decide)).trans s.key
  · exact (live 24 (by decide) (by decide)).trans s.signature
  · exact (live 23 (by decide) (by decide)).trans s.message
  · exact (live 22 (by decide) (by decide)).trans s.len
  · rw [reg 27 (by decide) (by decide),e.x27,stk,stack]
    exact Nat.mod_eq_of_lt (by have := h.layout.room;omega : sp+1216+112 < 2^64)
  · rw [mem,stack];exact post.memory
  · rw [mem];exact args.kept (fun i hi _ => post.outside i hi)
  · rw [mem];exact img

#print axioms restored
end Fastpq.Security.DeployConsumer
