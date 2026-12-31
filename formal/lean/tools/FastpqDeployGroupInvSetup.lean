import FastpqDeployGroupInvStore
import FastpqDeployGroupInvNormalize

/-! G1098–1146. Reconstruct the setup instructions, then perform the
eight STPs and two LDPs against the current mapped process. X20 names
the eventual output. X21 and X22 seed the first pass at G1413. -/
namespace Fastpq.Security.DeployGroup.Inversion
open IteratorMapping (Process)
open GroupScan (Field unpack zero)
open GroupWords (Fits)
open InvCode (imm mov stp ldp)
open InvColumns (Bank slots write)
set_option maxRecDepth 24000
set_option maxHeartbeats 1100000

def setupWords : List Nat :=
  [imm 0x91000000 0 31 288,imm 0x91000000 1 31 224,mov 20 0] ++
  modulusLoOps.map opcode ++ [stp 10 11 31 0] ++
  modulusHiOps.map opcode ++ [stp 11 12 31 16,ldp 2 3 1 0,ldp 4 5 1 16] ++
  normalizeOps.map opcode ++
  [stp 2 3 31 32,stp 4 5 31 48,stp 31 31 31 64,stp 31 31 31 80] ++
  seedOps.map opcode ++ [stp 10 11 31 96,stp 12 13 31 112] ++
  counterOps.map opcode ++ [0x14000000 + (1413-1146)]

theorem setupWords_eq : setupWords = InvSetup.code := by
  rw [setupWords,modulus_code.1,modulus_code.2,normalize_code,seed_code,counters_code]
  rfl

theorem setup_code : (GroupText.text.drop 1098).take 49 = setupWords :=
  InvSetup.sites.1.trans setupWords_eq.symm

structure Entry where
  mem : Process
  x20 : Nat
  x21 : Nat
  x22 : Int

private def addOffset (block : List Nat) (i : Nat) := block[i]?.getD 0 / 1024 % 4096
private def pairOffset (block : List Nat) (i : Nat) := 8 * (block[i]?.getD 0 / 32768 % 128)

/-- The guard fixes the second half of every field at displacement +16.
Each getField and putField still checks the two individual pair accesses. -/
def setup (ws : List Nat) (base : Nat) (m : Process) : Option Entry := do
  let block := (ws.drop 1098).take 49
  guard (block = setupWords)
  let x20 := base + addOffset block 0
  let x1 := base + addOffset block 1
  let p ← putField m (base + pairOffset block 5) modulus
  let z ← getField p (x1 + pairOffset block 8)
  let g ← putField p (base + pairOffset block 24) (normalize z)
  let u ← putField g (base + pairOffset block 26) zero
  let v ← putField u (base + pairOffset block 44) seedWords
  return ⟨v,x20,counters.1,counters.2⟩

def initial (z : Field) : InvLoop.Frame :=
  ⟨InvSteps.initial (unpack z),0,InvSetup.seed⟩

private theorem offsets :
    addOffset setupWords 0 = 288 ∧ addOffset setupWords 1 = 224 ∧
    pairOffset setupWords 5 = 0 ∧ pairOffset setupWords 8 = 0 ∧
    pairOffset setupWords 24 = 32 ∧ pairOffset setupWords 26 = 64 ∧
    pairOffset setupWords 44 = 96 := by
  rw [setupWords_eq]
  obtain ⟨out,src,pairs,_⟩ := InvSetup.addresses
  simp only [List.map_cons,List.map_nil,List.cons.injEq] at pairs
  obtain ⟨p,_,z,_,g,_,u,_,v,_⟩ := pairs
  exact ⟨out,src,p,z,g,u,v⟩

private theorem executed {base : Nat} {m p g u v : Process} {z : Field}
    (first : putField m base modulus = some p)
    (read : getField p (base+224) = some z)
    (second : putField p (base+32) (normalize z) = some g)
    (third : putField g (base+64) zero = some u)
    (last : putField u (base+96) seedWords = some v) :
    setup GroupText.text base m = some ⟨v,base+288,10,1⟩ := by
  obtain ⟨x20,x1,a,b,c,d,e⟩ := offsets
  simp only [setup,setup_code,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,x20,x1,a,b,c,d,e,first,Nat.add_zero,read,second,third,last,counters_eq]
  rfl

private theorem full (b : Bank) (f g u v : Int) :
    slots (InvColumns.stack b f g u v) = slots (InvColumns.stack InvColumns.zeroBank f g u v) :=
  rfl

private theorem initial_slots (b : Bank) {z : Field} (fit : Fits z) :
    slots (write (write (write (write b 0 (asWords modulus)) 32 (asWords (normalize z)))
      64 (asWords zero)) 96 (asWords seedWords)) = slots (frameBank (initial z)) := by
  obtain ⟨p,prime,seed,_⟩ := InvSetup.literals
  obtain ⟨g,value⟩ := InvSetup.output z fit
  rw [modulus_eq,seedWords_eq,normalize_eq fit,asWords_eq p,asWords_eq g,
    asWords_eq (show Fits zero by unfold Fits; decide),asWords_eq seed,prime,value]
  exact full b SignatureInput.prime (unpack z % SignatureInput.prime) 0 InvSetup.seed

theorem setup_eq {base : Nat} {m : Process} {z : Field}
    (r : Rights base m) (read : getField m (base+224) = some z) (fit : Fits z) :
    ∃ t, setup GroupText.text base m = some ⟨t,base+288,10,1⟩ ∧
      Effect base m t ∧ Maps base t (frameBank (initial z)) := by
  have pfit : Fits modulus := modulus_eq.symm ▸ InvSetup.literals.1
  have gfit : Fits (normalize z) := (normalize_eq fit).symm ▸ (InvSetup.output z fit).1
  have vfit : Fits seedWords := seedWords_eq.symm ▸ InvSetup.literals.2.2.1
  have start : Maps base m (image base m) := fun _ _ => rfl
  obtain ⟨p,first,e1,m1⟩ := store_eq (off:=0) r start (by decide) (by decide) pfit
  have input : getField p (base+224) = some z := (e1.outside _ (by omega)).trans read
  obtain ⟨g,second,e2,m2⟩ := store_eq (off:=32) (e1.rights r) m1 (by decide) (by decide) gfit
  have e := e1.trans e2
  obtain ⟨u,third,e3,m3⟩ := store_eq (off:=64) (e.rights r) m2 (by decide) (by decide)
    (show Fits zero by unfold Fits; decide)
  have f := e.trans e3
  obtain ⟨v,last,e4,m4⟩ := store_eq (off:=96) (f.rights r) m3 (by decide) (by decide) vfit
  refine ⟨v,executed first input second third last,f.trans e4,?_⟩
  intro off ok
  exact (m4 off ok).trans (slot_eq _ _ (initial_slots (image base m) fit) ok.1 ok.2)

#print axioms setupWords_eq
#print axioms setup_code
#print axioms setup_eq
end Fastpq.Security.DeployGroup.Inversion
