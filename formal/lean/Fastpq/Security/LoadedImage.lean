import Fastpq.Security.LinkedSemantics

/-! Read a sparse arm64 text image through 64-bit addresses. The image
contains the captured little-endian words through the first return of
each selected routine. The fetcher consults only mapped bytes. The two
independent notions of execution agree for arbitrary modular slides.
For aligned, nonwrapping mappings we also give ordinary address bounds. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.Link.LoadedImage
open Native
open Live (pcAt)
open Codegen (Owner)
set_option maxRecDepth 8192
set_option maxHeartbeats 4000000

def segments : List Slot :=
  [.charge,.limits,.segment,.exact,.entryAxt,.entryEffect,.commitAxt,.commitEffect,
   .borrow,.mapWork,.eraseAxt,.eraseEffect,.invokeWork,.readWork,.unitAxt,.unitEffect]

def extent (s : Slot) := 4 * (words s).length

def within (s : Slot) (x : Nat) : Prop := address s ≤ x ∧ x < address s + extent s

def covers (x : Nat) (s : Slot) := decide (address s ≤ x ∧ x < address s + extent s)

private theorem listed (s : Slot) : s ∈ segments := by cases s <;> decide

private theorem layout (s : Slot) :
    address s % 4 = 0 ∧ address s + extent s < 4194304 := by
  cases s <;> decide

private theorem disjoint (s : Slot) :
    segments.all (fun t => decide (s = t ∨ address s + extent s ≤ address t ∨
      address t + extent t ≤ address s)) = true := by
  cases s <;> rfl

private theorem unique {s t : Slot} {x : Nat} (a : within s x) (b : within t x) : s = t := by
  have sep := of_decide_eq_true (List.all_eq_true.mp (disjoint s) t (listed t))
  unfold within at *
  rcases sep with same|left|right
  · exact same
  · omega
  · omega

def atByte (offset : UInt64) (s : Slot) (j : Nat) :=
  UInt64.ofNat (address s + j) + offset

def pc (offset : UInt64) (s : Slot) (i : Nat) := UInt64.ofNat (pcAt s i) + offset

/-- Distinct bytes remain distinct, even when address arithmetic wraps.
This applies to every byte in every selected routine, not only entries. -/
theorem nonalias (offset : UInt64) {s t : Slot} {j k : Nat}
    (a : j < extent s) (b : k < extent t)
    (same : atByte offset s j = atByte offset t k) : s = t ∧ j = k := by
  have l := layout s
  have m := layout t
  have addr := congrArg (fun n => (n - offset).toNat) same
  simp only [atByte,UInt64.add_sub_cancel,UInt64.toNat_ofNat',Nat.mod_eq_of_lt
    (show address s + j < 2^64 by omega), Nat.mod_eq_of_lt (show address t + k < 2^64 by omega)] at addr
  have eq := unique (s:=s) (t:=t) (x:=address s+j) (by unfold within; omega)
    (by unfold within; omega)
  subst t
  exact ⟨rfl,by omega⟩

/-- A sufficient loader placement for ordinary 64-bit address arithmetic.
The four MiB bound contains all selected text and all referenced symbols. -/
def valid (offset : UInt64) : Prop :=
  offset.toNat % 4 = 0 ∧ offset.toNat + 4194304 ≤ 2^64

theorem valid_base : valid 0 := by unfold valid; decide

theorem pc_valid (offset : UInt64) (ok : valid offset) (s : Slot)
    {i : Nat} (bound : i < (words s).length) :
    (pc offset s i).toNat = address s + 4*i + offset.toNat ∧
    (pc offset s i).toNat % 4 = 0 ∧ (pc offset s i).toNat + 4 < 2^64 := by
  have shape := layout s
  unfold extent at shape
  unfold valid at ok
  rw [pc,pcAt,UInt64.toNat_add,UInt64.toNat_ofNat',Nat.mod_eq_of_lt
    (show address s + 4*i < 2^64 by omega),Nat.mod_eq_of_lt (by omega)]
  omega

def little (w : Nat) : List UInt8 :=
  [w.toUInt8,(w/256).toUInt8,(w/65536).toUInt8,(w/16777216).toUInt8]

