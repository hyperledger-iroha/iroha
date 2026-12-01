#include <metal_stdlib>
using namespace metal;

// FIPS 202 Keccak-f[1600]. Continuations are exact borrowed SHA3 states;
// the typed CPU owner has already encoded the complete prefix and body.
constant ulong keccak256_rc[24] = {
    0x0000000000000001UL,
    0x0000000000008082UL,
    0x800000000000808aUL,
    0x8000000080008000UL,
    0x000000000000808bUL,
    0x0000000080000001UL,
    0x8000000080008081UL,
    0x8000000000008009UL,
    0x000000000000008aUL,
    0x0000000000000088UL,
    0x0000000080008009UL,
    0x000000008000000aUL,
    0x000000008000808bUL,
    0x800000000000008bUL,
    0x8000000000008089UL,
    0x8000000000008003UL,
    0x8000000000008002UL,
    0x8000000000000080UL,
    0x000000000000800aUL,
    0x800000008000000aUL,
    0x8000000080008081UL,
    0x8000000000008080UL,
    0x0000000080000001UL,
    0x8000000080008008UL
};
inline ulong keccak256_rot(ulong value, uint count) {
    return rotate(value, ulong(count));
}

inline void keccak256_chi(thread ulong &a, thread ulong &b, thread ulong &c,
                          thread ulong &d, thread ulong &e) {
    const ulong first = a;
    const ulong second = b;
    a ^= (~b) & c;
    b ^= (~c) & d;
    c ^= (~d) & e;
    d ^= (~e) & first;
    e ^= (~first) & second;
}

// Each SIMD lane owns one message. Adjacent threads access adjacent scratch
// words. Keep the 25 lanes as named scalars through all 24 rounds so no
// addressable temporary array or global round-by-round exchange is needed.
inline void keccak256_permute(device volatile ulong *s, uint stride) {
    ulong a00 = s[0 * stride];
    ulong a10 = s[1 * stride];
    ulong a20 = s[2 * stride];
    ulong a30 = s[3 * stride];
    ulong a40 = s[4 * stride];
    ulong a01 = s[5 * stride];
    ulong a11 = s[6 * stride];
    ulong a21 = s[7 * stride];
    ulong a31 = s[8 * stride];
    ulong a41 = s[9 * stride];
    ulong a02 = s[10 * stride];
    ulong a12 = s[11 * stride];
    ulong a22 = s[12 * stride];
    ulong a32 = s[13 * stride];
    ulong a42 = s[14 * stride];
    ulong a03 = s[15 * stride];
    ulong a13 = s[16 * stride];
    ulong a23 = s[17 * stride];
    ulong a33 = s[18 * stride];
    ulong a43 = s[19 * stride];
    ulong a04 = s[20 * stride];
    ulong a14 = s[21 * stride];
    ulong a24 = s[22 * stride];
    ulong a34 = s[23 * stride];
    ulong a44 = s[24 * stride];

    for (uint round = 0; round < 24; ++round) {
        // Theta. The first subscript is x, the second y.
        const ulong c0 = a00 ^ a01 ^ a02 ^ a03 ^ a04;
        const ulong c1 = a10 ^ a11 ^ a12 ^ a13 ^ a14;
        const ulong c2 = a20 ^ a21 ^ a22 ^ a23 ^ a24;
        const ulong c3 = a30 ^ a31 ^ a32 ^ a33 ^ a34;
        const ulong c4 = a40 ^ a41 ^ a42 ^ a43 ^ a44;
        const ulong d0 = c4 ^ keccak256_rot(c1, 1);
        const ulong d1 = c0 ^ keccak256_rot(c2, 1);
        const ulong d2 = c1 ^ keccak256_rot(c3, 1);
        const ulong d3 = c2 ^ keccak256_rot(c4, 1);
        const ulong d4 = c3 ^ keccak256_rot(c0, 1);
        a00 ^= d0; a10 ^= d1; a20 ^= d2; a30 ^= d3; a40 ^= d4;
        a01 ^= d0; a11 ^= d1; a21 ^= d2; a31 ^= d3; a41 ^= d4;
        a02 ^= d0; a12 ^= d1; a22 ^= d2; a32 ^= d3; a42 ^= d4;
        a03 ^= d0; a13 ^= d1; a23 ^= d2; a33 ^= d3; a43 ^= d4;
        a04 ^= d0; a14 ^= d1; a24 ^= d2; a34 ^= d3; a44 ^= d4;

        // Rho and pi permute the 24 non-origin lanes in one cycle.
        // Walk the cycle backwards to overwrite each source only after use.
        const ulong first_lane = a10;
        a10 = keccak256_rot(a11, 44);
        a11 = keccak256_rot(a41, 20);
        a41 = keccak256_rot(a24, 61);
        a24 = keccak256_rot(a42, 39);
        a42 = keccak256_rot(a04, 18);
        a04 = keccak256_rot(a20, 62);
        a20 = keccak256_rot(a22, 43);
        a22 = keccak256_rot(a32, 25);
        a32 = keccak256_rot(a43, 8);
        a43 = keccak256_rot(a34, 56);
        a34 = keccak256_rot(a03, 41);
        a03 = keccak256_rot(a40, 27);
        a40 = keccak256_rot(a44, 14);
        a44 = keccak256_rot(a14, 2);
        a14 = keccak256_rot(a31, 55);
        a31 = keccak256_rot(a13, 45);
        a13 = keccak256_rot(a01, 36);
        a01 = keccak256_rot(a30, 28);
        a30 = keccak256_rot(a33, 21);
        a33 = keccak256_rot(a23, 15);
        a23 = keccak256_rot(a12, 10);
        a12 = keccak256_rot(a21, 6);
        a21 = keccak256_rot(a02, 3);
        a02 = keccak256_rot(first_lane, 1);

        keccak256_chi(a00, a10, a20, a30, a40);
        keccak256_chi(a01, a11, a21, a31, a41);
        keccak256_chi(a02, a12, a22, a32, a42);
        keccak256_chi(a03, a13, a23, a33, a43);
        keccak256_chi(a04, a14, a24, a34, a44);
        a00 ^= keccak256_rc[round];
    }
    s[0 * stride] = a00;
    s[1 * stride] = a10;
    s[2 * stride] = a20;
    s[3 * stride] = a30;
    s[4 * stride] = a40;
    s[5 * stride] = a01;
    s[6 * stride] = a11;
    s[7 * stride] = a21;
    s[8 * stride] = a31;
    s[9 * stride] = a41;
    s[10 * stride] = a02;
    s[11 * stride] = a12;
    s[12 * stride] = a22;
    s[13 * stride] = a32;
    s[14 * stride] = a42;
    s[15 * stride] = a03;
    s[16 * stride] = a13;
    s[17 * stride] = a23;
    s[18 * stride] = a33;
    s[19 * stride] = a43;
    s[20 * stride] = a04;
    s[21 * stride] = a14;
    s[22 * stride] = a24;
    s[23 * stride] = a34;
    s[24 * stride] = a44;
}

