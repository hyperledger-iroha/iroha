define hidden void @_RINvNtCshHpovKjHpbg_6norito4core24with_decode_limits_scopeINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16VerifiedArtifactNtB1y_13ArtifactErrorENCNvNtB1y_16execution_effect6verify0EB1E_(ptr dead_on_unwind noalias nofree noundef writable sret([472 x i8]) align 8 captures(none) dereferenceable(472) %0, ptr noalias nofree noundef align 8 captures(address) dead_on_return dereferenceable(40) %1, ptr noalias nofree noundef readonly align 8 captures(none) dead_on_return dereferenceable(56) %2) unnamed_addr #0 personality ptr @rust_eh_personality !guid !1333 {
  %4 = alloca [72 x i8], align 8
  call void @llvm.lifetime.start.p0(ptr nonnull %4)
  call void @_RNvMs4_NtCshHpovKjHpbg_6norito4coreNtB5_19DecodeBudgetContext3new(ptr noalias nofree noundef nonnull sret([72 x i8]) align 8 captures(none) dereferenceable(72) %4, ptr noalias nofree noundef nonnull align 8 captures(address) dereferenceable(40) %1)
  %5 = getelementptr inbounds nuw i8, ptr %4, i64 64
  %6 = load i64, ptr %5, align 8, !noundef !232
  invoke void @_RINvNtNtCshHpovKjHpbg_6norito4core12budget_scope11with_layersINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16VerifiedArtifactNtB1B_13ArtifactErrorENCNvNtB1B_16execution_effect6verify0EB1H_(ptr noalias nofree noundef nonnull sret([472 x i8]) align 8 captures(none) dereferenceable(472) %0, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) %4, i64 noundef 1, i64 noundef %6, ptr noalias nofree noundef nonnull readonly align 8 captures(none) dereferenceable(56) %2)
          to label %9 unwind label %7

7:                                                ; preds = %3
  %8 = landingpad { ptr, i32 }
          cleanup
  invoke fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core19DecodeBudgetContextECshkt6DMuYGDK_13fastpq_prover(ptr noalias nofree noundef align 8 dereferenceable(72) %4) #21
          to label %22 unwind label %20

9:                                                ; preds = %3
  call void @llvm.experimental.noalias.scope.decl(metadata !1334)
  call void @llvm.experimental.noalias.scope.decl(metadata !1337)
  call void @llvm.experimental.noalias.scope.decl(metadata !1340)
  call void @llvm.experimental.noalias.scope.decl(metadata !1343)
  %10 = load i64, ptr %4, align 8, !range !674, !alias.scope !1346, !noundef !232
  %11 = getelementptr inbounds nuw i8, ptr %4, i64 8
  %12 = icmp eq i64 %10, 0
  br i1 %12, label %13, label %18

13:                                               ; preds = %9
  call void @llvm.experimental.noalias.scope.decl(metadata !1347)
  call void @llvm.experimental.noalias.scope.decl(metadata !1350)
  %14 = load ptr, ptr %11, align 8, !alias.scope !1353, !nonnull !232, !noundef !232
  %15 = atomicrmw sub ptr %14, i64 1 release, align 8, !noalias !1353
  %16 = icmp eq i64 %15, 1
  br i1 %16, label %17, label %19

17:                                               ; preds = %13
  fence acquire
  call void @_RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersE9drop_slowBK_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %11) #22
  br label %19

18:                                               ; preds = %9
  call void @_RNvXsj_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropCshkt6DMuYGDK_13fastpq_prover(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %11)
  br label %19

19:                                               ; preds = %18, %17, %13
  call void @llvm.lifetime.end.p0(ptr nonnull %4)
  ret void

20:                                               ; preds = %7
  %21 = landingpad { ptr, i32 }
          filter [0 x ptr] zeroinitializer
  call void @_RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup() #20
  unreachable

22:                                               ; preds = %7
  resume { ptr, i32 } %8
}
