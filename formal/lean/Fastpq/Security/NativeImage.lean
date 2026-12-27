/-! AArch64 object words captured by scripts/formal/fastpq_native.py.
Offsets count 32-bit instructions from the symbol start. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(

namespace Fastpq.Security.Native

inductive Call where
  | copy | segment | exact | payload | minimum | newLimits | borrow | work | erase | observe | drop | abort | resume | overflow | body | committed
  deriving DecidableEq, Repr

structure Image where
  words : List Nat
  calls : List (Nat × Call)

-- __RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine26verification_payload_bytes
def charge : Image := ⟨[
  0xd10083ff, 0xf90007e0, 0xf9000be1, 0xf1600028, 0x540000a3, 0x14000001,
  0x52a01008, 0xf9000fe8, 0x14000004, 0xf9400be8, 0xf9000fe8, 0x14000001,
  0xf94007e8, 0xf9400fe9, 0xab090108, 0x1a9f37e9, 0x72000129, 0xda9f0100,
  0x910083ff, 0xd65f03c0],
  []⟩

-- __RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof29decode_limits_with_allocation
-- +8 __RNvYjNtNtCs3bJEMBXHbwl_4core3cmp3Ord3minCs2UTXdTUnEJV_11toml_parser
-- +18 __RNvMNtCsfy0NPANxHkc_6norito4coreNtB2_12DecodeLimits3new
def limits : Image := ⟨[
  0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90003e8, 0xf90007e0, 0xaa0103e0,
  0x52a01008, 0xaa0803e1, 0x94000000, 0xf94003e8, 0xf94007e1, 0xaa0003e3,
  0x5280a069, 0xaa0903e0, 0x528304c9, 0xaa0903e2, 0x52800209, 0xaa0903e4,
  0x94000000, 0xa9417bfd, 0x910083ff, 0xd65f03c0],
  [(8,.minimum), (18,.newLimits)]⟩

-- __RNvMs_NtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q77NtB4_14VerifierLimits11for_segment
-- +10 __RNvMs_NtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q77NtB4_14VerifierLimits5exact
-- +17 _memcpy
-- +36 _memcpy
def segment : Image := ⟨[
  0xd104c3ff, 0xa9116ffc, 0xa9127bfd, 0x910483fd, 0xf90033e8, 0xf9000be0,
  0xf90037e1, 0xf9400400, 0xd10203a8, 0xf90007e8, 0x94000000, 0xf94007e1,
  0x9101c3e0, 0xf9000fe0, 0x52800608, 0xaa0803e2, 0xf90013e2, 0x94000000,
  0xf94033e0, 0xf9400be8, 0xf9400fe1, 0xf94013e2, 0xf9400909, 0xf90017e9,
  0xf9400d09, 0xf9001be9, 0xf9401109, 0xf9001fe9, 0xf9401509, 0xf90023e9,
  0xf9401909, 0xf90027e9, 0xf9401d09, 0xf9002be9, 0xf9402108, 0xf9002fe8,
  0x94000000, 0xf94017ef, 0xf9401bee, 0xf9401fed, 0xf94023ec, 0xf94027eb,
  0xf9402bea, 0xf9402fe9, 0xf94033e8, 0xf94037e1, 0xf900190f, 0xf9001d0e,
  0xf900210d, 0xf900250c, 0xf900290b, 0xf9002d0a, 0xf9003109, 0xf9003501,
  0xa9527bfd, 0xa9516ffc, 0x9104c3ff, 0xd65f03c0],
  [(10,.exact), (17,.copy), (36,.copy)]⟩

-- __RNvMs_NtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q77NtB4_14VerifierLimits5exact
-- +21 __RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine26verification_payload_bytes
-- +38 _memcpy
def exact : Image := ⟨[
  0xd101c3ff, 0xa9067bfd, 0x910183fd, 0xf9000fe8, 0xf90013e0, 0x52802ac8,
  0xaa0803ea, 0x52a00028, 0xaa0803e9, 0x9bca7d28, 0x9baa7d29, 0xf90017e9,
  0xb50005e8, 0x14000001, 0x52942e88, 0x72a000e8, 0xaa0803e0, 0xf90007e0,
  0x52a01008, 0xaa0803e1, 0xf9000be1, 0x94000000, 0xf94017ea, 0xf94013e9,
  0xaa0003e8, 0xf9400fe0, 0x9100c3e1, 0x52a0002b, 0xf9001beb, 0xf9001fea,
  0x5280736a, 0xf90023ea, 0xf90027e9, 0xf9002be8, 0x528e86e8, 0xf9002fe8,
  0x52800608, 0xaa0803e2, 0x94000000, 0xf94007ea, 0xf9400fe9, 0xf9400be8,
  0xf900192a, 0x528000ca, 0xf9001d2a, 0x528009aa, 0xf900212a, 0x5280004a,
  0xf900252a, 0x528002ea, 0xf900292a, 0x5280020a, 0xf9002d2a, 0x528025aa,
  0xf900312a, 0xf9003528, 0xa9467bfd, 0x9101c3ff, 0xd65f03c0],
  [(21,.payload), (38,.copy)]⟩

-- __RINvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend18compact_public_apiNtB3_12DeepVerifier22verify_frame_committedNtNtB5_17compact_axt_batch21AxtTransferSegmentAirEB7_
-- +14 _memcpy
-- +19 __RNvMs_NtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q77NtB4_14VerifierLimits11for_segment
-- +25 __RINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB4_17compact_axt_batch21AxtTransferSegmentAirEB6_
def entryAxt : Image := ⟨[
  0xd10443ff, 0xa90f6ffc, 0xa9107bfd, 0x910403fd, 0xf9000be8, 0xf90007e0,
  0xf9000fe1, 0xf90013e2, 0xf90017e3, 0xaa0403e1, 0xd10163a0, 0xf90003e0,
  0x52800908, 0xaa0803e2, 0x94000000, 0xf94003e0, 0xf94007e1, 0x9100e3e8,
  0xf9001be8, 0x94000000, 0xf9400be8, 0xf9400fe0, 0xf94013e1, 0xf94017e2,
  0xf9401be3, 0x94000000, 0xa9507bfd, 0xa94f6ffc, 0x910443ff, 0xd65f03c0],
  [(14,.copy), (19,.segment), (25,.committed)]⟩

-- __RINvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend18compact_public_apiNtB3_12DeepVerifier22verify_frame_committedNtNtB5_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB7_
-- +14 _memcpy
-- +19 __RNvMs_NtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q77NtB4_14VerifierLimits11for_segment
-- +25 __RINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB4_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB6_
def entryEffect : Image := ⟨[
  0xd10443ff, 0xa90f6ffc, 0xa9107bfd, 0x910403fd, 0xf9000be8, 0xf90007e0,
  0xf9000fe1, 0xf90013e2, 0xf90017e3, 0xaa0403e1, 0xd10163a0, 0xf90003e0,
  0x52800908, 0xaa0803e2, 0x94000000, 0xf94003e0, 0xf94007e1, 0x9100e3e8,
  0xf9001be8, 0x94000000, 0xf9400be8, 0xf9400fe0, 0xf94013e1, 0xf94017e2,
  0xf9401be3, 0x94000000, 0xa9507bfd, 0xa94f6ffc, 0x910443ff, 0xd65f03c0],
  [(14,.copy), (19,.segment), (25,.committed)]⟩

-- __RINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB4_17compact_axt_batch21AxtTransferSegmentAirEB6_
-- +14 __RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB6_17compact_axt_batch21AxtTransferSegmentAirE0B8_
-- +16 __RNvMNtCs3bJEMBXHbwl_4core6resultINtB2_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofNtNtBN_5error5ErrorE6as_refBN_
-- +21 __RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtB4_6result6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofNtNtB13_5error5ErrorEEB13_
-- +30 __RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultRNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofRNtNtBP_5error5ErrorE3mapNtBL_16VerificationWorkNvMBL_BJ_4workEBP_
-- +34 __RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16VerificationWorkRNtNtBO_5error5ErrorE7map_erruNCINvBK_16verify_committedNtNtBM_17compact_axt_batch21AxtTransferSegmentAirEs_0EBO_
-- +38 __RINvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q7720observe_verificationNtNtB6_17compact_axt_batch21AxtTransferSegmentAirEB8_
-- +44 _memcpy
def commitAxt : Image := ⟨[
  0xd10643ff, 0xa9176ffc, 0xa9187bfd, 0x910603fd, 0xf90007e8, 0xaa0003e8,
  0xf9000be8, 0x910283e0, 0xf90053e8, 0xf90057e1, 0xf9005be2, 0xf9005fe3,
  0x9100c3e8, 0xf9000fe8, 0x94000000, 0xf9400fe0, 0x94000000, 0xf90013e0,
  0xf90017e1, 0x14000008, 0x9100c3e0, 0x94000000, 0x1400001c, 0xf81e03a0,
  0xaa0103e8, 0xb81e83a8, 0x17fffffa, 0xf94017e1, 0xf94013e0, 0xd101c3a8,
  0x94000000, 0x14000001, 0x910303e8, 0xd101c3a0, 0x94000000, 0x14000001,
  0xf9400be0, 0x910303e1, 0x94000000, 0x14000001, 0xf94007e0, 0x9100c3e1,
  0x52800e08, 0xaa0803e2, 0x94000000, 0xa9587bfd, 0xa9576ffc, 0x910643ff,
  0xd65f03c0],
  [(14,.body), (16,.borrow), (21,.drop), (30,.work), (34,.erase), (38,.observe), (44,.copy)]⟩

-- __RINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB4_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB6_
-- +14 __RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB6_30compact_execution_effect_batch25ExecutionEffectSegmentAirE0B8_
-- +16 __RNvMNtCs3bJEMBXHbwl_4core6resultINtB2_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofNtNtBN_5error5ErrorE6as_refBN_
-- +21 __RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtB4_6result6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofNtNtB13_5error5ErrorEEB13_
-- +30 __RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultRNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofRNtNtBP_5error5ErrorE3mapNtBL_16VerificationWorkNvMBL_BJ_4workEBP_
-- +34 __RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16VerificationWorkRNtNtBO_5error5ErrorE7map_erruNCINvBK_16verify_committedNtNtBM_30compact_execution_effect_batch25ExecutionEffectSegmentAirEs_0EBO_
-- +38 __RINvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q7720observe_verificationNtNtB6_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB8_
-- +44 _memcpy
def commitEffect : Image := ⟨[
  0xd10643ff, 0xa9176ffc, 0xa9187bfd, 0x910603fd, 0xf90007e8, 0xaa0003e8,
  0xf9000be8, 0x910283e0, 0xf90053e8, 0xf90057e1, 0xf9005be2, 0xf9005fe3,
  0x9100c3e8, 0xf9000fe8, 0x94000000, 0xf9400fe0, 0x94000000, 0xf90013e0,
  0xf90017e1, 0x14000008, 0x9100c3e0, 0x94000000, 0x1400001c, 0xf81e03a0,
  0xaa0103e8, 0xb81e83a8, 0x17fffffa, 0xf94017e1, 0xf94013e0, 0xd101c3a8,
  0x94000000, 0x14000001, 0x910303e8, 0xd101c3a0, 0x94000000, 0x14000001,
  0xf9400be0, 0x910303e1, 0x94000000, 0x14000001, 0xf94007e0, 0x9100c3e1,
  0x52800e08, 0xaa0803e2, 0x94000000, 0xa9587bfd, 0xa9576ffc, 0x910643ff,
  0xd65f03c0],
  [(14,.body), (16,.borrow), (21,.drop), (30,.work), (34,.erase), (38,.observe), (44,.copy)]⟩

end Fastpq.Security.Native