// Bodies have arbitrary byte alignment. The word loop reads only the bytes
// belonging to this job, including at a partial first or last sponge lane.
inline ulong keccak256_load_le(device const uchar *bytes, uint count) {
    ulong word = 0;
    for (uint i = 0; i < count; ++i) {
        word |= ulong(bytes[i]) << (8 * i);
    }
    return word;
}

kernel void fastpq_sha3_256_continuations(
    device const ulong *prefixes [[buffer(0)]],
    device const uchar *bodies [[buffer(1)]],
    device const ulong *slices [[buffer(2)]],
    device ulong *output [[buffer(3)]],
    device volatile ulong *scratch [[buffer(4)]],
    constant uint &job_count [[buffer(5)]],
    uint gid [[thread_position_in_grid]]
) {
    const uint stride = job_count;
    if (gid >= stride) return;
    device volatile ulong *s = scratch + gid;
    for (uint lane = 0; lane < 25; ++lane) s[lane * stride] = prefixes[26ul * gid + lane];
    uint position = uint(prefixes[26ul * gid + 25]);
    device const uchar *body = bodies + slices[2ul * gid];
    const uint length = uint(slices[2ul * gid + 1]); // host admits at most 8192 bytes
    for (uint offset = 0; offset < length;) {
        const uint byte_in_lane = position % 8;
        const uint take = min(8u - byte_in_lane, length - offset);
        const ulong word = keccak256_load_le(body + offset, take);
        s[(position / 8) * stride] ^= word << (8 * byte_in_lane);
        offset += take;
        position += take;
        if (position == 136) {
            keccak256_permute(s, stride);
            position = 0;
        }
    }
    s[(position / 8) * stride] ^= 0x06ul << ((position % 8) * 8);
    s[16 * stride] ^= 0x80ul << 56;
    keccak256_permute(s, stride);
    for (uint lane = 0; lane < 4; ++lane) output[4ul * gid + lane] = s[lane * stride];
    // The complete bound scratch span is observable to the host and erased
    // here. Host clearing and uncertain-completion quarantine also cover it.
    for (uint lane = 0; lane < 25; ++lane) s[lane * stride] = 0;
}
