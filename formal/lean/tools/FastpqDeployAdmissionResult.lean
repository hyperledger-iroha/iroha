import FastpqDeployAdmissionCode

/-! The two result paths of the borrowed-signature dispatcher. The
success path stores one word. The failure path packs two words and
then stores X19 and X21. Each instruction fetch after a store uses the
updated memory. The destination is the actual X8 at path entry. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (Bank CPU set)
open WideStack (Stack get put)
open DeployConsumer (Image)
open DeployFile (fetch instructions)
open DeployMach (fileSize)
open DecoderRefinement (writeLE)
open DeployStrictExit (selected)
set_option maxHeartbeats 1200000
set_option maxRecDepth 24000

private def ones : UInt64 := 0xffffffffffffffff

/-- Register operations at 872–875, 61–64 and 877. -/
private def operate (r : Bank) : Nat → Option Bank
  | 0x92800000 => some (set r 0 ones)
  | 0x52800149 => some (set r 9 10)
  | 0xd348fc0b => some (set r 11 (r 0 >>> 8))
  | 0x9270bc0a => some (set r 10 (r 0 &&& 0xffffffffffff0000))
  | 0xd3781d6b => some (set r 11 ((r 11 &&& 255) <<< 8))
  | 0xaa0a016a => some (set r 10 (r 11 ||| r 10))
  | 0x92401c0b => some (set r 11 (r 0 &&& 255))
  | 0xaa0b014a => some (set r 10 (r 10 ||| r 11))
  | 0x92800009 => some (set r 9 ones)
  | _ => none