def decode (a b c d : UInt8) : UInt32 :=
  UInt32.ofNat (a.toNat + 256 * (b.toNat + 256 * (c.toNat + 256 * d.toNat)))

theorem little_endian (w : Nat) :
    decode w.toUInt8 (w/256).toUInt8 (w/65536).toUInt8 (w/16777216).toUInt8 =
      w.toUInt32 := by
  apply UInt32.toNat_inj.mp
  simp only [decode,Nat.toUInt8,UInt8.toNat_ofNat',Nat.toUInt32,UInt32.toNat_ofNat']
  omega

def bytes (s : Slot) : List UInt8 := (words s).flatMap little

/-- Lookup by virtual address. There is no caller-supplied segment tag. -/
def read (offset atPC : UInt64) : Option UInt8 := do
  let pos := (atPC - offset).toNat
  let s ← segments.find? (covers pos)
  (bytes s)[pos - address s]?

theorem read_byte (offset : UInt64) (s : Slot) {j : Nat} (bound : j < extent s) :
    read offset (atByte offset s j) = (bytes s)[j]? := by
  have fits := layout s
  have here : covers (address s+j) s = true := by
    unfold covers; exact decide_eq_true (by omega)
  have found : segments.find? (covers (address s + j)) = some s := by
    cases h : segments.find? (covers (address s + j)) with
    | none => exact False.elim ((List.find?_eq_none.mp h) s (listed s) here)
    | some t =>
      have inside := List.find?_some h
      unfold covers at here inside
      have hit := of_decide_eq_true inside
      have expected := of_decide_eq_true here
      exact congrArg some (unique hit expected)
  simp only [read,atByte,UInt64.add_sub_cancel,UInt64.toNat_ofNat',
    Nat.mod_eq_of_lt (show address s+j < 2^64 by omega),found,bind,Option.bind_some,
    Nat.add_sub_cancel_left]

private theorem octet {ws : List Nat} {i w j : Nat} (hw : ws[i]? = some w) (hj : j < 4) :
    (ws.flatMap little)[4*i+j]? = (little w)[j]? := by
  induction ws generalizing i with
  | nil => simp at hw
  | cons a rest ih =>
    rw [List.flatMap_cons]
    cases i with
    | zero =>
      have same : a = w := Option.some.inj hw
      subst a
      rw [Nat.mul_zero,Nat.zero_add]
      exact List.getElem?_append_left (l₁:=little w) (l₂:=rest.flatMap little) (i:=j) hj
    | succ i =>
      rw [List.getElem?_append_right (by change 4 ≤ _; omega)]
      rw [show 4*(i+1)+j-(little a).length = 4*i+j by change 4*(i+1)+j-4 = _; omega]
      exact ih hw

def fetch (offset atPC : UInt64) : Option UInt32 := do
  let a ← read offset atPC
  let b ← read offset (atPC + 1)
  let c ← read offset (atPC + 2)
  let d ← read offset (atPC + 3)
  return decode a b c d

private theorem byte_at (offset : UInt64) (s : Slot) {i w : Nat} (hw : (words s)[i]? = some w)
    (j : Nat) (hj : j < 4) :
    read offset (pc offset s i + UInt64.ofNat j) = (little w)[j]? := by
  have idx := (List.getElem?_eq_some_iff.mp hw).choose
  have add : pc offset s i + UInt64.ofNat j = atByte offset s (4*i+j) := by
    simp only [pc,pcAt,atByte,← Nat.add_assoc,UInt64.ofNat_add,UInt64.add_assoc]
    rw [UInt64.add_comm offset]
  rw [add,read_byte offset s (by unfold extent; omega)]
  exact octet hw hj

theorem fetch_word (offset : UInt64) (s : Slot) {i w : Nat}
    (hw : (words s)[i]? = some w) :
    fetch offset (pc offset s i) = some w.toUInt32 := by
  have a : read offset (pc offset s i) = some w.toUInt8 := by
    have z := byte_at offset s hw 0 (by decide)
    rw [show UInt64.ofNat 0 = 0 by rfl,UInt64.add_zero] at z
    exact z
  have b : read offset (pc offset s i + 1) = some (w/256).toUInt8 := byte_at offset s hw 1 (by decide)
  have c : read offset (pc offset s i + 2) = some (w/65536).toUInt8 := byte_at offset s hw 2 (by decide)
  have d : read offset (pc offset s i + 3) = some (w/16777216).toUInt8 := byte_at offset s hw 3 (by decide)
  simp only [fetch,a,b,c,d,bind,Option.bind_some,little_endian]
  rfl

