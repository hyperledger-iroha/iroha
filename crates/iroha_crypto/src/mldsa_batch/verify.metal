#include <metal_stdlib>
using namespace metal;

// FIPS 202 Keccak-f[1600], indexed by x + 5*y.
constant ulong RC[24] = {
    0x0000000000000001ul, 0x0000000000008082ul, 0x800000000000808aul, 0x8000000080008000ul,
    0x000000000000808bul, 0x0000000080000001ul, 0x8000000080008081ul, 0x8000000000008009ul,
    0x000000000000008aul, 0x0000000000000088ul, 0x0000000080008009ul, 0x000000008000000aul,
    0x000000008000808bul, 0x800000000000008bul, 0x8000000000008089ul, 0x8000000000008003ul,
    0x8000000000008002ul, 0x8000000000000080ul, 0x000000000000800aul, 0x800000008000000aul,
    0x8000000080008081ul, 0x8000000000008080ul, 0x0000000080000001ul, 0x8000000080008008ul,
};
constant uint RHO[25] = {
     0,  1, 62, 28, 27,
    36, 44,  6, 55, 20,
     3, 10, 43, 25, 39,
    41, 45, 15, 21,  8,
    18,  2, 61, 56, 14,
};

inline void keccak_f1600(thread ulong *a) {
    // Unroll the fixed lane indices so the compiler can keep the state in registers.
    for (uint round = 0; round < 24; ++round) {
        ulong c[5], b[25];
        #pragma clang loop unroll(full)
        for (uint x = 0; x < 5; ++x) {
            c[x] = a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20];
        }
        #pragma clang loop unroll(full)
        for (uint i = 0; i < 25; ++i) {
            const uint x = i % 5, y = i / 5;
            const ulong d = c[(x + 4) % 5] ^ rotate(c[(x + 1) % 5], 1ul);
            b[y + 5 * ((2 * x + 3 * y) % 5)] = rotate(a[i] ^ d, ulong(RHO[i]));
        }
        #pragma clang loop unroll(full)
        for (uint i = 0; i < 25; ++i) {
            const uint row = 5 * (i / 5);
            a[i] = b[i] ^ (~b[row + (i + 1) % 5] & b[row + (i + 2) % 5]);
        }
        a[0] ^= RC[round];
    }
}

// FIPS 204 ExpandA. Dispatch exactly keys*K*L threads with shape = (K, L).
// Each thread produces one contiguous polynomial for [key][row][column].
kernel void mldsa_expand_a(
    device const ulong *keys [[buffer(0)]],
    device int *matrices [[buffer(3)]],
    constant uint2 &shape [[buffer(2)]],
    uint gid [[thread_position_in_grid]]
) {
    const uint column = gid % shape.y;
    const uint row = (gid / shape.y) % shape.x;
    const uint key = gid / (shape.x * shape.y);
    device int *out = matrices + 256 * gid;

    // SHAKE128(rho || column || row), padded to the 168-byte rate.
    ulong a[25] = {};
    for (uint i = 0; i < 4; ++i) a[i] = keys[(4 + 40 * shape.x) * key + i];
    a[4] = column | (row << 8) | 0x1f0000;
    a[20] = 1ul << 63;

    uint used = 0;
    #pragma clang loop unroll(disable)
    for (uint squeeze = 0; squeeze < 5; ++squeeze) {
        keccak_f1600(a);
        // Every three words yield eight little-endian 23-bit candidates.
        #pragma clang loop unroll(full)
        for (uint i = 0; i < 21; i += 3) {
            const ulong x = a[i], y = a[i + 1], z = a[i + 2];
            const uint candidates[8] = {
                uint(x), uint(x >> 24), uint((x >> 48) | (y << 16)), uint(y >> 8),
                uint(y >> 32), uint((y >> 56) | (z << 8)), uint(z >> 16), uint(z >> 40),
            };
            #pragma clang loop unroll(full)
            for (uint j = 0; j < 8; ++j) {
                const uint value = candidates[j] & 0x7fffff;
                if (used < 256 && value < 8380417) out[used++] = int(value);
            }
        }
    }
    // If 280 candidates did not suffice, request an unbounded CPU resample.
    if (used < 256) {
        for (uint i = used; i < 256; ++i) out[i] = 0;
        out[0] = -1;
    }
}
// Absorb a key or commitment input. Both lengths are whole words and
// both use the 136-byte SHAKE256 rate. Lane 16 carries the final pad bit.
inline void shake256(thread ulong *state, device const ulong *input, uint words) {
    while (words >= 17) {
        #pragma clang loop unroll(full)
        for (uint j = 0; j < 17; ++j) state[j] ^= input[j];
        keccak_f1600(state);
        input += 17;
        words -= 17;
    }
    #pragma clang loop unroll(full)
    for (uint j = 0; j < 17; ++j) {
        if (j < words) state[j] ^= input[j];
        if (j == words) state[j] ^= 0x1ful;
    }
    state[16] ^= 1ul << 63;
    keccak_f1600(state);
}

