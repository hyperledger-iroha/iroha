import FastpqDispatchOriginWords

/-! Core arm64 instructions for the lifecycle guards and the ordinary
instruction slice. The batch arm and the hash routine are outside the
retained windows. PCs are byte offsets in the Core text section. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn lifecycle_enabled(
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn execution_callback_active(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn instructions(
namespace Fastpq.Security.DispatchGuardWords

def entryHashPC : Nat := 0x88898f0

def enableLoadPC : Nat := 0x66f1a90
def enableLoad : List Nat :=
  [0xf9402fe0, 0xf950b408, 0xf90033e8, 0x92400908, 0xb4000048, 0x14000006,
   0xf94033e8, 0xf1000108, 0x1a9f17e8, 0x36000108, 0x1400000c]

def enableCallPC : Nat := 0x66f1ad4
def enableCall : List Nat := [0xf94033e8, 0x91130100, 0x94000000]

def activeCallPC : Nat := 0x66f1b18
def activeCall : List Nat := [0xf9402fe0, 0x94000000]

def bodyLoadPC : Nat := 0x66f1b28
def bodyLoad : List Nat :=
  [0xf9401fe0, 0x94000000, 0xf9000fe0, 0xf940000a, 0xd2f00008, 0x8b080148,
   0xd2f0000b, 0x52800069, 0xeb0b014a, 0x9a892108, 0xf90013e8, 0xb4000108,
   0x14000001, 0xf94013e8, 0xf1001108, 0x54000160, 0x14000001, 0xf9003fff,
   0x14000010, 0xf9400fe8, 0x91002100, 0x94000000, 0xf94027e2, 0x94000000,
   0xf9003fe0, 0x14000009]

def slotCheckPC : Nat := 0x66f1bb0
def slotCheck : List Nat :=
  [0xf9401fe0, 0x910217e8, 0x94000000, 0xf94023e1, 0xf9403fe0, 0x94000000]

def indexCheckPC : Nat := 0x66f1cc8
def indexCheck : List Nat := [0xf9402fe8, 0x91050100, 0x94000000]

def enablePC : Nat := 0x74c6810
def enable : List Nat :=
  [0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90003e0, 0x94000000, 0x370000e0,
   0x14000001, 0xf94003e8, 0x91096500, 0x94000000, 0x381ff3a0, 0x14000004,
   0x52800028, 0x381ff3a8, 0x14000001, 0x385ff3a8, 0x12000100, 0xa9417bfd,
   0x910083ff, 0xd65f03c0]

def journalSomePC : Nat := 0x6444aa4
def journalSome : List Nat :=
  [0xf9400008, 0xf1000908, 0x9a9f07e8, 0xf1000508, 0x1a9f17e0, 0xd65f03c0]

def activePC : Nat := 0x7003314
def active : List Nat :=
  [0x5284c788, 0x78686808, 0x53003d08, 0x71000108, 0x1a9f07e0, 0xd65f03c0]

def instructionsPC : Nat := 0x8889428
def instructions : List Nat :=
  [0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0]

def payloadBodyPC : Nat := 0x835fac4
def payloadBody : List Nat := [0x91028000, 0xd65f03c0]

def ptrSomePC : Nat := 0x2ea1d8
def ptrSome : List Nat :=
  [0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e1, 0xf9000be0, 0xf9400be8,
   0xf1000108, 0x9a9f07e8, 0x37000048, 0x14000006, 0xf94007e0, 0xf9400be1,
   0x94000000, 0x381ff3a0, 0x14000003, 0x381ff3bf, 0x14000001, 0x385ff3a8,
   0x12000100, 0xa9427bfd, 0x9100c3ff, 0xd65f03c0]

def ptrEqPC : Nat := 0x5d993a0
def ptrEq : List Nat := [0xeb000028, 0x1a9f17e0, 0xd65f03c0]

end Fastpq.Security.DispatchGuardWords
