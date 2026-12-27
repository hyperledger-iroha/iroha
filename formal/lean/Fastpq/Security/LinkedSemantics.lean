import Fastpq.Security.ExecutionPath

/-! Execute the selected Mach-O routines at a common load offset. For a BL,
the signed immediate and current instruction address determine the callee.
Only destinations outside the nested wrapper machine use call contracts.
The object fixups and MIR dispatch table are proof inputs. The running
machine does not read either of them. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.Link.Live
open Native
open Codegen (Owner)
set_option maxRecDepth 8192
set_option maxHeartbeats 3500000

def pcAt (s : Slot) (index : Nat) : Nat := address s + 4 * index

private def resolved (s : Slot) : Bool :=
  (fixups s).all fun (i,id) =>
    match symbols.find? (fun row => row.2.1 == id) with
    | none => false
    | some (dest,k,tag) =>
      k == id && symbols.lookup dest == some (id,tag) &&
        (original s).calls.lookup i == some tag &&
        (words s)[i]? == some (encode (pcAt s i) dest)

private theorem checked (s : Slot) : resolved s = true := by
  cases s <;> rfl

/-- Every object relocation names the same destination reached by
executing the linked instruction. This includes external calls through
their stubs. The load offset uses mathematical integer addresses. -/
theorem relocation (s : Slot) (shift : Int) {i id : Nat} (fixup : (i,id) ∈ fixups s) :
    ∃ w dest tag, (words s)[i]? = some w ∧
      symbols.lookup dest = some (id,tag) ∧ (original s).calls.lookup i = some tag ∧
      patch (pcAt s i + shift) (dest + shift) = some w ∧
      w / 67108864 = 37 ∧ landing (pcAt s i + shift) w = dest + shift := by
  have check := List.all_eq_true.mp (checked s) (i,id) fixup
  have limit := List.all_eq_true.mp (all_fit s) (i,id) fixup
  cases h : symbols.find? (fun row => row.2.1 == id) with
  | none => simp only [h] at check; contradiction
  | some row =>
    obtain ⟨dest,k,tag⟩ := row
    simp only [h,Bool.and_eq_true,beq_iff_eq,decide_eq_true_eq] at check limit
    have bounds := displacement (pcAt s i) dest (by unfold pcAt; omega)
      (by unfold pcAt; omega) (by unfold pcAt; omega)
    have hp := ((slide (pcAt s i) dest shift (encode (pcAt s i) dest)).1.trans bounds.1)
    exact ⟨_,_,_,check.2,check.1.1.2,check.1.2,hp,correct hp⟩

def owners : List Owner :=
  [.frame,.committed,.segment,.defaults,.borrow,.mapWork,.erase,.invokeWork,.readWork,.discard]

/-- Use the actual symbol address to enter a nested routine. A tag
alone cannot distinguish the two monomorphizations or the multiple
map, invoke and accessor operations labelled work. -/
def atAddress (r : Abi.Relation) (dest : Nat) : Option (Call × Option Owner) := do
  let (_,tag) ← symbols.lookup dest
  return (tag,owners.find? fun o => address (slot r o) == dest)

def dispatch (r : Abi.Relation) (shift : Int) (o : Owner) (i w : Nat) :=
  let target := landing (pcAt (slot r o) i + shift) w
  atAddress r (target - shift).toNat

private theorem unslide (pc : Nat) (shift : Int) (w : Nat) :
    (landing (pc + shift) w - shift).toNat = branch pc w := by
  rw [(slide pc pc shift w).2,Int.add_sub_cancel]
  unfold landing branch
  dsimp only
  split <;> omega

private def sites (r : Abi.Relation) (o : Owner) :=
  let s := slot r o
  (words s).zipIdx.all fun (w,i) =>
    if clean w == 0x94000000 then
      atAddress r (branch (pcAt s i) w) ==
        ((original s).calls.lookup i).map (fun tag => (tag,Codegen.target o tag))
    else true

private theorem allSites (r : Abi.Relation) (o : Owner) : sites r o = true := by
  cases r <;> cases o <;> rfl

/-- Both internal jumps and external calls agree with the ABI machine at
every call site in the linked routines, for either entry point. -/
theorem dispatch_eq (r : Abi.Relation) (shift : Int) (o : Owner) {i w : Nat}
    (atWord : (words (slot r o))[i]? = some w) (isCall : clean w == 0x94000000) :
    dispatch r shift o i w =
      ((program r o).calls.lookup i).map (fun tag => (tag,Codegen.target o tag)) := by
  have h := List.all_eq_true.mp (allSites r o) (w,i) (List.mk_mem_zipIdx_iff_getElem?.mpr atWord)
  simp only [isCall,↓reduceIte,beq_iff_eq] at h
  rw [dispatch,unslide,program,restored]
  exact h

