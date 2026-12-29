import FastpqDecodeObject
import FastpqPlanMoves

/-! Paired SIMD and scalar copies in the q77 opening-plan producers.
We use the successful constructor and array-builder windows only. The
collector supplies a Vec with five elements, and each clone and extend
has returned successfully. A call preserves other live slots. The local
scratch names of PlanMoves stand for each separate activation. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofPlan {
namespace Fastpq.Security.PlanObject
open DecodeMoves (Transfer piece plansSP checkSP)
open PlanMoves
open DecodeObject (Window Call Registers Value initial value inputs)
open Link.TextLink
set_option maxRecDepth 16384
set_option maxHeartbeats 8000000

-- Captured by scripts/formal/fastpq_plan_moves.py.
inductive Block where
  | plans0 | plans21 | plans99 | plans137 | plans170 | plans193 | plans218 | plans224 | plan0 | plan34 | ctor0 | ctor778 | ctor803 | round0 | round11 | fromFn0 | tryFn0 | loop0 | loop31 | loop59 | loop90 | wrap0 | index0 | index23 | index42 | branchVec0 | array0 | into0 | arrayTry0 | arrayTry24 | arrayTry33 | expect0 | expect27
  deriving DecidableEq, Repr

def target : Nat → Option Nat
  | 14252 => some 0x738f4
  | 15363 => some 0x7ea30
  | 15513 => some 0x847a4
  | 15652 => some 0x8f084
  | 18922 => some 0x149b60
  | 19159 => some 0x14c9fc
  | 19229 => some 0x14fcf8
  | 3773 => some 0x180b74
  | 4205 => some 0x180c4c
  | 21137 => some 0x1997ec
  | 554 => some 0x19b8ec
  | 1068 => some 0x1e6050
  | 22646 => some 0x2091f4
  | 4459 => some 0x241a00
  | 701 => some 0x304fdc
  | 1180 => some 0x305190
  | 761 => some 0x305a4c
  | 25217 => some 0x34c364
  | 25804 => some 0x364794
  | 25939 => some 0x36a810
  | 26020 => some 0x36b834
  | 26998 => some 0x38d4c4
  | 28445 => some 0x3b9ae4
  | 28911 => some 0x3bb098
  | 29688 => some 0x3bd0cc
  | 29813 => some 0x3bd624
  | 30121 => some 0x3be380
  | _ => none

def window : Block → Window
  | .plans0 => ⟨1714572,1685740,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd10703ff,0x912343e9,0xf9004fe9,0xaa0803e9,0xf9404fe8,0xf90053e9,0xf90057e0,0xf9005be1],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd10703ff,0x912343e9,0xf9004fe9,0xaa0803e9,0xf9404fe8,0xf90053e9,0xf90057e0,0xf9005be1]⟩
  | .plans21 => ⟨1714656,1685824,[0x9107a3e8,0xf9004be8,0x52a01009,0xaa0903e0,0x94000000],[(6352536,1714672,0x2d00116b)],[0x9107a3e8,0xf9004be8,0x52a01009,0xaa0903e0,0x9402982c]⟩
  | .plans99 => ⟨1714968,1686136,[0x910cc3e8,0x910c63e0,0x94000000],[(6352424,1714976,0x2d003d24)],[0x910cc3e8,0x910c63e0,0x97fbcd81]⟩
  | .plans137 => ⟨1715120,1686288,[0x911f43e8,0x9120e3e0,0x94000000,0x14000001,0x911da3e8,0x911f43e0,0x94000000,0x14000001,0x794ed3e8,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000013],[(6352384,1715128,0x2d0049ea),(6352376,1715144,0x2d006976)],[0x911f43e8,0x9120e3e0,0x97feb812,0x14000001,0x911da3e8,0x911f43e0,0x9407c667,0x14000001,0x794ed3e8,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000013]⟩
  | .plans170 => ⟨1715252,1686420,[0xf9404fe8,0x911da3e9,0x3cc08120,0x3d800100,0xf943c3e9,0xf90473e9,0x3dc00100,0x914007e0,0x9101c000,0x3d81e900,0xf94473e8,0xf90843e8,0x911623e8,0x94000000,0x14000001,0x910ea3e8,0x911623e0],[(6352328,1715304,0x2d006281)],[0xf9404fe8,0x911da3e9,0x3cc08120,0x3d800100,0xf943c3e9,0xf90473e9,0x3dc00100,0x914007e0,0x9101c000,0x3d81e900,0xf94473e8,0xf90843e8,0x911623e8,0x9406c1e7,0x14000001,0x910ea3e8,0x911623e0]⟩
  | .plans193 => ⟨1715344,1686512,[0x94000000],[(6352288,1715344,0x2d005291)],[0x97fff6ff]⟩
  | .plans218 => ⟨1715444,1686612,[0x913ca3e8,0x52800029,0xaa0903e2,0xaa0203e0],[],[0x913ca3e8,0x52800029,0xaa0903e2,0xaa0203e0]⟩
  | .plans224 => ⟨1715468,1686636,[0x94000000],[(6352240,1715468,0x2d00116b)],[0x94029765]⟩
  | .plan0 => ⟨2394788,2365952,[0xd101c3ff,0xa9067bfd,0x910183fd,0xf9000be8,0xf9000fe0,0xf90013e1,0xf90017e2],[],[0xd101c3ff,0xa9067bfd,0x910183fd,0xf9000be8,0xf9000fe0,0xf90013e1,0xf90017e2]⟩
  | .plan34 => ⟨2394924,2366088,[0xf94017e2,0xf94013e1,0xf9400fe0,0xf9400be8,0xf94007e9,0xf85d83aa,0xd10083a3,0x528002eb,0xf81e03ab,0x528009ab,0xf81e83ab,0xf81f03aa,0xf81f83a9,0x94000000],[(6155184,2394976,0x2d00042c)],[0xf94017e2,0xf94013e1,0xf9400fe0,0xf9400be8,0xf94007e9,0xf85d83aa,0xd10083a3,0x528002eb,0xf81e03ab,0x528009ab,0xf81e83ab,0xf81f03aa,0xf81f83a9,0x97fe9165]⟩
  | .ctor0 => ⟨2019568,1990736,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd11fc3ff,0xf94003ff,0x911503e9,0xf9011fe9,0xaa0803e9,0xf9411fe8,0xf90123e9,0xf90127e0,0xf9012be1,0xf9012fe2,0xf90133e3],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd14007ff,0xf94003ff,0xd11fc3ff,0xf94003ff,0x911503e9,0xf9011fe9,0xaa0803e9,0xf9411fe8,0xf90123e9,0xf90127e0,0xf9012be1,0xf9012fe2,0xf90133e3]⟩
  | .ctor778 => ⟨2022680,1993848,[0xf9412fe2,0xf9412be1,0xf9411fe8,0x914007e9,0x91052129,0x3cc08120,0x3d835100,0xf948b3e9,0xf9094be9,0x3dc35100,0x914007e0,0x9104c000,0x3d82fd00,0xf9494be8,0xf908a3e8,0x94000000,0x14000009],[(6255360,2022740,0x2d0070ef)],[0xf9412fe2,0xf9412be1,0xf9411fe8,0x914007e9,0x91052129,0x3cc08120,0x3d835100,0xf948b3e9,0xf9094be9,0x3dc35100,0x914007e0,0x9104c000,0x3d82fd00,0xf9494be8,0xf908a3e8,0x940750f9,0x14000009]⟩
  | .ctor803 => ⟨2022780,1993948,[0x911f63e0,0x94000000,0xf9000be0,0x14000001,0xf94123e8,0xf9411fe9,0xf94113ea,0xf94127eb,0xf9412fec,0xf9400bee,0xf943fbed,0xf90953ec,0xf90957ee,0xf9095bed,0xf9095fec,0x3dc2fd20,0x3d837920,0xf948a3ec,0xf9099bec,0x911b67ec,0x3ccff180,0x3d838120,0xf943f7ec,0xf909abec,0x914007e1,0x910b0021,0xf9097beb,0xf9097fea,0x3dc37920,0x3d836120,0xf9499bea,0xf9096bea,0x3dc38120,0x3c818020,0xf949abea,0xf90977ea,0x3dc35920,0x3d837120,0x3dc35d20,0x3d837520,0x91002100,0x52800c08,0xaa0803e2,0x94000000,0xf94123e9,0x529fffe8,0x79000128,0x9119c3e0,0x94000000,0x14000001],[(6255344,2022784,0x2d005876),(6255336,2022952,0x2d0075a9),(6255328,2022972,0x2d006f1d)],[0x911f63e0,0x94008945,0xf9000be0,0x14000001,0xf94123e8,0xf9411fe9,0xf94113ea,0xf94127eb,0xf9412fec,0xf9400bee,0xf943fbed,0xf90953ec,0xf90957ee,0xf9095bed,0xf9095fec,0x3dc2fd20,0x3d837920,0xf948a3ec,0xf9099bec,0x911b67ec,0x3ccff180,0x3d838120,0xf943f7ec,0xf909abec,0x914007e1,0x910b0021,0xf9097beb,0xf9097fea,0x3dc37920,0x3d836120,0xf9499bea,0xf9096bea,0x3dc38120,0x3c818020,0xf949abea,0xf90977ea,0x3dc35920,0x3d837120,0x3dc35d20,0x3d837520,0x91002100,0x52800c08,0xaa0803e2,0x94075d7e,0xf94123e9,0x529fffe8,0x79000128,0x9119c3e0,0x94074b52,0x14000001]⟩
  | .round0 => ⟨1604844,1576012,[0xd10183ff,0xa9057bfd,0x910143fd,0xf9000be8,0xf90013e1,0xf9000fe2,0x9100a3e0,0x52800508,0xaa0803e2],[],[0xd10183ff,0xa9057bfd,0x910143fd,0xf9000be8,0xf90013e1,0xf9000fe2,0x9100a3e0,0x52800508,0xaa0803e2]⟩
  | .round11 => ⟨1604888,1576056,[0x94000000,0xf94013e1,0xf1001428,0x54000043,0x14000011,0xf9400fe0,0xf94013e9,0x9100a3e8,0xf8697908,0xf90003e8,0x94000000,0xf9400be8,0xaa0003e2,0xf94003e0,0xf90007e2,0xaa0103e2,0xf94007e1,0x94000000],[(6384312,1604888,0x2d0075a9),(6384304,1604928,0x2d0073f8),(6384296,1604956,0x2d00116b)],[0x9408f5c2,0xf94013e1,0xf1001428,0x54000043,0x14000011,0xf9400fe0,0xf94013e9,0x9100a3e8,0xf8697908,0xf90003e8,0x9408f10b,0xf9400be8,0xaa0003e2,0xf94003e0,0xf90007e2,0xaa0103e2,0xf94007e1,0x94030351]⟩
  | .fromFn0 => ⟨614692,585860,[0xd10283ff,0xa9097bfd,0x910243fd,0xf90007e8,0x910063e8,0xf9000be8,0x94000000,0xf94007e0,0xf9400be1,0x52800f08,0xaa0803e2,0x94000000],[(6658096,614716,0x2d003c03),(6658088,614736,0x2d0075a9)],[0xd10283ff,0xa9097bfd,0x910243fd,0xf90007e8,0x910063e8,0xf9000be8,0x97ffbe65,0xf94007e0,0xf9400be1,0x52800f08,0xaa0803e2,0x940cbcb4]⟩
  | .tryFn0 => ⟨547536,518704,[0xd106c3ff,0xa9196ffc,0xa91a7bfd,0x910683fd,0xf9000fe8,0xaa0003e2,0x910083e0,0x528000a8,0xaa0803e1,0x94000000,0x14000001,0x910083e1,0xd10223a0,0xf90003e0,0x52800f08,0xaa0803e2,0xf90007e2,0x94000000,0xf94003e1,0xf94007e2,0x910283e0,0xf9000be0,0x94000000,0xf9400be0,0xf9400fe8,0x94000000],[(6675808,547572,0x2d003c99),(6675800,547604,0x2d0075a9),(6675792,547624,0x2d0075a9),(6675784,547636,0x2d006553)],[0xd106c3ff,0xa9196ffc,0xa91a7bfd,0x910683fd,0xf9000fe8,0xaa0003e2,0x910083e0,0x528000a8,0xaa0803e1,0x94001754,0x14000001,0x910083e1,0xd10223a0,0xf90003e0,0x52800f08,0xaa0803e2,0xf90007e2,0x940cfe43,0xf94003e1,0xf94007e2,0x910283e0,0xf9000be0,0x940cfe3e,0xf9400be0,0xf9400fe8,0x940baf5f]⟩
  | .loop0 => ⟨571460,542628,[0xd10583ff,0xa9146ffc,0xa9157bfd,0x910543fd,0xf90013e2,0xf90017e0,0xf9001be1,0xf9001fff,0x14000001,0xf9401fe8,0xf9401be9,0xeb090108,0x54000063,0x14000001,0x14000006,0xf9401fe1,0x9101c3e8,0x910083e0,0x94000000,0x1400000c],[(6669960,571532,0x2d004b1d)],[0xd10583ff,0xa9146ffc,0xa9157bfd,0x910543fd,0xf90013e2,0xf90017e0,0xf9001be1,0xf9001fff,0x14000001,0xf9401fe8,0xf9401be9,0xeb090108,0x54000063,0x14000001,0x14000006,0xf9401fe1,0x9101c3e8,0x910083e0,0x94032d43,0x1400000c]⟩
  | .loop31 => ⟨571584,542752,[0x910163e8,0x9101c3e0,0x94000000,0x14000001,0x14000001,0x3cc583e0,0x3c9603a0,0xf94037e8,0xf81703a8,0x3cd603a0,0x3d8013e0,0xf85703a8,0xf9002be8,0x3dc013e0,0x3d8027e0,0xf9402be8,0xf90053e8,0xf94017e8,0xf90007e8,0xf9401be8,0xf9000be8,0xf9401fe8,0xf9000fe8,0x14000001,0xf9400be1,0xf9400fe0],[(6669944,571592,0x2d0065a4)],[0x910163e8,0x9101c3e0,0x940b9c03,0x14000001,0x14000001,0x3cc583e0,0x3c9603a0,0xf94037e8,0xf81703a8,0x3cd603a0,0x3d8013e0,0xf85703a8,0xf9002be8,0x3dc013e0,0x3d8027e0,0xf9402be8,0xf90053e8,0xf94017e8,0xf90007e8,0xf9401be8,0xf9000be8,0xf9401fe8,0xf9000fe8,0x14000001,0xf9400be1,0xf9400fe0]⟩
  | .loop59 => ⟨571696,542864,[0x94000000,0x14000001,0xf94007e8,0xf9400fe9,0x5280030a,0x9b0a7d29,0x8b090109,0x3dc027e0,0x3c9c03a0,0xf94053e8,0xf81d03a8,0x3cdc03a0,0x3c9a03a0,0xf85d03a8,0xf81b03a8,0x3cda03a0,0x3c9803a0,0xf85b03a8,0xf81903a8,0x3cd803a0,0x3d800120,0xf85903a8,0xf9000928,0xf9401fe8,0xf90003e8,0x14000001,0xf94003e0,0x52800028,0xaa0803e1],[(6669920,571696,0x2d0002f9)],[0x940a046f,0x14000001,0xf94007e8,0xf9400fe9,0x5280030a,0x9b0a7d29,0x8b090109,0x3dc027e0,0x3c9c03a0,0xf94053e8,0xf81d03a8,0x3cdc03a0,0x3c9a03a0,0xf85d03a8,0xf81b03a8,0x3cda03a0,0x3c9803a0,0xf85b03a8,0xf81903a8,0x3cd803a0,0x3d800120,0xf85903a8,0xf9000928,0xf9401fe8,0xf90003e8,0x14000001,0xf94003e0,0x52800028,0xaa0803e1]⟩
  | .loop90 => ⟨571820,542988,[0x94000000,0x14000001,0xf94003e8,0x91000508,0xf9001fe8,0x17ffffaa],[(6669896,571820,0x2d0002bd)],[0x940a01b4,0x14000001,0xf94003e8,0x91000508,0xf9001fe8,0x17ffffaa]⟩
  | .wrap0 => ⟨1404312,1375480,[0xd100c3ff,0xa9027bfd,0x910083fd,0xf90003e8,0x910023e8,0x94000000,0xf94003e9,0x3cc083e0,0x3d800120,0xf9400fe8,0xf9000928],[(6440680,1404332,0x2d000ebd)],[0xd100c3ff,0xa9027bfd,0x910083fd,0xf90003e8,0x910023e8,0x9400c39a,0xf94003e9,0x3cc083e0,0x3d800120,0xf9400fe8,0xf9000928]⟩
  | .index0 => ⟨1604628,1575796,[0xd103c3ff,0xa90e7bfd,0x910383fd,0xf90007e8,0xf9001be0,0x9100e3e8,0xf9000be8,0xf9001fe1,0xf9400000],[],[0xd103c3ff,0xa90e7bfd,0x910383fd,0xf90007e8,0xf9001be0,0x9100e3e8,0xf9000be8,0xf9001fe1,0xf9400000]⟩
  | .index23 => ⟨1604720,1575888,[0xf94017e0,0x910103e8,0x94000000,0xf9401be0,0xf9400000,0x94000000,0x1400000d],[(6384360,1604728,0x2d004ad7),(6384352,1604740,0x2d006f1d)],[0xf94017e0,0x910103e8,0x97ff2f89,0xf9401be0,0xf9400000,0x9408e3c0,0x1400000d]⟩
  | .index42 => ⟨1604796,1575964,[0xf94007e8,0xf9401be9,0xf940012b,0x3dc013e0,0x3d800160,0xf9402bea,0xf900096a,0xf9400120,0x94000000],[(6384336,1604828,0x2d007475)],[0xf94007e8,0xf9401be9,0xf940012b,0x3dc013e0,0x3d800160,0xf9402bea,0xf900096a,0xf9400120,0x9408f27a]⟩
  | .branchVec0 => ⟨3614936,3586100,[0xd10083ff,0xaa0803e9,0x3dc00000,0x3d8003e0,0xf9400808,0xf9000be8,0x3dc003e0,0x3d800120,0xf9400be8,0xf9000928],[],[0xd10083ff,0xaa0803e9,0x3dc00000,0x3d8003e0,0xf9400808,0xf9000be8,0x3dc003e0,0x3d800120,0xf9400be8,0xf9000928]⟩
  | .array0 => ⟨3610804,3581968,[0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e8,0xaa0003e1,0xf94007e0,0x52800f08,0xaa0803e2,0x94000000],[(5804536,3610836,0x2d0075a9)],[0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e8,0xaa0003e1,0xf94007e0,0x52800f08,0xaa0803e2,0x94014ed4]⟩
  | .into0 => ⟨3486728,3457892,[0xa9bf7bfd,0x910003fd,0x94000000],[(5839760,3486736,0x2d0064cc)],[0xa9bf7bfd,0x910003fd,0x9400610a]⟩
  | .arrayTry0 => ⟨3586104,3557268,[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd10883ff,0xf9000be8,0xf9000fe0,0xf9400808,0xf1001508,0x54000061,0x14000001,0x1400000e],[],[0xa9be6ffc,0xa9017bfd,0x910043fd,0xd10883ff,0xf9000be8,0xf9000fe0,0xf9400808,0xf1001508,0x54000061,0x14000001,0x1400000e]⟩
  | .arrayTry24 => ⟨3586200,3557364,[0x14000001,0xf9400fe8,0xf9400108,0xf81e83a8,0x14000001,0xf85e83a1,0xd2800000],[],[0x14000001,0xf9400fe8,0xf9400108,0xf81e83a8,0x14000001,0xf85e83a1,0xd2800000]⟩
  | .arrayTry33 => ⟨3586236,3557400,[0x94000000,0x14000001,0xf9400fe8,0xf900091f,0xf9400501,0x9100e3e0,0xf90003e0,0x52803c08,0xaa0803e2,0xf90007e2,0x94000000,0xf9400be0,0xf94003e1,0xf94007e2,0x94000000,0xf9400fe0,0x94000000,0x14000001],[(5811224,3586236,0x2d00049c),(5811216,3586276,0x2d0075a9),(5811208,3586292,0x2d0075a9),(5811200,3586300,0x2d0037ac)],[0x97fe825e,0x14000001,0xf9400fe8,0xf900091f,0xf9400501,0x9100e3e0,0xf90003e0,0x52803c08,0xaa0803e2,0xf90007e2,0x940166d0,0xf9400be0,0xf94003e1,0xf94007e2,0x940166cc,0xf9400fe0,0x97f43c27,0x14000001]⟩
  | .expect0 => ⟨1706124,1677292,[0xd101c3ff,0xa9067bfd,0x910183fd,0xf90007e8,0xf9000be0,0xf9000fe1,0xf90013e2,0xf90017e3,0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x1400000e],[],[0xd101c3ff,0xa9067bfd,0x910183fd,0xf90007e8,0xf9000be0,0xf9000fe1,0xf90013e2,0xf90017e3,0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,0x1400000e]⟩
  | .expect27 => ⟨1706232,1677400,[0xf9400be1,0xf94007e0,0x52803c08,0xaa0803e2,0x94000000],[(6354520,1706248,0x2d0075a9)],[0xf9400be1,0xf94007e0,0x52803c08,0xaa0803e2,0x940892c6]⟩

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

