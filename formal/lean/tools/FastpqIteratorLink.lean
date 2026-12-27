import FastpqBundleCall
import Fastpq.Security.SymbolNames

/-! The two external Rust calls in the successful compact-bundle loop.
Read the nlists, relocations, indirect indices, literal helpers and lazy
requests from the arm64 capture. The image requests flat lookup. The
resolver supplies its result for a name, including possible failure.
A successful bind writes one lazy pointer and preserves the other. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_axt_transfer_bundle_with
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.IteratorLink
open Link
open Link.RelocationBytes (Records field record obj exe nlist)
open Native.Abi (Relation)
set_option maxRecDepth 32768
set_option maxHeartbeats 7000000

inductive External where
  | next | deref
  deriving DecidableEq, Repr

-- Captured independently by scripts/formal/fastpq_iterator_link.py.
def name : External → String
  | .next => "__RNvXs_NtNtNtCs3bJEMBXHbwl_4core4iter8adapters9enumerateINtB4_9EnumerateINtNtNtBa_5slice4iter4IterINtNtCs8Hh7wWMBHrQ_5alloc3vec3VechEEENtNtNtB8_6traits8iterator8Iterator4nextCs2jGxQmq4UoL_12aho_corasick"
  | .deref => "__RNvXs8_NtCs8Hh7wWMBHrQ_5alloc3vecINtB5_3VechENtNtNtCs3bJEMBXHbwl_4core3ops5deref5Deref5derefCs1BUIRUbcsnM_10num_bigint"

def owner : Relation → String
  | .transfer => "__RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend14compact_bundle31verify_axt_transfer_bundle_withNtNtNtCsFu1BwXrjTO_16iroha_data_model6fastpq14quantity_units19FastpqQuantityUnitsE0B8_"
  | .effect => "__RNCNvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend14compact_bundle16execution_effect6verifys_0B9_"

def oldIndex : External → Nat
  | .next => 29790
  | .deref => 29687

def oldIndexOfOwner : Relation → Nat
  | .transfer => 2932
  | .effect => 2934

def newIndex : External → Nat
  | .next => 22769
  | .deref => 22666

def newIndexOfOwner : Relation → Nat
  | .transfer => 293
  | .effect => 956

def objectRows : Records :=
  [(1504224,[0,0,0,148]),
   (1504768,[0,0,0,148]),
   (1660080,[0,0,0,148]),
   (1660936,[0,0,0,148]),
   (6365448,[96,83,25,0,247,115,0,45]),
   (6365600,[8,80,25,0,94,116,0,45]),
   (6413296,[88,241,22,0,247,115,0,45]),
   (6413440,[56,239,22,0,94,116,0,45]),
   (7355952,[141,172,67,0,14,1,0,0,92,235,22,0,0,0,0,0]),
   (7355984,[131,31,66,0,14,1,0,0,228,73,25,0,0,0,0,0]),
   (7784032,[137,243,0,0,1,0,0,0,0,0,0,0,0,0,0,0]),
   (7785680,[149,89,15,0,1,0,0,0,0,0,0,0,0,0,0,0])]