/-- Fetch instructions from the linked text. Resolve BL via the decoded
destination. Local arithmetic and memory instructions receive no tag map.
The saved return token and stack-pointer checks are those of the ABI. -/
def run (r : Abi.Relation) (shift : Int) (err : Bool) :
    Nat → Owner → Nat → List Codegen.Return → Abi.State → Option Abi.State
  | 0,_,_,_,_ => none
  | n+1,o,pc,rs,s => do
    let w ← (words (slot r o))[pc]?
    if clean w == 0xd65f03c0 then
      match rs with
      | [] =>
        guard (s.r 31 == .sp 4096 && [27,28,29,30].all (fun i => s.r i == .arg i))
        return s
      | ret::rest =>
        guard (s.r 30 == Codegen.link ret.owner ret.pc && s.r 31 == ret.sp)
        return ← run r shift err n ret.owner ret.pc rest s
    if clean w == 0x94000000 then
      let (tag,child) ← dispatch r shift o pc w
      if let some callee := child then
        let ret := { owner := o, pc := pc+1, sp := s.r 31 : Codegen.Return }
        return ← run r shift err n callee 0 (ret::rs) (Abi.put s 30 (Codegen.link o (pc+1)))
      return ← run r shift err n o (pc+1) rs (← Codegen.externalCall err s tag)
    let (j,t) ← Codegen.localStep ⟨[],[]⟩ pc (clean w) s
    run r shift err n o j rs t

private theorem local_eq (p : Image) (pc w : Nat) (s : Abi.State)
    (localWord : (w == 0x94000000) = false) :
    Codegen.localStep ⟨[],[]⟩ pc w s = Codegen.localStep p pc w s := by
  simp only [Codegen.localStep,Abi.step,localWord,Bool.false_eq_true,↓reduceIte]

/-- Arbitrary starting state, return stack, program counter and fuel.
The simulation includes a failed fetch or a refused memory operation. -/
theorem run_eq (r : Abi.Relation) (shift : Int) (err : Bool) (n : Nat)
    (o : Owner) (pc : Nat) (rs : List Codegen.Return) (s : Abi.State) :
    run r shift err n o pc rs s = Codegen.run (program r) err n o pc rs s := by
  induction n generalizing o pc rs s with
  | zero => rfl
  | succ n ih =>
    have text : (program r o).words = (words (slot r o)).map clean := rfl
    simp only [run,Codegen.run,text,List.getElem?_map]
    cases hw : (words (slot r o))[pc]? with
    | none => rfl
    | some w =>
      simp only [ih,Option.map_some,bind,Option.bind_some]
      cases call : clean w == 0x94000000 with
      | false =>
        simp only [Bool.false_eq_true,↓reduceIte,local_eq (program r o) pc _ s call] <;> rfl
      | true =>
        rw [dispatch_eq r shift o hw call]
        cases (program r o).calls.lookup pc <;> rfl

def trace (r : Abi.Relation) (shift : Int) (err : Bool) : Option Codegen.Trace := do
  let t ← run r shift err 320 .frame 0 [] {}
  return ⟨t.log.reverse.filter Codegen.visible, Abi.words t (.arg 8) 14⟩

theorem trace_eq (r : Abi.Relation) (shift : Int) (err : Bool) :
    trace r shift err = Codegen.trace (program r) err := by
  rw [trace,run_eq]
  rfl

variable {E σ : Type}

/-- Compute the actual body input from the first event. Read the report
and caller result from the path selected by the closure's result tag. -/
def execute (r : Abi.Relation) (shift : Int) (l : Codegen.Segment)
    (body : VerifierPolicy.Limits → Codegen.Outcome E) (raw : E → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) : Option (List Nat × σ) := do
  let ⟨(.body,args)::_,_⟩ ← trace r shift false | none
  let limit ← Codegen.decodeInputs l args
  let value := body limit
  let slots := Codegen.pack raw value
  let ⟨[(.body,again),(.observe,report)],result⟩ ← trace r shift value.toOption.isNone | none
  guard (args == again)
  let observed ← Codegen.event slots report
  let returned ← result.mapM (Codegen.resolve slots)
  return (returned,f observed)

theorem execute_eq (r : Abi.Relation) (shift : Int) (l : Codegen.Segment)
    (body : VerifierPolicy.Limits → Codegen.Outcome E) (raw : E → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) :
    execute r shift l body raw f = Codegen.execute (program r) l body raw f := by
  simp only [execute,trace_eq,Codegen.execute]
  rfl

theorem returned (r : Abi.Relation) (shift : Int) (l : Codegen.Segment)
    (body : VerifierPolicy.Limits → Codegen.Outcome E) (raw : E → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) :
    execute r shift l body raw f =
      some (Codegen.pack raw (body (Codegen.policy l)),f (Codegen.report (body (Codegen.policy l)))) := by
  rw [execute_eq,program_eq,Codegen.call_return]

open FieldRealization FixedAirInputs
noncomputable section
variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (r : Abi.Relation) (shift : Int)

def accepts : Bool :=
  let value := execute r shift l (Codegen.closure v p h a log) raw f
  ((value.map fun z => (Codegen.unpack z.1,z.2)).bind Prod.fst).isSome

theorem accepts_eq :
    accepts v p h a log l raw f r shift = Codegen.accepts v p h a log l raw f (program r) := by
  rw [accepts,execute_eq]
  rfl

theorem mir_agreement :
    accepts v p h a log l raw f r shift =
      Codegen.mir v p h (Codegen.submitted a l) log := by
  rw [accepts_eq,Link.mir_eq]

end
end Fastpq.Security.Link.Live