// The key and message digest have no dependency on the matrix,
// challenge or hint indices. Their only output is the 64-byte prefix.
kernel void mldsa_mu(
    device const ulong *keys [[buffer(0)]],
    constant uint2 &shape [[buffer(2)]],
    device ulong *transcript [[buffer(6)]],
    device const ulong *padded [[buffer(9)]],
    uint n [[thread_position_in_grid]]
) {
    const uint key_words = 4 + 40*shape.x;
    // tr = H(pk), mu = H(tr || 00 00 || M). Keep only tr in the first
    // eight lanes and absorb the remaining nine pre-padded words.
    ulong state[25] = {};
    shake256(state, keys + n*key_words, key_words);
    for (uint i = 8; i < 17; ++i) state[i] = padded[n*9 + i-8];
    for (uint i = 17; i < 25; ++i) state[i] = 0;
    keccak_f1600(state);
    for (uint i = 0; i < 8; ++i) transcript[n*136 + i] = state[i];
}

// One lane per signature. Two signature strides are odd, so use byte loads.
kernel void mldsa_inputs(
    device const uchar *sigs [[buffer(1)]],
    constant uint2 &shape [[buffer(2)]],
    device int *challenges [[buffer(4)]],
    device atomic_uint *errors [[buffer(7)]],
    device uchar *hints [[buffer(8)]],
    uint n [[thread_position_in_grid]]
) {
    const uint K = shape.x;
    const uint sig_bytes = K == 4 ? 2420 : (K == 6 ? 3309 : 4627);
    const uint omega = K == 4 ? 80 : (K == 6 ? 55 : 75);
    const uint tau = K == 4 ? 39 : (K == 6 ? 49 : 60);
    device const uchar *sig = sigs + n*sig_bytes;

    // SampleInBall. A single squeeze normally suffices. If it runs out,
    // the CPU verifier restarts with its unbounded rejection sampler.
    ulong sample[25] = {};
    for (uint i = 0; i < K*8; ++i) sample[i/8] |= ulong(sig[i]) << (8*(i%8));
    sample[K] = 0x1f;
    sample[16] = 1ul << 63;
    keccak_f1600(sample);
    ulong signs = sample[0];
    device int *c = challenges + n*256;
    device int4 *init = reinterpret_cast<device int4 *>(c);
    for (uint i = 0; i < 64; ++i) init[i] = 0;
    uint next = 256-tau;
    for (uint pos = 8; pos < 136 && next < 256; ++pos) {
        uint j = uchar(sample[pos/8] >> (8*(pos%8)));
        if (j <= next) {
            c[next++] = c[j];
            c[j] = 1 - 2*int(signs & 1ul);
            signs >>= 1;
        }
    }

    // HintBitUnpack. Validate the cumulative end before reading indices.
    device const uchar *indices = sig + sig_bytes - K - omega;
    device uchar *h = hints + n*K*256;
    device uint4 *clear = reinterpret_cast<device uint4 *>(h);
    for (uint i = 0; i < K*16; ++i) clear[i] = 0;
    uint flags = next == 256 ? 4 : 2;
    uint begin = 0;
    for (uint row = 0; row < K; ++row) {
        uint end = indices[omega+row];
        if (end < begin || end > omega) {
            flags |= 1;
            break;
        }
        for (uint j = begin; j < end; ++j) {
            if (j > begin && indices[j-1] >= indices[j]) flags |= 1;
            h[256*row + indices[j]] = 1;
        }
        begin = end;
    }
    for (uint j = begin; j < omega; ++j) {
        if (indices[j] != 0) flags |= 1;
    }
    atomic_store_explicit(errors+n, flags, memory_order_relaxed);
}