private def arithmetic (s n : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc n
  let r ← ws.foldlM operate a.reg
  return {a with pc := a.pc+4*n,reg := r}

private def branch (s : Nat) (a : CPU) : Option CPU := do
  let w ← fetch a.mem s a.pc
  guard (w / 2^26 = 5)
  return {a with pc := GuardControl.target a.pc w}

private def store (s : Nat) (a : CPU) : Option CPU := do
  let w ← fetch a.mem s a.pc
  let p := (a.reg 8).toNat
  let m ← match w with
    | 0xf9000109 => some (put a.mem p (writeLE 8 (a.reg 9).toNat))
    | 0xa9002909 => some (ReturnSave.store a.mem p (a.reg 9,a.reg 10))
    | 0xa9015513 => some (ReturnSave.store a.mem (p+16) (a.reg 19,a.reg 21))
    | _ => none
  return {a with pc := a.pc+4,mem := m}

private def successPath (s : Nat) (a : CPU) :=
  ((arithmetic s 1 a).bind (store s)).bind (branch s)

private def failurePath (s : Nat) (a : CPU) :=
  ((((arithmetic s 4 a).bind (branch s)).bind (arithmetic s 4)).bind (store s)).bind (store s)

def result (s : Nat) (success : Bool) (a : CPU) : Option CPU :=
  if (a.reg 8).toNat + 32 ≤ 2^64 then
    if success then successPath s a else failurePath s a
  else none

structure Written (s : Nat) (success : Bool) (a z : CPU) : Prop where
  next : z.pc = pc s 67
  stack : z.sp = a.sp
  ptr : z.reg 8 = a.reg 8
  tag : get z.mem (a.reg 8).toNat 8 = writeLE 8 (if success then 0xffffffffffffffff else 10)
  failure : success = false →
    get z.mem ((a.reg 8).toNat+8) 8 = writeLE 8 0xffffffffffffffff ∧
    get z.mem ((a.reg 8).toNat+16) 8 = writeLE 8 (a.reg 19).toNat ∧
    get z.mem ((a.reg 8).toNat+24) 8 = writeLE 8 (a.reg 21).toNat
  outside : ∀ i, i < (a.reg 8).toNat ∨
    (a.reg 8).toNat + (if success then 8 else 32) ≤ i → z.mem i = a.mem i

variable {disk : Stack} {h s : Nat} {a : CPU}

private theorem afterStore {m b : Stack} {p : Nat} (img : Image disk m h s)
    (away : p+32 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ p)
    (keep : ∀ i, i < p ∨ p+32 ≤ i → b i = m i) : Image disk b h s :=
  ⟨img.accepted,img.layout,img.text.afterReturn (fun i lo hi => keep i (by omega))⟩

private theorem back (s : Nat) :
    GuardControl.target (pc s 876) 0x17fffcd1 = pc s 61 ∧
    GuardControl.target (pc s 879) 0x17fffcd4 = pc s 67 := by
  simp only [GuardControl.target,pc,↓reduceIte,Nat.reducePow,Nat.reduceMod,
    Nat.reduceLT,Nat.reduceMul]
  omega

private theorem success (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (atPC : a.pc = pc s 877)
    (away : (a.reg 8).toNat+32 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ (a.reg 8).toNat) :
    ∃ z, successPath s a = some z ∧ Written s true a z := by
  let p := (a.reg 8).toNat
  let m := put a.mem p (writeLE 8 ones.toNat)
  let b := {a with pc := pc s 878, reg := set a.reg 9 ones}
  let c := {b with pc := pc s 879, mem := m}
  have keep (i : Nat) (hi : i < p ∨ p+8 ≤ i) : m i = a.mem i :=
    WideStack.outside _ _ _ _ (by rw [CompactFields.width]; omega)
  have img' : Image disk m h s := afterStore img away (fun i hi => keep i (by unfold p; omega))
  have start : arithmetic s 1 a = some b := by
    have rd : instructions a.mem s (pc s 877) 1 = some [0x92800009] :=
      block img ok 877 1 (by decide)
    rw [arithmetic,atPC,rd]
    rfl
  have write : store s b = some c := by
    have rd : fetch b.mem s b.pc = some 0xf9000109 := word img ok 878 (by decide)
    rw [store,rd]
    rfl
  have jump : branch s c = some {c with pc := pc s 67} := by
    have rd : fetch c.mem s c.pc = some 0x17fffcd4 := word img' ok 879 (by decide)
    rw [branch,rd]
    change some (α:=CPU) {c with pc := GuardControl.target (pc s 879) 0x17fffcd4} = _
    rw [(back s).2]
  refine ⟨{c with pc := pc s 67},?_,rfl,rfl,rfl,?_,(by intro eq; cases eq),keep⟩
  · rw [successPath,start,Option.bind_some,write,Option.bind_some]
    exact jump
  · exact AffineFrame.read _ _ _ _ (CompactFields.width ..)

private def rejected (m : Stack) (p : Nat) (x y : UInt64) :=
  ReturnSave.store (ReturnSave.store m p (10,ones)) (p+16) (x,y)

private theorem fields (m : Stack) (p : Nat) (x y : UInt64) :
    get (rejected m p x y) p 8 = writeLE 8 10 ∧
    get (rejected m p x y) (p+8) 8 = writeLE 8 0xffffffffffffffff ∧
    get (rejected m p x y) (p+16) 8 = writeLE 8 x.toNat ∧
    get (rejected m p x y) (p+24) 8 = writeLE 8 y.toNat := by
  have exactAt (m : Stack) (p : Nat) (w : UInt64) :
      get (put m p (writeLE 8 w.toNat)) p 8 = writeLE 8 w.toNat :=
    AffineFrame.read _ _ _ _ (CompactFields.width ..)
  change get (rejected m p x y) p 8 = writeLE 8 (10:UInt64).toNat ∧
    get (rejected m p x y) (p+8) 8 = writeLE 8 ones.toNat ∧
    get (rejected m p x y) (p+16) 8 = writeLE 8 x.toNat ∧
    get (rejected m p x y) (p+16+8) 8 = writeLE 8 y.toNat
  simp (disch := simp only [CompactFields.width]; omega) only
    [rejected,ReturnSave.store,ChallengeStack.pair,AffineFrame.apart,exactAt,and_self]

private def raised := ((ones >>> 8) &&& (255:UInt64)) <<< 8
private def middle := raised ||| (ones &&& 0xffffffffffff0000)
private def packed := middle ||| (ones &&& 255)
private theorem packed_eq : packed = ones := by decide

private theorem failure (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (atPC : a.pc = pc s 872)
    (away : (a.reg 8).toNat+32 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ (a.reg 8).toNat) :
    ∃ z, failurePath s a = some z ∧ Written s false a z := by
  let p := (a.reg 8).toNat
  let first := ReturnSave.store a.mem p (10,ones)
  let last := rejected a.mem p (a.reg 19) (a.reg 21)
  let r := set (set (set (set a.reg 0 ones) 9 10) 11 (ones >>> 8)) 10
    (ones &&& 0xffffffffffff0000)
  let r' := set (set (set (set r 11 raised) 10 middle) 11 (ones &&& 255)) 10 packed
  let b := {a with pc := pc s 876,reg := r}
  let c := {b with pc := pc s 61}
  let d := {c with pc := pc s 65,reg := r'}
  let e := {d with pc := pc s 66,mem := first}
  let z := {e with pc := pc s 67,mem := last}
  have keep (i : Nat) (hi : i < p ∨ p+32 ≤ i) : first i = a.mem i := by
    simp (disch := simp only [CompactFields.width]; omega) only
      [first,ReturnSave.store,ChallengeStack.pair,WideStack.outside]
  have img' : Image disk first h s := afterStore img away keep
  have start : arithmetic s 4 a = some b := by
    have rd : instructions a.mem s (pc s 872) 4 =
        some [0x92800000,0x52800149,0xd348fc0b,0x9270bc0a] :=
      block img ok 872 4 (by decide)
    rw [arithmetic,atPC,rd]
    rfl
  have jump : branch s b = some c := by
    have rd : fetch b.mem s b.pc = some 0x17fffcd1 := word img ok 876 (by decide)
    change branch s b = some {b with pc := pc s 61}
    rw [branch,rd]
    change some (α:=CPU) {b with pc := GuardControl.target (pc s 876) 0x17fffcd1} = _
    rw [(back s).1]
  have finish : arithmetic s 4 c = some d := by
    have rd : instructions c.mem s c.pc 4 = some [0xd3781d6b,0xaa0a016a,0x92401c0b,0xaa0b014a] :=
      block img ok 61 4 (by decide)
    rw [arithmetic,rd]
    rfl
  have store1 : store s d = some e := by
    have rd : fetch d.mem s d.pc = some 0xa9002909 := word img ok 65 (by decide)
    rw [store,rd]
    change some (α:=CPU) {d with pc := pc s 66,mem := ReturnSave.store a.mem p (10,packed)} = _
    rw [packed_eq]
  have store2 : store s e = some z := by
    have rd : fetch e.mem s e.pc = some 0xa9015513 := word img' ok 66 (by decide)
    rw [store,rd]
    rfl
  obtain ⟨tag,tail⟩ := fields a.mem p (a.reg 19) (a.reg 21)
  refine ⟨z,?_,rfl,rfl,rfl,tag,fun _ => tail,?_⟩
  · rw [failurePath,start,Option.bind_some,jump,Option.bind_some,finish,Option.bind_some,
      store1,Option.bind_some,store2]
  · intro i hi
    change i < p ∨ p+32 ≤ i at hi
    change last i = a.mem i
    simp (disch := simp only [CompactFields.width]; omega) only
      [last,rejected,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem result_eq (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (success : Bool) (atPC : a.pc = pc s (if success then 877 else 872))
    (fits : (a.reg 8).toNat+32 ≤ 2^64)
    (away : (a.reg 8).toNat+32 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ (a.reg 8).toNat) :
    ∃ z, result s success a = some z ∧ Written s success a z := by
  rw [result,selected fits]
  cases success
  · exact failure img ok atPC away
  · exact DeployAdmission.success img ok atPC away

#print axioms result_eq
end Fastpq.Security.DeployAdmission

