import FastpqDecodeMoves

/-! Resolve arm64 BRANCH26 records in the successful record-move windows.
The reader compares the object and image symbol tables and both instruction
streams. Here the kernel checks the zero addends, the linked words, the
slot arithmetic and the arguments to the copy calls. The windows omit
validation and unwind code. Intervening calls are assumed to return
successfully and preserve the live image outside their outputs. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::pub(super) fn decode(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
namespace Fastpq.Security.DecodeObject
open DecodeMoves
open BodyArguments (closureSP proofSlot)
open Link.TextLink
set_option maxRecDepth 16384
set_option maxHeartbeats 5500000

structure Window where
  start : Nat
  base : Nat
  raw : List Nat
  relocs : List (Nat × Nat × Nat)
  live : List Nat

-- Captured by scripts/formal/fastpq_decode_moves.py.
inductive Block where
  | axt60 | axt91 | effect60 | effect91 | decoder0 | decoder67 | decoder98 | decoder174 | decoder208 | deepTry0 | deepTry34 | plansTry0 | plansTry35 | decodedTry0 | decodedTry35 | planTry0 | planTry30 | canonical0 | canonical10 | canonical27 | canonical50 | intoValue0 | takeValue0 | take0 | okOrElse0 | okOrElse11 | preflight0 | preflight207 | preflight240 | preflight544 | plans0 | plans21 | plans71 | plans99 | plans185 | plans193 | plans195 | plans224 | plans233 | plans263
  deriving DecidableEq, Repr

def target : Nat → Option Nat
  | 12083 => some 0x2938
  | 12105 => some 0x41c0
  | 12246 => some 0x8e4c
  | 15652 => some 0x8f084
  | 2374 => some 0x1676b4
  | 2377 => some 0x1678b8
  | 21099 => some 0x198ce8
  | 21137 => some 0x1997ec
  | 554 => some 0x19b8ec
  | 21483 => some 0x1d3e14
  | 21484 => some 0x1d3e68
  | 21485 => some 0x1d3ea4
  | 4033 => some 0x20c300
  | 4459 => some 0x241a00
  | 568 => some 0x241d50
  | 27077 => some 0x390cd0
  | 27078 => some 0x390d9c
  | 27084 => some 0x391258
  | 27122 => some 0x392f04
  | 29972 => some 0x3bdd68
  | 30121 => some 0x3be380
  | _ => none

def window : Block → Window
  | .axt60 => ⟨1501252,1472420,[0x912ae3e8,0xf9001be8,0x94000000,0xf9401be0,0x9119c3e8,0x94000000,0xf9433be9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000014],[(6414048,1501260,0x2d000fc1),(6414040,1501272,0x2d0069c5)],[0x912ae3e8,0xf9001be8,0x940292d5,0xf9401be0,0x9119c3e8,0x9408a546,0xf9433be9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000014]⟩
  | .axt91 => ⟨1501376,1472544,[0x9119c3e1,0x913da3e0,0xf90003e0,0x52808908,0xaa0803e2,0xf90007e2,0x94000000,0xf94003e1,0xf94007e2,0x9108a3e0,0xf9000be0,0x94000000],[(6413992,1501400,0x2d0075a9),(6413984,1501420,0x2d0075a9)],[0x9119c3e1,0x913da3e0,0xf90003e0,0x52808908,0xaa0803e2,0xf90007e2,0x94095ad2,0xf94003e1,0xf94007e2,0x9108a3e0,0xf9000be0,0x94095acd]⟩
  | .effect60 => ⟨1501768,1472936,[0x912ae3e8,0xf9001be8,0x94000000,0xf9401be0,0x9119c3e8,0x94000000,0xf9433be9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000014],[(6413872,1501776,0x2d000fc1),(6413864,1501788,0x2d0069c5)],[0x912ae3e8,0xf9001be8,0x94029254,0xf9401be0,0x9119c3e8,0x9408a4c5,0xf9433be9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000014]⟩
  | .effect91 => ⟨1501892,1473060,[0x9119c3e1,0x913da3e0,0xf90003e0,0x52808908,0xaa0803e2,0xf90007e2,0x94000000,0xf94003e1,0xf94007e2,0x9108a3e0,0xf9000be0,0x94000000],[(6413816,1501916,0x2d0075a9),(6413808,1501936,0x2d0075a9)],[0x9119c3e1,0x913da3e0,0xf90003e0,0x52808908,0xaa0803e2,0xf90007e2,0x94095a51,0xf94003e1,0xf94007e2,0x9108a3e0,0xf9000be0,0x94095a4c]⟩
  | .decoder0 => ⟨2175904,2147072,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd12203ff,0xf94003ff,0x914007e9,0x911cfd29,0xf90073e9,0xaa0803e9,0xf94073e8,0xf90077e9],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd12203ff,0xf94003ff,0x914007e9,0x911cfd29,0xf90073e9,0xaa0803e9,0xf94073e8,0xf90077e9]⟩
  | .decoder67 => ⟨2176172,2147340,[0x9112a3e8,0xf90063e8,0x94000000,0xf94063e0,0x910de3e8,0x94000000,0xf941bfe9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000014],[(6219112,2176180,0x2d002f33),(6219104,2176192,0x2d0069cc)],[0x9112a3e8,0xf90063e8,0x97f7d949,0xf94063e0,0x910de3e8,0x9406138e,0xf941bfe9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000014]⟩
  | .decoder98 => ⟨2176296,2147464,[0x910de3e1,0x911983e0,0xf90043e0,0x52802608,0xaa0803e2,0xf90047e2,0x94000000,0xf94073e9,0xf94043e1,0xf94047e2,0x52800028,0x39000128,0x910923e0,0xf9004be0,0x94000000,0xf9404be8,0x91018100],[(6219056,2176320,0x2d0075a9),(6219048,2176352,0x2d0075a9)],[0x910de3e1,0x911983e0,0xf90043e0,0x52802608,0xaa0803e2,0xf90047e2,0x9406c7b8,0xf94073e9,0xf94043e1,0xf94047e2,0x52800028,0x39000128,0x910923e0,0xf9004be0,0x9406c7b0,0xf9404be8,0x91018100]⟩
  | .decoder174 => ⟨2176600,2147768,[0x912ca3e8,0x910923e0,0x94000000,0x14000001,0x912043e8,0x912ca3e0,0x94000000,0x14000001,0xf9440be9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000015],[(6218960,2176608,0x2d000238),(6218952,2176624,0x2d0069c6)],[0x912ca3e8,0x910923e0,0x9400d5e4,0x14000001,0x912043e8,0x912ca3e0,0x940611f3,0x14000001,0xf9440be9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000015]⟩
  | .decoder208 => ⟨2176736,2147904,[0x912043e1,0x913aa3e0,0xf9000be0,0x52806308,0xaa0803e2,0xf9000fe2,0x94000000,0xf94073e8,0x3900011f,0x910923e1,0x914007e0,0x91182000,0xf90003e0,0x52802608,0xaa0803e2,0xf90007e2,0x94000000,0xf94003e1,0xf94007e2,0x914007e0,0x91070000,0xf90013e0,0x94000000,0xf9400be1,0xf9400fe2,0xf94013e8,0x9104c100,0x94000000,0xf94077e0,0xf94013e1,0x52808908,0xaa0803e2,0x94000000],[(6218904,2176760,0x2d0075a9),(6218896,2176800,0x2d0075a9),(6218888,2176824,0x2d0075a9),(6218880,2176844,0x2d0075a9),(6218872,2176864,0x2d0075a9)],[0x912043e1,0x913aa3e0,0xf9000be0,0x52806308,0xaa0803e2,0xf9000fe2,0x9406c74a,0xf94073e8,0x3900011f,0x910923e1,0x914007e0,0x91182000,0xf90003e0,0x52802608,0xaa0803e2,0xf90007e2,0x9406c740,0xf94003e1,0xf94007e2,0x914007e0,0x91070000,0xf90013e0,0x9406c73a,0xf9400be1,0xf9400fe2,0xf94013e8,0x9104c100,0x9406c735,0xf94077e0,0xf94013e1,0x52808908,0xaa0803e2,0x9406c730]⟩
  | .deepTry0 => ⟨3769084,3740248,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd108c3ff,0xf9001be8,0xf9001fe0,0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000017],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd108c3ff,0xf9001be8,0xf9001fe0,0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000017]⟩
  | .deepTry34 => ⟨3769220,3740384,[0xf9401fe1,0x910103e0,0xf90007e0,0x52802608,0xaa0803e2,0xf9000be2,0x94000000,0xf9401be0,0xf94007e1,0xf9400be2,0x94000000],[(5765104,3769244,0x2d0075a9),(5765096,3769260,0x2d0075a9)],[0xf9401fe1,0x910103e0,0xf90007e0,0x52802608,0xaa0803e2,0xf9000be2,0x9400b422,0xf9401be0,0xf94007e1,0xf9400be2,0x9400b41e]⟩
  | .plansTry0 => ⟨3767872,3739036,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd11083ff,0xf94003ff,0xf90017e8,0xf9001be0,0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000017],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd11083ff,0xf94003ff,0xf90017e8,0xf9001be0,0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000017]⟩
  | .plansTry35 => ⟨3768012,3739176,[0xf9401be1,0x9100e3e0,0xf90003e0,0x52806308,0xaa0803e2,0xf90007e2,0x94000000,0xf94017e0,0xf94003e1,0xf94007e2,0x94000000],[(5765344,3768036,0x2d0075a9),(5765336,3768052,0x2d0075a9)],[0xf9401be1,0x9100e3e0,0xf90003e0,0x52806308,0xaa0803e2,0xf90007e2,0x9400b550,0xf94017e0,0xf94003e1,0xf94007e2,0x9400b54c]⟩
  | .decodedTry0 => ⟨3767668,3738832,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd11543ff,0xf94003ff,0xf90017e8,0xf9001be0,0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000017],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd11543ff,0xf94003ff,0xf90017e8,0xf9001be0,0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000017]⟩
  | .decodedTry35 => ⟨3767808,3738972,[0xf9401be1,0x9100e3e0,0xf90003e0,0x52808908,0xaa0803e2,0xf90007e2,0x94000000,0xf94017e0,0xf94003e1,0xf94007e2,0x94000000],[(5765384,3767832,0x2d0075a9),(5765376,3767848,0x2d0075a9)],[0xf9401be1,0x9100e3e0,0xf90003e0,0x52808908,0xaa0803e2,0xf90007e2,0x9400b583,0xf94017e0,0xf94003e1,0xf94007e2,0x9400b57f]⟩
  | .planTry0 => ⟨3776424,3747588,[0xd10643ff,0xa9176ffc,0xa9187bfd,0x910603fd,0xf9001be8,0xf9001fe0,0x79400008,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000012],[],[0xd10643ff,0xa9176ffc,0xa9187bfd,0x910603fd,0xf9001be8,0xf9001fe0,0x79400008,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000012]⟩
  | .planTry30 => ⟨3776544,3747708,[0xf9401fe8,0x91002101,0x910103e0,0xf90007e0,0x52800c08,0xaa0803e2,0xf9000be2,0x94000000,0xf94007e1,0xf9400be2,0xf9401be8,0x91002100,0x94000000],[(5763792,3776572,0x2d0075a9),(5763784,3776592,0x2d0075a9)],[0xf9401fe8,0x91002101,0x910103e0,0xf90007e0,0x52800c08,0xaa0803e2,0xf9000be2,0x9400acfa,0xf94007e1,0xf9400be2,0xf9401be8,0x91002100,0x9400acf5]⟩
  | .canonical0 => ⟨8816,10552,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd10f43ff,0xf9000be8,0xf9000fe0,0xf90013e1,0xf90017e2],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd10f43ff,0xf9000be8,0xf9000fe0,0xf90013e1,0xf90017e2]⟩
  | .canonical10 => ⟨8856,10592,[0x9100e3e8,0xf9001be8,0x94000000,0xf9400fe0,0xf94013e1,0xf94017e2,0xf9401be3,0x910723e8,0x94000000],[(6807408,8864,0x2d0053ed),(6807400,8888,0x2d002f49)],[0x9100e3e8,0xf9001be8,0x9407454f,0xf9400fe0,0xf94013e1,0xf94017e2,0xf9401be3,0x910723e8,0x94000610]⟩
  | .canonical27 => ⟨8924,10660,[0x9105a3e8,0x910723e0,0x94000000,0x14000001,0x3945a3e8,0x53001d08,0x7103fd08,0x9a9f07e8,0x37000048,0x1400000d],[(6807392,8932,0x2d007514)],[0x9105a3e8,0x910723e0,0x940eecef,0x14000001,0x3945a3e8,0x53001d08,0x7103fd08,0x9a9f07e8,0x37000048,0x1400000d]⟩
  | .canonical50 => ⟨9016,10752,[0x9100e3e1,0x910a23e0,0xf90003e0,0x52802608,0xaa0803e2,0x94000000,0xf94003e0,0xf9400be8,0x94000000],[(6807352,9036,0x2d0075a9),(6807344,9048,0x2d0053eb)],[0x9100e3e1,0x910a23e0,0xf90003e0,0x52802608,0xaa0803e2,0x940eee5b,0xf94003e0,0xf9400be8,0x940744fd]⟩
  | .intoValue0 => ⟨1945268,1916436,[0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x94000000],[(6275928,1945284,0x2d0053ec)],[0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x94000011]⟩
  | .takeValue0 => ⟨1945352,1916520,[0xd10583ff,0xa9146ffc,0xa9157bfd,0x910543fd,0xf90003e8,0x910043e8,0xf90007e8,0x94000000,0xf94003e8,0xf94007e0,0x94000000],[(6275888,1945380,0x2d00526b),(6275880,1945392,0x2d002fd6)],[0xd10583ff,0xa9146ffc,0xa9157bfd,0x910543fd,0xf90003e8,0x910043e8,0xf90007e8,0x97ff1399,0xf94003e8,0xf94007e0,0x97f8d3ef]⟩
  | .take0 => ⟨1703304,1674472,[0xd105c3ff,0xa9156ffc,0xa9167bfd,0x910583fd,0xf90003e8,0xaa0003e1,0xf94003e0,0xf90007e1,0x910083e8,0xf9000be8,0x92800008,0xf90013e8,0x52802608,0xaa0803e2,0xf9000fe2,0x94000000,0xf94007e0,0xf9400be1,0xf9400fe2,0x94000000],[(6354896,1703364,0x2d0075a9),(6354888,1703380,0x2d0075a9)],[0xd105c3ff,0xa9156ffc,0xa9167bfd,0x910583fd,0xf90003e8,0xaa0003e1,0xf94003e0,0xf90007e1,0x910083e8,0xf9000be8,0x92800008,0xf90013e8,0x52802608,0xaa0803e2,0xf9000fe2,0x94089597,0xf94007e0,0xf9400be1,0xf9400fe2,0x94089593]⟩
  | .okOrElse0 => ⟨34692,36428,[0xd10783ff,0xa91c6ffc,0xa91d7bfd,0x910743fd,0xf90013e8,0xf90017e0,0xf9400008,0xb1000508,0x9a9f07e8,0x37000048],[],[0xd10783ff,0xa91c6ffc,0xa91d7bfd,0x910743fd,0xf90013e8,0xf90017e0,0xf9400008,0xb1000508,0x9a9f07e8,0x37000048]⟩
  | .okOrElse11 => ⟨34736,36472,[0xf94017e1,0x9100c3e0,0xf9000be0,0x52802608,0xaa0803e2,0xf9000fe2,0x94000000,0xf94013e0,0xf9400be1,0xf9400fe2,0x94000000],[(6802208,34760,0x2d0075a9),(6802200,34776,0x2d0075a9)],[0xf94017e1,0x9100c3e0,0xf9000be0,0x52802608,0xaa0803e2,0xf9000fe2,0x940ed53c,0xf94013e0,0xf9400be1,0xf9400fe2,0x940ed538]⟩
  | .preflight0 => ⟨2395636,2366800,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd14007ff,0xf94003ff,0xd129c3ff,0xf94003ff,0x914007e9,0x91278129,0xf90183e9,0xf90187e8],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd14007ff,0xf94003ff,0xd129c3ff,0xf94003ff,0x914007e9,0x91278129,0xf90183e9,0xf90187e8]⟩
  | .preflight207 => ⟨2396464,2367628,[0x913a83e8,0xf9013be8,0x94000000,0xf9413be0,0x912e23e8,0x94000000,0xf945c7e9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000016],[(6154648,2396472,0x2d00022a),(6154640,2396484,0x2d0069c6)],[0x913a83e8,0xf9013be8,0x97fd6616,0xf9413be0,0x912e23e8,0x94053b3f,0xf945c7e9,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x14000016]⟩
  | .preflight240 => ⟨2396596,2367760,[0x912e23e1,0x914007e0,0x91088000,0xf9011fe0,0x52806308,0xaa0803e2,0xf90123e2,0x94000000,0xf9411fe1,0xf94123e2,0x9121c3e0,0x94000000],[(6154592,2396624,0x2d0075a9),(6154584,2396640,0x2d0075a9)],[0x912e23e1,0x914007e0,0x91088000,0xf9011fe0,0x52806308,0xaa0803e2,0xf90123e2,0x9405f095,0xf9411fe1,0xf94123e2,0x9121c3e0,0x9405f091]⟩
  | .preflight544 => ⟨2397812,2368976,[0x9121c3e1,0x91400be0,0x91080000,0xf9008be0,0x52806308,0xaa0803e2,0xf9008fe2,0x94000000,0xf94187e0,0xf9408be1,0xf9408fe2,0x94000000],[(6154240,2397840,0x2d0075a9),(6154232,2397856,0x2d0075a9)],[0x9121c3e1,0x91400be0,0x91080000,0xf9008be0,0x52806308,0xaa0803e2,0xf9008fe2,0x9405ef65,0xf94187e0,0xf9408be1,0xf9408fe2,0x9405ef61]⟩
  | .plans0 => ⟨1714572,1685740,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd10703ff,0x912343e9,0xf9004fe9,0xaa0803e9,0xf9404fe8,0xf90053e9,0xf90057e0,0xf9005be1],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd10703ff,0x912343e9,0xf9004fe9,0xaa0803e9,0xf9404fe8,0xf90053e9,0xf90057e0,0xf9005be1]⟩
  | .plans21 => ⟨1714656,1685824,[0x9107a3e8,0xf9004be8,0x52a01009,0xaa0903e0,0x94000000,0xf9404be0,0x910603e8,0x94000000,0x794303e8,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000268,0x14000024],[(6352536,1714672,0x2d00116b),(6352528,1714684,0x2d0069f2)],[0x9107a3e8,0xf9004be8,0x52a01009,0xaa0903e0,0x9402982c,0xf9404be0,0x910603e8,0x9407dd6a,0x794303e8,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000268,0x14000024]⟩
  | .plans71 => ⟨1714856,1686024,[0x910603e8,0x91002101,0x910ae3e0,0xf90033e0,0x52800c08,0xaa0803e2,0xf90037e2,0x94000000,0xf9404fe9,0xf94033e1,0xf94037e2,0x52800028,0x391e3928,0x910483e0,0x94000000],[(6352448,1714884,0x2d0075a9),(6352440,1714912,0x2d0075a9)],[0x910603e8,0x91002101,0x910ae3e0,0xf90033e0,0x52800c08,0xaa0803e2,0xf90037e2,0x94088a57,0xf9404fe9,0xf94033e1,0xf94037e2,0x52800028,0x391e3928,0x910483e0,0x94088a50]⟩
  | .plans99 => ⟨1714968,1686136,[0x910cc3e8,0x910c63e0,0x94000000],[(6352424,1714976,0x2d003d24)],[0x910cc3e8,0x910c63e0,0x97fbcd81]⟩
  | .plans185 => ⟨1715312,1686480,[0x910ea3e8,0x911623e0],[],[0x910ea3e8,0x911623e0]⟩
  | .plans193 => ⟨1715344,1686512,[0x94000000],[(6352288,1715344,0x2d005291)],[0x97fff6ff]⟩
  | .plans195 => ⟨1715352,1686520,[0xf9404fe8,0x52800029,0x391e3d09,0x391e391f,0x910483e1,0x913023e0,0x52800c08,0xaa0803e2,0x94000000,0xf9404fe8,0x391e351f,0x910cc3e1,0x9131a3e0,0x52800f08,0xaa0803e2,0x94000000,0xf9404fe8,0x391e3d1f,0x910ea3e1,0x913383e0,0x52803c08,0xaa0803e2,0x94000000,0x913ca3e8,0x52800029,0xaa0903e2,0xaa0203e0],[(6352280,1715384,0x2d0075a9),(6352272,1715412,0x2d0075a9),(6352264,1715440,0x2d0075a9)],[0xf9404fe8,0x52800029,0x391e3d09,0x391e391f,0x910483e1,0x913023e0,0x52800c08,0xaa0803e2,0x940889da,0xf9404fe8,0x391e351f,0x910cc3e1,0x9131a3e0,0x52800f08,0xaa0803e2,0x940889d3,0xf9404fe8,0x391e3d1f,0x910ea3e1,0x913383e0,0x52803c08,0xaa0803e2,0x940889cc,0x913ca3e8,0x52800029,0xaa0903e2,0xaa0203e0]⟩
  | .plans224 => ⟨1715468,1686636,[0x94000000],[(6352240,1715468,0x2d00116b)],[0x94029765]⟩
  | .plans233 => ⟨1715504,1686672,[0x913b03e8,0x913ca3e0,0x94000000,0x14000001,0x795d83e8,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000014],[(6352224,1715512,0x2d0069f2)],[0x913b03e8,0x913ca3e0,0x9407dc9b,0x14000001,0x795d83e8,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000014]⟩
  | .plans263 => ⟨1715624,1686792,[0x913b03e8,0x91002101,0x913fe3e0,0xf90007e0,0x52800c08,0xaa0803e2,0xf9000be2,0x94000000,0xf9400be2,0x9123c3e0,0xf9000fe0,0x913023e1,0x94000000,0xf9400fe8,0x91018100,0x9131a3e1,0x52800f08,0xaa0803e2,0x94000000,0xf9400fe8,0x91036100,0x913383e1,0x52803c08,0xaa0803e2,0x94000000,0xf94007e1,0xf9400be2,0xf9400fe8,0x910ae100,0x94000000,0xf94053e0,0xf9400fe1,0x52806308,0xaa0803e2,0x94000000],[(6352176,1715652,0x2d0075a9),(6352168,1715672,0x2d0075a9),(6352160,1715696,0x2d0075a9),(6352152,1715720,0x2d0075a9),(6352144,1715740,0x2d0075a9),(6352136,1715760,0x2d0075a9)],[0x913b03e8,0x91002101,0x913fe3e0,0xf90007e0,0x52800c08,0xaa0803e2,0xf9000be2,0x94088997,0xf9400be2,0x9123c3e0,0xf9000fe0,0x913023e1,0x94088992,0xf9400fe8,0x91018100,0x9131a3e1,0x52800f08,0xaa0803e2,0x9408898c,0xf9400fe8,0x91036100,0x913383e1,0x52803c08,0xaa0803e2,0x94088986,0xf94007e1,0xf9400be2,0xf9400fe8,0x910ae100,0x94088981,0xf94053e0,0xf9400fe1,0x52806308,0xaa0803e2,0x9408897c]⟩

