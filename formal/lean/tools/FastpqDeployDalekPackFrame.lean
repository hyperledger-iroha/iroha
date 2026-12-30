import FastpqDeployDalekPackCode
import FastpqDeployDalekPackEmit
import FastpqDeployDalekMemory

/-! The input loads occur before any stores. The STRB sequence is
therefore safe even if the caller aliases output with part of the input. -/
namespace Fastpq.Security.DeployDalekPack
open DeployDalekMachine (State Mem size load store write)
open DeployDalekMemory (storeSize writeSnoc)
open DeployDalekCalls (preserved)
open StrictField (Limbs B Loose value)
set_option maxRecDepth 16000
set_option maxHeartbeats 600000

def src (s : View) : Limbs :=
  let p := (s.r 0+0)%size
  let q := (s.r 0+24)%size
  let loadAt (n : Nat) := (load s.m n 8).1%size
  ⟨loadAt p,loadAt (p+8),loadAt ((s.r 0+16)%size),loadAt q,loadAt (q+8)⟩

def operand (s : View) : Limbs := ⟨s.r 13,s.r 15,s.r 11,s.r 10,s.r 9⟩

def rawCompute (x : Limbs) :=
  let f n := n%B%size
  let p : Limbs :=
    ⟨umadd (shr x.e 51) (f x.a),shifted (f x.b) x.a,shifted (f x.c) x.b,
     shifted (f x.d) x.c,shifted (f x.e) x.d⟩
  let b := shr (chain p ((p.a+19)%size)).e 51
  chain p (umadd b p.a)

theorem reducedRaw (s : View) :
    operand (reduceOps.foldl action s) = rawCompute (src s) := by rfl

theorem reducedView (s : View) :
    operand (reduceOps.foldl action s) = compute (src s) := by
  have cut (n : Nat) : n%B%size = n%B :=
    Nat.mod_eq_of_lt (Nat.lt_trans (Nat.mod_lt n (by decide : 0 < B)) (by decide : B < size))
  rw [reducedRaw]
  simp only [rawCompute,compute,fold,cut]

theorem readOk (s : View) :
    let p := (s.r 0+0)%size
    let q := (s.r 0+24)%size
    (reduceOps.foldl action s).ok = (s.ok && (load s.m p 8).2 && (load s.m (p+8) 8).2 &&
      (load s.m q 8).2 && (load s.m (q+8) 8).2 && (load s.m ((s.r 0+16)%size) 8).2) := by rfl

theorem readMem (s : View) : (reduceOps.foldl action s).m = s.m := by rfl

def send (m : Mem) (p : Nat) (xs : List Nat) :=
  xs.zipIdx.foldl (fun u (x,i) => store u ((p+i)%size) 1 x) m

def records : List Row → View → List (Nat × Nat)
  | [],_ => []
  | r::rs,s =>
    match r.act with
    | .byte d k => (if d = 31 then 0 else s.r d,k)::records rs (action s r)
    | _ => records rs (action s r)

theorem outputs (s : View) : records emitOps s = (values (operand s)).zipIdx := by rfl

private theorem snoc {motive : List Nat → Prop} (nil : motive [])
    (step : ∀ bs b, motive bs → motive (bs ++ [b])) (bs : List Nat) : motive bs := by
  have rev (ys : List Nat) : motive ys.reverse := by
    induction ys with
    | nil => exact nil
    | cons b ys ih => rw [List.reverse_cons];exact step _ b ih
  simpa only [List.reverse_reverse] using rev bs.reverse

theorem send_eq (m : Mem) (p : Nat) (xs : List Nat) (safe : p+xs.length ≤ size) :
    send m p xs = write m p (xs.map Nat.toUInt8) := by
  induction xs using snoc with
  | nil => rfl
  | step xs x ih =>
    simp only [List.length_append,List.length_singleton] at safe
    rw [send,List.zipIdx_append,List.zipIdx_singleton,Nat.zero_add,List.foldl_append,
        List.foldl_cons,List.foldl_nil,List.map_append,List.map_singleton,writeSnoc,List.length_map]
    change store (send m p xs) ((p + xs.length) % size) 1 x = _
    rw [Nat.mod_eq_of_lt (by omega : p+xs.length < size),ih (by omega)]
    rfl

#print axioms reducedView
#print axioms outputs
#print axioms send_eq
end Fastpq.Security.DeployDalekPack