/-- Operand log for the projection. Addresses are relative to the chosen
activation. The call log records the tracked operands of x0, x1, x2 and x8.
Zero denotes an untracked argument or a literal zero.
The scalar lane records a copy only for an adjacent load and store using
the same register. The q0 lane can span intervening integer arithmetic. -/
structure Seen where
  pc : Nat
  sp : Nat
  a : Nat
  b : Nat
  c : Nat
  out : Nat
  deriving DecidableEq, Repr

structure Trace where
  copies : List Transfer := []
  calls : List Seen := []
  tags : List (Nat × Nat) := []
  deriving DecidableEq, Repr

structure State where
  cpu : Registers
  q : Option Nat := none
  last : Option (Nat × Nat) := none
  log : Trace := {}

def start (sp out : Nat) (a b c : Value := .dead) : State :=
  ⟨initial ⟨0,sp,a,b,c,.dead,.sp out⟩,none,none,{}⟩

def set (s : State) (addr : Nat) (v : Value) := {s with cpu := BodyArguments.write s.cpu addr v}

def operand : Value → Nat
  | .num n | .sp n => n
  | _ => 0

def moved (s : State) (src dst n : Nat) : State :=
  {s with log := {s.log with copies := s.log.copies ++ [⟨src,dst,n⟩]}}