def resolve (b : Block) : Option Sites :=
  let d := window b
  let obj := Link.RelocationBytes.obj
  d.relocs.mapM fun (pos,pc,flags) => do
    let j := (pos-obj.rel)/8
    guard (pos = obj.rel+8*j ∧ j < obj.nrel ∧ d.start ≤ pc ∧ pc+4 ≤ obj.textSize ∧
      pc+4 ≤ d.start+4*d.raw.length ∧ flags/2^24 = 0x2d ∧ flags%2^24 < obj.nsym)
    return (pc-d.start, ← target (flags%2^24))

def sites (b : Block) := (resolve b).getD []
def source (b : Block) := (window b).raw.flatMap Link.LoadedImage.little
def load (b : Block) := (resolve b).bind (link (window b).base (source b))

theorem records (b : Block) : resolve b = some (sites b) := by cases b <;> rfl

theorem valid_input (b : Block) : valid (window b).base (source b) (sites b) = true := by
  cases b <;> rfl

theorem emitted (b : Block) :
    emitWords (window b).base (sites b) 0 (window b).raw = (window b).live := by
  cases b <;> rfl

theorem relocated (b : Block) :
    load b = some ((window b).live.flatMap Link.LoadedImage.little) := by
  rw [load,records,Option.bind_some,(link_ok (valid_input b)).1,source,output_words,emitted]

