import FastpqKeyChain
import FastpqKeyStore
import FastpqBorrowedKey

/-! Constructor at the borrowed caller's BL. Project the inner scratch
slots separately from the caller's stack. The caller provides three
readable slices, and no result bytes or coordinates. -/
namespace Fastpq.Security.KeyMachine
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get)
open NoritoProof (Bytes)
open BorrowedKey (base outside)
open SignatureInput (decodePoint)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

def Sites : Prop :=
  (BorrowedLink.borrowed.drop 33).take 4 = [0x910023e8,0xaa1603e0,0x52800401,0x9408c472] ∧
  KeyText.text.take 19 = [0xd10543ff,0xa9116ffc,0xa91257f6,0xa9134ff4,0xa9147bfd,
    0x910503fd,0xaa0803f3,0xf100803f,0x54003ec1,0xaa0003f6,0x6f00e400,0xad0103e0,
    0xad0003e0,0x910003e0,0xaa1603e1,0xa9bf53f3,0xa9bf7bf5,0xd10303ff,0xaa0003f3] ∧
  (KeyText.text.drop 317).take 4 = [0x910303ff,0xa8c17bf5,0xa8c153f3,0x140000bb] ∧
  8 + (0x54003ec1 / 32) % 2^19 = 510 ∧ 320 + 0x140000bb % 2^26 = 507
  deriving Decidable

theorem sites : Sites := by decide +kernel

structure Before (a : Caller) (s : Stack) (sig key msg : Bytes) : Prop where
  depth : 2848 ≤ a.sp
  keyLength : a.reg 1 = 32
  sigLength : a.reg 3 = 64
  msgLength : (a.reg 5).toNat = 32
  keyOutside : outside a 0 32
  sigOutside : outside a 2 64
  msgOutside : outside a 4 32
  signature : get s (a.reg 2).toNat 64 = sig
  message : get s (a.reg 4).toNat 32 = msg
  keyBytes : get s (a.reg 0).toNat 32 = key

def marked (a : Caller) (s : Stack) : Stack :=
  let localBytes := BorrowedKey.marker (fun i => s (base a+i))
  BorrowedKey.prepared a s (fun i => localBytes (i-base a))

variable {m : Process} {slide : Nat} {a : Caller} {s : Stack} {sig key msg : Bytes}

theorem separation (b : Before a s sig key msg) :
    336+32+192 ≤ base a ∧ base a+8+104 ≤ a.sp ∧
    get (marked a s) (BorrowedKey.hold a).x22.toNat 32 = key := by
  have d := b.depth
  have o := b.keyOutside
  unfold outside at o
  have sp : base a+272 = a.sp := by unfold base; omega
  refine ⟨by omega,by omega,?_⟩
  simp (disch := omega) only [marked,BorrowedKey.prepared,BorrowedKey.hold,
    ReturnSave.clear,BorrowedKey.save,ReturnSave.elsewhere,b.keyBytes]

/-- Keep the result of the call so reading successive bytes of the
returned frame does not repeat the entire field computation. -/
structure Result where
  memory : Stack

def construct (s : Stack) (dst len : Nat) (ptr : Nat) : Result :=
  if len = 32 then
    let bytes := get s ptr 32
    let r := KeyChain.decode KeyChain.ops (fun _ => 0) bytes
    ⟨KeyStore.run s dst r.2.1 r.2.2 bytes r.1⟩
  else ⟨KeyStore.run s dst 0 0 [] 2⟩

theorem wrongLength (s : Stack) (dst len ptr : Nat) (bad : len ≠ 32) :
    let t := (construct s dst len ptr).memory
    t dst = 1 ∧ t (dst+1) = 0 ∧ ∀ i, i < dst ∨ dst+2 ≤ i → t i = s i := by
  simp only [construct,bad,↓reduceIte]
  exact KeyStore.rejected s dst 0 0 [] 2 (by decide)