def unscaled (base w : Nat) : Option Nat := do
  let delta := w/4096%512
  if delta < 256 then return base+delta
  guard (512 ≤ base+delta)
  return base+delta-512

def instruction (old : State) (pc w : Nat) : Option State := do
  let s := {old with last := none}
  let r := s.cpu
  let d := w%32
  let b := r.reg (w/32%32)
  let arg := fun i => operand (r.reg i)
  if w/2^26 = 37 then
    let dest := Link.branch pc w
    let .sp sp := r.reg 31 | none
    let recd : Seen := ⟨dest,sp,arg 0,arg 1,arg 2,arg 8⟩
    let t := {s with cpu := BodyArguments.clobber r, q := none, log := {s.log with calls := s.log.calls ++ [recd]}}
    if dest ≠ 0x3be380 then return t
    let .sp dst := r.reg 0 | none
    let .sp src := r.reg 1 | none
    let .num n := r.reg 2 | none
    return moved t src dst n
  if w = 0xa9bf7bfd then
    let .sp sp := r.reg 31 | none
    guard (16 ≤ sp)
    return {s with cpu := BodyArguments.put r 31 (.sp (sp-16))}
  if w = 0x9b0a7d29 then
    let .num i := r.reg 9 | none
    let .num n := r.reg 10 | none
    guard (i*n < 2^64)
    return {s with cpu := BodyArguments.put r 9 (.num (i*n))}
  if w = 0x8b090109 then
    let .sp a := r.reg 8 | none
    let .num delta := r.reg 9 | none
    guard (a+delta < 2^64)
    return {s with cpu := BodyArguments.put r 9 (.sp (a+delta))}
  if w = 0x91000508 then
    let .num i := r.reg 8 | none
    guard (i+1 < 2^64)
    return {s with cpu := BodyArguments.put r 8 (.num (i+1))}
  if w = 0xd2800000 then return {s with cpu := BodyArguments.put r 0 (.num 0)}
  if w = 0x79000128 then
    let .sp a := b | none
    let .num v := r.reg d | none
    return {s with log := {s.log with tags := s.log.tags ++ [(a,v%65536)]}}
  let key := w/2^22
  let k := w &&& 0xffe00c00
  let imm := w/1024%4096
  let wide := key = 0x3dc00000/2^22 ∨ key = 0x3d800000/2^22
  if wide ∨ k = 0x3cc00000 ∨ k = 0x3c800000 then
    guard (d = 0)
    let .sp a := b | none
    let p ← if wide then some (a+16*imm) else unscaled a w
    if key = 0x3dc00000/2^22 ∨ k = 0x3cc00000 then return {s with q := some p}
    return moved s (← s.q) p 16
  if key = 0xf9400000/2^22 ∨ k = 0xf8400000 then
    let .sp a := b | none
    let p ← if k = 0xf8400000 then unscaled a w else some (a+8*imm)
    guard (d ≠ 31 ∨ w = 0xf94003ff)
    if d = 31 then return s
    return {s with cpu := BodyArguments.put r d (r.mem p),last := some (d,p)}
  if key = 0xf9000000/2^22 ∨ k = 0xf8000000 then
    let .sp a := b | none
    let p ← if k = 0xf8000000 then unscaled a w else some (a+8*imm)
    let t := set s p (if d = 31 then .num 0 else r.reg d)
    match old.last with
    | some (reg,src) => if reg = d then return moved t src p 8 else return t
    | none => return t
  return {s with cpu := ← DecodeObject.op r w}

