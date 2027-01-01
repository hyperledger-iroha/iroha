import FastpqDeployMirStorage
import FastpqDeployMirSlice

/-! Value projection of the verifier on a borrowed signature. The local
accesses and normal edges come from the separate MIR projection. Library
services below use the existing mathematical values of the signature
model. They do not model intermediate writes inside an arithmetic call. -/
namespace Fastpq.Security.DeployMir
open SignatureInput (Point order expected)
open DecoderRefinement (little)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open WideStack (Stack)
set_option maxHeartbeats 1400000
set_option maxRecDepth 16000

inductive Failure where
  | pointer (cause : Fault)
  | unwind (call : Service)
  | forbidden (call : Service)
  deriving DecidableEq, Repr

abbrev Answer := Except Failure (List Nat × Bool)

/-- A library call can return a normal value or fail to return one.
An absent scalar *inside* a normal return is a signature rejection. -/
structure Library where
  scalar : Bytes → Option (Option Nat)
  digest : Bytes → Bytes → Hash → Option Bytes
  reduce : Bytes → Option Nat
  negate : Point → Option Point
  group : Nat → Point → Nat → Option Point
  compress : Point → Option Bytes

def values : Library where
  scalar tail := some (if little tail < order then some (little tail) else none)
  digest r k msg := some (SignatureInput.Sha.digest (r ++ k ++ msg.toList))
  reduce d := some (little d % order)
  negate p := some (SignatureInput.opposite p)
  group k neg s := some (SignatureInput.add (SignatureInput.scale k neg)
    (SignatureInput.scale s SignatureInput.basePoint))
  compress r := some (SignatureInput.compress r)

/-- Preserve the compiler's unwind classification at a failed call.
This records an edge, without inventing a native unwind implementation. -/
def failure (pc : Nat) : Failure :=
  match (program[pc]?).map Block.term with
  | some (.call f _ true) => .unwind f
  | some (.call f _ false) => .forbidden f
  | _ => .pointer .invalid

def finish (m : Stack) (r : Slice) (n : Nat) (encoded : Bytes) : Answer :=
  match compare32 m r encoded with
  | .error e => .error (.pointer e)
  | .ok b => .ok (if r.len = 32 then [n,1,r.len,b.toNat] else [n,1,r.len], b)

/-- The order of calls is bb2, bb17, bb5, bb6, bb7 and bb18.
The four inline assembly pointers refer to the output, reduced digest,
negated point and signature scalar in this order. -/
def process (ops : Library) (m : Stack) (r tail : Slice) (k : Bytes) (msg : Hash) (p : Point) :
    Answer :=
  match ops.scalar (tail.bytes m) with
  | none => .error (failure 2)
  | some none => .ok ([tail.len,0],false)
  | some (some s) =>
    match ops.digest (r.bytes m) k msg with
    | none => .error (failure 17)
    | some digest =>
      match ops.reduce digest with
      | none => .error (failure 5)
      | some challenge =>
        match ops.negate p with
        | none => .error (failure 6)
        | some neg =>
          match ops.group challenge neg s with
          | none => .error (failure 7)
          | some q =>
            match ops.compress q with
            | none => .error (failure 18)
            | some encoded => finish m r tail.len encoded

def verify (ops : Library) (m : Stack) (sig : Slice) (k : Bytes) (msg : Hash) (p : Point) :
    Answer :=
  match unsize64 sig with
  | .error e => .error (.pointer e)
  | .ok bytes =>
    match splitAt bytes 32 with
    | .error e => .error (.pointer e)
    | .ok (r,t) =>
      match try32 t with
      | .error e => .error (.pointer e)
      | .ok cast =>
        match unwrap cast with
        | .error e => .error (.pointer e)
        | .ok tail => process ops m r tail k msg p

theorem policies :
    failure 0 = .unwind .split ∧ failure 15 = .unwind .unwrap ∧
    failure 2 = .unwind .scalar ∧ failure 17 = .unwind .digest ∧
    failure 5 = .unwind .reduce ∧ failure 6 = .unwind .negate ∧
    failure 7 = .forbidden .group ∧ failure 18 = .unwind .compress ∧
    failure 20 = .forbidden .rawEq := by decide +kernel

variable {m : Stack} {v : Slice}

theorem borrow (h : Halves m v) (ops : Library) (k : Bytes) (msg : Hash) (p : Point) :
    verify ops m v k msg p = process ops m (v.left 32) (v.right 32) k msg p := by
  simp only [verify,h.unsized,h.split,h.rightCast,h.unwrapped]

theorem badBorrow (h : ¬ v.Valid) (ops : Library) (k : Bytes) (msg : Hash) (p : Point) :
    verify ops m v k msg p = .error (.pointer .invalid) := by
  simp only [verify,(invalid m h 32 k).1]

def comparison (sig k : Bytes) (msg : Hash) (p : Point) :=
  sig.take 32 == expected k msg (sig.take 32) (little (sig.drop 32)) p

def verdict (sig k : Bytes) (msg : Hash) (p : Point) : List Nat × Bool :=
  if little (sig.drop 32) < order then
    let b := comparison sig k msg p
    ([32,1,32,b.toNat],b)
  else ([32,0],false)

theorem decision (h : Halves m v) (k : Bytes) (msg : Hash) (p : Point) :
    verify values m v k msg p = .ok (verdict (v.bytes m) k msg p) := by
  rw [borrow h]
  by_cases small : little ((v.bytes m).drop 32) < order <;>
    simp only [process,values,h.take,h.drop,h.rightLen,verdict,small,↓reduceIte]
  · let r := SignatureInput.add
      (SignatureInput.scale (SignatureInput.challenge k msg ((v.bytes m).take 32))
        (SignatureInput.opposite p))
      (SignatureInput.scale (little ((v.bytes m).drop 32)) SignatureInput.basePoint)
    change finish m (v.left 32) 32 (SignatureInput.compress r) = _
    rw [finish,h.compared _ (SignatureInput.compress_spec r).1]
    simp only [h.leftLen,↓reduceIte]
    rfl

def Safe (tags : List Nat) : Prop :=
  ∃ path frame, run path.length 0 tags initial = some (path,frame) ∧
    frame.live = initial.live ∧ 0 ∈ frame.ready ∧
    ((path = shortPath ∧ calls path = allCalls.take 3) ∨
     (∃ b, path = fullPath b ∧ calls path = allCalls))

theorem storage (sig k : Bytes) (msg : Hash) (p : Point) :
    Safe (verdict sig k msg p).1 := by
  unfold verdict
  split
  · let b := comparison sig k msg p
    obtain ⟨frame,r,l,i⟩ := returned (fullStorage b).1
    exact ⟨_,frame,r,l,i,.inr ⟨b,rfl,(fullStorage b).2⟩⟩
  · obtain ⟨frame,r,l,i⟩ := returned shortStorage.1
    exact ⟨_,frame,r,l,i,.inl ⟨rfl,shortStorage.2⟩⟩

#print axioms policies
#print axioms borrow
#print axioms badBorrow
#print axioms decision
#print axioms storage
end Fastpq.Security.DeployMir