def execute (m : Process) (slide : Nat) (a : Caller) (s : Stack) : Option Stack :=
  (ContextLink.words m (slide+KeyText.entry) 551).bind fun code =>
    if code == KeyText.text then
      some (construct (marked a s) (base a+8) 32 (BorrowedKey.hold a).x22.toNat).memory
    else none

private theorem each {f : Nat → Option Nat} {xs ys : List Nat} (h : xs.mapM f = some ys)
    (i : Nat) (lt : i < xs.length) : f xs[i] = ys[i]? := by
  induction xs generalizing i ys with
  | nil => simp at lt
  | cons x xs ih =>
    rw [List.mapM_cons] at h
    cases first : f x with
    | none => simp [first] at h
    | some y =>
      cases rest : xs.mapM f with
      | none => simp [first,rest] at h
      | some tail =>
        simp [first,rest] at h
        subst ys
        cases i with
        | zero => exact first
        | succ i => exact ih rest i (by simpa using lt)

/-- Covers all word positions, including the local multiply and square
helpers. A failed instruction fetch gives no modeled result. -/
theorem mismatch (m : Process) (slide : Nat) (a : Caller) (s : Stack)
    (i : Nat) (hi : i < 551)
    (bad : IteratorMapping.fetch m (slide+KeyText.entry+4*i) ≠ KeyText.text[i]?) :
    execute m slide a s = none := by
  rw [execute]
  cases h : ContextLink.words m (slide+KeyText.entry) 551 with
  | none => rfl
  | some code =>
    rw [Option.bind_some]
    split
    · rename_i eq
      have same := beq_iff_eq.mp eq
      subst code
      unfold ContextLink.words at h
      have read := each h i (by simpa using hi)
      rw [List.getElem_range] at read
      exact (bad read).elim
    · rfl

theorem supplies (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    {p} (ok : decodePoint key = some p) (b : Before a s sig key msg) :
    ∃ t, execute m slide a s = some t ∧ BorrowedKey.Inputs a s t p sig key msg := by
  have len := (SignatureInput.strict ok).1
  let dst := base a+8
  refine ⟨KeyStore.run (marked a s) dst p.x p.y key 0,?_,?_⟩
  · simp only [execute,BorrowedLink.constructorCode h v,Option.bind_some,beq_self_eq_true,
      ↓reduceIte,construct,(separation b).2.2,KeyChain.decoded KeyChain.ops KeyChain.correct _ ok]
    rfl
  · obtain ⟨tag,x,y,encoded⟩ := KeyStore.success (marked a s) dst p.x p.y key len
    exact ⟨b.depth,b.keyLength,b.sigLength,b.msgLength,b.sigOutside,b.msgOutside,
      b.signature,b.message,b.keyBytes,tag,x,y,encoded⟩

structure Checked (m : Process) (slide : Nat) : Prop where
  blocks : Sites
  target : BorrowedLink.call (slide+BorrowedLink.entry+144) BorrowedLink.borrowed[36]! =
    slide+KeyText.entry
  fetched : ContextLink.words m (slide+KeyText.entry) 551 = some KeyText.text
  refuses : ∀ image a s i, i < 551 →
    IteratorMapping.fetch image (slide+KeyText.entry+4*i) ≠ KeyText.text[i]? →
    execute image slide a s = none
  decoder : KeyChain.Checked
  store : KeyStore.Checked
  returns : ∀ a s sig key msg p, decodePoint key = some p → Before a s sig key msg →
    ∃ t, execute m slide a s = some t ∧ BorrowedKey.Inputs a s t p sig key msg

theorem checked (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide) : Checked m slide :=
  ⟨sites,(BorrowedLink.targets slide).2.1,BorrowedLink.constructorCode h v,
    fun image => mismatch image slide,KeyChain.checked,
    KeyStore.checked,fun _ _ _ _ _ _ => supplies h v⟩

end Fastpq.Security.KeyMachine