def run (s : State) (b : Block) (lo : Nat := 0) (hi : Nat := 1024) : Option State := do
  let d := window b
  guard (lo ≤ d.live.length ∧ (hi = 1024 ∨ lo ≤ hi ∧ hi ≤ d.live.length))
  ((d.live.take hi).drop lo).zipIdx.foldlM (fun a (w,i) =>
    instruction a (d.base+4*(lo+i)) w) s

def log (x : Option State) := x.map State.log

/-- Follow the sret register through the limits wrapper into the constructor.
The computed work bounds at SP+8 and FP-40 are untracked. -/
def plan (out : Nat) : Option State := do
  let s ← run (start (ctorSP+0x1810+0x70) out) .plan0
  run s .plan34

def construct (out : Nat) : Option State := do
  let s ← run (start (ctorSP+0x1810) out) .ctor0
  let s ← run s .ctor778 0 16
  run s .ctor803

def expectedCtor (out : Nat) : Trace :=
  let s := ctorSP
  let xs := constructor out
  let extra : List Transfer := [⟨s+0x12a0,s+0x1300,16⟩,⟨s+0x12b0,s+0x1310,16⟩]
  ⟨splitVec (s+0x1150) (s+0x1280) ++ splitVec (s+0x1280) (s+0x1130) ++
     xs.take 8 ++ extra ++ xs.drop 8,
   [⟨0x3bb098,s,s+0x1130,0,0,0⟩,⟨0x2091f4,s,s+0x7d8,0,0,0⟩,
    ⟨0x3be380,s,out+8,s+0x12c0,96,96⟩,⟨0x3b9ae4,s,s+0x670,0,0,65535⟩],[(out,65535)]⟩

