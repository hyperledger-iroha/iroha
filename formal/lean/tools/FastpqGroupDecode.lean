import FastpqGroupReloc

/-! Control and store projection of the linked double-scalar routine.
A program counter is a word index relative to its first STP. Local stores
must fit their current allocation. Retain every control transfer, stack
adjustment, indirect store and write to a live control or store register.
This projection ignores arithmetic results and assumes loads succeed. -/
namespace Fastpq.Security.GroupDecode
open GroupText
set_option maxRecDepth 32768
set_option maxHeartbeats 4200000

abbrev Events := List (Nat × Nat)

/-- The scalar window uses X19 before the inversion. Inversion uses X21
and holds its output pointer in X20. X0 and X4 are live across the two
short moves of that pointer. X22 is the store base passed to the four
local procedures. X25 holds the final caller output address. -/
def free (pc r : Nat) :=
  !(r == 22 || r == 25 || r == 30 || (r == 19 && (pc < 1098 || pc ≥ 2338)) ||
    ((r == 20 || r == 21) && pc ≥ 1098) ||
    (r == 0 && pc ≥ 1098 && pc ≤ 1100) || (r == 4 && pc ≥ 2123 && pc ≤ 2125))

def limit (pc : Nat) :=
  if pc < 5 then 0 else if pc < 2332 then 1440 else if pc < 2338 then 0
  else if pc < 3766 then 160 else 192

/-- STR with unsigned scaled offset and STP without writeback. The
seven-bit signed STP displacement must be nonnegative. -/
def localStore (pc w : Nat) (pair : Bool) : Bool :=
  let base := w/32%32
  let displacement := if pair then w/32768%128 else w/1024%4096
  base == 31 && (!pair || displacement < 64) &&
    8*displacement + (if pair then 16 else 8) ≤ limit pc

def quiet (pc w : Nat) : Bool :=
  let t := w / 2^21
  let r := w % 32
  if t == 0x548 then localStore pc w true
  else if t == 0x7c8 then localStore pc w false
  else if t == 0x54a then free pc r && free pc (w/1024%32)
  else if t == 0x7c3 || t == 0x7ca then free pc r
  else
    -- Data processing, immediate or register. Only flag-setting
    -- instructions in the listed classes may discard into XZR here.
    let op := w/2^25%16
    if op == 5 || op == 13 || op == 8 || op == 9 then
      if r == 31 then
        t == 0x558 || t == 0x750 || t == 0x758 || t == 0x788 || t == 0x792 || t == 0x793
      else free pc r
    else false

def scan (i : Nat) : List Nat → Events
  | [] => []
  | w::ws => if quiet i w then scan (i+1) ws else (i,w)::scan (i+1) ws

def chunks (i : Nat) : List (List Nat) → Events
  | [] => []
  | ws::rest => scan i ws ++ chunks (i+ws.length) rest

theorem append (i : Nat) (xs ys : List Nat) :
    scan i (xs ++ ys) = scan i xs ++ scan (i+xs.length) ys := by
  induction xs generalizing i with
  | nil => simp [scan]
  | cons x xs ih =>
    simp only [List.cons_append,scan,List.length_cons,ih,show i+1+xs.length=i+(xs.length+1) by omega]
    split <;> rfl

theorem flatten (i : Nat) (xs : List (List Nat)) : scan i xs.flatten = chunks i xs := by
  induction xs generalizing i with
  | nil => rfl
  | cons x xs ih => rw [List.flatten_cons,append,ih,chunks]

def opening : Events := [
  (0,0xa9bf53f3),(1,0xa9bf5bf5),(2,0xa9bf63f7),(3,0xa9bf7bf9),
  (4,0xd11683ff),(5,0xaa0003f9)]

def setup : Events := [
  (72,0x910803f6),(167,0xa90036cc),(168,0xa9013ece),(169,0x910883f6),
  (171,0x94000877),(172,0x910a83f6),(175,0x94000e07),(176,0x910c83f6),
  (178,0x94000870),(179,0x910e83f6),(182,0x94000e00),(183,0x911083f6),
  (185,0x94000869),(186,0x911283f6),(189,0x94000df9),(190,0x911483f6),
  (192,0x94000862),(193,0xd2801f93),(377,0x910683f6),(419,0x910202d6),
  (445,0x910202d6),(471,0x910202d6),(497,0x910202d6),(523,0x910202d6),
  (549,0x910202d6),(575,0x910202d6),(609,0x910283f6),(612,0x94001043)]

def window : Events := [
  (613,0xd1001273),(614,0x910283f6),(616,0x940009b3),(830,0x910683f6),
  (872,0x910202d6),(898,0x910202d6),(924,0x910202d6),(950,0x910202d6),
  (976,0x910202d6),(1002,0x910202d6),(1028,0x910202d6),(1080,0x910283f6),
  (1082,0x940007e1),(1083,0x910483f6),(1086,0x94000e69),(1087,0x910283f6),
  (1089,0x940007da),(1090,0x910283f6),(1092,0x940004de),(1093,0x910283f6),
  (1096,0x94000a6e),(1097,0xb5ffc393)]

def initial : Events := [
  (1098,0x910483e0),(1100,0xaa0003f4),(1144,0xd2800155),(1145,0xd2800036),
  (1146,0x1400010b)]

def inversion : Events := [
  (2021,0xaa0103f6),(2022,0xf10006b5),(2023,0x54ff9281)]

def result : Events := [
  (2123,0xaa1403e4),(2124,0xa9000480),(2125,0xa9011482),(2126,0xaa1903f6),
  (2227,0xa90036cc),(2228,0xa9013ece),(2229,0x91008336),(2330,0xa90036cc),
  (2331,0xa9013ece)]

def closing : Events := [
  (2332,0x911683ff),(2333,0xa8c17bf9),(2334,0xa8c163f7),(2335,0xa8c15bf5),
  (2336,0xa8c153f3),(2337,0x14000c89)]

def first : Events := [
  (2338,0xd10283ff),(2813,0xa90236cc),(2814,0xa9033ece),(2907,0xa90436cc),
  (2908,0xa9053ece),(3001,0xa90636cc),(3002,0xa9073ece),(3095,0xa90036cc),
  (3096,0xa9013ece),(3097,0x910283ff),(3098,0xd65f03c0)]

def second : Events := [
  (3099,0xd10283ff),(3574,0xa90236cc),(3575,0xa9033ece),(3668,0xa90436cc),
  (3669,0xa9053ece),(3762,0xa90036cc),(3763,0xa9013ece),(3764,0x910283ff),
  (3765,0xd65f03c0)]

def third : Events := [
  (3766,0xd10303ff),(4489,0xa90636cc),(4490,0xa9073ece),(4583,0xa90036cc),
  (4584,0xa9013ece),(4677,0xa90236cc),(4678,0xa9033ece),(4771,0xa90436cc),
  (4772,0xa9053ece),(4773,0x910303ff),(4774,0xd65f03c0)]

def fourth : Events := [
  (4775,0xd10303ff),(5260,0xa90436cc),(5261,0xa9053ece),(5354,0xa90036cc),
  (5355,0xa9013ece),(5448,0xa90236cc),(5449,0xa9033ece),(5542,0xa90636cc),
  (5543,0xa9073ece),(5544,0x910303ff),(5545,0xd65f03c0)]

def schedule : Events :=
  opening ++ setup ++ window ++ initial ++ inversion ++ result ++ closing ++
    first ++ second ++ third ++ fourth

theorem projected : scan 0 text = schedule := by
  rw [GroupText.text,flatten]
  rfl

end Fastpq.Security.GroupDecode
