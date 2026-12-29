import FastpqGroupBlocks
import FastpqGroupLink

/-! All invocations of the eight field blocks in the linked arm64 routine.
Each address is a base register and a byte displacement. X31 in a pair
address denotes SP. The two halves are always sixteen bytes apart.
The four helpers include the stack adjustment, restoration and RET. -/
namespace Fastpq.Security.GroupSites
open GroupOps (State Address Args Op word run)
open GroupText (text entry)
open IteratorMapping (Process)
set_option maxRecDepth 32000
set_option maxHeartbeats 4800000

inductive Kind where
  | normalize | plus | minus | twice | square | product | canonical | constant

def code : Kind → List Op
  | .normalize => GroupBlocks.normalize
  | .plus => GroupBlocks.plus
  | .minus => GroupBlocks.minus
  | .twice => GroupBlocks.twice
  | .square => GroupBlocks.square
  | .product => GroupBlocks.product
  | .canonical => GroupBlocks.canonical
  | .constant => GroupBlocks.constant

structure Call where
  kind : Kind
  args : Args

def emit (c : Call) := (code c.kind).map (word c.args)

def helper (frame : Nat) (cs : List Call) :=
  [0xd10003ff + frame*1024] ++ cs.flatMap emit ++ [0x910003ff + frame*1024,0xd65f03c0]

/- The arguments in each row are destination, left input and right input.
An unused address is written as ⟨31,0⟩. -/
def init : List Call := [
  ⟨.normalize,⟨⟨31,416⟩,⟨2,0⟩,⟨31,0⟩⟩⟩,
  ⟨.normalize,⟨⟨31,448⟩,⟨2,32⟩,⟨31,0⟩⟩⟩]

def seed : List Call := [
  ⟨.product,⟨⟨22,0⟩,⟨23,0⟩,⟨24,0⟩⟩⟩]

def outX : List Call := [
  ⟨.canonical,⟨⟨22,0⟩,⟨23,0⟩,⟨24,0⟩⟩⟩]

def outY : List Call := [
  ⟨.canonical,⟨⟨22,0⟩,⟨23,0⟩,⟨24,0⟩⟩⟩]

def epdouble : List Call := [
  ⟨.plus,⟨⟨31,0⟩,⟨23,0⟩,⟨23,32⟩⟩⟩,
  ⟨.square,⟨⟨31,32⟩,⟨23,64⟩,⟨31,0⟩⟩⟩,
  ⟨.square,⟨⟨31,64⟩,⟨23,0⟩,⟨31,0⟩⟩⟩,
  ⟨.square,⟨⟨31,96⟩,⟨23,32⟩,⟨31,0⟩⟩⟩,
  ⟨.twice,⟨⟨31,32⟩,⟨31,32⟩,⟨31,0⟩⟩⟩,
  ⟨.square,⟨⟨31,0⟩,⟨31,0⟩,⟨31,0⟩⟩⟩,
  ⟨.plus,⟨⟨31,128⟩,⟨31,64⟩,⟨31,96⟩⟩⟩,
  ⟨.minus,⟨⟨31,64⟩,⟨31,64⟩,⟨31,96⟩⟩⟩,
  ⟨.plus,⟨⟨31,96⟩,⟨31,32⟩,⟨31,64⟩⟩⟩,
  ⟨.minus,⟨⟨31,32⟩,⟨31,128⟩,⟨31,0⟩⟩⟩,
  ⟨.product,⟨⟨22,32⟩,⟨31,64⟩,⟨31,128⟩⟩⟩,
  ⟨.product,⟨⟨22,64⟩,⟨31,96⟩,⟨31,64⟩⟩⟩,
  ⟨.product,⟨⟨22,96⟩,⟨31,32⟩,⟨31,128⟩⟩⟩,
  ⟨.product,⟨⟨22,0⟩,⟨31,32⟩,⟨31,96⟩⟩⟩]

def pdouble : List Call := [
  ⟨.plus,⟨⟨31,0⟩,⟨23,0⟩,⟨23,32⟩⟩⟩,
  ⟨.square,⟨⟨31,32⟩,⟨23,64⟩,⟨31,0⟩⟩⟩,
  ⟨.square,⟨⟨31,64⟩,⟨23,0⟩,⟨31,0⟩⟩⟩,
  ⟨.square,⟨⟨31,96⟩,⟨23,32⟩,⟨31,0⟩⟩⟩,
  ⟨.twice,⟨⟨31,32⟩,⟨31,32⟩,⟨31,0⟩⟩⟩,
  ⟨.square,⟨⟨31,0⟩,⟨31,0⟩,⟨31,0⟩⟩⟩,
  ⟨.plus,⟨⟨31,128⟩,⟨31,64⟩,⟨31,96⟩⟩⟩,
  ⟨.minus,⟨⟨31,64⟩,⟨31,64⟩,⟨31,96⟩⟩⟩,
  ⟨.plus,⟨⟨31,96⟩,⟨31,32⟩,⟨31,64⟩⟩⟩,
  ⟨.minus,⟨⟨31,32⟩,⟨31,128⟩,⟨31,0⟩⟩⟩,
  ⟨.product,⟨⟨22,32⟩,⟨31,64⟩,⟨31,128⟩⟩⟩,
  ⟨.product,⟨⟨22,64⟩,⟨31,96⟩,⟨31,64⟩⟩⟩,
  ⟨.product,⟨⟨22,0⟩,⟨31,32⟩,⟨31,96⟩⟩⟩]