def outcomes := [plansSP+0x1e8,resultSlot,plansSP+0xf28]

def passed (out : Nat) : Bool :=
  decide (log (plan out) = some ⟨[],[⟨0x1e6050,ctorSP+0x1810,0,0,0,out⟩],[]⟩ ∧
    log (construct out) = some (expectedCtor out))

theorem constructors : outcomes.all passed = true := by decide +kernel

/-- The opening-plan caller supplies the sret addresses for its initial
and terminal constructors and for both arrays. Also recover the movement
of the intermediate Vec<MultiproofPlan> into try_into. -/
def caller : Option State := do
  let s ← run (start checkSP (checkSP+0xea0)) .plans0
  let s ← run s .plans21
  let s ← run s .plans99
  let s ← run s .plans137 0 8
  let s ← run s .plans170
  let s ← run s .plans193
  let s ← run s .plans218
  run s .plans224

/-- The round closure obtains its slice from Deref. It preserves the
hidden Result pointer across that call. -/
def roundCall : Option State := do
  let s ← run (start (ctorSP+0x1810+0x70+0x60) resultSlot) .round0 0 6
  run {s with cpu := BodyArguments.clobber s.cpu} .round11 10

def convert : Option State := do
  let p := plansSP
  let entry ← run (start p (p+0x588) (.sp (p+0x1070))) .into0
  let s := start (p-0x10) (p+0x588) (.sp (p+0x1070))
  let s := {s with log := entry.log}
  let s := set (set s (p+0x1078) (.sp dataSlot)) (p+0x1080) (.num 5)
  let s ← run s .arrayTry0 0 7
  let .num 5 := s.cpu.reg 8 | none
  let s ← run s .arrayTry24 1 4
  let s ← run s .arrayTry24 5
  let s ← run s .arrayTry33
  let .num 0 := s.cpu.mem (p+0x1080) | none
  return s