// Signed even representatives of 2^32*1753^bitreverse8(i) modulo 8,380,417.
constant int ml_roots[256] = {
    0, -8354570, -2608894, 7861508, 237124, -777960, -876248, 466468,
    -6554070, -6026966, 8021166, 6288512, -5260684, 5495562, -5268920, -5700314,
    2725464, 1024112, -1079900, 3585928, -549488, -1119584, 2619752, 6271868,
    -2118186, 4520680, 6980856, -3277672, -6623180, -19422, -4369920, -8100412,
    -5674394, 95776, -5303092, -4849980, 6718724, -3592148, -2537516, -4464978,
    4519302, -3043716, 3574422, 5512770, 3539968, 8079950, 2348700, 7841118,
    6681150, -1643818, 3505694, 4558682, -4873154, 6239768, -1600420, 3699596,
    811944, 531354, 954230, -4499374, 3900724, -2556880, 2071892, 5582638,
    4450022, 6851714, 4702672, 5339162, 6927966, 3475950, -6203962, 6795196,
    7122806, 1939314, -4083598, -1000202, -3190144, -3157330, -3632928, 126922,
    3412210, 7396998, 2147896, -5665122, 5412772, 4686924, 7969390, 5903370,
    -671102, 7151892, 8357436, 7072248, 7998430, 1349076, -6527646, -1430430,
    5037034, 264944, -7871466, 3097992, 44288, -1100098, 904516, 3958618,
    -3724342, -8578, 1653064, -3249728, 2389356, 8169440, -7620448, -1316856,
    189548, -3553272, 3159746, -1851402, 5971092, -177440, -7064828, 1341330,
    -7094748, -1584928, -812732, -1439742, -3019102, -3881060, 4751448, -4540456,
    -6288750, 3407706, 2316500, 3817976, -3342478, -6136326, 5933984, -3562462,
    -8113420, -5945978, -1235728, -4867236, -3520352, -3759364, -1197226, -3193378,
    900702, 1859098, 909542, 819034, -7884926, -1613174, -43260, -522500,
    7725090, -3122442, 2031748, 3207046, 4823422, -525098, -768622, -3595838,
    -8038120, 286988, 5942594, -4272102, -4943130, 5038140, -6644538, 203044,
    -5538076, -5688936, -2590150, -7115408, 4055324, 1247620, -5894064, 1595974,
    -3767016, 1250494, -5744496, -3548272, 5386378, -6511298, -6476982, -1050970,
    -1333058, -7143142, -3318210, 6950192, -451100, -7067962, -5074302, -1962642,
    7100756, -6463336, -2546312, 7005614, -6880252, -7603226, 2235880, -4974386,
    -542412, -2831860, -1671176, 6533464, 5796124, -3724270, 594136, 4603424,
    -2013608, -5948022, -5925962, 8215696, 1957272, 3369112, -8194886, 7173032,
    -3183426, 162844, 1616392, -5366416, -7570268, 1652634, 4686184, 6581310,
    -3038916, -4856520, -4513516, 269760, -6167306, -975884, -6662682, 472078,
    7953734, 1723600, -1803090, 1910376, -1667432, 7276084, -260646, 4546524,
    -2939036, 6144432, 7959518, 6094090, -8196974, 7403526, 1612842, 4834730,
    -554416, 3919660, -48306, 7018208, 3937738, 1400424, -846154, 1976782,
};