/-- Sign extend the low 26 bits and scale to a byte offset, using
64-bit operations throughout. -/
def delta (word : UInt32) : UInt64 :=
  let n := (word &&& 0x03ffffff).toUInt64
  4 * (if n < 0x02000000 then n else n - 0x04000000)

/-- A taken BL produces a target and the address to save in X30. -/
def bl (current : UInt64) (word : UInt32) : Option (UInt64 × UInt64) :=
  if word >>> 26 == 37 then some (current + delta word,current + 4) else none

theorem translated (current offset : UInt64) (word : UInt32) :
    bl (current + offset) word =
      (bl current word).map fun p => (p.1 + offset,p.2 + offset) := by
  unfold bl
  split
  · simp only [Option.map_some]
    rw [UInt64.add_assoc current offset,UInt64.add_comm offset (delta word),
      ← UInt64.add_assoc,UInt64.add_assoc current offset,UInt64.add_comm offset 4,← UInt64.add_assoc]
  · rfl

private def sites (s : Slot) : Bool :=
  (words s).zipIdx.all fun (w,i) =>
    let dest := branch (pcAt s i) w
    let expected := if clean w == 0x94000000 then
      some (dest.toUInt64,(pcAt s (i+1)).toUInt64) else none
    w.toUInt32.toNat == w && dest.toUInt64.toNat == dest &&
      bl (pcAt s i).toUInt64 w.toUInt32 == expected

private theorem all_sites (s : Slot) : sites s = true := by
  cases s <;> rfl

theorem decoded (offset : UInt64) (s : Slot) {i w : Nat} (hw : (words s)[i]? = some w) :
    w.toUInt32.toNat = w ∧ (branch (pcAt s i) w).toUInt64.toNat = branch (pcAt s i) w ∧
    bl (pc offset s i) w.toUInt32 = if clean w == 0x94000000 then
      some ((branch (pcAt s i) w).toUInt64 + offset,pc offset s (i+1)) else none := by
  have checks := List.all_eq_true.mp (all_sites s) (w,i) (List.mk_mem_zipIdx_iff_getElem?.mpr hw)
  simp only [Bool.and_eq_true,beq_iff_eq] at checks
  refine ⟨checks.1.1,checks.1.2,?_⟩
  rw [pc,translated,checks.2]
  simp only [beq_iff_eq]
  split <;> rfl

private theorem targets :
    symbols.all (fun row => decide (row.1 % 4 = 0 ∧ row.1 + 4 < 4194304)) = true := by rfl

theorem symbol_valid (offset : UInt64) (ok : valid offset) {dest id : Nat} {kind : Call}
    (h : symbols.lookup dest = some (id,kind)) :
    (dest.toUInt64 + offset).toNat = dest + offset.toNat ∧
    (dest.toUInt64 + offset).toNat % 4 = 0 ∧ (dest.toUInt64 + offset).toNat + 4 < 2^64 := by
  have member : (dest,id,kind) ∈ symbols := by
    obtain ⟨before,afterList,eq,_⟩ := List.lookup_eq_some_iff.mp h
    rw [eq]; exact List.mem_append_right _ (List.mem_cons_self ..)
  have bounded := of_decide_eq_true (List.all_eq_true.mp targets _ member)
  change dest % 4 = 0 ∧ dest + 4 < 4194304 at bounded
  unfold valid at ok
  rw [Nat.toUInt64,UInt64.toNat_add,UInt64.toNat_ofNat',Nat.mod_eq_of_lt
    (show dest < 2^64 by omega),Nat.mod_eq_of_lt (by omega)]
  omega

private theorem no_shift (pos : Nat) (w : Nat) :
    (landing pos w).toNat = branch pos w := by
  unfold landing branch
  dsimp only
  split <;> omega

