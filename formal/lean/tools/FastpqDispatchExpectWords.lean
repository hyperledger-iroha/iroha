import FastpqDispatchDigestWords

/-! Normal return from the transaction identity memo. The two Result
windows cover slots 0–13 and 28–36 of expect. The message and caller
addresses at slots 9–10 and 13–14 of expectEntry remain unrelocated.
Neither address is dereferenced on the successful path. BL words are
placeholders in these Mach-O members. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn expect_entrypoint_hash(&self) -> HashOf<TransactionEntrypoint> {
-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> From<HashOf<T>> for Hash
namespace Fastpq.Security.DispatchExpectWords

def entryHashPC : Nat := 0x88898f0
def entryHash : List Nat :=
  [0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0]

def txHashPC : Nat := 0x8889988
def txHash : List Nat :=
  [0xd10203ff, 0xa9077bfd, 0x9101c3fd, 0xf90003e8, 0x910043e8, 0x94000000,
   0x3dc007e0, 0xd10083a0, 0x3c9e03a0, 0x3dc00be0, 0x3c9f03a0, 0x9100c3e8,
   0xf90007e8, 0x94000000, 0xf94003e8, 0xf94007e0, 0x94000000, 0xa9477bfd,
   0x910203ff, 0xd65f03c0]

def expectEntryPC : Nat := 0x888991c
def expectEntry : List Nat :=
  [0xd10203ff, 0xa9077bfd, 0x9101c3fd, 0xf90003e8, 0x910043e8, 0xf90007e8,
   0x94000000, 0xf94003e8, 0xf94007e0, 0x90000001, 0x91000021, 0x52800649,
   0xaa0903e2, 0x90000003, 0x91000063, 0x94000000, 0xa9477bfd, 0x910203ff,
   0xd65f03c0]

def asTxPC : Nat := 0x34c164
def asTx : List Nat :=
  [0x3dc00000, 0x3d800100, 0x3dc00400, 0x3d800500, 0xd65f03c0]

def expectTestPC : Nat := 0x278640
def expectTest : List Nat :=
  [0xd102c3ff, 0xa90a7bfd, 0x910283fd, 0xf90007e8, 0xf9000be0, 0xf9000fe1,
   0xf90013e2, 0xf90017e3, 0x39400008, 0x53001d08, 0x7103fd08, 0x9a9f07e8,
   0x37000048, 0x1400000f]

def expectReturnPC : Nat := 0x2786b0
def expectReturn : List Nat :=
  [0xf94007e8, 0xf9400be9, 0x3cc01120, 0x3d800100, 0x3cc11120, 0x3d800500,
   0xa94a7bfd, 0x9102c3ff, 0xd65f03c0]

end Fastpq.Security.DispatchExpectWords