def epadd : List Call := [
  ⟨.product,⟨⟨31,0⟩,⟨23,96⟩,⟨24,96⟩⟩⟩,
  ⟨.minus,⟨⟨31,32⟩,⟨23,32⟩,⟨23,0⟩⟩⟩,
  ⟨.minus,⟨⟨31,64⟩,⟨24,32⟩,⟨24,0⟩⟩⟩,
  ⟨.plus,⟨⟨31,96⟩,⟨23,32⟩,⟨23,0⟩⟩⟩,
  ⟨.plus,⟨⟨31,128⟩,⟨24,32⟩,⟨24,0⟩⟩⟩,
  ⟨.twice,⟨⟨31,160⟩,⟨24,64⟩,⟨31,0⟩⟩⟩,
  ⟨.product,⟨⟨31,32⟩,⟨31,32⟩,⟨31,64⟩⟩⟩,
  ⟨.product,⟨⟨31,96⟩,⟨31,96⟩,⟨31,128⟩⟩⟩,
  ⟨.constant,⟨⟨31,64⟩,⟨31,0⟩,⟨31,0⟩⟩⟩,
  ⟨.product,⟨⟨31,64⟩,⟨31,64⟩,⟨31,0⟩⟩⟩,
  ⟨.product,⟨⟨31,128⟩,⟨23,64⟩,⟨31,160⟩⟩⟩,
  ⟨.minus,⟨⟨31,0⟩,⟨31,96⟩,⟨31,32⟩⟩⟩,
  ⟨.plus,⟨⟨31,160⟩,⟨31,96⟩,⟨31,32⟩⟩⟩,
  ⟨.minus,⟨⟨31,32⟩,⟨31,128⟩,⟨31,64⟩⟩⟩,
  ⟨.plus,⟨⟨31,96⟩,⟨31,128⟩,⟨31,64⟩⟩⟩,
  ⟨.product,⟨⟨22,96⟩,⟨31,0⟩,⟨31,160⟩⟩⟩,
  ⟨.product,⟨⟨22,0⟩,⟨31,0⟩,⟨31,32⟩⟩⟩,
  ⟨.product,⟨⟨22,32⟩,⟨31,96⟩,⟨31,160⟩⟩⟩,
  ⟨.product,⟨⟨22,64⟩,⟨31,32⟩,⟨31,96⟩⟩⟩]

def pepadd : List Call := [
  ⟨.twice,⟨⟨31,0⟩,⟨23,64⟩,⟨31,0⟩⟩⟩,
  ⟨.minus,⟨⟨31,32⟩,⟨23,32⟩,⟨23,0⟩⟩⟩,
  ⟨.plus,⟨⟨31,64⟩,⟨23,32⟩,⟨23,0⟩⟩⟩,
  ⟨.product,⟨⟨31,96⟩,⟨23,96⟩,⟨24,64⟩⟩⟩,
  ⟨.product,⟨⟨31,32⟩,⟨31,32⟩,⟨24,0⟩⟩⟩,
  ⟨.product,⟨⟨31,64⟩,⟨31,64⟩,⟨24,32⟩⟩⟩,
  ⟨.minus,⟨⟨31,128⟩,⟨31,0⟩,⟨31,96⟩⟩⟩,
  ⟨.plus,⟨⟨31,0⟩,⟨31,0⟩,⟨31,96⟩⟩⟩,
  ⟨.minus,⟨⟨31,160⟩,⟨31,64⟩,⟨31,32⟩⟩⟩,
  ⟨.plus,⟨⟨31,32⟩,⟨31,64⟩,⟨31,32⟩⟩⟩,
  ⟨.product,⟨⟨22,64⟩,⟨31,128⟩,⟨31,0⟩⟩⟩,
  ⟨.product,⟨⟨22,0⟩,⟨31,160⟩,⟨31,128⟩⟩⟩,
  ⟨.product,⟨⟨22,32⟩,⟨31,0⟩,⟨31,32⟩⟩⟩,
  ⟨.product,⟨⟨22,96⟩,⟨31,160⟩,⟨31,32⟩⟩⟩]

/-- X2 supplies the two affine fields. Z is one and X22 receives the
address of W. The other two addresses point back to normalized X and Y. -/
def initialCode := init.flatMap emit ++
  [0xd2800021,0xa91e7fe1,0xa91f7fff,0x910803f6,0x910683f7,0x910703f8] ++ seed.flatMap emit

/-- Both final products use the inverse at SP+288. X25 holds the result pointer. -/
def finish := [0xaa1903f6,0x910283f7,0x910483f8] ++ outX.flatMap emit ++
  [0x91008336,0x910303f7,0x910483f8] ++ outY.flatMap emit

def helpers := helper 160 epdouble ++ helper 160 pdouble ++ helper 192 epadd ++ helper 192 pepadd

structure Image (ws : List Nat) : Prop where
  first : (ws.drop 45).take 124 = initialCode
  last : (ws.drop 2126).take 206 = finish
  localCode : ws.drop 2338 = helpers

theorem sizes :
    (init ++ seed ++ outX ++ outY ++ epdouble ++ pdouble ++ epadd ++ pepadd).length = 65 ∧
    initialCode.length = 124 ∧ finish.length = 206 ∧
    (helper 160 epdouble).length = 761 ∧ (helper 160 pdouble).length = 667 ∧
    (helper 192 epadd).length = 1009 ∧ (helper 192 pepadd).length = 771 := by decide +kernel

theorem exact_words : Image text := by
  constructor <;> decide +kernel

theorem linked {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide) (v : ScalarLink.Valid slide) :
    ∃ ws, ContextLink.words m (slide+entry) 5546 = some ws ∧ Image ws :=
  ⟨text,GroupLink.group h v,exact_words⟩

end Fastpq.Security.GroupSites