/-- The four bytes of every registered call give the imported or local
destination with the correct symbol identity and next-PC link register. -/
theorem every_call (offset : UInt64) (s : Slot) {i id : Nat} (h : (i,id) ∈ fixups s) :
    ∃ (word : UInt32) (target : UInt64) (kind : Call),
      fetch offset (pc offset s i) = some word ∧
      bl (pc offset s i) word = some (target,pc offset s (i+1)) ∧
      symbols.lookup (target - offset).toNat = some (id,kind) ∧
      (original s).calls.lookup i = some kind := by
  obtain ⟨w,dest,tag,hw,sym,owner,_,op,land⟩ := Live.relocation s 0 h
  rw [Int.add_zero,Int.add_zero] at land
  have to : branch (pcAt s i) w = dest := by
    rw [← no_shift,land,Int.toNat_natCast]
  have call := decoded offset s hw
  rw [to] at call
  refine ⟨_,dest.toUInt64+offset,tag,fetch_word offset s hw,?_,?_,owner⟩
  · rw [call.2.2]
    simp only [clean,op,beq_self_eq_true,↓reduceIte]
  · rw [UInt64.add_sub_cancel,call.2.1,sym]

def dispatch (r : Abi.Relation) (offset atPC : UInt64) (word : UInt32) :
    Option (Call × Option Owner) := do
  let (target,_) ← bl atPC word
  Live.atAddress r (target - offset).toNat

theorem dispatch_eq (r : Abi.Relation) (offset : UInt64) (o : Owner) {i w : Nat}
    (hw : (words (slot r o))[i]? = some w) (call : clean w == 0x94000000) :
    dispatch r offset (pc offset (slot r o) i) w.toUInt32 = Live.dispatch r 0 o i w := by
  obtain ⟨_,width,eq⟩ := decoded offset (slot r o) hw
  rw [dispatch,eq]
  simp only [call,↓reduceIte,bind,Option.bind_some,UInt64.add_sub_cancel,width,
    Live.dispatch,Int.add_zero,Int.sub_zero,no_shift]

/-- The callee selected at a decoded address really starts there. -/
theorem entered (r : Abi.Relation) (offset target : UInt64) {tag : Call} {child : Owner}
    (selected : Live.atAddress r (target - offset).toNat = some (tag,some child)) :
    target = pc offset (slot r child) 0 := by
  unfold Live.atAddress at selected
  cases h : symbols.lookup (target - offset).toNat with
  | none => simp only [h,bind,Option.bind_none] at selected; contradiction
  | some row =>
    obtain ⟨id,kind⟩ := row
    rw [h] at selected
    have found : Live.owners.find? (fun o => address (slot r o) == (target - offset).toNat) =
        some child := (Prod.mk.inj (Option.some.inj selected)).2
    have hit := List.find?_some found
    have eq : address (slot r child) = (target - offset).toNat := beq_iff_eq.mp hit
    simp only [pc,pcAt,Nat.mul_zero,Nat.add_zero,eq,UInt64.ofNat_toNat,UInt64.sub_add_cancel]

def instruction (offset : UInt64) (s : Slot) (i : Nat) : Option UInt32 :=
  if i < (words s).length then fetch offset (pc offset s i) else none

theorem instruction_eq (offset : UInt64) (s : Slot) (i : Nat) :
    instruction offset s i = (words s)[i]?.map Nat.toUInt32 := by
  unfold instruction
  cases hw : (words s)[i]? with
  | none =>
    have absent := List.getElem?_eq_none_iff.mp hw
    split
    · omega
    · rfl
  | some w =>
    have bound := (List.getElem?_eq_some_iff.mp hw).choose
    split
    · exact fetch_word offset s hw
    · omega

/-- The executing machine reads the four bytes at the current address.
Each BL dispatches by the 64-bit target. The saved return token in
the ABI machine denotes the next instruction in the current symbol. -/
def run (r : Abi.Relation) (offset : UInt64) (err : Bool) :
    Nat → Owner → Nat → List Codegen.Return → Abi.State → Option Abi.State
  | 0,_,_,_,_ => none
  | n+1,o,i,rs,s => do
    let word ← instruction offset (slot r o) i
    if clean word.toNat == 0xd65f03c0 then
      match rs with
      | [] =>
        guard (s.r 31 == .sp 4096 && [27,28,29,30].all (fun j => s.r j == .arg j))
        return s
      | ret::rest =>
        guard (s.r 30 == Codegen.link ret.owner ret.pc && s.r 31 == ret.sp)
        return ← run r offset err n ret.owner ret.pc rest s
    if clean word.toNat == 0x94000000 then
      let (tag,child) ← dispatch r offset (pc offset (slot r o) i) word
      if let some callee := child then
        let ret := { owner := o, pc := i+1, sp := s.r 31 : Codegen.Return }
        return ← run r offset err n callee 0 (ret::rs) (Abi.put s 30 (Codegen.link o (i+1)))
      return ← run r offset err n o (i+1) rs (← Codegen.externalCall err s tag)
    let (j,t) ← Codegen.localStep ⟨[],[]⟩ i (clean word.toNat) s
    run r offset err n o j rs t

