import Kotodama.NativeGas

/-!
# Oracle formula-18 quote records

The Rust comparison checks the syscall number, maximum base, document register and
rate for each admitted row. The theorem concerns successful TLV inspection, including
the zero pointer branch. It assumes the register lengths, canonical metadata size,
branch and instructions retained by the host. It does not model ledger settlement.
-/

namespace Kotodama.NativeQueue

open NativeGas

/-- The five shapes distinguish decoding work from retained instruction charges. -/
inductive Shape where
  | fixed (base : Nat)
  | document (base register : Nat)
  | metadata
  | toggle
  | mintNft

/-- Numeric syscall order in the candidate ABI. Replayed against the compiled registry. -/
def rows : List (Nat × Shape) := [
  -- Domain, account, peer, signatory and metadata operations.
  (0x10, .fixed 200), (0x11, .fixed 32918), (0x12, .fixed 200),
  (0x13, .fixed 32968), (0x14, .fixed 32918),
  (0x15, .document 220 10), (0x16, .document 150 10),
  (0x17, .document 32896 11), (0x18, .document 32896 11),
  (0x19, .fixed 32896), (0x1A, .metadata),
  -- Assets and NFTs. Batch apply uses a different reservation rule.
  (0x20, .fixed 200), (0x21, .fixed 150), (0x22, .fixed 150),
  (0x23, .fixed 150), (0x24, .fixed 180), (0x25, .mintNft),
  (0x26, .fixed 180), (0x27, .metadata), (0x28, .fixed 150), (0x2C, .fixed 180),
  -- Roles and permissions.
  (0x30, .document 200 11), (0x31, .fixed 150), (0x32, .fixed 96), (0x33, .fixed 96),
  (0x34, .document 96 11), (0x35, .document 96 11), (0x36, .fixed 96), (0x37, .fixed 96),
  -- Triggers and contract publication.
  (0x40, .document 250 10), (0x41, .fixed 150), (0x42, .toggle),
  (0x43, .document 128 10), (0x44, .document 128 10), (0x45, .document 320 10),
  (0x46, .document 128 10), (0x47, .document 128 10),
  -- Escrow.
  (0xB8, .document 128 13), (0xB9, .fixed 128), (0xBA, .fixed 128),
  (0xBB, .fixed 128), (0xBC, .fixed 128), (0xBD, .document 128 11),
  (0xBE, .document 128 13),
  -- Lock drawdown, cancellation, expiry, linked FI and waterfall operations.
  (0x10221, .fixed 128), (0x10222, .fixed 128), (0x10223, .fixed 128),
  (0x10225, .fixed 128), (0x10226, .fixed 128), (0x10227, .fixed 128), (0x10228, .fixed 128)
]

/-- The two components of the compiled native price record. -/
structure Row where
  price : Nat
  document : Option (Nat × Nat)

/-- The second pair names the input register and its per-payload-byte reserve. -/
def record : Shape → Row
  | .fixed base => ⟨min ceiling base, none⟩
  | .document base reg => ⟨min ceiling base, some (reg, 64)⟩
  | .metadata => ⟨64, some (12, 1)⟩
  | .toggle => ⟨69, none⟩
  | .mintNft => ⟨380, none⟩

/-- A missing document contributes zero bytes. The metadata premises are used
only on metadata calls. The flag selects enablement or a transfer after mint. -/
structure Input where
  size : Nat → Nat
  stored : Nat
  encoded : stored ≤ size 12
  fits : size 12 < 2^32
  flag : Bool

/-- The quote from the selected record after the document lookup has succeeded. -/
def prepared (r : Row) (x : Input) : Nat :=
  let extra := match r.document with
    | none => 0
    | some (reg, rate) => min ceiling (rate * x.size reg)
  min ceiling (r.price + extra)

/-- Select the instruction queue charged on a successful host reply. -/
def call (x : Input) : Shape → Call
  | .fixed base => .flat (min ceiling base) 0 (Nat.min_le_left ..)
  | .document base reg => .flat (min ceiling base) (x.size reg) (Nat.min_le_left ..)
  | .metadata => .metadata x.stored (x.size 12) x.encoded x.fits
  | .toggle => .toggle x.flag
  | .mintNft => .mintNft x.flag

theorem quote_eq (kind : Shape) (x : Input) :
    prepared (record kind) x = quote (call x kind) := by
  cases kind with
  | fixed base => simp [prepared, record, call, quote, withDocument]
  | document | metadata => rfl
  | toggle | mintNft => rfl

/-- A successful charge cannot exceed the prepared quote. After SCALL, a
short reservation leaves the balance unchanged. When funded, only the price
of the actual queue is retained, even for aliased document registers. -/
theorem exact_debit (kind : Shape) (x : Input) (limit available : Nat)
    (inside : available ≤ limit) (valid : limit ≤ ceiling) :
    let q := prepared (record kind) x
    let debit := (prices (call x kind)).sum
    debit ≤ q ∧ q ≤ ceiling ∧
      settle limit available q debit true =
        if available < q then ⟨available, .trap⟩ else ⟨available - debit, .success⟩ := by
  dsimp only
  rw [quote_eq]
  refine ⟨(covers _).1, (covers _).2, ?_⟩
  split
  · exact insufficient_reserve (by assumption) true
  · exact native_exact _ inside valid (by omega)

private def exampleInput (flag : Bool) : Input :=
  ⟨fun r => if r == 12 then 37 else r, 19, by decide, by decide, flag⟩

/-- Concrete documents distinguish all register choices and both conditional queues. -/
theorem checked :
    rows.length = 51 ∧ (rows.map Prod.fst).Nodup ∧
    prepared (record (.document 128 13)) (exampleInput false) = 960 ∧
    prepared (record .metadata) (exampleInput false) = 101 ∧
    prices (call (exampleInput true) .metadata) = [83] ∧
    prices (call (exampleInput true) .toggle) = [68] ∧
    prices (call (exampleInput false) .toggle) = [69] ∧
    prices (call (exampleInput true) .mintNft) = [200, 180] ∧
    prices (call (exampleInput false) .mintNft) = [200] ∧
    prepared (record .mintNft) (exampleInput false) = 380 := by
  decide

end Kotodama.NativeQueue