def imageRows : Records :=
  [(184,[95,95,115,116,117,98,115,0,0,0,0,0,0,0,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,220,141,59,0,0,0,0,0,200,85,0,0,0,0,0,0,220,141,59,0,2,0,0,0,0,0,0,0,0,0,0,0,8,4,0,128,0,0,0,0,12,0,0,0,0,0,0,0]),
   (264,[95,95,115,116,117,98,95,104,101,108,112,101,114,0,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,164,227,59,0,0,0,0,0,224,85,0,0,0,0,0,0,164,227,59,0,2,0,0,0,0,0,0,0,0,0,0,0,0,4,0,128,0,0,0,0,0,0,0,0,0,0,0,0]),
   (744,[25,0,0,0,232,0,0,0,95,95,68,65,84,65,95,67,79,78,83,84,0,0,0,0,0,64,79,0,0,0,0,0,0,0,2,0,0,0,0,0,0,64,79,0,0,0,0,0,0,0,2,0,0,0,0,0,3,0,0,0,3,0,0,0,2,0,0,0,16,0,0,0]),
   (896,[95,95,103,111,116,0,0,0,0,0,0,0,0,0,0,0,95,95,68,65,84,65,95,67,79,78,83,84,0,0,0,0,168,58,81,0,0,0,0,0,152,0,0,0,0,0,0,0,168,58,81,0,3,0,0,0,0,0,0,0,0,0,0,0,6,0,0,0,38,7,0,0,0,0,0,0,0,0,0,0]),
   (976,[25,0,0,0,56,1,0,0,95,95,68,65,84,65,0,0,0,0,0,0,0,0,0,0,0,64,81,0,0,0,0,0,0,192,0,0,0,0,0,0,0,64,81,0,0,0,0,0,0,192,0,0,0,0,0,0,3,0,0,0,3,0,0,0,3,0,0,0,0,0,0,0]),
   (1048,[95,95,108,97,95,115,121,109,98,111,108,95,112,116,114,0,95,95,68,65,84,65,0,0,0,0,0,0,0,0,0,0,0,64,81,0,0,0,0,0,48,57,0,0,0,0,0,0,0,64,81,0,3,0,0,0,0,0,0,0,0,0,0,0,7,0,0,0,57,7,0,0,0,0,0,0,0,0,0,0]),
   (1360,[34,0,0,128,48,0,0,0,0,0,82,0,216,4,0,0,216,4,82,0,16,124,0,0,0,0,0,0,0,0,0,0,232,128,82,0,168,139,3,0,144,12,86,0,192,203,34,0]),
   (1432,[11,0,0,0,80,0,0,0,0,0,0,0,155,19,0,0,155,19,0,0,255,62,0,0,154,82,0,0,167,7,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,200,221,126,0,95,14,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0]),
   (1474200,[176,85,9,148]),
   (1474744,[2,84,9,148]),
   (1630056,[124,189,8,148]),
   (1630912,[128,187,8,148]),
   (3920064,[208,10,0,176,16,78,70,249,0,2,31,214]),
   (3921240,[208,10,0,176,16,214,71,249,0,2,31,214]),
   (3924900,[241,10,0,208,49,194,30,145,240,71,191,169,176,10,0,176,16,86,69,249,0,2,31,214]),
   (3942048,[80,0,0,24,64,239,255,23,110,151,2,0]),
   (3943224,[80,0,0,24,26,238,255,23,39,208,2,0]),
   (5336216,[160,38,60,0,0,0,0,0]),
   (5337000,[56,43,60,0,0,0,0,0]),
   (5576790,[114,152,89,62,64,95,95,82,78,118,88,115,56,95,78,116,67,115,56,72,104,55,119,87,77,66,72,114,81,95,53,97,108,108,111,99,51,118,101,99,73,78,116,66,53,95,51,86,101,99,104,69,78,116,78,116,78,116,67,115,51,98,74,69,77,66,88,72,98,119,108,95,52,99,111,114,101,51,111,112,115,53,100,101,114,101,102,53,68,101,114,101,102,53,100,101,114,101,102,67,115,49,66,85,73,82,85,98,99,115,110,77,95,49,48,110,117,109,95,98,105,103,105,110,116,0,144,0]),
   (5591311,[114,168,95,62,64,95,95,82,78,118,88,115,95,78,116,78,116,78,116,67,115,51,98,74,69,77,66,88,72,98,119,108,95,52,99,111,114,101,52,105,116,101,114,56,97,100,97,112,116,101,114,115,57,101,110,117,109,101,114,97,116,101,73,78,116,66,52,95,57,69,110,117,109,101,114,97,116,101,73,78,116,78,116,78,116,66,97,95,53,115,108,105,99,101,52,105,116,101,114,52,73,116,101,114,73,78,116,78,116,67,115,56,72,104,55,119,87,77,66,72,114,81,95,53,97,108,108,111,99,51,118,101,99,51,86,101,99,104,69,69,69,78,116,78,116,78,116,66,56,95,54,116,114,97,105,116,115,56,105,116,101,114,97,116,111,114,56,73,116,101,114,97,116,111,114,52,110,101,120,116,67,115,50,106,71,120,81,109,113,52,85,111,76,95,49,50,97,104,111,95,99,111,114,97,115,105,99,107,0,144,0]),
   (7949320,[100,189,72,0,14,1,0,0,188,122,22,0,0,0,0,0]),
   (7959928,[186,203,73,0,14,1,0,0,68,217,24,0,0,0,0,0]),
   (8307288,[112,0,71,0,1,0,0,254,0,0,0,0,0,0,0,0]),
   (8308936,[153,56,71,0,1,0,0,254,0,0,0,0,0,0,0,0]),
   (8314296,[123,251,71,0,1,0,0,1,0,0,0,0,0,0,0,0]),
   (8320020,[138,88,0,0]),
   (8320412,[241,88,0,0]),
   (8321632,[64,90,0,0]),
   (8327416,[138,88,0,0]),
   (8327808,[241,88,0,0]),
   (13046467,[100,121,108,100,95,115,116,117,98,95,98,105,110,100,101,114,0])]

def objectNames : SymbolNames.Table :=
  [(7853385,121,0x5f5f524e765873385f4e7443733848683777574d424872515f35616c6c6f6333766563494e7442355f3356656368454e744e744e74437333624a454d42584862776c5f34636f7265336f707335646572656635446572656635646572656643733142554952556263736e4d5f31306e756d5f626967696e7400),
   (8797013,204,0x5f5f524e7658735f4e744e744e74437333624a454d42584862776c5f34636f7265346974657238616461707465727339656e756d6572617465494e7442345f39456e756d6572617465494e744e744e7442615f35736c69636534697465723449746572494e744e7443733848683777574d424872515f35616c6c6f633376656333566563684545454e744e744e7442385f36747261697473386974657261746f72384974657261746f72346e6578744373326a4778516d7134556f4c5f313261686f5f636f72617369636b00),
   (12124483,98,0x5f5f524e434e764e744e744e74437331695a46316b467a34384d5f31336661737470715f70726f766572376261636b656e643134636f6d706163745f62756e646c653136657865637574696f6e5f65666665637436766572696679735f3042395f00),
   (12226125,185,0x5f5f524e43494e764e744e74437331695a46316b467a34384d5f31336661737470715f70726f766572376261636b656e643134636f6d706163745f62756e646c6533317665726966795f6178745f7472616e736665725f62756e646c655f776974684e744e744e744373467531427758726a544f5f313669726f68615f646174615f6d6f64656c3666617374707131347175616e746974795f756e69747331394661737470715175616e74697479556e697473453042385f00)]