theorem run_eq (r : Abi.Relation) (offset : UInt64) (err : Bool) (n : Nat)
    (o : Owner) (i : Nat) (rs : List Codegen.Return) (s : Abi.State) :
    run r offset err n o i rs s = Live.run r 0 err n o i rs s := by
  induction n generalizing o i rs s with
  | zero => rfl
  | succ n ih =>
    simp only [run,Live.run,instruction_eq]
    cases hw : (words (slot r o))[i]? with
    | none => rfl
    | some w =>
      simp only [ih,Option.map_some,bind,Option.bind_some,(decoded offset _ hw).1]
      cases call : clean w == 0x94000000 with
      | false => rfl
      | true =>
        rw [dispatch_eq r offset o hw call]
        rfl

def trace (r : Abi.Relation) (offset : UInt64) (err : Bool) : Option Codegen.Trace := do
  let t ← run r offset err 320 .frame 0 [] {}
  return ⟨t.log.reverse.filter Codegen.visible, Abi.words t (.arg 8) 14⟩

theorem trace_eq (r : Abi.Relation) (offset : UInt64) (err : Bool) :
    trace r offset err = Live.trace r 0 err := by
  rw [trace,run_eq]
  rfl

variable {E σ : Type}

/-- Compute the actual body input from the first event. Read the report
and caller result from the path selected by the closure's result tag. -/
def execute (r : Abi.Relation) (offset : UInt64) (l : Codegen.Segment)
    (body : VerifierPolicy.Limits → Codegen.Outcome E) (raw : E → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) : Option (List Nat × σ) := do
  let ⟨(.body,args)::_,_⟩ ← trace r offset false | none
  let limit ← Codegen.decodeInputs l args
  let value := body limit
  let slots := Codegen.pack raw value
  let ⟨[(.body,again),(.observe,report)],result⟩ ← trace r offset value.toOption.isNone | none
  guard (args == again)
  let observed ← Codegen.event slots report
  let returned ← result.mapM (Codegen.resolve slots)
  return (returned,f observed)

theorem execute_eq (r : Abi.Relation) (offset : UInt64) (l : Codegen.Segment)
    (body : VerifierPolicy.Limits → Codegen.Outcome E) (raw : E → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) :
    execute r offset l body raw f = Codegen.execute (program r) l body raw f := by
  rw [← Live.execute_eq r 0]
  simp only [execute,trace_eq,Live.execute]
  rfl

theorem returned (r : Abi.Relation) (offset : UInt64) (l : Codegen.Segment)
    (body : VerifierPolicy.Limits → Codegen.Outcome E) (raw : E → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) :
    execute r offset l body raw f =
      some (Codegen.pack raw (body (Codegen.policy l)),f (Codegen.report (body (Codegen.policy l)))) := by
  rw [execute_eq,program_eq,Codegen.call_return]

open FieldRealization FixedAirInputs
noncomputable section
variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (r : Abi.Relation) (offset : UInt64)

def accepts : Bool :=
  let value := execute r offset l (Codegen.closure v p h a log) raw f
  ((value.map fun z => (Codegen.unpack z.1,z.2)).bind Prod.fst).isSome

theorem accepts_eq :
    accepts v p h a log l raw f r offset = Codegen.accepts v p h a log l raw f (program r) := by
  rw [accepts,execute_eq]
  rfl

theorem mir_agreement :
    accepts v p h a log l raw f r offset =
      Codegen.mir v p h (Codegen.submitted a l) log := by
  rw [accepts_eq,Link.mir_eq]

end
end Fastpq.Security.Link.LoadedImage
