# Iroha SDK core-jvm — consumer ProGuard/R8 rules
#
# Bundled in the JAR at META-INF/proguard/ and applied automatically
# when consuming Android apps enable minification.

# Zstd-JNI — JNI linking requires class names to match native symbols.
# Renaming any class with native methods breaks native library loading.
-keep,allowoptimization class com.github.luben.zstd.Zstd { native <methods>; }
-keep,allowoptimization class com.github.luben.zstd.ZstdCompressCtx { native <methods>; }
-keep,allowoptimization class com.github.luben.zstd.ZstdDecompressCtx { native <methods>; }
-keep,allowoptimization class com.github.luben.zstd.ZstdDictCompress { native <methods>; }
-keep,allowoptimization class com.github.luben.zstd.ZstdDictDecompress { native <methods>; }
-keep,allowoptimization class com.github.luben.zstd.ZstdInputStreamNoFinalizer { native <methods>; }
-keep,allowoptimization class com.github.luben.zstd.ZstdOutputStreamNoFinalizer { native <methods>; }
-keep,allowoptimization class com.github.luben.zstd.util.Native { native <methods>; }
-dontwarn com.github.luben.zstd.**

# Local confidential proving JNI names and the native-thrown stable error constructor.
-keep,allowoptimization class org.hyperledger.iroha.sdk.privacy.ConfidentialProverNative { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.privacy.ConfidentialProverException { public <init>(int); }

# Address admission throws a structured category before crossing into the JVM.
-keep,allowoptimization class org.hyperledger.iroha.sdk.address.AccountAddressNativeException { public <init>(java.lang.String,java.lang.String,java.lang.String,java.lang.String); }

# X.509 signing preparation JNI entrypoint and native-thrown stable error constructor.
-keep,allowoptimization class org.hyperledger.iroha.sdk.privacy.ZkX509SigningPreparationNative { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.privacy.ZkX509SigningPreparationException { public <init>(int); }

# Kaigi JNI entrypoints and native-thrown stable error constructor.
-keep,allowoptimization class org.hyperledger.iroha.sdk.kaigi.KaigiProofNativeV1 { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.kaigi.KaigiProofExceptionV1 { <init>(int,java.lang.String); }

# Local Parliament wallet JNI symbols are matched by class and method name.
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.AnonymousBallotWalletNative { native <methods>; }

# Complete Rust native-payment workflow and closed error constructor used by JNI.
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.NativePaymentNative { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.NativePaymentException { public <init>(int); }

# Signing and ML-DSA verification JNI symbols; every KAGEMUSHA Spartan exchange depends on them.
-keep,allowoptimization class org.hyperledger.iroha.sdk.crypto.NativeSignerBridge { native <methods>; }

# Remaining JNI entrypoints. The bridge exports each one by its class and method name.
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.AtomicPrivateSettlementNativeResponseVerifierV1 { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.CommittedTransactionInclusionBridge { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.NativeFiContextAssertionBridge { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.NativeFiContextContinuationBridge { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.NativeFinalityCheckpointAdvanceBridge { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.client.NativeFinalityCheckpointBridge { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.gpu.Accelerators { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.privacy.PrivacyNativeBridge { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.sorafs.SorafsReferenceValidators { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.tx.norito.NativeInstructionLayoutBridge { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.validationfee.RetailFeeAssessmentBridge { native <methods>; }
-keep,allowoptimization class org.hyperledger.iroha.sdk.validationfee.ValidationFeeConsensusProofBridge { native <methods>; }
