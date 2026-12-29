import Fastpq.Security.TransactionAuth

/-! Sequential BLAKE2b in the transaction and account hash paths.
The vector update follows blake2 0.11.0 src/macros.rs. The scalar
specification applies the mixing function independently to four
columns and four diagonals. Words wrap at 64 bits. Counter overflow
is excluded by the caller's size bound. -/

namespace Fastpq.Security.BlakeCore
open NoritoProof (Bytes)
set_option maxRecDepth 8192
set_option maxHeartbeats 650000

structure Quad (α : Type) where
  a : α
  b : α
  c : α
  d : α
  deriving Repr, DecidableEq

abbrev Row := Quad UInt64
abbrev State := Quad Row
abbrev Digest := Row × Row

def iv0 : Row := ⟨0x6a09e667f3bcc908,0xbb67ae8584caa73b,0x3c6ef372fe94f82b,0xa54ff53a5f1d36f1⟩
def iv1 : Row := ⟨0x510e527fade682d1,0x9b05688c2b3e6c1f,0x1f83d9abfb41bd6b,0x5be0cd19137e2179⟩

def sigma : List (List Nat) :=
  [[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3]]

theorem schedule : sigma.length = 12 ∧
    sigma.all (fun s => s.length == 16 && s.all (· < 16) && decide s.Nodup) = true := by decide +kernel

def rotate (x k : UInt64) := (x >>> k) ||| (x <<< (64-k))

def scalar (x : Row) (rd rb msg : UInt64) : Row :=
  let a := x.a + x.b + msg
  let d := rotate (x.d ^^^ a) rd
  let c := x.c + d
  ⟨a,rotate (x.b ^^^ c) rb,c,d⟩

def mix (x : Row) (m n : UInt64) := scalar (scalar x 32 24 m) 16 63 n

def zip (op : UInt64 → UInt64 → UInt64) (x y : Row) : Row :=
  ⟨op x.a y.a,op x.b y.b,op x.c y.c,op x.d y.d⟩

def rot (x : Row) (k : UInt64) : Row :=
  ⟨rotate x.a k,rotate x.b k,rotate x.c k,rotate x.d k⟩

def quarter (x : State) (rd rb : UInt64) (msg : Row) : State :=
  let a := zip (· + ·) (zip (· + ·) x.a x.b) msg
  let d := rot (zip (· ^^^ ·) x.d a) rd
  let c := zip (· + ·) x.c d
  ⟨a,rot (zip (· ^^^ ·) x.b c) rb,c,d⟩

def transpose (x : State) : State :=
  ⟨⟨x.a.a,x.b.a,x.c.a,x.d.a⟩,⟨x.a.b,x.b.b,x.c.b,x.d.b⟩,
   ⟨x.a.c,x.b.c,x.c.c,x.d.c⟩,⟨x.a.d,x.b.d,x.c.d,x.d.d⟩⟩

def columns (x : State) (m n : Row) : State :=
  let c := transpose x
  transpose ⟨mix c.a m.a n.a,mix c.b m.b n.b,mix c.c m.c n.c,mix c.d m.d n.d⟩

theorem column_mix (x : State) (m n : Row) :
    quarter (quarter x 32 24 m) 16 63 n = columns x m n := by rfl

def left (x : Row) : Row := ⟨x.b,x.c,x.d,x.a⟩
def half (x : Row) : Row := ⟨x.c,x.d,x.a,x.b⟩
def right (x : Row) : Row := ⟨x.d,x.a,x.b,x.c⟩
def shuffle (x : State) : State := ⟨x.a,left x.b,half x.c,right x.d⟩
def unshuffle (x : State) : State := ⟨x.a,right x.b,half x.c,left x.d⟩

theorem inverse (x : State) : unshuffle (shuffle x) = x ∧ shuffle (unshuffle x) = x :=
  ⟨rfl,rfl⟩