def imageNames : SymbolNames.Table :=
  [(12982200,121,0x5f5f524e765873385f4e7443733848683777574d424872515f35616c6c6f6333766563494e7442355f3356656368454e744e744e74437333624a454d42584862776c5f34636f7265336f707335646572656635446572656635646572656643733142554952556263736e4d5f31306e756d5f626967696e7400),
   (12996577,204,0x5f5f524e7658735f4e744e744e74437333624a454d42584862776c5f34636f7265346974657238616461707465727339656e756d6572617465494e7442345f39456e756d6572617465494e744e744e7442615f35736c69636534697465723449746572494e744e7443733848683777574d424872515f35616c6c6f633376656333566563684545454e744e744e7442385f36747261697473386974657261746f72384974657261746f72346e6578744373326a4778516d7134556f4c5f313261686f5f636f72617369636b00),
   (13096108,185,0x5f5f524e43494e764e744e74437331695a46316b467a34384d5f31336661737470715f70726f766572376261636b656e643134636f6d706163745f62756e646c6533317665726966795f6178745f7472616e736665725f62756e646c655f776974684e744e744e744373467531427758726a544f5f313669726f68615f646174615f6d6f64656c3666617374707131347175616e746974795f756e69747331394661737470715175616e74697479556e697473453042385f00),
   (13165314,98,0x5f5f524e434e764e744e744e74437331695a46316b467a34384d5f31336661737470715f70726f766572376261636b656e643134636f6d706163745f62756e646c653136657865637574696f6e5f65666665637436766572696679735f3042395f00)]

