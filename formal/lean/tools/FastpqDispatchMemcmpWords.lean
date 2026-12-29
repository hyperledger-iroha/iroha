/-! The arm64e _platform_memcmp entry in libsystem_platform.dylib.
The three HashOf comparisons pass 32 in X2. These 35 words include
both returns for that length. The short-input branch at index 1 targets
the next word outside this interval. The vector literal immediately
before the entry gives the byte indices in increasing address order.
All offsets are relative to the loaded Mach-O header. -/

-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
namespace Fastpq.Security.DispatchMemcmpWords

def textStart : Nat := 0x920
def textEnd : Nat := 0x86c8
def offset : Nat := 0x1170

def literal : List Nat :=
  [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]

def code : List Nat :=
  [0xf1004042, 0x54000443, 0x54000200, 0x8b020004, 0x8b020025, 0xd503201f,
   0xd503201f, 0xd503201f, 0x3cc10400, 0x3cc10421, 0x6e218c01, 0x6e31a820,
   0x1e260003, 0x340001a3, 0xf1004042, 0x54ffff28, 0xaa0403e0, 0xaa0503e1,
   0x3cc10400, 0x3cc10421, 0x6e218c01, 0x6e31a820, 0x1e260003, 0x34000063,
   0xca000000, 0xd65f03c0, 0x9cfffc40, 0x4ea01c21, 0x6e31a821, 0x1e260023,
   0xd1004063, 0x38636800, 0x38636821, 0xcb010000, 0xd65f03c0]

end Fastpq.Security.DispatchMemcmpWords