def diagonals (x : State) (m n : Row) : State :=
  let r := mix ⟨x.a.a,x.b.b,x.c.c,x.d.d⟩ m.a n.a
  let s := mix ⟨x.a.b,x.b.c,x.c.d,x.d.a⟩ m.b n.b
  let t := mix ⟨x.a.c,x.b.d,x.c.a,x.d.b⟩ m.c n.c
  let u := mix ⟨x.a.d,x.b.a,x.c.b,x.d.c⟩ m.d n.d
  ⟨⟨r.a,s.a,t.a,u.a⟩,⟨u.b,r.b,s.b,t.b⟩,⟨t.c,u.c,r.c,s.c⟩,⟨s.d,t.d,u.d,r.d⟩⟩

theorem diagonal_mix (x : State) (m n : Row) :
    unshuffle (quarter (quarter (shuffle x) 32 24 m) 16 63 n) = diagonals x m n := by rfl

def word (bs : Bytes) (j : Nat) : UInt64 :=
  ((bs.drop (8*j)).take 8).foldr (fun b acc => b.toUInt64 ||| (acc <<< 8)) 0

def gather (bs : Bytes) (s : List Nat) (j : Nat) : Row :=
  let msg := fun i => word bs (s[i]?.getD 0)
  ⟨msg j,msg (j+2),msg (j+4),msg (j+6)⟩

def round (bs : Bytes) (x : State) (s : List Nat) : State :=
  let g := gather bs s
  let y := quarter (quarter x 32 24 (g 0)) 16 63 (g 1)
  unshuffle (quarter (quarter (shuffle y) 32 24 (g 8)) 16 63 (g 9))

def sequential (bs : Bytes) (x : State) (s : List Nat) : State :=
  let g := gather bs s
  diagonals (columns x (g 0) (g 1)) (g 8) (g 9)

theorem round_eq (bs : Bytes) (x : State) (s : List Nat) :
    round bs x s = sequential bs x s := by
  unfold round sequential
  dsimp only
  rw [diagonal_mix,column_mix]

def beginBlock (h : Digest) (counter : UInt64) (last : Bool) : State :=
  ⟨h.1,h.2,iv0,zip (· ^^^ ·) iv1 ⟨counter,0,if last then ~~~0 else 0,0⟩⟩

def finish (h : Digest) (v : State) : Digest :=
  (zip (· ^^^ ·) h.1 (zip (· ^^^ ·) v.a v.c),zip (· ^^^ ·) h.2 (zip (· ^^^ ·) v.b v.d))

def compress (h : Digest) (bs : Bytes) (counter : UInt64) (last : Bool) : Digest :=
  finish h (sigma.foldl (round bs) (beginBlock h counter last))

theorem compress_eq (h : Digest) (bs : Bytes) (counter : UInt64) (last : Bool) :
    compress h bs counter last =
      finish h (sigma.foldl (sequential bs) (beginBlock h counter last)) := by
  have same : round bs = sequential bs := funext fun x => funext (round_eq bs x)
  rw [compress,same]

def initial (n : UInt64) (personal : Bytes) : Digest :=
  (zip (· ^^^ ·) iv0 ⟨0x01010000 ^^^ n,0,0,0⟩,
    zip (· ^^^ ·) iv1 ⟨0,0,word personal 0,word personal 1⟩)

def byte (h : Digest) (i : Nat) : UInt8 :=
  let w := [h.1.a,h.1.b,h.1.c,h.1.d,h.2.a,h.2.b,h.2.c,h.2.d][i/8]?.getD 0
  (w >>> ((i%8)*8).toUInt64).toUInt8

def output (h : Digest) : SourceAdmission.Hash := Vector.ofFn fun i => byte h i.val

/-- The single-key controller preimage occupies 36 bytes. Rust uses
Blake2bMac<U48> with no key, no salt and a 16-byte account domain. -/
def controller (personal key : Bytes) : Vector UInt8 48 :=
  let block := [4,0,1,32] ++ key ++ List.replicate 92 0
  let h := compress (initial 48 personal) block 36 true
  Vector.ofFn fun i => byte h i.val

theorem controller_width (key : Bytes) (size : key.length = 32) :
    ([4,0,1,32] ++ key ++ List.replicate 92 0).length = 128 := by simp [size]

end Fastpq.Security.BlakeCore