def rebaseBytes : List Nat :=
  [17,33,0,128,55,16,84,66,128,18,16,128,3,8,112,16,112,8,112,72,128,34,16,112,
   40,83,69,82,67,82,67,82,67,82,67,82,67,82,67,82,67,82,67,82,67,82,67,82,
   67,82,67,82,67,82,67,83,66,128,32,16,112,96,128,60,16,82,66,128,3,16,112,40,
   83,67,82,67,82,67,83,67,82,67,82,67,83,67,82,67,82,67,83,67,82,67,82,67,
   83,67,82,67,82,67,83,67,82,67,82,67,83,67,82,67,83,67,82,67,83,66,128,22,
   16,112,40,112,24,112,56,128,5,24,112,32,128,117,16,112,8,128,22,16,112,72,82,66,
   128,13,16,112,48,82,65,84,66,128,15,16,84,66,112,16,112,40,84,66,84,66,83,67,
   83,67,84,66,83,48,152,3,83,67,84,66,83,67,83,67,83,67,83,67,83,67,82,66,
   128,21,16,85,66,112,40,84,67,84,67,84,67,85,66,84,71,128,7,16,82,66,84,66,
   128,6,16,112,40,83,67,83,67,83,67,84,66,83,67,84,66,84,66,84,66,128,23,16,
   112,96,128,16,16,112,72,112,16,112,16,85,66,84,67,85,66,84,67,84,67,85,66,112,
   16,85,66,85,66,85,66,85,66,85,66,84,67,84,67,85,66,84,74,84,67,85,66,128,
   4,16,112,40,88,66,112,40,88,66,128,186,2,16,84,66,112,16,84,66,84,66,84,66,
   84,66,84,66,84,66,128,13,16,82,66,128,3,16,112,40,88,66,112,40,87,67,87,67,
   88,66,128,5,16,112,40,82,66,112,40,128,10,24,82,66,112,16,112,112,128,182,2,16,
   112,64,128,47,16,112,80,128,74,16,112,8,112,8,128,133,1,16,112,40,82,66,82,66,
   112,32,112,16,112,56,112,24,112,24,82,66,128,3,24,82,66,128,96,16,84,66,128,124,
   16,84,66,128,210,2,16,82,67,128,60,16,112,48,128,7,16,112,40,112,24,82,66,128,
   233,4,16,82,66,128,207,1,16,112,8,128,33,16,112,8,128,133,1,16,112,8,112,8,
   128,139,1,16,112,40,82,66,128,27,16,82,66,128,46,16,112,8,128,226,4,16,82,66,
   128,231,3,16,112,8,112,40,112,24,128,3,8,83,65,112,16,128,3,8,112,24,128,3,
   8,83,65,112,16,112,8,112,24,128,3,8,83,65,112,16,128,3,8,112,24,128,3,8,
   83,65,112,32,128,3,8,83,65,112,32,128,3,8,83,65,112,16,128,4,8,112,24,128,
   3,8,83,65,112,16,112,24,128,3,8,83,65,112,16,112,8,112,8,112,24,128,3,8,
   83,65,112,32,128,3,8,83,65,112,16,112,8,112,24,128,3,8,83,65,112,16,128,6,
   8,112,24,128,3,8,83,65,112,32,128,3,8,83,65,112,16,128,6,8,112,24,128,3,
   8,83,65,112,16,128,5,8,112,24,128,3,8,83,65,112,32,128,3,8,83,65,112,32,
   128,3,8,83,65,112,16,128,6,8,112,24,128,3,8,83,65,112,32,128,3,8,83,65,
   112,16,128,4,8,112,24,128,3,8,83,65,112,16,128,5,8,112,24,128,3,8,83,65,
   112,32,128,3,8,83,65,112,32,128,3,8,83,65,112,32,128,3,8,83,65,112,32,128,
   3,8,83,65,112,16,112,8,112,24,128,3,8,83,65,112,32,128,3,8,83,65,112,16,
   112,8,112,24,128,3,8,83,65,112,32,128,3,8,83,65,112,32,128,3,8,83,65,112,
   16,112,8,112,24,128,3,8,83,65,112,32,128,3,8,83,65,112,32,128,3,8,83,65,
   112,16,128,3,8,112,24,128,3,8,83,65,112,32,128,3,8,83,65,112,32,128,3,8,
   83,65,112,16,112,8,112,8,112,24,128,3,8,83,65,112,32,128,3,8,83,65,112,32,
   128,3,8,83,65,112,32,128,3,8,83,65,112,32,128,3,8,83,65,112,200,1,112,88,
   112,56,112,32,112,16,82,66,88,71,112,8,86,71,112,8,87,66,82,66,89,66,82,66,
   89,67,112,16,112,8,112,8,85,66,128,10,16,112,48,128,3,16,112,88,83,67,83,67,
   84,66,128,7,16,112,40,112,24,112,24,82,66,112,64,112,16,83,48,144,1,128,8,16,
   112,48,112,40,84,66,112,16,84,66,84,66,84,66,84,66,84,66,83,67,83,67,84,66,
   83,73,83,67,84,66,84,66,112,16,128,5,8,112,64,112,32,128,14,16,112,64,112,16,
   83,70,128,22,16,112,40,82,66,128,5,16,112,64,112,40,84,66,128,15,16,112,40,112,
   72,83,76,128,6,16,112,40,82,66,112,16,112,160,1,112,16,112,72,112,184,1,82,66,
   112,16,112,40,84,66,84,66,128,5,16,112,40,83,70,128,3,16,112,64,128,7,16,112,
   40,84,69,83,76,112,16,112,16,84,66,112,16,112,64,112,16,112,16,112,40,83,67,83,
   67,84,66,128,25,16,128,11,8,112,32,112,24,112,24,84,66,128,4,16,112,40,82,65,
   112,16,112,16,112,64,128,3,16,128,3,8,112,32,82,67,82,66,112,16,112,16,112,112,
   112,16,84,66,112,16,112,40,82,66,112,24,112,24,112,56,82,66,128,9,16,112,40,83,
   67,84,69,112,24,83,66,128,4,16,112,40,83,67,83,67,83,67,84,48,208,1,128,4,
   16,128,7,8,112,32,112,24,82,66,128,4,8,112,40,84,69,83,66,112,40,82,66,112,
   24,82,69,112,64,112,40,82,69,112,24,82,66,112,16,112,16,81,34,0,96,167,14,66,
   128,9,16,112,200,144,1,128,27,16,112,112,112,16,81,0]

def slot : External → Nat
  | .next => 1525
  | .deref => 1427

def stub (x : External) := 3902940 + 12 * slot x
def cell (x : External) := 5324800 + 8 * slot x

/-- Segment order comes from the same command table as the RX mapping.
The indirect slots of the stubs, GOT and lazy pointers are consecutive. -/
def tables : Option Unit := do
  let st ← record imageRows 184 80
  let helpers ← record imageRows 264 80
  let constSeg ← record imageRows 744 72
  let got ← record imageRows 896 80
  let dataSeg ← record imageRows 976 72
  let ptr ← record imageRows 1048 80
  let info ← record imageRows 1360 48
  let sym ← record imageRows 1432 80
  guard (BundleLoad.otherSegments.lookup 744 = some (constSeg.take 40) ∧
    BundleLoad.otherSegments.lookup 976 = some (dataSeg.take 40) ∧
    BundleLoad.commands.lookup 1360 = some (info.take 8) ∧
    BundleLoad.commands.lookup 1432 = some (sym.take 8))
  guard (field constSeg 24 8 = 5193728 ∧ field constSeg 32 8 = 131072 ∧
    field constSeg 40 8 = 5193728 ∧ field constSeg 48 8 = 131072 ∧
    field dataSeg 24 8 = 5324800 ∧ field dataSeg 32 8 = 49152 ∧
    field dataSeg 40 8 = 5324800 ∧ field dataSeg 48 8 = 49152 ∧ field dataSeg 60 = 3)
  guard (field st 32 8 = 3902940 ∧ field st 48 = 3902940 ∧ field st 40 8 = 1830*12 ∧
    field st 64 % 256 = 8 ∧ field st 68 = 0 ∧ field st 72 = 12 ∧
    field helpers 32 8 = 3924900 ∧ field helpers 48 = 3924900 ∧
    field helpers 40 8 = 24+1830*12 ∧ field helpers 64 = 0x80000400)
  guard (field got 32 8 = 5323432 ∧ field got 48 = 5323432 ∧ field got 40 8 = 19*8 ∧
    field got 64 = 6 ∧ field got 68 = 1830 ∧
    field ptr 32 8 = 5324800 ∧ field ptr 48 = 5324800 ∧ field ptr 40 8 = 1830*8 ∧
    field ptr 64 = 7 ∧ field ptr 68 = 1849 ∧ field sym 56 = 8314312 ∧
    field sym 60 = 1849+1830)
  guard (field info 8 = 5373952 ∧ field info 12 = rebaseBytes.length ∧
    field info 16 = 5375192 ∧ field info 20 = 31760 ∧ field info 28 = 0 ∧
    field info 32 = 5406952 ∧ field info 36 = 232360)

