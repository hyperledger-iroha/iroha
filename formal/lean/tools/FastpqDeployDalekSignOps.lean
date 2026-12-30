import FastpqDeployDalekSignBarrier

/-! Decompress words 16–53. The stack view addresses complete 64-bit
words by byte offset. Q registers are pairs of little-endian lanes.
BSL reads the old destination as the mask, BIF reads the third operand
as the mask. EXT by eight bytes crosses the Q-register boundary. -/
namespace Fastpq.Security.DeployDalekSign
open DeployWords (decompress decompressEntry dalekBiasEntry)
open StrictField (Limbs)
open NoritoProof (Bytes)
set_option maxHeartbeats 420000
set_option maxRecDepth 24000

abbrev Q := UInt64 × UInt64
def pair (op : UInt64 → UInt64 → UInt64) (x y : Q) : Q :=
  (op x.1 y.1,op x.2 y.2)
def blend (mask x y : UInt64) := (x &&& mask) ||| (y &&& (~~~mask))
def pick (mask x y : Q) : Q := (blend mask.1 x.1 y.1,blend mask.2 x.2 y.2)
def usra (x y : UInt64) := x+(y >>> 51)
def madd (u v z : UInt64) := u.toUInt32.toUInt64 * v.toUInt32.toUInt64 + z

inductive Op where
  | ldr (d : Nat)
  | ldrq (d : Nat)
  | ldur (d off : Nat)
  | movn (d n shift : Nat)
  | movk (d n : Nat)
  | sub (d n m : Nat)
  | adrp (d pages : Nat)
  | literal (d n off : Nat)
  | top (d : Nat)
  | dup (d n : Nat)
  | vsub (d n m : Nat)
  | mask (d n : Nat)
  | vand (d n m : Nat)
  | high (d n : Nat)
  | lsr (d n : Nat)
  | movz (d n : Nat)
  | umaddl (d n m a : Nat)
  | neg (d n : Nat)
  | and64 (d n m : Nat)
  | accumulate (d n : Nat)
  | copy (d n : Nat)
  | bsl (d n m : Nat)
  | stur (d off : Nat)
  | ext (d n m : Nat)
  | dec (d n : Nat)
  | orr (d n m : Nat)
  | str (d : Nat)
  | bif (d n m : Nat)

def rn (base d n : Nat) := base+d+32*n
def reg (base d n m : Nat) := rn base d n + 65536*m

def encode : Op → Nat
  | .ldr d => rn 0xf9400000 d 31
  | .ldrq d => rn 0x3dc00000 d 31
  | .ldur d i => rn 0x3cc00000 d 31 + i*4096
  | .movn d n s => rn 0x92800000 d n + s/16*2^21
  | .movk d n => rn 0xf2e00000 d n
  | .sub d n m => reg 0xcb000000 d n m
  | .adrp d i => 0x90000000+d+i%4*2^29+i/4*32
  | .literal d n i => rn 0x3dc00000 d n + i/16*1024
  | .top d => 0xb27ccbe0+d
  | .dup d n => rn 0x4e080c00 d n
  | .vsub d n m => reg 0x6ee08400 d n m
  | .mask d n => rn 0x9240c800 d n
  | .vand d n m => reg 0x4e201c00 d n m
  | .high d n => rn 0x4e183c00 d n
  | .lsr d n => rn 0xd373fc00 d n
  | .movz d n => rn 0x52800000 d n
  | .umaddl d n m a => reg 0x9ba00000 d n m + a*1024
  | .neg d n => reg 0xcb000000 d 31 n
  | .and64 d n m => reg 0x8a000000 d n m
  | .accumulate d n => rn 0x6f4d1400 d n
  | .copy d n => reg 0x4ea01c00 d n n
  | .bsl d n m => reg 0x6e601c00 d n m
  | .stur d i => rn 0x3c800000 d 31 + i*4096
  | .ext d n m => reg 0x6e004000 d n m
  | .dec d n => rn 0xd1000400 d n
  | .orr d n m => reg 0xaa000000 d n m
  | .str d => rn 0xf9000000 d 31
  | .bif d n m => reg 0x6ee01c00 d n m

def code : List Op := [
  .ldr 9,.ldrq 0,.ldur 1 8,.movn 10 303 0,.movk 10 7,.sub 10 10 9,
  .adrp 11 79204,.literal 2 11 3072,.top 11,.dup 3 11,.vsub 0 2 0,.vsub 2 3 1,
  .mask 10 10,.movn 11 65528 48,.dup 4 11,.vand 5 2 4,.ldur 6 24,.vsub 3 3 6,
  .high 11 3,.lsr 11 11,.movz 12 19,.umaddl 10 11 12 10,.neg 11 8,.and64 10 10 11,
  .dup 7 11,.accumulate 5 0,.copy 0 7,.bsl 0 5 1,.stur 0 8,.vand 0 3 4,
  .ext 1 2 3,.accumulate 0 1,.dec 8 8,.and64 8 9 8,.orr 8 10 8,.str 8,.bif 0 6 7,.stur 0 24]

theorem linked : (decompress.drop 16).take 38 = code.map encode ∧ code.length = 38 :=
  ⟨rfl,rfl⟩

structure State where
  r : Nat → UInt64
  v : Nat → Q
  m : Nat → UInt64

def setX (t : State) (i : Nat) (x : UInt64) :=
  {t with r := fun j => if j = i then x else t.r j}
def setV (t : State) (i : Nat) (x : Q) :=
  {t with v := fun j => if j = i then x else t.v j}
def setQ (t : State) (p : Nat) (v : Q) :=
  {t with m := fun i => if i = p then v.1 else if i = p+8 then v.2 else t.m i}