theorem branch (b : Block) (shift : Int) (off dest : Nat) (mem : (off,dest) ∈ sites b) :
    let word := Link.encode ((window b).base + off) dest
    readWord (source b) off = some 0x94000000 ∧
      (load b).bind (fun bs => readWord bs off) = some word ∧
      Link.landing ((((window b).base + off : Nat) : Int) + shift) word = dest + shift := by
  have h := patch_correct (valid_input b) mem shift
  rw [load,records,Option.bind_some,(link_ok (valid_input b)).1,Option.bind_some]
  exact ⟨h.1,h.2.1,h.2.2.2.2.2.2.2⟩

def closures : Native.Abi.Relation → List Block
  | .transfer => [.axt60,.axt91]
  | .effect => [.effect60,.effect91]

theorem closure_words (r : Native.Abi.Relation) :
    let code := BodyImage.closureWords.map (BodyLink.linked r)
    (closures r).map (fun b => ((window b).base,(window b).live)) =
      [(BodyLink.base r .closure+4*60,(code.drop 60).take 12),
       (BodyLink.base r .closure+4*91,(code.drop 91).take 12)] := by
  cases r <;> rfl

/-- Stack-only abstract state. Other arguments are dead in this
projection. A BL records its operands before clobbering volatile registers. -/
abbrev Registers := BodyArguments.State Unit
abbrev Value := BodyArguments.Cell Unit

