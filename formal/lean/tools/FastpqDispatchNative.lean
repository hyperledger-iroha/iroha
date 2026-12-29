import FastpqTransferDispatch

/-! The two ordinary instruction adapters from the arm64 Core library.
The object has two unresolved BR26 calls. Apply each to its symbol's
section offset and execute the resulting words. The machine uses text
offsets and a separate 240-byte aligned stack window. Registers contain
natural representatives of words. The only arithmetic on incoming
register values is copying. The stack base must allow the whole window.

The policy call is external. The normal continuation requires its four
saved stack words and the stack pointer, but permits arbitrary scratch
registers, tag storage and result values on return.
TODO: derive the actual placement, calling layout and lifetime of the
stack window from the linked caller and verify the policy body. -/

-- Rust: crates/iroha_core/src/executor.rs::pub fn execute_instruction(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_instruction_with_profile_and_contract_runtime_context(
namespace Fastpq.Security.DispatchNative
set_option maxRecDepth 8192
set_option maxHeartbeats 120000

def entryPC : Nat := 0x869a35c
def profilePC : Nat := 0x86b527c
def policyPC : Nat := 0x86b3c04

def direct : List Nat :=
  [0xa9bf7bfd, 0x910003fd, 0x52800009, 0x12000124, 0xd2800005, 0x94000000,
   0xa8c17bfd, 0xd65f03c0]

def profile : List Nat :=
  [0xd10383ff, 0xa90d7bfd, 0x910343fd, 0x910023e6, 0xf90007ff, 0x9100a3e7,
   0x52800049, 0xf90017e9, 0x94000000, 0xa94d7bfd, 0x910383ff, 0xd65f03c0]

def relocate (word pc target : Nat) : Option Nat :=
  if word == 0x94000000 && pc % 4 == 0 && target % 4 == 0 &&
      Nat.blt target (pc + 2^27) && Nat.ble pc (target + 2^27) then
    some (word + ((target + 2^28 - pc) / 4) % 2^26)
  else none

def destination (pc word : Nat) : Nat :=
  let delta := (word % 2^26) * 4
  if Nat.blt delta (2^27) then pc + delta else pc + delta - 2^28

private theorem translate (slide pc w : Nat)
    (fits : 2^28 ≤ pc + (w % 2^26) * 4 ∨ (w % 2^26) * 4 < 2^27) :
    destination (slide + pc) w = slide + destination pc w := by
  simp only [destination, Nat.blt_eq]
  split
  · exact Nat.add_assoc ..
  · rw [Nat.add_assoc, Nat.add_sub_assoc (fits.resolve_right (by assumption))]

/-- The second displacement is negative. Adding any common text slide
preserves both destinations, provided the text fits in the address space. -/
theorem targets (slide : Nat) :
    (direct[5]?.bind (fun w => relocate w (entryPC+20) profilePC)).map
        (destination (slide + (entryPC+20))) = some (slide + profilePC) ∧
    (profile[8]?.bind (fun w => relocate w (profilePC+32) policyPC)).map
        (destination (slide + (profilePC+32))) = some (slide + policyPC) := by
  have a : direct[5]?.bind (fun w => relocate w (entryPC+20) profilePC) =
      some 0x94006bc3 := by rfl
  have b : profile[8]?.bind (fun w => relocate w (profilePC+32) policyPC) =
      some 0x97fffa5a := by rfl
  have h : ∀ (p w : Nat), (2^28 ≤ p + (w % 2^26) * 4 ∨ (w % 2^26) * 4 < 2^27) →
      (some w).map (destination (slide + p)) = some (slide + destination p w) := by
    intro p w fits
    exact congrArg some (translate slide p w fits)
  rw [a, b]
  constructor
  · exact h (entryPC+20) 0x94006bc3 (by decide +kernel)
  · exact h (profilePC+32) 0x97fffa5a (by decide +kernel)

def fetch (pc : Nat) : Option Nat := do
  guard (pc % 4 = 0)
  if Nat.ble profilePC pc then
    let w ← profile[(pc-profilePC)/4]?
    if pc = profilePC+32 then relocate w pc policyPC else some w
  else
    guard (Nat.ble entryPC pc)
    let w ← direct[(pc-entryPC)/4]?
    if pc = entryPC+20 then relocate w pc profilePC else some w

structure Data where
  reg : Nat → Nat
  slot : Nat → Nat

structure Cpu extends Data where
  pc : Nat
  sp : Nat

def put (m : Data) (rd v : Nat) : Data :=
  {m with reg := fun i => if i = rd then v else m.reg i}

def store (m : Data) (k v : Nat) : Data :=
  {m with slot := fun i => if i = k then v else m.slot i}

def save (m : Data) (k : Nat) : Data :=
  store (store m k (m.reg 29)) (k+8) (m.reg 30)

def restore (m : Data) (k : Nat) : Data :=
  put (put m 29 (m.slot k)) 30 (m.slot (k+8))

inductive Next where
  | go (pc sp : Nat) (effect : Nat → Data → Data)
  | ret

/-- Decode just the captured subset. An unexpected opcode or an
unaligned or out-of-frame stack operation has no successor. -/
def decode (pc s : Nat) : Option Next := do
  let w ← fetch pc
  let t := pc + 4
  guard (s % 16 = 0 ∧ s ≤ 240)
  match w with
  | 0xa9bf7bfd => guard (16 ≤ s); return .go t (s-16) fun _ m => save m (s-16)
  | 0x910003fd => return .go t s fun b m => put m 29 (b+s)
  | 0x52800009 => return .go t s fun _ m => put m 9 0
  | 0x12000124 => return .go t s fun _ m => put m 4 (m.reg 9 % 2)
  | 0xd2800005 => return .go t s fun _ m => put m 5 0
  | 0xa8c17bfd => guard (s+16 ≤ 240); return .go t (s+16) fun _ m => restore m s
  | 0xd65f03c0 => return .ret
  | 0xd10383ff => guard (224 ≤ s); return .go t (s-224) fun _ m => m
  | 0xa90d7bfd => guard (s+224 ≤ 240); return .go t s fun _ m => save m (s+208)
  | 0x910343fd => return .go t s fun b m => put m 29 (b+s+208)
  | 0x910023e6 => return .go t s fun b m => put m 6 (b+s+8)
  | 0xf90007ff => guard (s+16 ≤ 240); return .go t s fun _ m => store m (s+8) 0
  | 0x9100a3e7 => return .go t s fun b m => put m 7 (b+s+40)
  | 0x52800049 => return .go t s fun _ m => put m 9 2
  | 0xf90017e9 => guard (s+48 ≤ 240); return .go t s fun _ m => store m (s+40) (m.reg 9)
  | 0xa94d7bfd => guard (s+224 ≤ 240); return .go t s fun _ m => restore m (s+208)
  | 0x910383ff => guard (s+224 ≤ 240); return .go t (s+224) fun _ m => m
  | _ =>
    guard (w / 2^26 = 37)
    return .go (destination pc w) s fun _ m => put m 30 t

def run (base : Nat) : Nat → Cpu → Option Cpu
  | 0, m => some m
  | n+1, ⟨m,pc,s⟩ => do
    match ← decode pc s with
    | .go p k f => run base n ⟨f base m,p,k⟩
    | .ret => run base n ⟨m,m.reg 30,s⟩

def start (reg slot : Nat → Nat) : Cpu := ⟨⟨reg,slot⟩,entryPC,240⟩

structure Forwarded (base : Nat) (reg : Nat → Nat) (m : Cpu) : Prop where
  policy : m.pc = policyPC
  depth : m.sp = 0
  executor : m.reg 0 = reg 0
  transaction : m.reg 1 = reg 1
  authority : m.reg 2 = reg 2
  instruction : m.reg 3 = reg 3
  runtime : m.reg 4 = 0
  context : m.reg 5 = 0
  attachment : m.reg 6 = base + 8
  debit : m.reg 7 = base + 40
  resultBuffer : m.reg 8 = reg 8
  attachmentTag : m.slot 8 = 0
  debitTag : m.slot 40 = 2
  innerFrame : m.slot 208 = base + 224
  link : m.slot 216 = entryPC + 24
  frame : m.slot 224 = reg 29
  caller : m.slot 232 = reg 30
  resume : m.reg 30 = profilePC + 36

def arrived (base : Nat) (reg slot : Nat → Nat) : Cpu :=
  let x := Data.mk reg slot
  let x := save x 224
  let x := put (put (put (put x 29 (base+224)) 9 0) 4 0) 5 0
  let x := save (put x 30 (entryPC+24)) 208
  let x := put (put x 29 (base+208)) 6 (base+8)
  let x := put (put (store x 8 0) 7 (base+40)) 9 2
  let x := put (store x 40 2) 30 (profilePC+36)
  ⟨x,policyPC,0⟩

theorem call (base : Nat) (reg slot : Nat → Nat) :
    ∃ m, run base 15 (start reg slot) = some m ∧ Forwarded base reg m := by
  refine ⟨arrived base reg slot, ?_, ?_⟩
  · rfl
  constructor <;> rfl

def Returns (base : Nat) (reg : Nat → Nat) (m : Cpu) : Prop :=
  ∀
 (out : Data), (∀ k, k = 208 ∨ k = 216 ∨ k = 224 ∨ k = 232 →
      out.slot k = m.slot k) →
    ∃ done, run base 5 ⟨out,m.reg 30,m.sp⟩ = some done ∧
      done.pc = reg 30 ∧ done.sp = 240 ∧ done.reg 29 = reg 29 ∧
      done.reg 30 = reg 30 ∧ done.reg 0 = out.reg 0 ∧ done.reg 1 = out.reg 1 ∧
      done.slot = out.slot

/-- The policy may change all scratch registers and its argument storage.
On ordinary resumption at its saved link, with the same stack pointer,
the two epilogues restore the caller's frame, link and stack pointer.
The policy's return registers and memory are unchanged by those loads. -/
theorem returned {base reg m} (p : Forwarded base reg m) : Returns base reg m := by
  intro out preserved
  have epilogue : run base 5 ⟨out,profilePC+36,0⟩ =
      run base 2 ⟨restore out 208, out.slot 216, 224⟩ := by rfl
  rw [p.resume, p.depth, epilogue, preserved 216 (by decide), p.link]
  refine ⟨⟨restore (restore out 208) 224, out.slot 232, 240⟩,
    rfl, ?_, rfl, ?_, ?_, rfl, rfl, rfl⟩
  · exact (preserved 232 (by decide)).trans p.caller
  · exact (preserved 224 (by decide)).trans p.frame
  · exact (preserved 232 (by decide)).trans p.caller

variable {α β : Type}

/-- ABI projection for this object. Read the tags at the two addresses
passed to the policy. A reference must be defined in the calling layout. -/
def arguments (base : Nat) (read : Nat → Option α) (m : Cpu) :
    Option (List (DispatchMir.Value α)) := do
  guard (m.pc = policyPC ∧ m.reg 4 = 0 ∧ m.reg 5 = 0 ∧ m.reg 6 = base+8 ∧ m.reg 7 = base+40)
  guard (m.slot (m.reg 6 - base) = 0 ∧ m.slot (m.reg 7 - base) = 2)
  return [.ref (← read (m.reg 0)), .ref (← read (m.reg 1)),
    .ref (← read (m.reg 2)), .ref (← read (m.reg 3)),
    .mode true, .opt .context none, .opt .attachment none, .opt .debit none]

theorem mir (base : Nat) (reg slot : Nat → Nat) {read : Nat → Option α}
    {e t a i} (he : read (reg 0) = some e) (ht : read (reg 1) = some t)
    (ha : read (reg 2) = some a) (hi : read (reg 3) = some i)
    (policy : List (DispatchMir.Value α) → Option β) :
    ((run base 15 (start reg slot)).bind (arguments base read)).bind policy =
      DispatchMir.invoke e t a i policy := by
  obtain ⟨m,h,p⟩ := call base reg slot
  rw [h, Option.bind_some, DispatchMir.ordinary]
  simp [arguments, guard, p.policy, p.runtime, p.context, p.attachment, p.debit,
    p.attachmentTag, p.debitTag, p.executor, p.transaction, p.authority, p.instruction,
    he, ht, ha, hi]

open TransferDispatch

/-- For the signed singleton, substitute the machine execution for the
two MIR adapters in the dispatch proof. The caller supplies the four
typed references. The policy here is the registered Initial projection. -/
theorem dispatched (base : Nat) (reg slot : Nat → Nat)
    {read : Nat → Option Ref} {raw} {d : AuthenticatedExecution.Evidence}
    (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (he : read (reg 0) = some .initial) (ht : read (reg 1) = some .transaction)
    (ha : read (reg 2) = some (.authority (stated d).actor))
    (hi : read (reg 3) = some (.transfer (stated d).source (stated d).receiver (stated d).quantity))
    (s : Snapshots) :
    (((run base 15 (start reg slot)).bind (arguments base read)).bind policy).map (handler s) =
      dispatch raw s := by
  rw [mir base reg slot he ht ha hi, dispatch, selected signed single, Option.bind_some]
  rfl

/-- Quantify over every entry register file and stack. The return
guarantee needs no interpretation of the input references. For a layout
carrying the signed instruction, the projected program runs in the
recorded opening world and produces the recorded post-state. -/
def Verified (raw : NoritoProof.Bytes) (d : AuthenticatedExecution.Evidence)
    (w finalWorld : Iroha.Isi.Asset.Numeric.W) : Prop :=
  ∀ base reg slot, ∃ m, run base 15 (start reg slot) = some m ∧
    Forwarded base reg m ∧ Returns base reg m ∧
    ∀ (read : Nat → Option Ref),
      read (reg 0) = some .initial → read (reg 1) = some .transaction →
      read (reg 2) = some (.authority (stated d).actor) →
      read (reg 3) = some (.transfer (stated d).source (stated d).receiver (stated d).quantity) →
      ∀ s, let prog := ((arguments base read m).bind policy).map (handler s)
           prog = dispatch raw s ∧ prog.map (fun code => code.run w) = some (.ok ((), finalWorld))

theorem verified {v h q c w r d}
    (bound : TransferDispatch.Bound v h q c w r d)
    (signed : PaymentInput.extract q.signedBytes = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action]) :
    Verified q.signedBytes d w r.finalWorld := by
  intro base reg slot
  obtain ⟨m,ran,p⟩ := call base reg slot
  refine ⟨m,ran,p,returned p,?_⟩
  intro read he ht ha hi s
  have agree := dispatched base reg slot signed single he ht ha hi s
  rw [ran, Option.bind_some] at agree
  exact ⟨agree, (congrArg (Option.map (fun code => code.run w)) agree).trans (bound.2 s).2.1⟩

#print axioms targets
#print axioms call
#print axioms returned
#print axioms mir
#print axioms dispatched
#print axioms verified

end Fastpq.Security.DispatchNative
