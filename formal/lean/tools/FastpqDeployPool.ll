source_filename = "fastpq_prover.c9dae1c9ba600e0a-cgu.13"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx11.0.0"
define hidden void @_RNvNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16execution_effect6verify(ptr dead_on_unwind noalias nofree noundef writable sret([472 x i8]) align 8 captures(address) dereferenceable(472) %0, ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) %1, i64 noundef range(i64 0, -9223372036854775808) %2, ptr noalias nofree noundef readonly align 8 captures(address) dead_on_return dereferenceable(224) %3, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(264) %4, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) %5, ptr noalias nofree noundef align 8 dereferenceable(16) %6) unnamed_addr #3 !guid !3817 {
  %8 = alloca [56 x i8], align 8
  %9 = alloca [40 x i8], align 8
  %10 = load ptr, ptr %6, align 8, !nonnull !439, !noundef !439
  %11 = getelementptr inbounds nuw i8, ptr %10, i64 8
  %12 = load ptr, ptr %5, align 8, !nonnull !439, !noundef !439
  %13 = getelementptr inbounds nuw i8, ptr %12, i64 8
  %14 = load ptr, ptr %11, align 8, !nonnull !439, !noundef !439
  %15 = load ptr, ptr %13, align 8, !nonnull !439, !noundef !439
  %16 = icmp eq ptr %14, %15
  br i1 %16, label %19, label %17

17:                                               ; preds = %7
  %18 = getelementptr inbounds nuw i8, ptr %0, i64 8
  store i16 8, ptr %18, align 8
  store i64 -1, ptr %0, align 8
  br label %29

19:                                               ; preds = %7
  call void @llvm.lifetime.start.p0(ptr nonnull %9)
  %20 = getelementptr inbounds nuw i8, ptr %4, i64 224
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(40) %9, ptr noundef nonnull align 8 dereferenceable(40) %20, i64 40, i1 false)
  call void @llvm.lifetime.start.p0(ptr nonnull %8)
  %21 = load ptr, ptr %3, align 8, !nonnull !439, !align !849, !noundef !439
  %22 = getelementptr inbounds nuw i8, ptr %3, i64 8
  store ptr %1, ptr %8, align 8
  %23 = getelementptr inbounds nuw i8, ptr %8, i64 8
  store i64 %2, ptr %23, align 8
  %24 = getelementptr inbounds nuw i8, ptr %8, i64 16
  store ptr %4, ptr %24, align 8
  %25 = getelementptr inbounds nuw i8, ptr %8, i64 24
  store ptr %21, ptr %25, align 8
  %26 = getelementptr inbounds nuw i8, ptr %8, i64 32
  store ptr %22, ptr %26, align 8
  %27 = getelementptr inbounds nuw i8, ptr %8, i64 40
  store ptr %5, ptr %27, align 8
  %28 = getelementptr inbounds nuw i8, ptr %8, i64 48
  store ptr %6, ptr %28, align 8
  call void @_RINvNtCshHpovKjHpbg_6norito4core24with_decode_limits_scopeINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16VerifiedArtifactNtB1y_13ArtifactErrorENCNvNtB1y_16execution_effect6verify0EB1E_(ptr noalias nofree noundef nonnull sret([472 x i8]) align 8 captures(address) dereferenceable(472) %0, ptr noalias nofree noundef nonnull align 8 captures(address) dereferenceable(40) %9, ptr noalias nofree noundef nonnull readonly align 8 captures(none) dereferenceable(56) %8)
  call void @llvm.lifetime.end.p0(ptr nonnull %8)
  call void @llvm.lifetime.end.p0(ptr nonnull %9)
  br label %29

29:                                               ; preds = %19, %17
  ret void
}
declare void @llvm.lifetime.start.p0(ptr captures(none)) #16
declare void @llvm.lifetime.end.p0(ptr captures(none)) #16
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #16
declare hidden void @_RINvNtCshHpovKjHpbg_6norito4core24with_decode_limits_scopeINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16VerifiedArtifactNtB1y_13ArtifactErrorENCNvNtB1y_16execution_effect6verify0EB1E_(ptr dead_on_unwind noalias nofree noundef writable sret([472 x i8]) align 8 captures(address) dereferenceable(472), ptr noalias nofree noundef align 8 captures(address) dead_on_return dereferenceable(40), ptr noalias nofree noundef readonly align 8 captures(none) dead_on_return dereferenceable(56)) unnamed_addr #3
attributes #3 = { uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #16 = { nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
!439 = !{}
!849 = !{i64 8}
!3817 = !{i64 1866891674872819210}