def inputs : BodyArguments.Inputs Unit := ⟨(),(),(),(),fun _ => (),fun _ => (),()⟩

structure Call where
  pc : Nat
  sp : Nat
  x0 : Value
  x1 : Value
  x2 : Value
  x3 : Value
  x8 : Value

def initial (c : Call) : Registers :=
  ⟨fun i => match i with
    | 0 => c.x0
    | 1 => c.x1
    | 2 => c.x2
    | 3 => c.x3
    | 8 => c.x8
    | 31 => .sp c.sp
    | _ => .dead,fun _ => .dead⟩

def value : Value → Nat
  | .sp p => p
  | _ => 0

def op (s : Registers) (w : Nat) : Option Registers := do
  if w = 0x14000001 then return s
  if w = 0x92800008 then return BodyArguments.put s 8 (.num (2^64-1))
  if w = 0x52a01009 then return BodyArguments.put s 9 (.num 8388608)
  if w/2^22 = 0x39000000/2^22 then
    let .sp p := s.reg (w/32%32) | none
    let addr := p + w/1024%4096
    guard (addr = decoderSP+0x173f ∨ plansSP+0x105d ≤ addr ∧ addr ≤ plansSP+0x105f)
    return s
  BodyArguments.step inputs s w

/-- The supplied blocks are successful execution slices. Recognize each
Result discriminator and check the taken success edge against the next
block, separately from the arithmetic supplying the call operands. -/
def gate : Block → Option (Nat × Block)
  | .axt60 => some (6,.axt91)
  | .effect60 => some (6,.effect91)
  | .decoder67 => some (6,.decoder98)
  | .decoder174 => some (8,.decoder208)
  | .deepTry0 => some (6,.deepTry34)
  | .plansTry0 => some (7,.plansTry35)
  | .decodedTry0 => some (7,.decodedTry35)
  | .planTry0 => some (6,.planTry30)
  | .canonical27 => some (4,.canonical50)
  | .preflight207 => some (6,.preflight240)
  | .plans21 => some (8,.plans71)
  | .plans233 => some (4,.plans263)
  | .okOrElse0 => some (6,.okOrElse11)
  | _ => none