// Montgomery reduction using the signed low-word correction in the CPU verifier.
// Even with L=7 the full dot and correction stay inside signed 64 bits.
inline int ml_reduce(long a) {
    int correction = as_type<int>(uint(a) * 58728449u);
    return int((a - long(correction) * 8380417L) >> 32);
}
inline int ml_product(int x, int root) {
    // x*root and correction*q have exactly the same low half. Their
    // signed high halves therefore subtract with no borrowed bit.
    int correction = as_type<int>(uint(x) * uint(root) * 58728449u);
    return mulhi(x,root) - mulhi(correction,8380417);
}
inline int ml_unpack_z(device const uchar *src, uint i, uint bits) {
    uint bit = i * bits;
    device const uchar *p = src + (bit >> 3);
    uint packed = uint(p[0]) | (uint(p[1]) << 8) | (uint(p[2]) << 16);
    return int(1u << (bits-1)) - int((packed >> (bit & 7u)) & ((1u << bits)-1u));
}
inline int ml_unpack_t1(device const uchar *src, uint i) {
    uint bit = i * 10u;
    device const uchar *p = src + (bit >> 3);
    return int((((uint(p[0]) | (uint(p[1]) << 8)) >> (bit & 7u)) & 1023u) << 13);
}

// One 128-thread group per polynomial, storing z, t1*2^13, c in order.
kernel void mldsa_ntt(
    device const uchar *keys [[buffer(0)]],
    device const uchar *sigs [[buffer(1)]],
    constant uint2 &shape [[buffer(2)]],
    device const int *challenge [[buffer(4)]],
    device int *transformed [[buffer(5)]],
    device atomic_uint *errors [[buffer(7)]],
    uint g [[threadgroup_position_in_grid]],
    uint t [[thread_index_in_threadgroup]]) {
    uint K = shape.x, L = shape.y;
    uint n = g / (K+L+1u);
    uint j = g - n*(K+L+1u);
    int a, b;
    if (j < L) {
        uint bytes = K == 4 ? 2420u : (K == 6 ? 3309u : 4627u);
        uint bits = K == 4 ? 18u : 20u;
        uint beta = K == 4 ? 78u : (K == 6 ? 196u : 120u);
        device const uchar *src = sigs + n*bytes + K*8u + j*32u*bits;
        a = ml_unpack_z(src,t,bits);
        b = ml_unpack_z(src,t+128u,bits);
        if (uint(max(abs(a),abs(b))) >= (1u << (bits-1u))-beta) {
            atomic_fetch_or_explicit(errors+n,1u,memory_order_relaxed);
        }
    } else if (j < L+K) {
        device const uchar *src = keys + n*(32u + 320u*K) + 32u + 320u*(j-L);
        a = ml_unpack_t1(src,t);
        b = ml_unpack_t1(src,t+128u);
    } else {
        a = challenge[n*256u + t];
        b = challenge[n*256u + t+128u];
    }
    threadgroup int x[256];
    int r = ml_product(b,ml_roots[1]);
    x[t] = a+r;
    x[t+128] = a-r;
    for (uint h=64u; h>0; h>>=1u) {
        threadgroup_barrier(mem_flags::mem_threadgroup);
        uint group = t/h;
        uint i = t + group*h;
        int lo = x[i];
        int hi = ml_product(x[i+h],ml_roots[128u/h + group]);
        x[i] = lo+hi;
        x[i+h] = lo-hi;
    }
    // The final butterfly writes adjacent frequencies owned by this thread.
    transformed[g*256u + 2u*t] = x[2u*t];
    transformed[g*256u + 2u*t+1u] = x[2u*t+1u];
}

