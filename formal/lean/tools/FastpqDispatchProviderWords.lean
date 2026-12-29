/-! Complete provider routines selected by exact Rust symbols in four
arm64 Mach-O members. PCs are local to each member. The slice wrapper's
BL is a relocation to the slice index implementation in the same object. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_primitives/src/const_vec.rs::fn deref(
namespace Fastpq.Security.DispatchProviderWords

def constDerefPC : Nat := 0x482638
def constDeref : List Nat :=
  [0xaa0003e8, 0xf9400100, 0xf9400501, 0xd65f03c0]

def sliceGetPC : Nat := 0x2558
def sliceGet : List Nat :=
  [0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90003e0, 0xaa0103e0, 0xf94003e1,
   0xf90007e0, 0xaa0203e0, 0xf94007e2, 0x94000000, 0xa9417bfd, 0x910083ff,
   0xd65f03c0]

def sliceIndexPC : Nat := 0x5e7f7c
def sliceIndex : List Nat :=
  [0xd10083ff, 0xf90007e0, 0xf9000be1, 0xeb020008, 0x54000083, 0x14000001,
   0xf9000fff, 0x14000006, 0xf9400be8, 0xf94007e9, 0x8b091108, 0xf9000fe8,
   0x14000001, 0xf9400fe0, 0x910083ff, 0xd65f03c0]

def indexNonePC : Nat := 0x380
def indexNone : List Nat :=
  [0xf9400008, 0xf1000508, 0x1a9f07e0, 0xd65f03c0]

def sealSomePC : Nat := 0xbfc
def sealSome : List Nat :=
  [0x39400008, 0x53001d08, 0x71000908, 0x9a9f07e8, 0xf1000508, 0x1a9f17e0,
   0xd65f03c0]

end Fastpq.Security.DispatchProviderWords