def success (pc dst : Nat) (ws : List Nat) : Bool :=
  match ws with
  | [0xf9400008,0xb1000508,0x9a9f07e8,0x37000048] => pc+20 == dst
  | [ldr,0xd2800008,0xb1000529,0x9a9f1508,t,b] =>
    ldr/2^22 == 0xf9400000/2^22 && ldr%32 == 9 && t/2^19 == 0x37000000/2^19 &&
      t%32 == 8 && b/2^26 == 5 && pc+20+4*(b%2^26) == dst
  | [ldr,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,t,b] =>
    ldr/2^22 == 0x79400000/2^22 && ldr%32 == 8 && t/2^19 == 0x37000000/2^19 &&
      t%32 == 8 && b/2^26 == 5 && pc+24+4*(b%2^26) == dst
  | [0x3945a3e8,0x53001d08,0x7103fd08,0x9a9f07e8,0x37000048,b] =>
    b/2^26 == 5 && pc+20+4*(b%2^26)+4 == dst
  | _ => false

/-- The conditional branch must read the result of the producer.
None of these checks presupposes that padding in a record is readable. -/
def tested (b : Block) (s : Registers) (ldr : Nat) : Bool :=
  let base := value (s.reg (ldr/32%32))
  let unit := match b with
    | .plans21 | .plans233 | .planTry0 => 2
    | .canonical27 => 1
    | _ => 8
  let addr := base+unit*(ldr/1024%4096)
  match b with
  | .axt60 | .effect60 => addr == closureSP+0x670
  | .decoder67 => addr == decoderSP+0x378
  | .decoder174 => addr == decoderSP+0x810
  | .preflight207 => addr == checkSP+0xb88
  | .canonical27 => addr == noritoSP+0x168
  | .plans21 => addr == plansSP+0x180
  | .plans233 => addr == plansSP+0xec0
  | _ => base != 0 && addr == value (s.reg 0)