def expectArray : Option State := do
  let s ← run (start plansSP (piece .rounds).src (.sp (plansSP+0x588))) .expect0 0 8
  run s .expect27

def fromFn := run (start plansSP (piece .indices).src (.sp (plansSP+0x318))) .fromFn0
def tryFn := run (start fromSP (fromSP+0x18) (.sp (plansSP+0x318))) .tryFn0
def array := run (start trySP (fromSP+0x18) (.sp (trySP+0xa0))) .array0
def wrap := run (start loopSP (loopSP+0x70) (.sp (loopSP+0x20))) .wrap0
def branchVec := run (start loopSP (loopSP+0x58) (.sp (loopSP+0x70))) .branchVec0

def current := plansSP+0x318
def closure : Option State := do
  let s := start (loopSP-0x30) cloneSlot (.sp (loopSP+0x20))
  let s ← run (set s (loopSP+0x20) (.sp current)) .index0
  let s ← run {s with cpu := BodyArguments.clobber s.cpu} .index23 0 6
  run s .index42

def loopStart := run (start trySP 0 (.sp (trySP+0x20)) (.num 5) (.sp current)) .loop0 0 9

/-- At the loop head x8 and x9 receive the guard count and array
capacity. Each body computes the destination with MUL and ADD and
increments the stored guard count after the last store. -/
def iteration (s : State) : Option State := do
  let s ← run s .loop0 9 11
  let .num i := s.cpu.reg 8 | none
  let .num n := s.cpu.reg 9 | none
  guard (i < n)
  let s ← run s .loop0 15 19
  let s ← run s .loop31
  let s ← run s .loop59
  run s .loop90 0 5

