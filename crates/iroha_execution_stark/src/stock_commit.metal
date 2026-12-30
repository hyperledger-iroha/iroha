#include <metal_stdlib>
using namespace metal;

namespace stock_lde {
constant ulong epsilon = 0xfffffffful;

inline ulong sub(ulong a, ulong b) {
    return a - b - (a < b ? epsilon : 0ul);
}

inline ulong add(ulong a, ulong b) {
    const ulong biased = a + epsilon;
    const ulong sum = biased + b;
    return sum < biased ? sum : sum - epsilon;
}

// The host stores each twiddle scaled by 2^64 modulo the Goldilocks prime.
inline ulong mul_twiddle(ulong value, ulong factor) {
    const ulong lo = value * factor;
    const ulong hi = mulhi(value, factor);
    const ulong m = lo + (lo << 32);
    const ulong mp_hi = m - (m >> 32) - ulong(m < lo);
    return sub(hi, mp_hi);
}
}

// Dispatch (2 * physical columns, 1, 1) groups with (128 or 256, 1, 1)
// threads. The host binds n/2 ulong values at threadgroup-memory index zero.
kernel void stock_extend(
    device const ulong *coefficients [[buffer(0)]],
    device const ulong *factors [[buffer(1)]],
    device ulong *evaluations [[buffer(2)]],
    constant uint &log_n [[buffer(3)]],
    threadgroup ulong *scratch [[threadgroup(0)]],
    uint3 group [[threadgroup_position_in_grid]],
    uint lane [[thread_index_in_threadgroup]],
    uint3 group_size [[threads_per_threadgroup]])
{
    const uint n = 1u << log_n;
    const uint side_width = n >> 1;
    const uint side = group.x & 1u;
    const size_t column_base = size_t(group.x >> 1) * n;
    const uint stride = group_size.x;

    // The first split gives two disjoint subproblems after reading their
    // common input. Each group retains just its own half in local memory.
    for (uint i = lane; i < side_width; i += stride) {
        const ulong a = coefficients[column_base + i];
        const ulong t = stock_lde::mul_twiddle(coefficients[column_base + side_width + i], factors[1]);
        scratch[i] = side == 0 ? stock_lde::add(a, t) : stock_lde::sub(a, t);
    }

    for (uint stage = 1; stage < log_n; ++stage) {
        const uint log_h = log_n - 1u - stage;
        const uint h = 1u << log_h;
        const uint groups = 1u << stage;
        threadgroup_barrier(mem_flags::mem_threadgroup);
        const uint side_factor = groups + side * (groups >> 1);
        for (uint i = lane; i < (side_width >> 1); i += stride) {
            const uint block = i >> log_h;
            const uint k = i + (block << log_h);
            const ulong a = scratch[k];
            const ulong t = stock_lde::mul_twiddle(scratch[k + h], factors[side_factor + block]);
            scratch[k] = stock_lde::add(a, t);
            scratch[k + h] = stock_lde::sub(a, t);
        }
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);

    // The first split selected the low bit of the natural evaluation index.
    // Reverse the remaining bits locally, including the n=2 single-point case.
    for (uint k = lane; k < side_width; k += stride) {
        const uint source = reverse_bits(k << 1) >> (32u - log_n);
        evaluations[column_base + 2u * k + side] = scratch[source];
    }
}


