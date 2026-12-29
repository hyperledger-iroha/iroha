source_filename = "fastpq_prover.c9dae1c9ba600e0a-cgu.06"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx11.0.0"
define void @_RNvNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16execution_effect33verify_quantity_ordinary_artifact(ptr dead_on_unwind noalias nofree noundef writable writeonly sret([472 x i8]) align 8 captures(none) dereferenceable(472) initializes((0, 112)) %0, ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) %1, i64 noundef range(i64 0, -9223372036854775808) %2, ptr noalias nofree noundef readonly align 8 captures(address) dead_on_return dereferenceable(224) %3, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(264) %4, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) %5, ptr noalias nofree noundef align 8 dereferenceable(16) %6) unnamed_addr #1 !guid !5371 {
  %8 = alloca [102 x i8], align 2
  %9 = alloca [102 x i8], align 2
  %10 = alloca [472 x i8], align 8
  call void @llvm.lifetime.start.p0(ptr nonnull %10)
  call void @_RNvNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16execution_effect6verify(ptr noalias nofree noundef nonnull sret([472 x i8]) align 8 captures(address) dereferenceable(472) %10, ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) %1, i64 noundef %2, ptr noalias nofree noundef nonnull readonly align 8 captures(address) dereferenceable(224) %3, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(264) %4, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(8) %5, ptr noalias nofree noundef nonnull align 8 dereferenceable(16) %6)
  %11 = load i64, ptr %10, align 8, !range !412, !noundef !395
  %12 = icmp eq i64 %11, -1
  br i1 %12, label %13, label %25

13:                                               ; preds = %7
  %14 = getelementptr inbounds nuw i8, ptr %10, i64 8
  %15 = load i16, ptr %14, align 8
  %16 = getelementptr inbounds nuw i8, ptr %10, i64 10
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 2 dereferenceable(102) %9, ptr noundef nonnull align 2 dereferenceable(102) %16, i64 102, i1 false)
  call void @llvm.lifetime.end.p0(ptr nonnull %10)
  call void @llvm.lifetime.start.p0(ptr nonnull %8)
  %17 = icmp eq i16 %15, -1
  br i1 %17, label %19, label %18

18:                                               ; preds = %13
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 2 dereferenceable(102) %8, ptr noundef nonnull align 2 dereferenceable(102) %9, i64 102, i1 false)
  br label %22

19:                                               ; preds = %13
  %20 = getelementptr inbounds nuw i8, ptr %8, i64 6
  %21 = getelementptr inbounds nuw i8, ptr %9, i64 6
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 2 dereferenceable(96) %20, ptr noundef nonnull align 2 dereferenceable(96) %21, i64 96, i1 false)
  br label %22

22:                                               ; preds = %19, %18
  %23 = getelementptr inbounds nuw i8, ptr %0, i64 8
  store i16 %15, ptr %23, align 8
  %24 = getelementptr inbounds nuw i8, ptr %0, i64 10
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 2 dereferenceable(102) %24, ptr noundef nonnull align 2 dereferenceable(102) %8, i64 102, i1 false)
  store i64 -1, ptr %0, align 8
  call void @llvm.lifetime.end.p0(ptr nonnull %8)
  br label %33

25:                                               ; preds = %7
  %26 = getelementptr inbounds nuw i8, ptr %10, i64 8
  %27 = load i16, ptr %26, align 8
  %28 = getelementptr inbounds nuw i8, ptr %10, i64 10
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 2 dereferenceable(102) %9, ptr noundef nonnull align 2 dereferenceable(102) %28, i64 102, i1 false)
  %29 = getelementptr inbounds nuw i8, ptr %10, i64 112
  %30 = getelementptr inbounds nuw i8, ptr %0, i64 112
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(360) %30, ptr noundef nonnull align 8 dereferenceable(360) %29, i64 360, i1 false)
  call void @llvm.lifetime.end.p0(ptr nonnull %10)
  %31 = getelementptr inbounds nuw i8, ptr %0, i64 10
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 2 dereferenceable(102) %31, ptr noundef nonnull align 2 dereferenceable(102) %9, i64 102, i1 false)
  store i64 %11, ptr %0, align 8
  %32 = getelementptr inbounds nuw i8, ptr %0, i64 8
  store i16 %27, ptr %32, align 8
  br label %33

33:                                               ; preds = %25, %22
  ret void
}
declare void @llvm.lifetime.start.p0(ptr captures(none)) #16
declare void @llvm.lifetime.end.p0(ptr captures(none)) #16
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #16
declare hidden void @_RNvNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16execution_effect6verify(ptr dead_on_unwind noalias nofree noundef writable sret([472 x i8]) align 8 captures(address) dereferenceable(472), ptr noalias nofree noundef nonnull readonly captures(address, read_provenance), i64 noundef range(i64 0, -9223372036854775808), ptr noalias nofree noundef readonly align 8 captures(address) dead_on_return dereferenceable(224), ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(264), ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8), ptr noalias nofree noundef align 8 dereferenceable(16)) unnamed_addr #1
attributes #1 = { uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #16 = { nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
!395 = !{}
!412 = !{i64 -1, i64 -9223372036854775808}
!5371 = !{i64 521358948005303222}
