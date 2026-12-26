import Sumeragi.AppliedNotice

/-! Generated from the reducer MIR. The CompactShape geometry below is the
specified external codec_shape, chunk_count and encoded_bytes interface on
the 64-bit target. Box dereferences take their well-formed normal edges. -/
namespace Sumeragi.CompiledValidateHeight

structure Chain where
  blockTime : UInt64
  retry : UInt64
  execution : UInt64
  applyTime : UInt64
  maxBlock : UInt32
  epochLength : UInt64
  deriving DecidableEq, Repr

structure Layout where
  row : UInt32
  data : UInt16
  parity : UInt16
  payload : UInt64
  chunks : UInt32
  deriving DecidableEq, Repr

structure Fields where
  layout : Layout
  chain : Chain
  deriving DecidableEq, Repr

inductive Error where
  | blockTime | zeroRetry | transport | layout | payload
  deriving DecidableEq, Repr

structure Shape where
  chunks : Nat
  encoded : Nat
  deriving Repr

abbrev within (range : Nat × Nat) (n : Nat) := range.1 ≤ n ∧ n ≤ range.2

/-- External compact RS16 geometry, in bytes, on the 64-bit emitter target.
These are mathematical products with the constructor's checked-size boundary. -/
def codecShape (l : Layout) (payload : Nat) : Except Error Shape := Id.run do
  let k := l.data.toNat
  let m := l.parity.toNat
  let row := l.row.toNat
  let width := k + m
  let cap := k * row
  if payload = 0 || payload ≥ 2^64 || k = 0 || m = 0 || width ≥ 2^16 ||
      row < 2 || row % 2 != 0 || cap ≥ 2^64 then return .error .layout
  let full := (payload - 1) / cap
  let tail := 2 * (1 + (payload - full * cap - 1) / (2*k))
  let chunks := (full + 1) * width
  let encoded := (full * row + tail) * width
  if max (max chunks encoded) (k * (m + 3)) ≥ 2^64 then return .error .layout
  return .ok ⟨chunks,encoded⟩

def minimumFrame (size : Nat) : Nat := (size + 11940244)

def layout (l : Layout) : Except Error Unit :=
  if (within (2, 262144) l.row.toNat) then
    if (l.row.toNat % 2 = 0) then
      if (within (1, 16) l.data.toNat) then
        if (within (1, 16) l.parity.toNat) then
          if (within (1, 16777216) l.payload.toNat) then
            if (within (1, 1024) l.chunks.toNat) then
              match (codecShape l l.payload.toNat) with
              | .ok shape =>
                if (shape.chunks > l.chunks.toNat) then
                  .error .layout
                else
                  if (shape.encoded > 33554432) then
                    .error .layout
                  else
                    .ok ()
              | .error err =>
                .error err
            else
              .error .layout
          else
            .error .layout
        else
          .error .layout
      else
        .error .layout
    else
      .error .layout
  else
    .error .layout

def chain (c : Chain) (budget : Nat) : Except Error Unit :=
  if (c.blockTime.toNat > c.retry.toNat) then
    .error .blockTime
  else
    if (c.retry.toNat = 0) then
      .error .zeroRetry
    else
      if (c.maxBlock.toNat + 5970122 ≥ 2^32) then
        .error .transport
      else
        if ((minimumFrame c.maxBlock.toNat) > budget) then
          .error .transport
        else
          .ok ()

def parts (l : Layout) (c : Chain) (budget : Nat) : Except Error Unit :=
  match (chain c budget) with
  | .ok _ =>
    match (layout l) with
    | .ok _ =>
      if (c.maxBlock.toNat > l.payload.toNat) then
        .error .payload
      else
        .ok ()
    | .error err =>
      .error err
  | .error err =>
    .error err

def run (h : Fields) (budget : UInt64) : Except Error Unit :=
  (parts h.layout h.chain budget.toNat)

def word (n : Nat) : Nat → UInt64
  | 0 => UInt64.ofNat n
  | i+1 => word (n / 2^64) i

/-- Fields represented by the two model identities on the projected node. -/
def fields (c : AppliedNotice.Config) : Fields :=
  let p := word c.params
  let l := word c.epoch.layout
  ⟨⟨(l 0).toUInt32,(l 1).toUInt16,(l 2).toUInt16,l 3,(l 4).toUInt32⟩,
    ⟨p 0,p 1,p 2,p 3,(p 4).toUInt32,p 5⟩⟩

def validateHeight (c : AppliedNotice.Config) (budget : UInt64) : Bool :=
  (run (fields c) budget).isOk

def valid (c : AppliedNotice.Config) : Bool := validateHeight c (2^64-1)

end Sumeragi.CompiledValidateHeight