namespace stock_leaf {
constant ulong iv[8] = {
    0x6a09e667f3bcc908UL, 0xbb67ae8584caa73bUL, 0x3c6ef372fe94f82bUL, 0xa54ff53a5f1d36f1UL,
    0x510e527fade682d1UL, 0x9b05688c2b3e6c1fUL, 0x1f83d9abfb41bd6bUL, 0x5be0cd19137e2179UL
};

constant uchar sigma[10][16] = {
    {0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15},
    {14,10,4,8,9,15,13,6,1,12,0,2,11,7,5,3},
    {11,8,12,0,5,2,15,13,10,14,3,6,7,1,9,4},
    {7,9,3,1,13,12,11,14,2,6,5,10,4,0,15,8},
    {9,0,5,7,2,4,10,15,14,1,11,12,6,8,3,13},
    {2,12,6,10,0,11,8,3,4,13,7,5,15,14,1,9},
    {12,5,1,15,14,13,4,10,0,7,6,3,9,2,8,11},
    {13,11,7,14,12,1,3,9,5,0,15,4,8,6,2,10},
    {6,15,14,9,11,3,0,8,12,2,13,7,1,4,10,5},
    {10,2,8,4,7,6,1,5,15,11,9,14,3,12,13,0}
};

inline ulong ror(ulong x, uint n) { return (x >> n) | (x << (64u - n)); }

inline void mix(thread ulong &a, thread ulong &b, thread ulong &c, thread ulong &d,
                ulong x, ulong y) {
    a += b + x;
    d = ror(d ^ a, 32);
    c += d;
    b = ror(b ^ c, 24);
    a += b + y;
    d = ror(d ^ a, 16);
    c += d;
    b = ror(b ^ c, 63);
}

// RFC 7693 §3.2. The largest accepted uint width fits in the low counter word.
inline void compress(thread ulong *h, thread const ulong *m, ulong bytes, bool last) {
    ulong v[16];
    #pragma clang loop unroll(full)
    for (uint i = 0; i < 8; ++i) {
        v[i] = h[i];
        v[i + 8] = iv[i];
    }
    v[12] ^= bytes;
    if (last) v[14] = ~v[14];
    #pragma clang loop unroll(full)
    for (uint r = 0; r < 12; ++r) {
        constant uchar *s = sigma[r % 10];
        mix(v[0],v[4],v[8],v[12],m[s[0]],m[s[1]]);
        mix(v[1],v[5],v[9],v[13],m[s[2]],m[s[3]]);
        mix(v[2],v[6],v[10],v[14],m[s[4]],m[s[5]]);
        mix(v[3],v[7],v[11],v[15],m[s[6]],m[s[7]]);
        mix(v[0],v[5],v[10],v[15],m[s[8]],m[s[9]]);
        mix(v[1],v[6],v[11],v[12],m[s[10]],m[s[11]]);
        mix(v[2],v[7],v[8],v[13],m[s[12]],m[s[13]]);
        mix(v[3],v[4],v[9],v[14],m[s[14]],m[s[15]]);
    }
    #pragma clang loop unroll(full)
    for (uint i = 0; i < 8; ++i) h[i] ^= v[i] ^ v[i + 8];
}
} // namespace stock_leaf

kernel void stock_leaves(device const ulong *values [[buffer(0)]],
                         device const uint *logical_to_physical [[buffer(1)]],
                         device const ulong *header [[buffer(2)]],
                         device ulong *output [[buffer(3)]],
                         constant uint2 &shape [[buffer(4)]],
                         uint row [[thread_position_in_grid]]) {
    const uint n = shape.x, width = shape.y;
    if (row >= n) return;
    ulong h[8];
    #pragma clang loop unroll(full)
    for (uint i = 0; i < 8; ++i) h[i] = stock_leaf::iv[i];
    h[0] ^= 0x01010030UL; // Sequential, unkeyed BLAKE2b with a 48-byte digest.

    ulong m[16] = {};
    #pragma clang loop unroll(full)
    for (uint i = 0; i < 8; ++i) m[i] = header[i];
    uint consumed = min(width, 8u);
    for (uint i = 0; i < consumed; ++i) {
        m[8+i] = values[ulong(logical_to_physical[i]) * n + row];
    }
    stock_leaf::compress(h, m, 64UL + 8UL * consumed, consumed == width);
    while (width - consumed >= 16) {
        #pragma clang loop unroll(full)
        for (uint j = 0; j < 16; ++j)
            m[j] = values[ulong(logical_to_physical[consumed + j]) * n + row];
        consumed += 16;
        stock_leaf::compress(h, m, 64UL + 8UL * consumed, consumed == width);
    }
    if (consumed != width) {
        #pragma clang loop unroll(full)
        for (uint j = 0; j < 16; ++j)
            m[j] = j < width - consumed ? values[ulong(logical_to_physical[consumed+j]) * n + row] : 0;
        stock_leaf::compress(h, m, 64UL + 8UL * width, true);
    }
    #pragma clang loop unroll(full)
    for (uint i = 0; i < 6; ++i) output[ulong(row)*6 + i] = h[i];
}
