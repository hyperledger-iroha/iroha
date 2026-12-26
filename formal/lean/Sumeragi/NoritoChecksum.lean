/-! CRC-64/XZ on the uncompressed Norito payload, as specified in norito.md.
The reflected ECMA polynomial, initial register and final xor are fixed. -/
namespace Sumeragi.NoritoChecksum

private def bit (r : UInt64) :=
  (r >>> 1) ^^^ (if r &&& 1 == 0 then 0 else 0xC96C5795D7870F42)

private def byte (r : UInt64) (b : UInt8) : UInt64 :=
  let x := r ^^^ b.toUInt64
  bit (bit (bit (bit (bit (bit (bit (bit x)))))))

/-- The wire header stores this result in little-endian order. -/
def crc64 (payload : List UInt8) : UInt64 := ~~~(payload.foldl byte (~~~0))

example : crc64 [] = 0 := by decide +kernel
example : crc64 "123456789".toUTF8.data.toList = 0x995DC9BBDF1939FA := by decide +kernel

end Sumeragi.NoritoChecksum