// Same signed reciprocal as soranet_pq::hint_codes. For |x| < q,
// h = floor((-x - [x < 0])/gamma2) modulo 2m. Its parity records
// the direction of UseHint, so toggling that bit applies the hint.
// mulhi followed by >>15 implements the full signed product >>47.
inline int ml_high(int x, uint K, uchar hint) {
    int reciprocal = K == 4 ? -1477838209 : -537395712;
    int h = (mulhi(x, reciprocal) >> 15) ^ int(hint);
    int d = (-h) >> 1;
    return K == 4 ? (d+44)%44 : (d&15);
}

// One 128-thread group per row of A. Every product uses FIPS frequency order.
kernel void mldsa_rows(
    constant uint2 &shape [[buffer(2)]],
    device const int *matrices [[buffer(3)]],
    device const int *transformed [[buffer(5)]],
    device uchar *transcript [[buffer(6)]],
    device atomic_uint *errors [[buffer(7)]],
    device const uchar *hints [[buffer(8)]],
    uint g [[threadgroup_position_in_grid]],
    uint t [[thread_index_in_threadgroup]]) {
    uint K = shape.x, L = shape.y;
    uint n = g/K;
    uint row = g-n*K;
    uint f = 2u*t;
    device const int *v = transformed + n*(K+L+1u)*256u + f;
    device const int *m = matrices + g*L*256u + f;
    long a = 0, b = 0;
    for (uint j=0; j<L; ++j) {
        int u = m[256u*j];
        if (t == 0u && u < 0) {
            atomic_fetch_or_explicit(errors+n,2u,memory_order_relaxed);
            u = 0;
        }
        a += long(u)*v[j*256u];
        b += long(m[256u*j+1])*v[j*256u+1];
    }
    a -= long(v[(L+K)*256u])*v[(L+row)*256u];
    b -= long(v[(L+K)*256u+1])*v[(L+row)*256u+1];
    threadgroup int x[256];
    int lo = ml_reduce(a), hi = ml_reduce(b);
    x[f] = lo+hi;
    x[f+1] = ml_product(lo-hi,-ml_roots[255u-t]);
    for (uint h=2u; h<128u; h<<=1u) {
        threadgroup_barrier(mem_flags::mem_threadgroup);
        uint group = t/h;
        uint i = t + group*h;
        int u = x[i], w = x[i+h];
        x[i] = u+w;
        x[i+h] = ml_product(u-w,-ml_roots[256u/h-1u-group]);
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);
    // Merge the final difference twiddle and inverse scale into one REDC.
    int u=x[t], w=x[t+128u];
    int p=ml_product(u+w,41978);
    int q=ml_product(u-w,-4404704);
    x[t]=ml_high(p,K,hints[g*256u+t]);
    x[t+128u]=ml_high(q,K,hints[g*256u+t+128u]);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    device uchar *out = transcript + n*1088u + 64u;
    if (K == 4u) {
        if (t < 64u) {
            uint i = 4u*t;
            int packed = x[i] | (x[i+1]<<6) | (x[i+2]<<12) | (x[i+3]<<18);
            out[192u*row + 3u*t] = uchar(packed);
            out[192u*row + 3u*t+1u] = uchar(packed>>8);
            out[192u*row + 3u*t+2u] = uchar(packed>>16);
        }
    } else {
        out[128u*row+t] = uchar(x[f] | (x[f+1u]<<4));
    }
}

// Return the recomputed commitment to the host for exact comparison.
kernel void mldsa_commitment(
    constant uint2 &shape [[buffer(2)]],
    device const ulong *transcript [[buffer(6)]],
    device ulong *out [[buffer(10)]],
    uint n [[thread_position_in_grid]]
) {
    ulong state[25] = {};
    shake256(state, transcript + n*136, shape.x == 8 ? 136 : 104);
    for (uint i = 0; i < 8; ++i) out[n*8+i] = state[i];
}
