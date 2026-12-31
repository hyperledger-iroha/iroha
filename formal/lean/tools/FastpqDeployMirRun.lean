import FastpqDeployMirSteps

/-! Execution from the entry, without a caller-supplied path or branch
tags. A missing answer denotes a stuck state or exhausted fuel. A modeled
pointer or service failure has an explicit answer and cannot be mistaken
for BadSignature. -/
namespace Fastpq.Security.DeployMir.Machine
open SignatureInput (Point)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open WideStack (Stack)
set_option maxHeartbeats 2500000
set_option maxRecDepth 22000

abbrev Response := Option (Except Failure Val)

def pointer {α : Type} (f : α → Val) : Except Fault α → Response
  | .ok x => some (.ok (f x))
  | .error e => some (.error (.pointer e))

def service {α : Type} (name : Service) (unwind : Bool) (f : α → Val) : Option α → Response
  | some a => some (.ok (f a))
  | none => some (.error (if unwind then .unwind name else .forbidden name))

def respond (ops : Library) (m : Stack) (u : Bool) :
    Service → List Val → Option Nat → Response
  | .split, [.input v], some n =>
    pointer (fun z => .pair z.1 z.2) (do splitAt (← unsize64 v) n)
  | .unwrap, [.cast c], none => pointer .array (unwrap c)
  | .scalar, [.array t], none => service .scalar u .decoded (ops.scalar (t.bytes m))
  | .digest, [.bytes r,.keyBytes k,.message msg], none =>
    service .digest u .digest (ops.digest (r.bytes m) k msg)
  | .reduce, [.hashRef d], none => service .reduce u .scalar (ops.reduce d)
  | .negate, [.pointRef p], none => service .negate u .point (ops.negate p)
  | .group, [.scalar c,.point neg,.scalar s], none =>
    service .group u .point (ops.group c neg s)
  | .compress, [.pointRef q], none => service .compress u .compressed (ops.compress q)
  | .rawEq, [.array r,.encodedRef enc], none => pointer .bit (rawEq m r enc)
  | _, _, _ => none

abbrev Output := Option Answer

def record (k : Option Nat) (out : Output) : Output :=
  match k,out with
  | some n,some (.ok (ns,b)) => some (.ok (n::ns,b))
  | _,o => o

def resume (ops : Library) (m : Stack) (next : Nat → Locals → Output) : Option Step → Output
  | none => none
  | some (.ret b) => some (.ok ([],b))
  | some (.jump n k s) => record k (next n s)
  | some (.issue f args imm u dst n s) =>
    match respond ops m u f args imm with
    | none => none
    | some (.error e) => some (.error e)
    | some (.ok v) => next n (put s dst v)

def execute (ops : Library) (m : Stack) (code : List Code) : Nat → Nat → Locals → Output
  | 0, _, _ => none
  | fuel+1, pc, s => resume ops m (execute ops m code fuel) (step code pc s)

def evaluate (ops : Library) (m : Stack) (x : Input) :=
  execute ops m blocks 17 0 x.init

variable {m : Stack} (ops : Library) (x : Input)

theorem finalSteps (r t : Slice) (s c : Nat) (enc : Bytes) (b : Bool) :
    execute ops m blocks 4 19 (put (compareFrame x r t s c enc) 26 (.bit b)) =
      some (.ok ([b.toNat],b)) := by
  rw [execute,resultBranch,resume,execute,storeResult,resume,execute,cleanup,resume,
    execute,returning,resume]
  rfl

theorem compareSteps (r t : Slice) (s c : Nat) (neg q : Point) (enc : Bytes)
    (hr : r.Valid) (len : r.len = 32) :
    execute ops m blocks 6 8 (put (packed x r t s c neg q) 21 (.compressed enc)) =
      (if enc.length = 32 then some (.ok ([32,(r.bytes m == enc).toNat],r.bytes m == enc))
       else some (.error (.pointer .invalid))) := by
  rw [execute,headBranch _ _ _ _ _ _ _ _ len,resume,execute,
    eqCall _ _ _ _ _ _ (cast32 hr len).1,resume,respond]
  by_cases width : enc.length = 32
  · rw [raw_eq m hr len width]
    simp only [width,↓reduceIte]
    change record (some 32) (execute ops m blocks 4 19
      (put (compareFrame x r t s c enc) 26 (.bit (r.bytes m == enc)))) = _
    rw [finalSteps]
    rfl
  · simp only [rawEq,width,and_false,↓reduceIte]
    rfl