def visits : Option (List Trace) := do
  let mut s ← loopStart
  let mut traces := []
  for k in List.range 5 do
    let .num i := s.cpu.mem (loopSP+0x38) | none
    guard (i = k)
    s ← iteration {s with log := {}}
    traces := s.log :: traces
  let t ← run s .loop0 9 11
  let .num 5 := t.cpu.reg 8 | none
  let .num 5 := t.cpu.reg 9 | none
  return traces.reverse

def expectedVisit (i : Nat) : Trace :=
  let s := loopSP
  let moves := (indexMoves i).drop 6
  let spills : List Transfer :=
    [⟨s+0x28,s+8,8⟩,⟨s+0x30,s+0x10,8⟩,⟨s+0x38,s+0x18,8⟩]
  ⟨moves.take 6 ++ spills ++ moves.drop 6 ++ [⟨s+0x38,s,8⟩],
    [⟨0x14fcf8,s,s+0x20,i,if i = 0 then current else 0,s+0x70⟩,
     ⟨0x36b834,s,s+0x70,0,0,s+0x58⟩,⟨0x305a4c,s,i,5,0,i⟩,
     ⟨0x304fdc,s,i,1,0,1⟩],[]⟩

theorem iterations : visits = some ((List.range 5).map expectedVisit) := by decide +kernel

theorem clone_return :
    let s := loopSP
    let c := s-0x30-0xf0
    log closure = some ⟨splitVec (c+0x40) current,
      [⟨0x14c9fc,c,0,0,0,c+0x40⟩,⟨0x3b9ae4,c,current,0,0,0⟩,
       ⟨0x3bd624,c,current,0,0,cloneSlot⟩],[]⟩ ∧
    log wrap = some ⟨splitVec cloneSlot (s+0x70),
      [⟨0x180b74,s-0x30,s+0x20,0,0,cloneSlot⟩],[]⟩ ∧
    log branchVec = some ⟨splitVec (s+0x70) (s-0x20) ++ splitVec (s-0x20) (s+0x58),[],[]⟩ := by
  decide +kernel

theorem indices_return :
    let s := trySP
    let t := fromSP
    log tryFn = some ⟨fromArray.take 2,
      [⟨0x847a4,s,s+0x20,5,current,5⟩,⟨0x3be380,s,s+0x118,s+0x20,120,120⟩,
       ⟨0x3be380,s,s+0xa0,s+0x118,120,0⟩,⟨0x36a810,s,s+0xa0,0,0,t+0x18⟩],[]⟩ ∧
    log array = some ⟨(fromArray.drop 2).take 1,[⟨0x3be380,s-0x20,t+0x18,s+0xa0,120,120⟩],[]⟩ ∧
    log fromFn = some ⟨fromArray.drop 3,[⟨0x7ea30,t,current,0,0,t+0x18⟩,
      ⟨0x3be380,t,(piece .indices).src,t+0x18,120,120⟩],[]⟩ := by
  decide +kernel

theorem rounds_return :
    let p := plansSP
    let s := p-0x10-0x240
    let r := ctorSP+0x1810+0x70
    log roundCall = some ⟨[],[⟨0x3bd0cc,r,0,0,0,0⟩,⟨0x241a00,r,0,0,0,resultSlot⟩],[]⟩ ∧
    log convert = some ⟨⟨p+0x1070,s+0x218,8⟩ :: tryInto.take 2,
      [⟨0x364794,p-0x10,p+0x1070,0,0,p+0x588⟩,⟨0x305190,s,0,0,0,0⟩,
       ⟨0x3be380,s,s+0x38,dataSlot,480,480⟩,⟨0x3be380,s,p+0x588,s+0x38,480,0⟩,
       ⟨0x738f4,s,p+0x1070,0,0,0⟩],[]⟩ ∧
    log expectArray = some ⟨tryInto.drop 2,
      [⟨0x3be380,p-0x70,(piece .rounds).src,p+0x588,480,480⟩],[]⟩ := by
  decide +kernel

