import FastpqDispatchWriterWords
import FastpqDispatchMemo

/-! The two OnceLock initialization callbacks for the transaction memo.
Frame offsets use the lowest SP of the prepared-value callback, reserving
the same 128 bytes on the computed path. The data-bearing Q transfers,
the 33-byte Option replacement and the error copies use one byte memory.
Other private spills are local variables. Padding can have any value.

TODO: establish the input frame and the serializer, Try, memcpy and ABI
contracts from the loaded executable, including exceptional exits. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn install(self) {
namespace Fastpq.Security.DispatchWriter
open DispatchWriterWords
open DispatchCopy (Bytes copy byte_copy byte_copy_other word)
open DispatchDigest (pair copied pack packed)
open DispatchCompare (read)
open SourceAdmission (Hash)
open DispatchNative (destination)
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

private def imm (w : Nat) := w / 1024 % 4096
private def mov (w : Nat) := w / 32 % 65536
private def off (w : Nat) := w / 4096 % 512
private def neg (w : Nat) := 512 - off w

/-- On the computed route the caller frame starts at z+848. On the
prepared route try_insert starts at z+832. The two Try frames thus
agree. The callback at vtable offset 32 uses the two pointers captured
in the first 16 bytes, leaving the completion target untouched. -/
def Layout : Prop :=
  computedStart = preparedStart ∧ computedForce = preparedForce ∧
  computedTry = preparedTry ∧ computedTake = preparedTake ∧
  computedWrite = preparedWrite ∧ computedInit = preparedInit ∧
  computedValue = [0x3dc00000,0x3d800100,0x3dc00400,0x3d800500,0xd65f03c0] ∧
  imm install[10]! = 472 ∧ imm computedTry[7]! = 32 ∧ imm computedStart[9]! = 32 ∧
  imm preparedValue[0]! + imm computedInit[0]! + imm computedWrite[0]! +
    imm computedTake[0]! + 80 + imm computedForce[0]! + imm computedStart[0]! +
    imm computedTry[0]! = 832 ∧
  imm tryInsert[0]! + imm setValue[0]! + 832 = 1088 ∧
  computedTake[4]! = 0xf9400009 ∧ computedTake[11]! = 0x3d800120 ∧
  computedTake[17]! = 0x37000048 ∧ computedWrite[4]! = 0xf9400000 ∧
  computedWrite[13]! = 0xf9400508 ∧ computedWrite[27]! = 0x3d800100 ∧
  computedWrite[29]! = 0x3d800500 ∧ mov computedForce[28]! = 1 ∧
  mov computedError[3]! = 96 ∧ imm computedBranch[6]! = 255 ∧
  destination (computedColdPC+16) computedCold[4]! = computedBranchPC ∧
  destination (computedBranchPC+36) computedBranch[9]! = computedSubmitPC ∧
  destination (computedErrorPC+68) computedError[17]! = computedErrorBackPC ∧
  destination computedErrorBackPC computedErrorBack[0]! = DispatchMemoWords.memoJoinPC ∧
  destination (computedSubmitPC+112) computedSubmit[28]! = DispatchMemoWords.memoReturnPC

theorem layout : Layout := by unfold Layout; decide +kernel

/-- The residual skips the CAS. It carries all 96 bytes from SP + 144
through SP + 336 to FP - 112 before FromResidual is called. -/
def residual (m : Bytes) (s : Nat) :=
  let n := mov computedError[3]!
  let tmp := s + imm computedError[1]!
  copy (copy m tmp (s+imm computedError[0]!) n) (s+624-imm computedError[9]!) tmp n

theorem refused (m : Bytes) (s i : Nat) (bound : i < 96) :
    residual m s (s+512+i) = m (s+144+i) := by
  change copy (copy m (s+336) (s+144) 96) (s+624-112) (s+336) 96 (s+512+i) = _
  rw [show s+624-112 = s+512 by omega,byte_copy _ _ _ _ _ (by omega) bound,
    byte_copy _ _ _ _ _ (by omega) bound]

/-- Move a successful Try result through FP - 192 to the closure input. -/
def submit (m : Bytes) (z : Nat) :=
  let s := z+848
  let tmp := s+624-192
  let src := s+imm computedSubmit[2]!+off computedSubmit[3]!
  pair (pair m tmp src) (s+imm computedSubmit[8]!) tmp

theorem submitted (m : Bytes) (z : Nat) :
    read (submit m z) (z+960) = read m (z+993) := by
  change read (pair (pair m (z+848+624-192) (z+993)) (z+960) (z+848+624-192)) _ = _
  rw [copied _ _ _ (by omega),copied _ _ _ (by omega)]

/-- The prepared handle contains the borrowed transaction followed by
the identity. try_insert tags the value at SP + 31. -/
def insert (m : Bytes) (z arg : Nat) :=
  let s := z+1088
  let tmp := s+80-imm install[5]!
  pack (pair m tmp (arg+off install[4]!)) (z+832+imm tryInsert[6]!) tmp

theorem inserted (m : Bytes) (z arg : Nat) (separate : arg+40 ≤ z ∨ z+1488 ≤ arg) :
    DispatchCompare.Rep (insert m z arg) (z+863) (some (read m (arg+8))) := by
  let tmp := z+1088+80-32
  have h := packed (pair m tmp (arg+8)) (z+863) tmp (by unfold tmp; omega)
  rw [copied _ _ _ (by unfold tmp; omega)] at h
  exact h

/-- Option::take moves the tag and digest together and replaces the
source with None. Its 32 unused payload bytes stay unconstrained. -/
def take (m : Bytes) (z : Nat) :=
  let tmp := z + imm preparedValue[9]!
  let clear := z + 112 - imm preparedValue[6]!
  let fresh := fun i => if i = clear then (0 : UInt8) else m i
  let n := mov preparedValue[10]!
  copy (copy fresh tmp (z+863) n) (z+863) clear n

theorem taken {m z h} (input : DispatchCompare.Rep m (z+863) (some h)) :
    let x := take m z
    x (z+863) = 0 ∧ x (z+46) = 1 ∧ read x (z+47) = h := by
  let fresh : Bytes := fun i => if i = z+79 then 0 else m i
  let x := copy fresh (z+46) (z+863) 33
  have eq : take m z = copy x (z+863) (z+79) 33 := by
    unfold take
    rw [show imm preparedValue[6]! = 33 from rfl,show z+112-33 = z+79 by omega]
    rfl
  rw [eq]
  obtain ⟨tag,data⟩ := input
  refine ⟨?_,?_,?_⟩
  · change copy x (z+863) (z+79) 33 (z+863+0) = 0
    rw [byte_copy _ _ _ _ _ (by omega) (by decide)]
    unfold x
    rw [byte_copy_other _ _ _ _ _ (by omega)]
    simp [fresh]
  · rw [byte_copy_other _ _ _ _ _ (by omega)]
    change copy fresh (z+46) (z+863) 33 (z+46+0) = 1
    rw [byte_copy _ _ _ _ _ (by omega) (by decide)]
    simpa [fresh] using tag
  · rw [← data]
    apply Vector.ext
    intro i bound
    simp only [DispatchCompare.read,Vector.getElem_ofFn]
    rw [byte_copy_other _ _ _ _ _ (by omega)]
    unfold x
    rw [show z+47+i = z+46+(1+i) by omega,byte_copy _ _ _ _ _ (by omega) (by omega)]
    simp only [fresh,show z+(863+(1+i)) ≠ z+79 by omega,↓reduceIte,Nat.add_assoc]

/-- The computed callback copies the digest directly. The prepared
one takes the saved Some and tests the saved tag before reading it. -/
inductive Input where
  | computed
  | prepared (arg : Nat)

def start (m : Bytes) (z : Nat) : Input → Option Bytes
  | .computed =>
    if (m (z+992)).toNat = imm computedBranch[6]! then
      some (pair (submit m z) (z+144) (z+960)) else none
  | .prepared arg =>
    let x := take (insert m z arg) z
    if (x (z+46)).toNat % 2 = 1 then some (pair x (z+144) (z+47)) else none

theorem no_submit (m : Bytes) (z : Nat) (bad : m (z+992) ≠ 255) :
    start m z .computed = none := by
  simp only [start]
  split
  · rename_i h
    rw [show imm computedBranch[6]! = 255 from rfl] at h
    exact (bad (UInt8.toNat_inj.mp h)).elim
  · rfl

/-- The input contract is on the result of Try::branch or a retained
prepared identity, never the content of the destination memo. -/
def Source (b : NoritoProof.Bytes) (m : Bytes) (tx z : Nat) : Input → Prop
  | .computed => m (z+992) = 255 ∧ ∃ a, ExecutorMemo.compute b a = .ok (read m (z+993))
  | .prepared arg => (arg+40 ≤ z ∨ z+1488 ≤ arg) ∧ word m arg = tx ∧
    ∃ s i, ExecutorMemo.Reached b s ∧ s.slots i = .prepared (read m (arg+8))

theorem source {b m tx z k} (given : Source b m tx z k) :
    ∃ x, start m z k = some x ∧ read x (z+144) = ExecutorEntry.entry b := by
  cases k with
  | computed =>
    obtain ⟨tag,a,ok⟩ := given
    refine ⟨pair (submit m z) (z+144) (z+960),?_,?_⟩
    · simp only [start,tag]; rfl
    · rw [copied _ _ _ (by omega),submitted]
      exact ExecutorMemo.returned ok
  | prepared arg =>
    obtain ⟨apart,_,s,i,r,slot⟩ := given
    have valid := (ExecutorMemo.reached r).worker i
    rw [slot] at valid
    obtain ⟨_,tag,data⟩ := taken (inserted m z arg apart)
    refine ⟨pair (take (insert m z arg) z) (z+144) (z+47),?_,?_⟩
    · simp only [start,tag]; rfl
    · rw [copied _ _ _ (by omega),data]
      exact valid

/-- X8 names the memo at the final pair of stores. The output of each
pair supplies the next load, including both negative FP displacements. -/
def write (x : Bytes) (z p : Nat) : Bytes :=
  let s := z+192
  let fp := s + imm computedWrite[2]!
  let a := pair x (s+16) (z+128+imm computedInit[4]!)
  let b := pair a (s+16*imm computedWrite[10]!) (s+16*imm computedWrite[9]!)
  let c := pair b (fp-neg computedWrite[15]!) (s+16*imm computedWrite[14]!)
  let d := pair c (fp-neg computedWrite[19]!) (fp-neg computedWrite[18]!)
  let e := pair d (s+16*imm computedWrite[23]!) (fp-neg computedWrite[22]!)
  pair e p (s+16*imm computedWrite[26]!)

theorem written (x : Bytes) (z p : Nat) (apart : p+32 ≤ z ∨ z+1488 ≤ p) :
    read (write x z p) p = read x (z+144) := by
  unfold write
  dsimp only
  rw [show imm computedWrite[2]! = 192 from rfl, show imm computedInit[4]! = 16 from rfl,
    show imm computedWrite[10]! = 3 from rfl, show imm computedWrite[9]! = 1 from rfl,
    show neg computedWrite[15]! = 48 from rfl, show imm computedWrite[14]! = 3 from rfl,
    show neg computedWrite[19]! = 80 from rfl, show neg computedWrite[18]! = 48 from rfl,
    show imm computedWrite[23]! = 5 from rfl, show neg computedWrite[22]! = 80 from rfl,
    show imm computedWrite[26]! = 5 from rfl]
  rw [copied _ _ _ (by omega),copied _ _ _ (by omega),copied _ _ _ (by omega),
      copied _ _ _ (by omega),copied _ _ _ (by omega),copied _ _ _ (by omega)]

structure Frame (tx z : Nat) : Prop where
  apart : tx+512 ≤ z ∨ z+1488 ≤ tx
  fit : tx+512 ≤ 2^64 ∧ z+1488 ≤ 2^64
  aligned : tx % 8 = 0 ∧ z % 16 = 0

def run (m : Bytes) (tx z : Nat) (k : Input) : Option Bytes :=
  (start m z k).map fun x => write x z (tx+472)

theorem initialized {b m tx z k} (given : Source b m tx z k) (frame : Frame tx z) :
    ∃ out, run m tx z k = some out ∧ read out (tx+472) = ExecutorEntry.entry b := by
  obtain ⟨x,step,ok⟩ := source given
  refine ⟨write x z (tx+472),by rw [run,step]; rfl,?_⟩
  rw [written _ _ _ (by have := frame.apart; omega),ok]

private theorem outside (m : Bytes) (dst src a : Nat) (apart : a < dst ∨ dst+32 ≤ a) :
    pair m dst src a = m a := by
  unfold pair
  rw [byte_copy_other _ _ _ _ _ (by omega),byte_copy_other _ _ _ _ _ (by omega)]

/-- The projected payload stores leave all eight synchronization bytes
alone. Concurrent changes to the word are separate atomic events. -/
theorem control {m tx z k out} (frame : Frame tx z) (stores : run m tx z k = some out) :
    word out (tx+504) = word m (tx+504) := by
  obtain ⟨x,step,rfl'⟩ := Option.map_eq_some_iff.mp stores
  subst out
  have apart := frame.apart
  apply DispatchCopy.same_read
  intro i hi
  have lift : ∀ dst src, z ≤ dst → dst+32 ≤ z+1488 → ∀ v : Bytes,
      pair v dst src (tx+504+i) = v (tx+504+i) :=
    fun _ _ _ _ _ => outside _ _ _ _ (by omega)
  change write x z (tx+472) (tx+504+i) = _
  unfold write
  try dsimp only
  rw [show imm computedWrite[2]! = 192 from rfl,show imm computedWrite[10]! = 3 from rfl,
    show neg computedWrite[15]! = 48 from rfl,show neg computedWrite[19]! = 80 from rfl,
    show imm computedWrite[23]! = 5 from rfl]
  rw [outside _ _ _ _ (by omega)]
  iterate 5 rw [lift _ _ (by omega) (by omega)]
  cases k with
  | computed =>
    simp only [start] at step
    split at step <;> try contradiction
    cases step
    rw [lift _ _ (by omega) (by omega)]
    unfold submit
    try dsimp only
    rw [show imm computedSubmit[8]! = 112 from rfl,
        lift _ _ (by omega) (by omega),lift _ _ (by omega) (by omega)]
  | prepared arg =>
    simp only [start] at step
    split at step <;> try contradiction
    cases step
    rw [lift _ _ (by omega) (by omega)]
    unfold take
    try dsimp only
    rw [show imm preparedValue[9]! = 46 from rfl,show imm preparedValue[6]! = 33 from rfl,
      show mov preparedValue[10]! = 33 from rfl,
      byte_copy_other _ _ _ _ _ (by omega),byte_copy_other _ _ _ _ _ (by omega)]
    try dsimp only
    split
    · omega
    · unfold insert pack
      try dsimp only
      rw [show imm tryInsert[6]! = 31 from rfl,show imm install[5]! = 32 from rfl]
      split
      · omega
      · rw [lift _ _ (by omega) (by omega),lift _ _ (by omega) (by omega)]

#print axioms control
#print axioms layout
#print axioms refused
#print axioms submitted
#print axioms inserted
#print axioms taken
#print axioms no_submit
#print axioms source
#print axioms written
#print axioms initialized
end Fastpq.Security.DispatchWriter