theorem rejectedSteps (r t : Slice) :
    execute ops m blocks 12 3 (put (ready x r t) 13 (.decoded none)) =
      some (.ok ([0],false)) := by
  rw [execute,rejected,resume,execute,residualReturn,resume,execute,returning,resume]
  rfl

theorem enter (h : Halves m x.v) :
    evaluate ops m x =
      record (some 32) (execute ops m blocks 13 2
        (put (ready x (x.v.left 32) (x.v.right 32)) 8 (.array (x.v.right 32)))) := by
  rw [evaluate,execute,entry]
  have split : respond ops m true .split [.input x.v] (some 32) =
      some (.ok (.pair (x.v.left 32) (x.v.right 32))) := by
    rw [respond,h.unsized]
    change pointer _ (splitAt x.v 32) = _
    rw [h.split]
    rfl
  change resume ops m (execute ops m blocks 16)
    (some (.issue .split [.input x.v] (some 32) true 6 1 x.init)) = _
  rw [resume,split]
  change execute ops m blocks 16 1 (put x.init 6 (.pair (x.v.left 32) (x.v.right 32))) = _
  rw [execute,tailBranch _ _ _ h.rightLen,resume,execute,
    tailCast _ _ _ (cast32 h.rightValid h.rightLen).1,resume,execute,unwrapCall,resume]
  rfl

theorem runServices (r t : Slice) (hr : r.Valid) (len : r.len = 32) (width : t.len = 32) :
    record (some 32) (execute ops m blocks 13 2 (put (ready x r t) 8 (.array t))) =
      some (process ops m r t x.k x.msg x.p) := by
  rw [execute,scalarCall,resume,respond,process]
  cases hs : ops.scalar (t.bytes m) with
  | none => rfl
  | some opt =>
    cases opt with
    | none =>
      simp only [service]
      rw [rejectedSteps,width]
      rfl
    | some s =>
      simp only [service]
      rw [execute,decoded,resume,execute,digestCall,resume,respond]
      cases hd : ops.digest (r.bytes m) x.k x.msg with
      | none => rfl
      | some d =>
        simp only [service]
        rw [execute,reduceCall,resume,respond]
        cases hc : ops.reduce d with
        | none => rfl
        | some c =>
          simp only [service]
          rw [execute,negateCall,resume,respond]
          cases hn : ops.negate x.p with
          | none => rfl
          | some neg =>
            simp only [service]
            rw [execute,groupCall,resume,respond]
            cases hg : ops.group c neg s with
            | none => rfl
            | some q =>
              simp only [service]
              rw [execute,compressCall,resume,respond]
              cases hp : ops.compress q with
              | none => rfl
              | some enc =>
                simp only [service]
                rw [compareSteps _ _ _ _ _ _ _ _ _ hr len,finish,compare32]
                by_cases w : enc.length = 32
                · simp only [w,↓reduceIte,(cast32 hr len).2.1,raw_eq m hr len w,len,width]
                  rfl
                · simp only [w,↓reduceIte]
                  rfl

/-- All input descriptors, including malformed ones, and every
interpretation of the six fallible arithmetic services. -/
theorem refines : evaluate ops m x = some (verify ops m x.v x.k x.msg x.p) := by
  by_cases ok : x.v.Valid ∧ x.v.len = 64
  · have h := halves m ok.1 ok.2
    rw [enter _ _ h,borrow h]
    exact runServices ops x _ _ h.leftValid h.leftLen h.rightLen
  · have invalidInput : unsize64 x.v = .error .invalid := by simp [unsize64,ok]
    rw [evaluate,execute,entry,resume,respond,verify,invalidInput]
    rfl
#print axioms finalSteps
#print axioms compareSteps
#print axioms rejectedSteps
#print axioms enter
#print axioms runServices
#print axioms refines
end Fastpq.Security.DeployMir.Machine