abbrev Scan := Registers × List Call

def line (acc : Scan) (pos w : Nat) : Option Scan := do
  let (s,cs) := acc
  if w/2^26 = 37 then
    let .sp p := s.reg 31 | none
    let c : Call := ⟨Link.branch pos w,p,s.reg 0,s.reg 1,s.reg 2,s.reg 3,s.reg 8⟩
    return (BodyArguments.clobber s,c::cs)
  return (← op s w,cs)

def scan (acc : Scan) (b : Block) : Option Scan := do
  let d := window b
  let n := ((gate b).map Prod.fst).getD d.live.length
  let (s,cs) ← (d.live.take n).zipIdx.foldlM (fun a (w,i) => line a (d.base+4*i) w) acc
  match gate b with
  | none => return (s,cs)
  | some (_,next) =>
    let some ldr := d.live[n]? | none
    guard (tested b s ldr)
    guard (success (d.base+4*n) (window next).base (d.live.drop n))
    return (BodyArguments.put (BodyArguments.put s 8 .dead) 9 .dead,cs)

def collect (c : Call) (bs : List Block) : Option (List Call) := do
  let (_,cs) ← bs.foldlM scan (initial c,[])
  return cs.reverse

def route : Nat → List Block
  | 0x2938 => [.canonical0,.canonical10,.canonical27,.canonical50]
  | 0x1d3e14 => [.intoValue0]
  | 0x1d3e68 => [.takeValue0]
  | 0x198ce8 => [.take0]
  | 0x8e4c => [.okOrElse0,.okOrElse11]
  | 0x19b8ec => [.plans0,.plans21,.plans71,.plans99,.plans185,.plans193,.plans195,
      .plans224,.plans233,.plans263]
  | 0x241d50 => [.preflight0,.preflight207,.preflight240,.preflight544]
  | 0x20c300 => [.decoder0,.decoder67,.decoder98,.decoder174,.decoder208]
  | 0x391258 => [.deepTry0,.deepTry34]
  | 0x390d9c => [.plansTry0,.plansTry35]
  | 0x390cd0 => [.decodedTry0,.decodedTry35]
  | 0x392f04 => [.planTry0,.planTry30]
  | _ => []