theorem layout : tables = some () := by decide +kernel

def named (i j : Nat) : Option (String × String × Option Nat × Option Nat) := do
  let (a,p) ← nlist obj objectRows i
  let (b,q) ← nlist exe imageRows j
  let u ← SymbolNames.readName obj objectNames a
  let v ← SymbolNames.readName exe imageNames b
  return (u,v,p,q)

def block (r : Relation) : External → BundleCall.Block
  | .next => (BundleCall.path r).next
  | .deref => (BundleCall.path r).segment

def index (r : Relation) : External → Nat
  | .next => 1
  | .deref => match r with | .transfer => 16 | .effect => 17

def ordinal (r : Relation) (x : External) : Nat :=
  match r,x with
  | .transfer,.next => 247
  | .transfer,.deref => 383
  | .effect,.next => 393
  | .effect,.deref => 607

def site (r : Relation) (x : External) :=
  (BundleCall.window (block r x)).base + 4*index r x

def source (r : Relation) (x : External) :=
  (BundleCall.window (block r x)).start + 4*index r x

theorem owners (r : Relation) (x : External) :
    let k := 4*ordinal r x
    named (oldIndexOfOwner r) (newIndexOfOwner r) =
      some (owner r,owner r,some (source r x-k),some (site r x-k)) ∧
    k ≤ source r x ∧ k ≤ site r x := by cases r <;> cases x <;> decide +kernel

theorem labels (x : External) :
    named (oldIndex x) (newIndex x) = some (name x,name x,none,none) := by
  cases x <;> decide +kernel

/-- Decode the object BRANCH26 record and both indirect symbol entries.
The two-level library ordinal 0xfe requests flat lookup. -/
def relocation (r : Relation) (x : External) : Option (Nat × Nat × Nat × Nat) := do
  let p := source r x
  let w := BundleCall.window (block r x)
  let (off,targetPC,info) ← w.relocs.find? fun t => t.2.1 == p
  let bytes ← record objectRows off 8
  let original ← record objectRows (obj.raw+p) 4
  let actual ← record imageRows (site r x) 4
  let k := (off-obj.rel)/8
  guard (off = obj.rel + 8*k ∧ k < obj.nrel ∧ field bytes 0 = targetPC ∧ targetPC = p ∧
    field bytes 4 = info ∧ info / 2^24 = 0x2d ∧ info % 2^24 = oldIndex x)
  let imp ← record imageRows (exe.sym+16*newIndex x) 16
  let s := slot x
  let a ← record imageRows (8314312+4*s) 4
  let b ← record imageRows (8314312+4*(1849+s)) 4
  guard (s < 1830 ∧ field a 0 = newIndex x ∧ field b 0 = newIndex x ∧
    field imp 6 2 = 0xfe00 ∧ w.raw[index r x]? = some (field original 0) ∧
    w.live[index r x]? = some (field actual 0))
  return (field original 0,field actual 0,3902940+12*s,5324800+8*s)

theorem fixup (r : Relation) (x : External) :
    relocation r x = some (0x94000000,Link.encode (site r x) (stub x),stub x,cell x) ∧
      (4*index r x,stub x) ∈ BundleCall.sites (block r x) := by
  cases r <;> cases x <;> decide +kernel

theorem relocated (r : Relation) (x : External) (shift : Int) :
    let w := Link.encode (site r x) (stub x)
    (BundleCall.load (block r x)).bind (fun bs => TextLink.readWord bs (4*index r x)) =
      some w ∧ Link.landing ((site r x : Int)+shift) w = (stub x : Int)+shift :=
  (BundleCall.branch _ shift _ _ (fixup r x).2).2


/-- The retained rebase stream uses ULEB operands up to three bytes.
The capture check rejects any non-octets before scanning. -/
def uleb : List Nat → Option (Nat × List Nat)
  | [] => none
  | a::xs => do
    if a < 128 then return (a,xs)
    let b::ys := xs | none
    if b < 128 then return (a%128+128*b,ys)
    let c::zs := ys | none
    guard (c < 128)
    return (a%128+128*(b%128+128*c),zs)