theorem caller_slots :
    let s := plansSP
    log caller = some ⟨splitVec (s+0x770) (s+0x8d0) ++ splitVec (s+0x8d0) (s+0x1070),
      [⟨0x241a00,s,8388608,0,0,(piece .initial).src-8⟩,
       ⟨0x8f084,s,current,0,0,(piece .indices).src⟩,
       ⟨0x149b60,s,s+0x838,0,0,s+0x7d0⟩,⟨0x38d4c4,s,s+0x7d0,0,0,s+0x768⟩,
       ⟨0x34c364,s,s+0x1070,0,0,s+0x588⟩,
       ⟨0x1997ec,s,s+0x588,0,0,(piece .rounds).src⟩,
       ⟨0x241a00,s,1,0,1,(piece .terminal).src-8⟩],[]⟩ := by decide +kernel

/-- Decode the direct jumps between the selected successful windows,
including the backward array-builder edge and the five-element test. -/
def jumps (src : Block) (i : Nat) (dst : Block) (j : Nat) : Bool :=
  let d := window src
  let w := d.live[i]?.getD 0
  let target := (window dst).base + 4*j
  let pc := d.base + 4*i
  let off := w % 2^26
  w / 2^26 == 5 && if off < 2^25 then pc+4*off == target else
    pc+4*off == target+4*2^26

def below (src : Block) (i : Nat) (dst : Block) (j : Nat) : Bool :=
  let d := window src
  let w := d.live[i]?.getD 0
  w &&& 0xff00001f == 0x54000003 && w/32%2^19 < 2^18 &&
    d.base+4*i+4*(w/32%2^19) == (window dst).base+4*j

def gate (a : Block) (i : Nat) (b : Block) : Bool :=
  DecodeObject.success ((window a).base+4*i) (window b).base ((window a).live.drop i)

theorem edges :
    jumps .ctor778 16 .ctor803 0 = true ∧ jumps .index23 6 .index42 0 = true ∧
    jumps .loop0 19 .loop31 0 = true ∧ jumps .loop90 5 .loop0 9 = true ∧
    (window .loop0).live[11]? = some 0xeb090108 ∧ below .loop0 12 .loop0 15 = true ∧
    jumps .loop0 13 .loop0 14 = true ∧ jumps .loop0 14 .loop0 20 = true ∧
    (window .round11).live[2]? = some 0xf1001428 ∧ below .round11 3 .round11 5 = true ∧
    ((window .arrayTry0).live.drop 7).take 2 = [0xf1001508,0x54000061] ∧
    jumps .arrayTry0 9 .arrayTry0 10 = true ∧ jumps .arrayTry0 10 .arrayTry24 0 = true ∧
    gate .plans137 8 .plans170 = true ∧ gate .expect0 8 .expect27 = true := by decide +kernel

/-- Reconstruct the chronological retained-header transfers. At the
constructor, the first four copies precede extend_from_slice and two
SIMD stores carry only work counters. At each loop step the skipped
copies save the array pointer, capacity and count around bounds checks.
The allocator supplies the tape of vector headers. The contract for
collect deposits a successful Result payload into the corresponding
element, with the same order as the input iterator. -/
def buildOne (p out : Nat) : Option (List Transfer) := do
  let t ← log (construct out)
  return [⟨PlanMoves.origin p,ctorSP+0x1130,24⟩,⟨PlanMoves.origin p+24,ctorSP+0x7d8,24⟩] ++
    (t.copies.drop 4).take 8 ++ t.copies.drop 14

def buildIndices : Option (List Transfer) := do
  let w ← log wrap
  let b ← log branchVec
  let xs ← visits
  let ts := xs.zipIdx.flatMap fun (t,i) =>
    [⟨PlanMoves.origin ((piece .indices).src+24*i),cloneSlot,24⟩] ++ w.copies ++ b.copies ++
      t.copies.take 6 ++ (t.copies.drop 9).take 8
  return ts ++ (← log tryFn).copies ++ (← log array).copies ++ (← log fromFn).copies

def buildRound (i : Nat) : Option (List Transfer) := do
  let x ← buildOne ((piece .rounds).src+96*i) resultSlot
  return x ++ [⟨resultSlot+8,dataSlot+96*i,96⟩]

def extracted : Option (List Transfer) := do
  let a ← buildOne (piece .initial).src (plansSP+0x1e8)
  let b ← buildIndices
  let c ← (List.range 5).mapM buildRound
  let d := (← log convert).copies.drop 1 ++ (← log expectArray).copies
  let e ← buildOne (piece .terminal).src (plansSP+0xf28)
  return a ++ b ++ c.flatten ++ d ++ e

theorem transfers : extracted = some moves := by decide +kernel

theorem retained (m : ReturnBytes.Memory) (p : Nat) (h : HeapBridge.Slot p) :
    (extracted.map (fun xs => DecodedHeap.header
      (DecodeMoves.execute DecodeMoves.allMoves (DecodeMoves.execute xs m)) p)) =
        some (DecodedHeap.header m (PlanMoves.origin (HeapBridge.origin p))) := by
  rw [transfers,Option.map_some]
  exact congrArg some (assembled m p h)
end Fastpq.Security.PlanObject
