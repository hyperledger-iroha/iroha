import FastpqDispatchCapture

/-! Core arm64 windows for constructing, reading and restoring lifecycle origins.
Each PC is the offset of its first instruction in the object text. The guard
windows begin after the preceding predicate call. The misaligned and null
pointer panic handlers lie outside these windows. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn derived_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_policy<
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn lifecycle_origin(
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn set_lifecycle_origin(
namespace Fastpq.Security.DispatchOriginWords

def originEntryPC : Nat := 0x66f1a58
def originEntry : List Nat :=
  [0xd106c3ff, 0xa9196ffc, 0xa91a7bfd, 0x910683fd, 0xd102e7a9, 0xf90017e9,
   0xf9001be8, 0xf9002fe0, 0xf9001fe1, 0xf90023e2, 0xf90027e3, 0xb90057e4,
   0x9101b3e8, 0x94000000]

def originEnabledPC : Nat := 0x66f1ae0
def originEnabled : List Nat := [0x37000160, 0x14000004]

def originFallbackPC : Nat := 0x66f1af4
def originFallback : List Nat :=
  [0xf9401be9, 0xf846c3e8, 0xf9000128, 0xb94077e8, 0xb9000928, 0x14000086]

def originBodyPC : Nat := 0x66f1b0c
def originBody : List Nat := [0xb94057e8, 0x37000048, 0x17fffff8]

def originCallbackPC : Nat := 0x66f1b20
def originCallback : List Nat := [0x3707fea0, 0x14000001]

def originPointerPC : Nat := 0x66f1bc8
def originPointer : List Nat := [0x37000100, 0x14000001]

def originRejectedPC : Nat := 0x66f1bd0
def originRejected : List Nat :=
  [0xf9401be9, 0xf846c3e8, 0xf9000128, 0xb94077e8, 0xb9000928, 0x1400004f]

def originEntryHashPC : Nat := 0x66f1c14
def originEntryHash : List Nat := [0x3707fde0, 0x14000001]

def originCallHashPC : Nat := 0x66f1c74
def originCallHash : List Nat := [0x3707fae0, 0x14000001]

def originTxHashPC : Nat := 0x66f1cc0
def originTxHash : List Nat := [0x3707f880, 0x14000001]

def originSelectPC : Nat := 0x66f1cd4
def originSelect : List Nat :=
  [0x3707f7e0, 0x14000001, 0xf94027e0, 0x94000000, 0xf94017ea, 0xf9401be8,
   0xf8089140, 0xf8489149, 0xf8061149, 0xf8461149, 0xf8091149, 0xf8491140,
   0xf846c3e9, 0xd10083a1, 0xf8099149, 0xb94077e9, 0xb81e83a9, 0x94000000,
   0x14000001, 0xa95a7bfd, 0xa9596ffc, 0x9106c3ff, 0xd65f03c0]

def tryIndexPC : Nat := 0x943d55c
def tryIndex : List Nat :=
  [0xd10043ff, 0xf90003e0, 0x12800008, 0xeb080008, 0x540000c8, 0x14000001,
   0xf94003e8, 0xb9000fe8, 0x390023ff, 0x14000006, 0x52800048, 0x390027e8,
   0x52800028, 0x390023e8, 0x14000001, 0xf94007e0, 0x910043ff, 0xd65f03c0]

def mapOrPC : Nat := 0x7b3a88
def mapOr : List Nat :=
  [0xd10103ff, 0xa9037bfd, 0x9100c3fd, 0xf90007e8, 0xf9000be1, 0xf81f03a0,
   0xf85f03a8, 0xf9000fe8, 0x52800028, 0x381ff3a8, 0x394063e8, 0x37000048,
   0x14000009, 0xf94007e9, 0xf9400be8, 0x381ff3bf, 0xf940010a, 0xf900012a,
   0xb9400908, 0xb9000928, 0x14000006, 0xf94007e8, 0xb9401fe0, 0x94000000,
   0x14000001, 0x14000001, 0x394063e8, 0x37000048, 0x14000002, 0x14000001,
   0xa9437bfd, 0x910103ff, 0xd65f03c0]

def makeDirectPC : Nat := 0x5d99394
def makeDirect : List Nat := [0xb9000500, 0x3900011f, 0xd65f03c0]

def derivedEntryPC : Nat := 0x66f1d30
def derivedEntry : List Nat :=
  [0xd10103ff, 0xa9037bfd, 0x9100c3fd, 0xf90007e8, 0xf950b408, 0xf9000be8,
   0x92400908, 0xb4000048, 0x14000006, 0xf9400be8, 0xf1000108, 0x1a9f17e8,
   0x36000108, 0x14000011]

def derivedReadPC : Nat := 0x66f1d80
def derivedRead : List Nat :=
  [0xf9400be8, 0x91130100, 0xd10033a8, 0x94000000, 0x385f43a8, 0x53001d08,
   0x7103fd08, 0x9a9f07e8, 0x370000a8, 0x1400000d]

def derivedFinishPC : Nat := 0x66f1db4
def derivedFinish : List Nat :=
  [0x385f43a8, 0xf90003e8, 0xb40000e8, 0x14000001, 0xf94003e8, 0xf1000508,
   0x540000a0, 0x14000001, 0x14000008, 0xb81ec3bf, 0x1400000b, 0xb85f83a9,
   0xb85fc3a8, 0xb81ec3a9, 0xb81f03a8, 0x14000006, 0xb85f83a8, 0xb81f03a8,
   0x52800028, 0xb81ec3a8, 0x14000001, 0xf94007e9, 0xb85ec3aa, 0xb85f03a8,
   0xb900052a, 0xb9000928, 0x52800028, 0x39000128, 0xa9437bfd, 0x910103ff,
   0xd65f03c0]

def getterPC : Nat := 0x74c66dc
def getter : List Nat :=
  [0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90007e8, 0x94000000, 0xf94007e8,
   0x94000000, 0xa9417bfd, 0x910083ff, 0xd65f03c0]

def asRefPC : Nat := 0x6444a50
def asRef : List Nat :=
  [0xd10043ff, 0xf90003e0, 0xf9400008, 0xf1000908, 0x9a9f07e8, 0x37000048,
   0x14000004, 0xf94003e8, 0xf90007e8, 0x14000003, 0xf90007ff, 0x14000001,
   0xf94007e0, 0x910043ff, 0xd65f03c0]

def mapOriginPC : Nat := 0x38d4c4
def mapOrigin : List Nat :=
  [0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90003e8, 0xf90007e0, 0xf94007e8,
   0xf1000108, 0x9a9f07e8, 0x37000048, 0x1400000a, 0xf94007e0, 0xd10033a8,
   0x94000000, 0xf94003e9, 0xf85f43a8, 0xf9000128, 0xb85fc3a8, 0xb9000928,
   0x14000005, 0xf94003e9, 0x52801fe8, 0x39000128, 0x14000001, 0xa9427bfd,
   0x9100c3ff, 0xd65f03c0]

def originFieldPC : Nat := 0x5edd834
def originField : List Nat :=
  [0xaa0803e9, 0xf940a808, 0xf9000128, 0xb9415808, 0xb9000928, 0xd65f03c0]

def setterPC : Nat := 0x74c6a94
def setter : List Nat :=
  [0xd10043ff, 0xf90003e0, 0xf90007e1, 0xf9400008, 0xf1000908, 0x9a9f07e8,
   0x37000048, 0x14000008, 0xf94003e9, 0xf94007e8, 0xf940010a, 0xf900a92a,
   0xb9400908, 0xb9015928, 0x14000001, 0x910043ff, 0xd65f03c0]

def lifeFetchPC : Nat := 0x9517dc
def lifeFetch : List Nat :=
  [0xf950b408, 0xf90033e8, 0x92400908, 0xb4000048, 0x14000006, 0xf94033e8,
   0xf1000108, 0x1a9f17e8, 0x36000108, 0x1400000c]

def lifeReadPC : Nat := 0x95181c
def lifeRead : List Nat :=
  [0xf94033e8, 0x91130100, 0x910273e8, 0x94000000, 0x14000004]

def lifeSavePC : Nat := 0x951854
def lifeSave : List Nat :=
  [0xf94027e8, 0xf849c3e9, 0xf9004be9, 0xb940a7e9, 0xb9009be9, 0xf950b508,
   0xf9001fe8, 0x92400908, 0xb40001c8, 0x14000012]

def lifeNullPC : Nat := 0x9518ac
def lifeNull : List Nat :=
  [0xf9401fe8, 0xf1000108, 0x1a9f17e8, 0x36000108, 0x14000011]

def lifeInstallPC : Nat := 0x9518d8
def lifeInstall : List Nat :=
  [0xf9402be8, 0xf9401fe9, 0x91130120, 0xf9400109, 0xd10103a1, 0xf81c03a9,
   0xb9400908, 0xb81c83a8, 0x94000000, 0x14000004]

def lifeAfterPC : Nat := 0x951954
def lifeAfter : List Nat :=
  [0x14000001, 0xf94027e8, 0x52800029, 0x381bd3a9, 0x381be3a9, 0xf950b508,
   0xf9000fe8, 0x92400908, 0xb4000048, 0x14000006, 0xf9400fe8, 0xf1000108,
   0x1a9f17e8, 0x36000108, 0x14000010]

def lifeRestorePC : Nat := 0x9519a8
def lifeRestore : List Nat :=
  [0xf9400fe8, 0x91130100, 0xf9404be8, 0xd100c3a1, 0xf81d03a8, 0xb9409be8,
   0xb81d83a8, 0x94000000, 0x1400000e]

def policyEntryPC : Nat := 0x9536cc
def policyEntry : List Nat :=
  [0xd10143ff, 0xa9047bfd, 0x910103fd, 0xf90007e8, 0xf9000be0, 0xb9001fe3,
   0xf90013e4, 0xb81ec3a1, 0xb81f03a2, 0xb85ec3a8, 0xaa0803e0, 0xaa0003e8,
   0x37000048, 0x1400000d, 0xf94013e2, 0xf9400be0, 0xf94007e8]

def policyFieldsPC : Nat := 0x953710
def policyFields : List Nat :=
  [0xb9401fe9, 0xb85f03aa, 0xd10033a1, 0xb81f83aa, 0x381f53a9, 0x52800049,
   0x381f43a9]

end Fastpq.Security.DispatchOriginWords