/-- Stop at the producer of each separately proved layer. Require
the exact receiving address even at those boundaries. -/
def boundary (c : Call) : Bool :=
  let a := value c.x0
  let b := value c.x8
  match c.pc with
  | 0x20c300 => b == decodedResult && c.sp == closureSP
  | 0x2938 => b == inputProof && c.sp == decoderSP
  | 0x241d50 => a == decoderSP+0x248 && b == inputPlans && c.sp == decoderSP
  | 0x19b8ec => b == checkSP+0xea0 && c.sp == checkSP
  | 0x1d3ea4 => b == noritoSP+0x38
  | 0x41c0 => value c.x3 == noritoSP+0x38 && b == noritoSP+0x1c8
  | 0x3bdd68 => a == noritoSP+0x1c8 && b == noritoSP+0x168
  | 0x241a00 => b == plansSP+0x1e8 || b == plansSP+0xf28
  | 0x8f084 => b == plansSP+0x330
  | 0x1997ec => b == plansSP+0x3a8
  | _ => false

def expand (full : Bool) : Nat → Call → Option (List Transfer)
  | 0,_ => none
  | fuel+1,c => do
    if c.pc = 0x3be380 then
      let .sp dst := c.x0 | none
      let .sp src := c.x1 | none
      let .num n := c.x2 | none
      return [⟨src,dst,n⟩]
    let bs := route c.pc
    if boundary c then
      if !full || bs.isEmpty then return []
    else
      guard (c.pc ≠ 0x20c300 ∧ c.pc ≠ 0x2938 ∧ c.pc ≠ 0x241d50 ∧ c.pc ≠ 0x19b8ec)
    guard (bs.head?.map (fun b => (window b).base) = some c.pc)
    return (← (← collect c bs).mapM (expand full fuel)).flatten

def layer (pc sp out : Nat) (bs : List Block) : Option (List Transfer) := do
  let c : Call := ⟨pc,sp,.dead,.dead,.dead,.dead,.sp out⟩
  let cs ← collect c bs
  return (← cs.mapM (expand false 5)).flatten

theorem norito :
    layer 0x2938 decoderSP inputProof (route 0x2938) = some canonical := by decide +kernel

theorem new_plans :
    layer 0x19b8ec checkSP (checkSP+0xea0) (route 0x19b8ec) = some opening := by decide +kernel

theorem checked_plans :
    layer 0x241d50 decoderSP inputPlans (route 0x241d50) = some preflight := by decide +kernel

theorem decoded :
    layer 0x20c300 closureSP decodedResult (route 0x20c300) = some construction := by decide +kernel

theorem committed (r : Native.Abi.Relation) :
    layer (BodyLink.base r .closure) closureSP 0 (closures r) = some continuation := by
  cases r <;> decide +kernel

/-- Start after the two producers have materialized their Results. -/
def consumer (r : Native.Abi.Relation) (m : ReturnBytes.Memory) : Option ReturnBytes.Memory := do
  let a ← layer 0x20c300 closureSP decodedResult (route 0x20c300)
  let b ← layer (BodyLink.base r .closure) closureSP 0 (closures r)
  return execute (a ++ b) m

theorem consumer_eq (r : Native.Abi.Relation) (m : ReturnBytes.Memory) :
    consumer r m = some (move m) := by
  rw [consumer,decoded,committed]
  rfl

/-- Expand calls at all four layer boundaries in the order they occur,
including preflight between the two Result values. -/
def trace (r : Native.Abi.Relation) : Option (List Transfer) := do
  let c : Call := ⟨BodyLink.base r .closure,closureSP,.dead,.dead,.dead,.dead,.dead⟩
  let cs ← collect c (closures r)
  return (← cs.mapM (expand true 8)).flatten

theorem chronological (r : Native.Abi.Relation) : trace r = some allMoves := by
  cases r <;> decide +kernel

def replayMoves (r : Native.Abi.Relation) (m : ReturnBytes.Memory) :=
  (trace r).map fun steps => execute steps m

