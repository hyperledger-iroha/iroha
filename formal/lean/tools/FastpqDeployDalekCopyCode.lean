import FastpqDeployDalekCopyImage

/-! Decode the ten LDUR Q and five STP Q instructions of the validator.
The source offsets name point bytes, so the immediate also counts the
eight-byte option tag. The schedule records which source fragment a Q
register holds and which offsets have been written. -/
namespace Fastpq.Security.DeployDalekCopy
open DeployDalekMachine (State access size sext)
open DeployDalekDecode (decode reg)
open DeployDalekCalls (next noneLeft block)
open DeployWords (validate validateEntry)
set_option maxRecDepth 14000
set_option maxHeartbeats 600000

inductive Move where
  | fetch (r off : Nat)
  | pair (a b off : Nat)

def perform (s : State) : Move → State
  | .fetch r j => access s true ((s.raw 8+(j+8))%size) 16 r
  | .pair a b j =>
    let p := (s.sp+j)%size
    access (access s false p 16 a) false (p+16) 16 b

structure Row where
  word : Nat
  move : Move
  checked : ∀ pc s, next noneLeft pc word s = perform s move

def ldur (w r j : Nat)
    (tag : decode w = .loadStore 16 true := by rfl)
    (dest : reg w 0 = r := by rfl)
    (base : reg w 5 = 8 := by rfl)
    (ld : w.testBit 22 = true := by rfl)
    (off : sext ((w >>> 12)%512) 9 = j+8 := by rfl) : Row :=
  ⟨w,.fetch r j,by
    intro pc s
    rw [next,tag]
    change DeployDalekMachine.single s w 16 true = _
    simp only [DeployDalekMachine.single,perform,base,ld,dest,off,↓reduceIte]⟩

def stp (w a b j : Nat)
    (tag : decode w = .pair 16 := by rfl)
    (first : reg w 0 = a := by rfl)
    (base : reg w 5 = 31 := by rfl)
    (second : reg w 10 = b := by rfl)
    (mode : (w >>> 23)%4 = 2 := by rfl)
    (ld : w.testBit 22 = false := by rfl)
    (off : sext ((w >>> 15)%128) 7 * 16 = j := by rfl) : Row :=
  ⟨w,.pair a b j,by
    intro pc s
    rw [next,tag]
    change DeployDalekMachine.double s w 16 = _
    simp only [DeployDalekMachine.double,perform,State.sp,first,base,second,mode,ld,off,
      show (2:Nat) ≠ 1 by decide,↓reduceIte]⟩

def rows : List Row := [
  ldur 0x3cc98100 0 144,ldur 0x3cc58101 1 80,ldur 0x3cc68102 2 96,
  ldur 0x3cc78103 3 112,stp 0xad030fe2 2 3 96,ldur 0x3cc88102 2 128,
  stp 0xad0403e2 2 0 128,ldur 0x3cc18100 0 16,ldur 0x3cc28102 2 32,
  ldur 0x3cc38103 3 48,stp 0xad010fe2 2 3 32,ldur 0x3cc48102 2 64,
  stp 0xad0207e2 2 1 64,ldur 0x3cc08101 1 0,stp 0xad0003e1 1 0 0]

structure Book where
  src : Nat → Option Nat := fun _ => none
  done : List Nat := []

def Book.next (x : Book) : Move → Book
  | .fetch r j => {x with src := fun i => if i = r then some j else x.src i}
  | .pair _ _ j => {x with done := (j+16)::j::x.done}

def allowed (x : Book) : Move → Bool
  | .fetch r j => r < 32 && j+16 ≤ 160
  | .pair a b j => j+32 ≤ 160 && x.src a == some j && x.src b == some (j+16)

def secure (x : Book) : List Row → Bool
  | [] => true
  | r::rs => allowed x r.move && secure (x.next r.move) rs

def applyRow (s : State) (r : Row) := perform s r.move
def record (x : Book) (r : Row) := x.next r.move

theorem schedule :
    (validate.drop 35).take 15 = rows.map Row.word ∧ secure {} rows = true ∧
    (rows.foldl record {}).done = [16,0,80,64,48,32,144,128,112,96] := ⟨rfl,rfl,rfl⟩

theorem runRows (rs : List Row) (s : State) (pc i : Nat) :
    ((rs.map Row.word).zipIdx i).foldl (fun t (w,j) => next noneLeft (pc+4*j) w t) s =
      rs.foldl applyRow s := by
  induction rs generalizing i s with
  | nil => rfl
  | cons r rs ih =>
    simp only [List.map_cons,List.zipIdx_cons,List.foldl_cons,r.checked]
    exact ih _ (i+1)

def run (s : State) := block noneLeft (validateEntry+4*34) ((validate.drop 34).take 17) s
def prepared (s : State) := s.base 8 (s.sp+168)
def argument (s : State) := s.put 0 (s.x 19)

theorem flow (s : State) : run s = argument (rows.foldl applyRow (prepared s)) := by
  have eq : (validate.drop 34).take 17 =
      0x9102a3e8 :: (rows.map Row.word ++ [0xaa1303e0]) := by rfl
  have prep (pc : Nat) (t : State) : next noneLeft pc 0x9102a3e8 t = prepared t := by rfl
  have mov (pc : Nat) (t : State) : next noneLeft pc 0xaa1303e0 t = argument t := by
    have orX : decode 0xaa1303e0 = .orX := by rfl
    rw [next,orX]
    change t.put 0 (0 ||| t.x 19) = argument t
    rw [Nat.zero_or]
    rfl
  simp only [run,block,eq,List.zipIdx_cons,List.zipIdx_append,List.zipIdx_nil,
      List.foldl_cons,prep,List.foldl_append,runRows,List.foldl_nil,mov]

#print axioms schedule
#print axioms flow
end Fastpq.Security.DeployDalekCopy
