// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2018-2026 The RustCrypto Project Developers. Modified for Iroha.
// Derived from RustCrypto keccak 0.2.2, aarch64_sha3; retained rustc 1.99.1 register allocation.
// Full FIPS 202 Keccak-f[1600] on two distinct states, with six-round register renaming.
// Keep Apple AArch64 callee-saved D8-D15 and leave X18, FP and LR untouched.
.text
.arch_extension sha3
.p2align 2
.globl _iroha_mldsa_keccak_f1600x2_six
.private_extern _iroha_mldsa_keccak_f1600x2_six
_iroha_mldsa_keccak_f1600x2_six:
    .cfi_startproc
    sub sp, sp, #64
    .cfi_def_cfa_offset 64
    stp d8, d9, [sp, #0]
    .cfi_offset 72, -64
    .cfi_offset 73, -56
    stp d10, d11, [sp, #16]
    .cfi_offset 74, -48
    .cfi_offset 75, -40
    stp d12, d13, [sp, #32]
    .cfi_offset 76, -32
    .cfi_offset 77, -24
    stp d14, d15, [sp, #48]
    .cfi_offset 78, -16
    .cfi_offset 79, -8
    ldp d0, d1, [x0]
    ldp d15, d3, [x0, #0xc0]
    mov v0.d[1], v3.d[0]
    ldp d3, d4, [x0, #0xd0]
    mov v1.d[1], v3.d[0]
    ldp d31, d17, [x0, #0x10]
    mov v31.d[1], v4.d[0]
    ldp d3, d4, [x0, #0xe0]
    mov v17.d[1], v3.d[0]
    ldp d27, d19, [x0, #0x20]
    mov v27.d[1], v4.d[0]
    ldp d3, d4, [x0, #0xf0]
    mov v19.d[1], v3.d[0]
    ldp d8, d6, [x0, #0x30]
    mov v8.d[1], v4.d[0]
    ldp d3, d4, [x0, #0x100]
    mov v6.d[1], v3.d[0]
    ldp d22, d30, [x0, #0x40]
    mov v22.d[1], v4.d[0]
    ldp d3, d4, [x0, #0x110]
    mov v30.d[1], v3.d[0]
    ldp d2, d5, [x0, #0x50]
    mov v2.d[1], v4.d[0]
    ldp d4, d7, [x0, #0x120]
    mov v5.d[1], v4.d[0]
    ldp d28, d25, [x0, #0x60]
    mov v28.d[1], v7.d[0]
    ldp d4, d7, [x0, #0x130]
    mov v25.d[1], v4.d[0]
    ldp d29, d20, [x0, #0x70]
    mov v29.d[1], v7.d[0]
    ldp d4, d7, [x0, #0x140]
    mov v20.d[1], v4.d[0]
    ldp d18, d4, [x0, #0x80]
    mov v18.d[1], v7.d[0]
    ldp d7, d16, [x0, #0x150]
    mov v4.d[1], v7.d[0]
    ldp d7, d23, [x0, #0x90]
    mov v7.d[1], v16.d[0]
    ldp d16, d21, [x0, #0x160]
    mov v23.d[1], v16.d[0]
    ldp d24, d16, [x0, #0xa0]
    mov v24.d[1], v21.d[0]
    ldp d21, d9, [x0, #0x170]
    mov v16.d[1], v21.d[0]
    ldp d26, d21, [x0, #0xb0]
    mov v26.d[1], v9.d[0]
    ldp d9, d10, [x0, #0x180]
    mov v21.d[1], v9.d[0]
    mov v15.d[1], v10.d[0]
    adrp x1, Lmldsa_keccak6_rc@PAGE
    add x1, x1, Lmldsa_keccak6_rc@PAGEOFF
    mov w2, #4
Lmldsa_keccak6_rounds:
    // Round 1, constants advance in FIPS 202 order.
    eor3 v9.16b, v2.16b, v20.16b, v24.16b
    eor3 v9.16b, v0.16b, v19.16b, v9.16b
    eor3 v10.16b, v5.16b, v18.16b, v16.16b
    eor3 v10.16b, v1.16b, v8.16b, v10.16b
    eor3 v11.16b, v28.16b, v4.16b, v26.16b
    eor3 v11.16b, v31.16b, v6.16b, v11.16b
    eor3 v12.16b, v25.16b, v7.16b, v21.16b
    eor3 v12.16b, v17.16b, v22.16b, v12.16b
    eor3 v13.16b, v29.16b, v23.16b, v15.16b
    eor3 v13.16b, v27.16b, v30.16b, v13.16b
    rax1 v14.2d, v13.2d, v10.2d
    rax1 v3.2d, v9.2d, v11.2d
    rax1 v10.2d, v10.2d, v12.2d
    rax1 v11.2d, v11.2d, v13.2d
    rax1 v9.2d, v12.2d, v9.2d
    eor v0.16b, v14.16b, v0.16b
    xar v1.2d, v1.2d, v3.2d, #0x3f
    xar v12.2d, v8.2d, v3.2d, #0x14
    xar v8.2d, v30.2d, v9.2d, #0x2c
    xar v30.2d, v26.2d, v10.2d, #0x3
    xar v26.2d, v29.2d, v9.2d, #0x19
    xar v29.2d, v24.2d, v14.2d, #0x2e
    xar v31.2d, v31.2d, v10.2d, #0x2
    xar v13.2d, v28.2d, v10.2d, #0x15
    xar v25.2d, v25.2d, v11.2d, #0x27
    xar v24.2d, v23.2d, v9.2d, #0x38
    xar v23.2d, v21.2d, v11.2d, #0x8
    xar v20.2d, v20.2d, v14.2d, #0x17
    xar v27.2d, v27.2d, v9.2d, #0x25
    xar v9.2d, v15.2d, v9.2d, #0x32
    xar v28.2d, v16.2d, v3.2d, #0x3e
    xar v22.2d, v22.2d, v11.2d, #0x9
    xar v15.2d, v18.2d, v3.2d, #0x13
    xar v18.2d, v19.2d, v14.2d, #0x1c
    xar v17.2d, v17.2d, v11.2d, #0x24
    xar v11.2d, v7.2d, v11.2d, #0x2b
    xar v19.2d, v4.2d, v10.2d, #0x31
    xar v5.2d, v5.2d, v3.2d, #0x36
    xar v6.2d, v6.2d, v10.2d, #0x3a
    xar v10.2d, v2.2d, v14.2d, #0x3d
    ld1r {v14.2d}, [x1], #8
    bcax v2.16b, v31.16b, v26.16b, v22.16b
    bcax v16.16b, v22.16b, v20.16b, v26.16b
    bcax v26.16b, v26.16b, v28.16b, v20.16b
    bcax v21.16b, v20.16b, v31.16b, v28.16b
    bcax v3.16b, v28.16b, v22.16b, v31.16b
    bcax v4.16b, v5.16b, v23.16b, v19.16b
    bcax v7.16b, v19.16b, v27.16b, v23.16b
    bcax v23.16b, v23.16b, v18.16b, v27.16b
    bcax v20.16b, v27.16b, v5.16b, v18.16b
    bcax v18.16b, v18.16b, v19.16b, v5.16b
    bcax v19.16b, v1.16b, v25.16b, v6.16b
    bcax v5.16b, v6.16b, v24.16b, v25.16b
    bcax v28.16b, v25.16b, v29.16b, v24.16b
    bcax v25.16b, v24.16b, v1.16b, v29.16b
    bcax v29.16b, v29.16b, v6.16b, v1.16b
    bcax v6.16b, v10.16b, v30.16b, v15.16b
    bcax v22.16b, v15.16b, v17.16b, v30.16b
    bcax v30.16b, v30.16b, v8.16b, v17.16b
    bcax v24.16b, v17.16b, v10.16b, v8.16b
    bcax v8.16b, v8.16b, v15.16b, v10.16b
    bcax v17.16b, v11.16b, v0.16b, v9.16b
    bcax v27.16b, v9.16b, v12.16b, v0.16b
    bcax v0.16b, v0.16b, v13.16b, v12.16b
    bcax v1.16b, v12.16b, v11.16b, v13.16b
    bcax v31.16b, v13.16b, v9.16b, v11.16b
    eor v0.16b, v0.16b, v14.16b
    // Round 2, constants advance in FIPS 202 order.
    eor3 v9.16b, v19.16b, v20.16b, v2.16b
    eor3 v9.16b, v0.16b, v24.16b, v9.16b
    eor3 v10.16b, v5.16b, v18.16b, v16.16b
    eor3 v10.16b, v1.16b, v8.16b, v10.16b
    eor3 v11.16b, v28.16b, v4.16b, v26.16b
    eor3 v11.16b, v31.16b, v6.16b, v11.16b
    eor3 v12.16b, v25.16b, v7.16b, v21.16b
    eor3 v12.16b, v17.16b, v22.16b, v12.16b
    eor3 v13.16b, v29.16b, v23.16b, v3.16b
    eor3 v13.16b, v27.16b, v30.16b, v13.16b
    rax1 v14.2d, v13.2d, v10.2d
    rax1 v15.2d, v9.2d, v11.2d
    rax1 v10.2d, v10.2d, v12.2d
    rax1 v11.2d, v11.2d, v13.2d
    rax1 v9.2d, v12.2d, v9.2d
    eor v0.16b, v14.16b, v0.16b
    xar v1.2d, v1.2d, v15.2d, #0x3f
    xar v12.2d, v8.2d, v15.2d, #0x14
    xar v8.2d, v30.2d, v9.2d, #0x2c
    xar v30.2d, v26.2d, v10.2d, #0x3
    xar v26.2d, v29.2d, v9.2d, #0x19
    xar v29.2d, v2.2d, v14.2d, #0x2e
    xar v31.2d, v31.2d, v10.2d, #0x2
    xar v13.2d, v28.2d, v10.2d, #0x15
    xar v25.2d, v25.2d, v11.2d, #0x27
    xar v2.2d, v23.2d, v9.2d, #0x38
    xar v23.2d, v21.2d, v11.2d, #0x8
    xar v20.2d, v20.2d, v14.2d, #0x17
    xar v27.2d, v27.2d, v9.2d, #0x25
    xar v9.2d, v3.2d, v9.2d, #0x32
    xar v28.2d, v16.2d, v15.2d, #0x3e
    xar v22.2d, v22.2d, v11.2d, #0x9
    xar v3.2d, v18.2d, v15.2d, #0x13
    xar v18.2d, v24.2d, v14.2d, #0x1c
    xar v17.2d, v17.2d, v11.2d, #0x24
    xar v11.2d, v7.2d, v11.2d, #0x2b
    xar v24.2d, v4.2d, v10.2d, #0x31
    xar v5.2d, v5.2d, v15.2d, #0x36
    xar v6.2d, v6.2d, v10.2d, #0x3a
    xar v10.2d, v19.2d, v14.2d, #0x3d
    ld1r {v14.2d}, [x1], #8
    bcax v19.16b, v31.16b, v26.16b, v22.16b
    bcax v16.16b, v22.16b, v20.16b, v26.16b
    bcax v26.16b, v26.16b, v28.16b, v20.16b
    bcax v21.16b, v20.16b, v31.16b, v28.16b
    bcax v15.16b, v28.16b, v22.16b, v31.16b
    bcax v4.16b, v5.16b, v23.16b, v24.16b
    bcax v7.16b, v24.16b, v27.16b, v23.16b
    bcax v23.16b, v23.16b, v18.16b, v27.16b
    bcax v20.16b, v27.16b, v5.16b, v18.16b
    bcax v18.16b, v18.16b, v24.16b, v5.16b
    bcax v24.16b, v1.16b, v25.16b, v6.16b
    bcax v5.16b, v6.16b, v2.16b, v25.16b
    bcax v28.16b, v25.16b, v29.16b, v2.16b
    bcax v25.16b, v2.16b, v1.16b, v29.16b
    bcax v29.16b, v29.16b, v6.16b, v1.16b
    bcax v6.16b, v10.16b, v30.16b, v3.16b
    bcax v22.16b, v3.16b, v17.16b, v30.16b
    bcax v30.16b, v30.16b, v8.16b, v17.16b
    bcax v2.16b, v17.16b, v10.16b, v8.16b
    bcax v8.16b, v8.16b, v3.16b, v10.16b
    bcax v17.16b, v11.16b, v0.16b, v9.16b
    bcax v27.16b, v9.16b, v12.16b, v0.16b
    bcax v0.16b, v0.16b, v13.16b, v12.16b
    bcax v1.16b, v12.16b, v11.16b, v13.16b
    bcax v31.16b, v13.16b, v9.16b, v11.16b
    eor v0.16b, v0.16b, v14.16b
    // Round 3, constants advance in FIPS 202 order.
    eor3 v9.16b, v24.16b, v20.16b, v19.16b
    eor3 v9.16b, v0.16b, v2.16b, v9.16b
    eor3 v10.16b, v5.16b, v18.16b, v16.16b
    eor3 v10.16b, v1.16b, v8.16b, v10.16b
    eor3 v11.16b, v28.16b, v4.16b, v26.16b
    eor3 v11.16b, v31.16b, v6.16b, v11.16b
    eor3 v12.16b, v25.16b, v7.16b, v21.16b
    eor3 v12.16b, v17.16b, v22.16b, v12.16b
    eor3 v13.16b, v29.16b, v23.16b, v15.16b
    eor3 v13.16b, v27.16b, v30.16b, v13.16b
    rax1 v14.2d, v13.2d, v10.2d
    rax1 v3.2d, v9.2d, v11.2d
    rax1 v10.2d, v10.2d, v12.2d
    rax1 v11.2d, v11.2d, v13.2d
    rax1 v9.2d, v12.2d, v9.2d
    eor v0.16b, v14.16b, v0.16b
    xar v1.2d, v1.2d, v3.2d, #0x3f
    xar v12.2d, v8.2d, v3.2d, #0x14
    xar v8.2d, v30.2d, v9.2d, #0x2c
    xar v30.2d, v26.2d, v10.2d, #0x3
    xar v26.2d, v29.2d, v9.2d, #0x19
    xar v29.2d, v19.2d, v14.2d, #0x2e
    xar v31.2d, v31.2d, v10.2d, #0x2
    xar v13.2d, v28.2d, v10.2d, #0x15
    xar v25.2d, v25.2d, v11.2d, #0x27
    xar v19.2d, v23.2d, v9.2d, #0x38
    xar v23.2d, v21.2d, v11.2d, #0x8
    xar v20.2d, v20.2d, v14.2d, #0x17
    xar v27.2d, v27.2d, v9.2d, #0x25
    xar v9.2d, v15.2d, v9.2d, #0x32
    xar v28.2d, v16.2d, v3.2d, #0x3e
    xar v22.2d, v22.2d, v11.2d, #0x9
    xar v15.2d, v18.2d, v3.2d, #0x13
    xar v18.2d, v2.2d, v14.2d, #0x1c
    xar v17.2d, v17.2d, v11.2d, #0x24
    xar v11.2d, v7.2d, v11.2d, #0x2b
    xar v2.2d, v4.2d, v10.2d, #0x31
    xar v5.2d, v5.2d, v3.2d, #0x36
    xar v6.2d, v6.2d, v10.2d, #0x3a
    xar v10.2d, v24.2d, v14.2d, #0x3d
    ld1r {v14.2d}, [x1], #8
    bcax v24.16b, v31.16b, v26.16b, v22.16b
    bcax v16.16b, v22.16b, v20.16b, v26.16b
    bcax v26.16b, v26.16b, v28.16b, v20.16b
    bcax v21.16b, v20.16b, v31.16b, v28.16b
    bcax v3.16b, v28.16b, v22.16b, v31.16b
    bcax v4.16b, v5.16b, v23.16b, v2.16b
    bcax v7.16b, v2.16b, v27.16b, v23.16b
    bcax v23.16b, v23.16b, v18.16b, v27.16b
    bcax v20.16b, v27.16b, v5.16b, v18.16b
    bcax v18.16b, v18.16b, v2.16b, v5.16b
    bcax v2.16b, v1.16b, v25.16b, v6.16b
    bcax v5.16b, v6.16b, v19.16b, v25.16b
    bcax v28.16b, v25.16b, v29.16b, v19.16b
    bcax v25.16b, v19.16b, v1.16b, v29.16b
    bcax v29.16b, v29.16b, v6.16b, v1.16b
    bcax v6.16b, v10.16b, v30.16b, v15.16b
    bcax v22.16b, v15.16b, v17.16b, v30.16b
    bcax v30.16b, v30.16b, v8.16b, v17.16b
    bcax v19.16b, v17.16b, v10.16b, v8.16b
    bcax v8.16b, v8.16b, v15.16b, v10.16b
    bcax v17.16b, v11.16b, v0.16b, v9.16b
    bcax v27.16b, v9.16b, v12.16b, v0.16b
    bcax v0.16b, v0.16b, v13.16b, v12.16b
    bcax v1.16b, v12.16b, v11.16b, v13.16b
    bcax v31.16b, v13.16b, v9.16b, v11.16b
    eor v0.16b, v0.16b, v14.16b
    // Round 4, constants advance in FIPS 202 order.
    eor3 v9.16b, v2.16b, v20.16b, v24.16b
    eor3 v9.16b, v0.16b, v19.16b, v9.16b
    eor3 v10.16b, v5.16b, v18.16b, v16.16b
    eor3 v10.16b, v1.16b, v8.16b, v10.16b
    eor3 v11.16b, v28.16b, v4.16b, v26.16b
    eor3 v11.16b, v31.16b, v6.16b, v11.16b
    eor3 v12.16b, v25.16b, v7.16b, v21.16b
    eor3 v12.16b, v17.16b, v22.16b, v12.16b
    eor3 v13.16b, v29.16b, v23.16b, v3.16b
    eor3 v13.16b, v27.16b, v30.16b, v13.16b
    rax1 v14.2d, v13.2d, v10.2d
    rax1 v15.2d, v9.2d, v11.2d
    rax1 v10.2d, v10.2d, v12.2d
    rax1 v11.2d, v11.2d, v13.2d
    rax1 v9.2d, v12.2d, v9.2d
    eor v0.16b, v14.16b, v0.16b
    xar v1.2d, v1.2d, v15.2d, #0x3f
    xar v12.2d, v8.2d, v15.2d, #0x14
    xar v8.2d, v30.2d, v9.2d, #0x2c
    xar v30.2d, v26.2d, v10.2d, #0x3
    xar v26.2d, v29.2d, v9.2d, #0x19
    xar v29.2d, v24.2d, v14.2d, #0x2e
    xar v31.2d, v31.2d, v10.2d, #0x2
    xar v13.2d, v28.2d, v10.2d, #0x15
    xar v25.2d, v25.2d, v11.2d, #0x27
    xar v24.2d, v23.2d, v9.2d, #0x38
    xar v23.2d, v21.2d, v11.2d, #0x8
    xar v20.2d, v20.2d, v14.2d, #0x17
    xar v27.2d, v27.2d, v9.2d, #0x25
    xar v9.2d, v3.2d, v9.2d, #0x32
    xar v28.2d, v16.2d, v15.2d, #0x3e
    xar v22.2d, v22.2d, v11.2d, #0x9
    xar v3.2d, v18.2d, v15.2d, #0x13
    xar v18.2d, v19.2d, v14.2d, #0x1c
    xar v17.2d, v17.2d, v11.2d, #0x24
    xar v11.2d, v7.2d, v11.2d, #0x2b
    xar v19.2d, v4.2d, v10.2d, #0x31
    xar v5.2d, v5.2d, v15.2d, #0x36
    xar v6.2d, v6.2d, v10.2d, #0x3a
    xar v10.2d, v2.2d, v14.2d, #0x3d
    ld1r {v14.2d}, [x1], #8
    bcax v2.16b, v31.16b, v26.16b, v22.16b
    bcax v16.16b, v22.16b, v20.16b, v26.16b
    bcax v26.16b, v26.16b, v28.16b, v20.16b
    bcax v21.16b, v20.16b, v31.16b, v28.16b
    bcax v15.16b, v28.16b, v22.16b, v31.16b
    bcax v4.16b, v5.16b, v23.16b, v19.16b
    bcax v7.16b, v19.16b, v27.16b, v23.16b
    bcax v23.16b, v23.16b, v18.16b, v27.16b
    bcax v20.16b, v27.16b, v5.16b, v18.16b
    bcax v18.16b, v18.16b, v19.16b, v5.16b
    bcax v19.16b, v1.16b, v25.16b, v6.16b
    bcax v5.16b, v6.16b, v24.16b, v25.16b
    bcax v28.16b, v25.16b, v29.16b, v24.16b
    bcax v25.16b, v24.16b, v1.16b, v29.16b
    bcax v29.16b, v29.16b, v6.16b, v1.16b
    bcax v6.16b, v10.16b, v30.16b, v3.16b
    bcax v22.16b, v3.16b, v17.16b, v30.16b
    bcax v30.16b, v30.16b, v8.16b, v17.16b
    bcax v24.16b, v17.16b, v10.16b, v8.16b
    bcax v8.16b, v8.16b, v3.16b, v10.16b
    bcax v17.16b, v11.16b, v0.16b, v9.16b
    bcax v27.16b, v9.16b, v12.16b, v0.16b
    bcax v0.16b, v0.16b, v13.16b, v12.16b
    bcax v1.16b, v12.16b, v11.16b, v13.16b
    bcax v31.16b, v13.16b, v9.16b, v11.16b
    eor v0.16b, v0.16b, v14.16b
    // Round 5, constants advance in FIPS 202 order.
    eor3 v9.16b, v19.16b, v20.16b, v2.16b
    eor3 v9.16b, v0.16b, v24.16b, v9.16b
    eor3 v10.16b, v5.16b, v18.16b, v16.16b
    eor3 v10.16b, v1.16b, v8.16b, v10.16b
    eor3 v11.16b, v28.16b, v4.16b, v26.16b
    eor3 v11.16b, v31.16b, v6.16b, v11.16b
    eor3 v12.16b, v25.16b, v7.16b, v21.16b
    eor3 v12.16b, v17.16b, v22.16b, v12.16b
    eor3 v13.16b, v29.16b, v23.16b, v15.16b
    eor3 v13.16b, v27.16b, v30.16b, v13.16b
    rax1 v14.2d, v13.2d, v10.2d
    rax1 v3.2d, v9.2d, v11.2d
    rax1 v10.2d, v10.2d, v12.2d
    rax1 v11.2d, v11.2d, v13.2d
    rax1 v9.2d, v12.2d, v9.2d
    eor v0.16b, v14.16b, v0.16b
    xar v1.2d, v1.2d, v3.2d, #0x3f
    xar v12.2d, v8.2d, v3.2d, #0x14
    xar v8.2d, v30.2d, v9.2d, #0x2c
    xar v30.2d, v26.2d, v10.2d, #0x3
    xar v26.2d, v29.2d, v9.2d, #0x19
    xar v29.2d, v2.2d, v14.2d, #0x2e
    xar v31.2d, v31.2d, v10.2d, #0x2
    xar v13.2d, v28.2d, v10.2d, #0x15
    xar v25.2d, v25.2d, v11.2d, #0x27
    xar v2.2d, v23.2d, v9.2d, #0x38
    xar v23.2d, v21.2d, v11.2d, #0x8
    xar v20.2d, v20.2d, v14.2d, #0x17
    xar v27.2d, v27.2d, v9.2d, #0x25
    xar v9.2d, v15.2d, v9.2d, #0x32
    xar v28.2d, v16.2d, v3.2d, #0x3e
    xar v22.2d, v22.2d, v11.2d, #0x9
    xar v15.2d, v18.2d, v3.2d, #0x13
    xar v18.2d, v24.2d, v14.2d, #0x1c
    xar v17.2d, v17.2d, v11.2d, #0x24
    xar v11.2d, v7.2d, v11.2d, #0x2b
    xar v24.2d, v4.2d, v10.2d, #0x31
    xar v5.2d, v5.2d, v3.2d, #0x36
    xar v6.2d, v6.2d, v10.2d, #0x3a
    xar v10.2d, v19.2d, v14.2d, #0x3d
    ld1r {v14.2d}, [x1], #8
    bcax v19.16b, v31.16b, v26.16b, v22.16b
    bcax v16.16b, v22.16b, v20.16b, v26.16b
    bcax v26.16b, v26.16b, v28.16b, v20.16b
    bcax v21.16b, v20.16b, v31.16b, v28.16b
    bcax v3.16b, v28.16b, v22.16b, v31.16b
    bcax v4.16b, v5.16b, v23.16b, v24.16b
    bcax v7.16b, v24.16b, v27.16b, v23.16b
    bcax v23.16b, v23.16b, v18.16b, v27.16b
    bcax v20.16b, v27.16b, v5.16b, v18.16b
    bcax v18.16b, v18.16b, v24.16b, v5.16b
    bcax v24.16b, v1.16b, v25.16b, v6.16b
    bcax v5.16b, v6.16b, v2.16b, v25.16b
    bcax v28.16b, v25.16b, v29.16b, v2.16b
    bcax v25.16b, v2.16b, v1.16b, v29.16b
    bcax v29.16b, v29.16b, v6.16b, v1.16b
    bcax v6.16b, v10.16b, v30.16b, v15.16b
    bcax v22.16b, v15.16b, v17.16b, v30.16b
    bcax v30.16b, v30.16b, v8.16b, v17.16b
    bcax v2.16b, v17.16b, v10.16b, v8.16b
    bcax v8.16b, v8.16b, v15.16b, v10.16b
    bcax v17.16b, v11.16b, v0.16b, v9.16b
    bcax v27.16b, v9.16b, v12.16b, v0.16b
    bcax v0.16b, v0.16b, v13.16b, v12.16b
    bcax v1.16b, v12.16b, v11.16b, v13.16b
    bcax v31.16b, v13.16b, v9.16b, v11.16b
    eor v0.16b, v0.16b, v14.16b
    // Round 6, constants advance in FIPS 202 order.
    eor3 v9.16b, v24.16b, v20.16b, v19.16b
    eor3 v9.16b, v0.16b, v2.16b, v9.16b
    eor3 v10.16b, v5.16b, v18.16b, v16.16b
    eor3 v10.16b, v1.16b, v8.16b, v10.16b
    eor3 v11.16b, v28.16b, v4.16b, v26.16b
    eor3 v11.16b, v31.16b, v6.16b, v11.16b
    eor3 v12.16b, v25.16b, v7.16b, v21.16b
    eor3 v12.16b, v17.16b, v22.16b, v12.16b
    eor3 v13.16b, v29.16b, v23.16b, v3.16b
    eor3 v13.16b, v27.16b, v30.16b, v13.16b
    rax1 v14.2d, v13.2d, v10.2d
    rax1 v15.2d, v9.2d, v11.2d
    rax1 v10.2d, v10.2d, v12.2d
    rax1 v11.2d, v11.2d, v13.2d
    rax1 v9.2d, v12.2d, v9.2d
    eor v0.16b, v14.16b, v0.16b
    xar v1.2d, v1.2d, v15.2d, #0x3f
    xar v12.2d, v8.2d, v15.2d, #0x14
    xar v8.2d, v30.2d, v9.2d, #0x2c
    xar v30.2d, v26.2d, v10.2d, #0x3
    xar v26.2d, v29.2d, v9.2d, #0x19
    xar v29.2d, v19.2d, v14.2d, #0x2e
    xar v31.2d, v31.2d, v10.2d, #0x2
    xar v13.2d, v28.2d, v10.2d, #0x15
    xar v25.2d, v25.2d, v11.2d, #0x27
    xar v19.2d, v23.2d, v9.2d, #0x38
    xar v23.2d, v21.2d, v11.2d, #0x8
    xar v20.2d, v20.2d, v14.2d, #0x17
    xar v27.2d, v27.2d, v9.2d, #0x25
    xar v9.2d, v3.2d, v9.2d, #0x32
    xar v28.2d, v16.2d, v15.2d, #0x3e
    xar v22.2d, v22.2d, v11.2d, #0x9
    xar v3.2d, v18.2d, v15.2d, #0x13
    xar v18.2d, v2.2d, v14.2d, #0x1c
    xar v17.2d, v17.2d, v11.2d, #0x24
    xar v11.2d, v7.2d, v11.2d, #0x2b
    xar v2.2d, v4.2d, v10.2d, #0x31
    xar v5.2d, v5.2d, v15.2d, #0x36
    xar v6.2d, v6.2d, v10.2d, #0x3a
    xar v10.2d, v24.2d, v14.2d, #0x3d
    ld1r {v14.2d}, [x1], #8
    bcax v24.16b, v31.16b, v26.16b, v22.16b
    bcax v16.16b, v22.16b, v20.16b, v26.16b
    bcax v26.16b, v26.16b, v28.16b, v20.16b
    bcax v21.16b, v20.16b, v31.16b, v28.16b
    bcax v15.16b, v28.16b, v22.16b, v31.16b
    bcax v4.16b, v5.16b, v23.16b, v2.16b
    bcax v7.16b, v2.16b, v27.16b, v23.16b
    bcax v23.16b, v23.16b, v18.16b, v27.16b
    bcax v20.16b, v27.16b, v5.16b, v18.16b
    bcax v18.16b, v18.16b, v2.16b, v5.16b
    bcax v2.16b, v1.16b, v25.16b, v6.16b
    bcax v5.16b, v6.16b, v19.16b, v25.16b
    bcax v28.16b, v25.16b, v29.16b, v19.16b
    bcax v25.16b, v19.16b, v1.16b, v29.16b
    bcax v29.16b, v29.16b, v6.16b, v1.16b
    bcax v6.16b, v10.16b, v30.16b, v3.16b
    bcax v22.16b, v3.16b, v17.16b, v30.16b
    bcax v30.16b, v30.16b, v8.16b, v17.16b
    bcax v19.16b, v17.16b, v10.16b, v8.16b
    bcax v8.16b, v8.16b, v3.16b, v10.16b
    bcax v17.16b, v11.16b, v0.16b, v9.16b
    bcax v27.16b, v9.16b, v12.16b, v0.16b
    bcax v0.16b, v0.16b, v13.16b, v12.16b
    bcax v1.16b, v12.16b, v11.16b, v13.16b
    bcax v31.16b, v13.16b, v9.16b, v11.16b
    eor v0.16b, v0.16b, v14.16b
    subs w2, w2, #1
    b.ne Lmldsa_keccak6_rounds
    zip1 v9.2d, v0.2d, v1.2d
    zip2 v1.2d, v1.2d, v31.2d
    zip1 v31.2d, v31.2d, v17.2d
    stp q9, q31, [x0]
    zip2 v17.2d, v17.2d, v27.2d
    zip1 v27.2d, v27.2d, v19.2d
    zip2 v19.2d, v19.2d, v8.2d
    stp q17, q19, [x0, #0xe0]
    zip1 v17.2d, v8.2d, v6.2d
    stp q27, q17, [x0, #0x20]
    zip2 v6.2d, v6.2d, v22.2d
    zip1 v17.2d, v22.2d, v30.2d
    zip2 v19.2d, v30.2d, v2.2d
    stp q6, q19, [x0, #0x100]
    zip1 v3.2d, v2.2d, v5.2d
    stp q17, q3, [x0, #0x40]
    zip2 v3.2d, v5.2d, v28.2d
    zip1 v5.2d, v28.2d, v25.2d
    zip2 v6.2d, v25.2d, v29.2d
    stp q3, q6, [x0, #0x120]
    zip1 v3.2d, v29.2d, v20.2d
    stp q5, q3, [x0, #0x60]
    zip2 v3.2d, v20.2d, v18.2d
    zip1 v5.2d, v18.2d, v4.2d
    zip2 v4.2d, v4.2d, v7.2d
    stp q3, q4, [x0, #0x140]
    zip1 v3.2d, v7.2d, v23.2d
    stp q5, q3, [x0, #0x80]
    zip2 v3.2d, v23.2d, v24.2d
    zip1 v4.2d, v24.2d, v16.2d
    zip2 v5.2d, v16.2d, v26.2d
    stp q3, q5, [x0, #0x160]
    zip1 v3.2d, v26.2d, v21.2d
    stp q4, q3, [x0, #0xa0]
    zip2 v3.2d, v21.2d, v15.2d
    mov v15.d[1], v0.d[1]
    stp q15, q1, [x0, #0xc0]
    str q3, [x0, #0x180]
    ldp d8, d9, [sp, #0]
    .cfi_restore 72
    .cfi_restore 73
    ldp d10, d11, [sp, #16]
    .cfi_restore 74
    .cfi_restore 75
    ldp d12, d13, [sp, #32]
    .cfi_restore 76
    .cfi_restore 77
    ldp d14, d15, [sp, #48]
    .cfi_restore 78
    .cfi_restore 79
    add sp, sp, #64
    .cfi_def_cfa_offset 0
    ret
    .cfi_endproc
.section __TEXT,__const
.p2align 3
Lmldsa_keccak6_rc:
    .quad 0x0000000000000001
    .quad 0x0000000000008082
    .quad 0x800000000000808a
    .quad 0x8000000080008000
    .quad 0x000000000000808b
    .quad 0x0000000080000001
    .quad 0x8000000080008081
    .quad 0x8000000000008009
    .quad 0x000000000000008a
    .quad 0x0000000000000088
    .quad 0x0000000080008009
    .quad 0x000000008000000a
    .quad 0x000000008000808b
    .quad 0x800000000000008b
    .quad 0x8000000000008089
    .quad 0x8000000000008003
    .quad 0x8000000000008002
    .quad 0x8000000000000080
    .quad 0x000000000000800a
    .quad 0x800000008000000a
    .quad 0x8000000080008081
    .quad 0x8000000000008080
    .quad 0x0000000080000001
    .quad 0x8000000080008008