/-- Number of pointer writes, stride between them and non-writing
address increment. This handles all relative opcodes in the capture. -/
def batch (op : Nat) (xs : List Nat) : Option (Nat × Nat × Nat × List Nat) := do
  if op = 0x30 then
    let (k,ys) ← uleb xs
    return (0,8,k,ys)
  if op/16 = 4 then return (0,8,8*(op%16),xs)
  if op/16 = 5 then return (op%16,8,0,xs)
  if op = 0x60 then
    let (n,ys) ← uleb xs
    return (n,8,0,ys)
  if op = 0x70 then
    let (skip,ys) ← uleb xs
    return (1,8+skip,0,ys)
  if op = 0x80 then
    let (n,ys) ← uleb xs
    let (skip,zs) ← uleb ys
    return (n,8+skip,0,zs)
  none

/-- Execute the rebase program at pointer width eight. For a queried
aligned cell, count the writes in each arithmetic progression. An
aligned stride of at least eight permits at most one hit per run. -/
def walk (q : Nat) : Nat → List Nat → Nat → Nat → Nat → Nat → Option (Nat × Nat)
  | 0,_,_,_,_,_ => none
  | _+1,[],_,_,_,_ => none
  | fuel+1,op::xs,p,stop,count,hits => do
    if op = 0 then
      guard xs.isEmpty
      return (count,hits)
    if op = 0x21 ∨ op = 0x22 then
      let (k,ys) ← uleb xs
      let (base,limit) := if op = 0x21 then (5193728,5324800) else (5324800,5373952)
      guard (base+k ≤ limit ∧ k%8 = 0)
      walk q fuel ys (base+k) limit count hits
    else
      let (n,stride,extra,ys) ← batch op xs
      let last := p+n*stride
      guard (stop ≠ 0 ∧ stride%8 = 0 ∧ extra%8 = 0 ∧ last+extra ≤ stop)
      let inc := if p ≤ q ∧ q < last ∧ (q-p)%stride = 0 then 1 else 0
      walk q fuel ys (last+extra) stop (count+n) (hits+inc)

def rebases (q : Nat) : Option (Nat × Nat) := do
  let 0x11::ops := rebaseBytes | none
  guard (q%8 = 0 ∧ rebaseBytes.all (· < 256))
  walk q 1240 ops 0 0 0 0

theorem unique_rebase (x : External) : rebases (cell x) = some (7474,1) := by
  cases x <;> decide +kernel

def helper : External → Nat
  | .next => 0x3c2b38
  | .deref => 0x3c26a0

def filePointer (p : Nat) : Option Nat := do
  let a ← record imageRows p 8
  return field a 0 8

theorem initial_helper (x : External) : filePointer (cell x) = some (helper x) := by
  cases x <;> rfl

def rebase (shift p : Nat) : Option Nat := do
  let (_,n) ← rebases p
  let a ← filePointer p
  return a+n*shift

theorem initial (x : External) (shift : Nat) :
    rebase shift (cell x) = some (helper x+shift) := by
  simp only [rebase,unique_rebase,initial_helper,bind,Option.bind_some,Nat.one_mul]
  rfl

def rawByte (p : Nat) : Option UInt8 := do
  let bs ← record imageRows (p-p%4) 4
  let b ← bs[p%4]?
  return b.toUInt8

def pc (r : Relation) (x : External) (slide : UInt64) := UInt64.ofNat (site r x)+slide
def lr (r : Relation) (x : External) (slide : UInt64) := UInt64.ofNat (site r x+4)+slide

def jump (r : Relation) (x : External) (slide : UInt64) : Option (UInt64 × UInt64) := do
  let w ← BundleLoad.fetchAt rawByte slide (pc r x slide)
  LoadedImage.bl (pc r x slide) w

theorem fetched (r : Relation) (x : External) (slide : UInt64)
    (hs : NativeLoading.placement slide) :
    BundleLoad.fetchAt rawByte slide (pc r x slide) =
      some (Link.encode (site r x) (stub x)).toUInt32 := by
  have bounds : 1736 ≤ site r x ∧ site r x+4 ≤ 3902940 ∧ site r x % 4 = 0 := by
    cases r <;> cases x <;> decide +kernel
  rw [BundleLoad.fetchAt,pc,BundleLoad.translate slide hs _ bounds.1 bounds.2.1 bounds.2.2,
    Option.bind_some]
  cases r <;> cases x <;> rfl

theorem jump_base (r : Relation) (x : External) :
    LoadedImage.bl (UInt64.ofNat (site r x)) (Link.encode (site r x) (stub x)).toUInt32 =
      some (UInt64.ofNat (stub x),UInt64.ofNat (site r x+4)) := by
  cases r <;> cases x <;> decide +kernel

private theorem transport (a b c shift : UInt64) (query : Option UInt32) (w : UInt32)
    (read : query = some w) (base : LoadedImage.bl a w = some (b,c)) :
    (query.bind (LoadedImage.bl (a+shift))) = some (b+shift,c+shift) := by
  rw [read,Option.bind_some,LoadedImage.translated,base]
  rfl