def page (slide i : Nat) := ((slide+decompressEntry+4*22)/4096+i)*4096
def bias (bs : Bytes) : Q :=
  ((DecoderRefinement.little (bs.take 8)).toUInt64,(DecoderRefinement.little (bs.drop 8)).toUInt64)
def literal (slide : Nat) (bs : Bytes) (base : UInt64) (offset : Nat) : Q :=
  if base+offset.toUInt64 = (slide+dalekBiasEntry).toUInt64 then bias bs else (0,0)

theorem address (slide : Nat) (pages : slide%4096 = 0) :
    page slide 79204+3072 = slide+dalekBiasEntry := by
  unfold page dalekBiasEntry decompressEntry
  omega

theorem mapped (slide : Nat) (pages : slide%4096 = 0) (bs : Bytes) :
    literal slide bs (page slide 79204).toUInt64 3072 = bias bs := by
  rw [literal,← UInt64.ofNat_add,address _ pages,taken rfl]

theorem biasBytes : DeployWords.dalekBias.length = 16 ∧
    bias DeployWords.dalekBias = (0x7ffffffffffed0,0x7ffffffffffff0) := ⟨rfl,rfl⟩

def step (slide : Nat) (bs : Bytes) (t : State) : Op → State
  | .ldr d => setX t d (t.m 0)
  | .ldrq d => setV t d (t.m 0,t.m 8)
  | .ldur d i => setV t d (t.m i,t.m (i+8))
  | .movn d n s => setX t d (~~~(n.toUInt64 <<< s.toUInt64))
  | .movk d n => setX t d ((t.r d &&& (0xffffffffffff : UInt64)) ||| (n.toUInt64 <<< 48))
  | .sub d n m => setX t d (t.r n - t.r m)
  | .adrp d i => setX t d (page slide i).toUInt64
  | .literal d n i => setV t d (literal slide bs (t.r n) i)
  | .top d => setX t d 0x7ffffffffffff0
  | .dup d n => setV t d (t.r n,t.r n)
  | .vsub d n m => setV t d (pair (· - ·) (t.v n) (t.v m))
  | .mask d n => setX t d (t.r n &&& 0x7ffffffffffff)
  | .vand d n m => setV t d (pair (· &&& ·) (t.v n) (t.v m))
  | .high d n => setX t d (t.v n).2
  | .lsr d n => setX t d (t.r n >>> 51)
  | .movz d n => setX t d n.toUInt64
  | .umaddl d n m a => setX t d (madd (t.r n) (t.r m) (t.r a))
  | .neg d n => setX t d (-(t.r n))
  | .and64 d n m => setX t d (t.r n &&& t.r m)
  | .accumulate d n => setV t d (pair usra (t.v d) (t.v n))
  | .copy d n => setV t d (t.v n)
  | .bsl d n m => setV t d (pick (t.v d) (t.v n) (t.v m))
  | .stur d i => setQ t i (t.v d)
  | .ext d n m => setV t d ((t.v n).2,(t.v m).1)
  | .dec d n => setX t d (t.r n-1)
  | .orr d n m => setX t d (t.r n ||| t.r m)
  | .str d => {t with m := fun i => if i = 0 then t.r d else t.m i}
  | .bif d n m => setV t d (pick (t.v m) (t.v d) (t.v n))

def view (x : Limbs) : Nat → UInt64
  | 0 => x.a.toUInt64
  | 8 => x.b.toUInt64
  | 16 => x.c.toUInt64
  | 24 => x.d.toUInt64
  | 32 => x.e.toUInt64
  | _ => 0

def start (x : Limbs) (b : UInt64) : State :=
  ⟨fun i => if i = 8 then b else 0,fun _ => (0,0),view x⟩

def output (t : State) : Limbs :=
  ⟨(t.m 0).toNat,(t.m 8).toNat,(t.m 16).toNat,(t.m 24).toNat,(t.m 32).toNat⟩

def execute (slide : Nat) (bs : Bytes) (x : Limbs) (b : UInt64) :=
  output (code.foldl (step slide bs) (start x b))

def arithmetic (k : Q) (x : Limbs) (b : UInt64) : Limbs :=
  let a := x.a.toUInt64
  let y := x.b.toUInt64
  let z := x.c.toUInt64
  let w := x.d.toUInt64
  let v := x.e.toUInt64
  let h : UInt64 := 0x7ffffffffffff0
  let m : UInt64 := 0x7ffffffffffff
  let u := madd ((h-v) >>> 51) 19 ((0x7fffffffffed0-a) &&& m)
  ⟨((u &&& (-b)) ||| (a &&& (b-1))).toNat,
   (blend (-b) (usra ((h-y) &&& m) (k.1-a)) y).toNat,
   (blend (-b) (usra ((h-z) &&& m) (k.2-y)) z).toNat,
   (blend (-b) (usra ((h-w) &&& m) (h-z)) w).toNat,
   (blend (-b) (usra ((h-v) &&& m) (h-w)) v).toNat⟩

theorem arithmetic_eq (slide : Nat) (pages : slide%4096 = 0) (bs : Bytes) (x : Limbs) (b : UInt64) :
    execute slide bs x b = arithmetic (bias bs) x b := by
  simp only [execute,output,code,List.foldl_cons,List.foldl_nil,step,setX,setV,setQ,start,
    Nat.reduceAdd,Nat.reduceEqDiff,↓reduceIte,view,pair,pick,mapped slide pages]
  rfl

#print axioms linked
#print axioms address
#print axioms mapped
#print axioms biasBytes
#print axioms arithmetic_eq
end Fastpq.Security.DeployDalekSign
