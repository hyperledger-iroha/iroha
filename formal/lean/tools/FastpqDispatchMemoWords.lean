/-! The hot entrypoint memo path in the pinned arm64 development objects.
Each PC is relative to its own object member. All three BL instructions
have external relocations. The atomic provider is the monomorphization
in the k256 archive. Order 2 selects LDAPR on this target. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn memoized_entrypoint_hash(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
namespace Fastpq.Security.DispatchMemoWords

def memoForwardPC : Nat := 0x8889968
def memoForward : List Nat :=
  [0xa9bf7bfd, 0x910003fd, 0xaa0003e1, 0xaa0103e0, 0x91076000, 0x94000000,
   0xa8c17bfd, 0xd65f03c0]

def memoStartPC : Nat := 0x25e318
def memoStart : List Nat :=
  [0xa9be6ffc, 0xa9017bfd, 0x910043fd, 0xd10983ff, 0xd10303a9, 0xf90017e9,
   0xf9001be8, 0xf9001fe0, 0xf90023e1, 0x3818f3bf, 0x52800028, 0x3818f3a8,
   0x94000000, 0xf90027e0, 0x14000001, 0xf94027e8, 0xf1000108, 0x9a9f07e8,
   0x37000048, 0x1400000e, 0xf9401be9, 0xf94027e8, 0x3dc00100, 0x3d8017e0,
   0x3dc00500, 0x3d801be0, 0x3dc017e0, 0x3c801120, 0x3dc01be0, 0x3c811120,
   0x52801fe8, 0x39000128, 0x14000006]

def memoJoinPC : Nat := 0x25e3b0
def memoJoin : List Nat :=
  [0x3858f3a8, 0x37000808, 0x1400003a]

def memoReturnPC : Nat := 0x25e4a0
def memoReturn : List Nat :=
  [0x910983ff, 0xa9417bfd, 0xa8c26ffc, 0xd65f03c0]

def memoBackPC : Nat := 0x25e4b4
def memoBack : List Nat :=
  [0x17fffffb]

def onceGetPC : Nat := 0x79a43c
def onceGet : List Nat :=
  [0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90003e0, 0x91008000, 0x52800041,
   0x94000000, 0xb4000080, 0x14000001, 0xf90007ff, 0x14000004, 0xf94003e8,
   0xf90007e8, 0x14000001, 0xf94007e0, 0xa9417bfd, 0x910083ff, 0xd65f03c0]

def atomicStartPC : Nat := 0x0
def atomicStart : List Nat :=
  [0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e0, 0xaa0103e8, 0x92401d08,
   0xf9000be8, 0xb40001e8, 0x14000001, 0xf9400be8, 0xf1000508, 0x540001e0,
   0x14000001, 0xf9400be8, 0xf1000908, 0x54000240]

def atomicReadPC : Nat := 0x84
def atomicRead : List Nat :=
  [0xf94007e8, 0xf8bfc108, 0xf81f83a8, 0x1400000c]

def atomicReturnPC : Nat := 0xc0
def atomicReturn : List Nat :=
  [0xf85f83a0, 0xa9427bfd, 0x9100c3ff, 0xd65f03c0]

end Fastpq.Security.DispatchMemoWords