theorem jumped (r : Relation) (x : External) (slide : UInt64)
    (hs : NativeLoading.placement slide) :
    jump r x slide = some (UInt64.ofNat (stub x)+slide,lr r x slide) :=
  transport (UInt64.ofNat (site r x)) (UInt64.ofNat (stub x)) (UInt64.ofNat (site r x+4))
    slide (BundleLoad.fetchAt rawByte slide (pc r x slide))
    (Link.encode (site r x) (stub x)).toUInt32 (fetched r x slide hs) (jump_base r x)

/-- Lookup uses the actual branch destination rather than a caller-supplied
symbol identifier. Decode the ADRP, LDR and BR X16 instructions. -/
def veneer (shift p : Nat) : Option Nat := do
  let bs ← record imageRows (p-shift) 12
  NativeLoading.cell p (field bs 0) (field bs 4) (field bs 8)

theorem veneer_eq (x : External) (shift : Nat) (aligned : shift%4096 = 0) :
    veneer shift (stub x+shift) = some (cell x+shift) := by
  simp only [veneer,Nat.add_sub_cancel,NativeLoading.cell_slide shift _ _ _ _ aligned]
  cases x <;> rfl

def indirect (r : Relation) (x : External) (slide : UInt64) : Option (Nat × UInt64) := do
  let (p,ret) ← jump r x slide
  let address ← veneer slide.toNat p.toNat
  return (address,ret)

theorem pointer (r : Relation) (x : External) (slide : UInt64)
    (hs : NativeLoading.placement slide) :
    indirect r x slide = some (cell x+slide.toNat,lr r x slide) := by
  have h : stub x < 0x520000 := by cases x <;> decide
  have room := hs.2
  have fit : (UInt64.ofNat (stub x)+slide).toNat = stub x+slide.toNat := by
    rw [UInt64.toNat_add,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (show stub x < 2^64 by omega),
      Nat.mod_eq_of_lt (by omega)]
  simp only [indirect,jumped r x slide hs,bind,Option.bind_some,fit,veneer_eq x _ hs.1]
  rfl

theorem addresses (x : External) (slide : UInt64) (hs : NativeLoading.placement slide) :
    (cell x+slide.toNat)%8 = 0 ∧ cell x+slide.toNat+8 ≤ 2^64 ∧
    (helper x+slide.toNat)%4 = 0 ∧ helper x+slide.toNat+12 ≤ 2^64 := by
  have h : cell x%8 = 0 ∧ cell x+8 ≤ 0x520000 ∧ helper x%4 = 0 ∧
      helper x+12 ≤ 0x520000 := by cases x <;> decide
  unfold NativeLoading.placement at hs
  omega

/-- W16 is loaded from the literal at PC+8. The following B preserves
the caller's LR. The record offset is relative to lazy_bind_off. -/
def requestCode (addr : Nat) : Option (Nat × Nat × String) := do
  let code ← record imageRows addr 12
  let lit := field code 0
  let branch := field code 4
  let start := field code 8
  let bytes ← imageRows.lookup (5406952+start)
  guard (3924924 ≤ addr ∧ addr+12 ≤ 3924900+21984 ∧ (addr-3924924)%12 = 0 ∧
    lit = 0x18000050 ∧ branch/2^26 = 5 ∧ start+bytes.length ≤ 232360)
  let (dest,scope,raw) ← NativeLoading.decodeBind bytes
  guard (scope = 0x3e ∧ raw.all (· < 128))
  return (branch,dest,String.ofList (raw.map Char.ofNat))

def helperBranch : External → Nat
  | .next => 0x17ffee1a
  | .deref => 0x17ffef40

theorem request_code (x : External) :
    requestCode (helper x) = some (helperBranch x,cell x,name x) := by
  cases x <;> decide +kernel

def request (shift p : Nat) : Option (Int × Nat × String) := do
  let addr := p-shift
  let (branch,dest,label) ← requestCode addr
  return (Link.landing ((addr : Int)+4+shift) branch,dest+shift,label)

theorem requested (x : External) (shift : Nat) :
    request shift (helper x+shift) =
      some (0x3be3a4+(shift : Int),cell x+shift,name x) := by
  simp only [request,Nat.add_sub_cancel,request_code,bind,Option.bind_some,
    (Link.slide _ 0 (shift : Int) _).2]
  cases x <;> rfl

/-- Check the binder GOT reference, nlist and indirect slot. The
replay also checks the ordinary bind writing dyld_stub_binder here. -/
def binderCode (base : Nat) : Option (Nat × Nat × Nat) := do
  let code ← record imageRows base 24
  let indexBytes ← record imageRows (8314312+4*1830) 4
  let j := field indexBytes 0
  let row ← record imageRows (exe.sym+16*j) 16
  let (off,none) ← nlist exe imageRows j | none
  let label ← record imageRows off 17
  guard (field row 6 2 = 256 ∧ label = "dyld_stub_binder".toList.map Char.toNat ++ [0] ∧
    field code 0 = 0xd0000af1 ∧ field code 4 = 0x911ec231 ∧ field code 8 = 0xa9bf47f0)
  return (field code 12,field code 16,field code 20)