theorem restored_header (r : Native.Abi.Relation) (m : ReturnBytes.Memory)
    (t : DecodedRecipe.Task) (mem : t ∈ DecodedRecipe.proof ++ DecodedRecipe.plans) :
    let p := proofSlot+t.field.offset
    let x := piece (owner t.field.offset)
    (replayMoves r m).bind (fun after => DecodedHeap.header after p) =
      DecodedHeap.header m (x.src+(p-x.dst)) := by
  dsimp only
  rw [replayMoves,chronological,Option.map_some,Option.bind_some]
  exact restored m t mem

theorem preserved_heap (r : Native.Abi.Relation) (m : ReturnBytes.Memory) (i : Nat)
    (heap : BodyArguments.entrySP ≤ i) :
    (replayMoves r m).bind (fun after => after i) = m i := by
  rw [replayMoves,chronological,Option.map_some,Option.bind_some]
  exact outside _ _ layout.1 _ heap

/-- The nine 64-bit discriminant reads, indexed by the number of
completed copies. The other Try arms use explicit byte or halfword tags. -/
inductive Niche where
  | taken | proofTry | proofOk | checkTry | checkOk | plansTry | plansOk | decodedTry | decodedOk
  deriving DecidableEq, Repr

structure Site where
  count : Nat
  addr : Nat
  record : Piece
  code : Block

def site (r : Native.Abi.Relation) : Niche → Site
  | .taken => ⟨3,takeSP+0x10,.deep,.okOrElse0⟩
  | .proofTry => ⟨5,inputProof,.deep,.deepTry0⟩
  | .proofOk => ⟨7,decoderSP+0x378,.deep,.decoder67⟩
  | .checkTry => ⟨24,checkSP+0xea0,.initial,.plansTry0⟩
  | .checkOk => ⟨26,checkSP+0xb88,.initial,.preflight207⟩
  | .plansTry => ⟨30,inputPlans,.initial,.plansTry0⟩
  | .plansOk => ⟨32,decoderSP+0x810,.initial,.decoder174⟩
  | .decodedTry => ⟨37,decodedResult,.deep,.decodedTry0⟩
  | .decodedOk => ⟨39,closureSP+0x670,.deep,
    match r with | .transfer => .axt60 | .effect => .effect60⟩

theorem before_test (r : Native.Abi.Relation) (x : Niche) :
    let a := site r x
    origin (allMoves.take a.count).reverse a.addr 24 = some (piece a.record).src := by
  cases r <;> cases x <;> decide +kernel

/-- ADDS sets Z on wrapping addition. CSET NE jumps to the Some
path for the option. CSINC NE with zero inputs jumps on error for
Result. Both observed TBNZ instructions skip the next instruction. -/
def nextPC (b : Block) (z : Bool) : Option Nat := do
  let (n,_) ← gate b
  let pc := (window b).base+4*n
  match (window b).live.drop n with
  | [0xf9400008,0xb1000508,0x9a9f07e8,0x37000048] =>
    return if z then pc+16 else pc+20
  | [_,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,j] =>
    return if z then pc+24 else pc+20+4*(j%2^26)
  | _ => none

def expectedPC (b : Block) : Option Nat :=
  (gate b).map fun g => (window g.2).base

theorem discriminate (r : Native.Abi.Relation) (x : Niche) :
    let b := (site r x).code
    nextPC b false = expectedPC b ∧ (expectedPC b).isSome = true ∧
      nextPC b true ≠ expectedPC b := by
  cases r <;> cases x <;> decide +kernel

def testPC (r : Native.Abi.Relation) (x : Niche) (m : ReturnBytes.Memory) : Option Nat := do
  let a := site r x
  let xs ← trace r
  let w ← ReportDrop.word (execute (xs.take a.count) m) a.addr
  nextPC a.code (decide ((w+1)%2^64 = 0))

/-- A valid backing allocation forces the capacity below the niche.
The first vector of DeepProof or of the initial multiproof supplies
the actual loaded word, even after the two records are joined. -/
theorem success_pc (r : Native.Abi.Relation) (x : Niche) (m : ReturnBytes.Memory)
    (q : DecodedHeap.Request)
    (present : DecodedHeap.header m (piece (site r x).record).src = some q.header)
    (stride : 0 < q.stride) (size : q.bytes < 2^63) :
    testPC r x m = expectedPC (site r x).code := by
  let a := site r x
  have capacity := (DecodedHeap.header_iff _ _ _).mp present |>.1
  have word : ReportDrop.word (execute (allMoves.take a.count) m) a.addr =
      some q.header.capacity := by
    unfold ReportDrop.word at *
    rw [load_eq _ m a.addr (piece a.record).src 8 (by
      intro i hi
      exact origin_ok m (allMoves.take a.count).reverse a.addr (piece a.record).src
        24 (before_test r x) i (by omega))]
    exact capacity
  have low := Nat.le_mul_of_pos_right q.header.capacity stride
  unfold DecodedHeap.Request.bytes at size
  have nz : decide ((q.header.capacity+1)%2^64 = 0) = false := by
    rw [Nat.mod_eq_of_lt (by omega)]
    simp
  change ReportDrop.word (execute (allMoves.take (site r x).count) m)
    (site r x).addr = some q.header.capacity at word
  simp only [testPC,chronological,bind,Option.bind_some,word,nz]
  exact (discriminate r x).1

end Fastpq.Security.DecodeObject