theorem binder_code : binderCode 0x3be3a4 =
    some (0xb0000ab0,0xf9455610,0xd61f0200) := by decide +kernel

def binder (shift p : Nat) : Option Nat := do
  let (a,b,c) ← binderCode (p-shift)
  NativeLoading.cell (p+12) a b c

theorem binder_eq (shift : Nat) (aligned : shift%4096 = 0) :
    binder shift (0x3be3a4+shift) = some (0x513aa8+shift) := by
  simp only [binder,Nat.add_sub_cancel,binder_code,bind,Option.bind_some,
    show 0x3be3a4+shift+12 = 0x3be3b0+shift by omega,
    NativeLoading.cell_slide shift _ _ _ _ aligned]
  rfl

/-- An unbound call follows the rebased initial pointer through the
helper. Require the request to bind that same cell and reference the
checked binder GOT slot. The three outputs are the write address,
requested name and return address for the eventual target. -/
def ask (r : Relation) (x : External) (slide : UInt64) :
    Option (Nat × String × UInt64) := do
  let shift := slide.toNat
  let (loc,ret) ← indirect r x slide
  let a ← rebase shift (loc-shift)
  let (target,dst,sym) ← request shift a
  guard (target = 0x3be3a4+(shift : Int) ∧ dst = loc)
  let got ← binder shift (0x3be3a4+shift)
  guard (got = 0x513aa8+shift)
  return (dst,sym,ret)

theorem ask_eq (r : Relation) (x : External) (slide : UInt64)
    (hs : NativeLoading.placement slide) :
    ask r x slide = some (cell x+slide.toNat,name x,lr r x slide) := by
  simp only [ask,pointer r x slide hs,bind,Option.bind_some,Nat.add_sub_cancel,initial,
    requested,binder_eq _ hs.1]
  simp only [and_self]
  rfl

abbrev Resolver := String → Option UInt64

def dispatch (r : Relation) (x : External) (slide : UInt64)
    (lookup : Resolver) : Option (UInt64 × UInt64) := do
  let (_,sym,ret) ← ask r x slide
  return (← lookup sym,ret)

theorem dispatch_eq (r : Relation) (x : External) (slide : UInt64)
    (hs : NativeLoading.placement slide) (lookup : Resolver) :
    dispatch r x slide lookup = (lookup (name x)).map fun p => (p,lr r x slide) := by
  simp only [dispatch,ask_eq r x slide hs,bind,Option.bind_some]
  cases lookup (name x) <;> rfl

/-- Represent just the aligned lazy pointer cells. A failed lookup
publishes no target. The successful binder writes the decoded destination. -/
abbrev Pointers := Nat → Option UInt64

def write (m : Pointers) (addr : Nat) (target : UInt64) : Pointers :=
  fun p => if p = addr then some target else m p

def resolveOnce (r : Relation) (x : External) (slide : UInt64)
    (lookup : Resolver) (m : Pointers) : Option (Pointers × UInt64 × UInt64) := do
  let (dst,sym,ret) ← ask r x slide
  let target ← lookup sym
  return (write m dst target,target,ret)

def bound (r : Relation) (x : External) (slide : UInt64) (m : Pointers) :
    Option (UInt64 × UInt64) := do
  let (p,ret) ← indirect r x slide
  return (← m p,ret)

theorem failed (r : Relation) (x : External) (slide : UInt64)
    (hs : NativeLoading.placement slide) (lookup : Resolver) (m : Pointers)
    (miss : lookup (name x) = none) :
    dispatch r x slide lookup = none ∧ resolveOnce r x slide lookup m = none := by
  rw [dispatch_eq r x slide hs,miss]
  simp only [resolveOnce,ask_eq r x slide hs,bind,Option.bind_some,miss]
  exact ⟨rfl,rfl⟩

/-- A first call from either relation and a subsequent call from
either relation use one slot. No equality or inequality of resolver
results is assumed. The other lazy slot retains its previous value. -/
theorem resolved (r s : Relation) (x y : External) (different : y ≠ x)
    (slide : UInt64) (hs : NativeLoading.placement slide)
    (lookup : Resolver) (m : Pointers) (target : UInt64)
    (found : lookup (name x) = some target) :
    ∃ m',
      resolveOnce r x slide lookup m = some (m',target,lr r x slide) ∧
      bound s x slide m' = some (target,lr s x slide) ∧
      bound s y slide m' = bound s y slide m ∧
      (∀ p, p ≠ cell x+slide.toNat → m' p = m p) := by
  have apart : cell y ≠ cell x := by
    cases x <;> cases y <;> first | contradiction | decide
  refine ⟨write m (cell x+slide.toNat) target,?_,?_,?_,?_⟩
  · simp only [resolveOnce,ask_eq r x slide hs,bind,Option.bind_some,found]
    rfl
  · simp [bound,pointer s x slide hs,write]
  · simp [bound,pointer s y slide hs,write,apart]
  · intro p ne
    simp [write,ne]
end Fastpq.Security.IteratorLink
