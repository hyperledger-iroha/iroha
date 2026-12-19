#import <Metal/Metal.h>
#import <Foundation/Foundation.h>
#include <stdint.h>
#include <stddef.h>

static NSString* kMSLSource = @"\n"
"using namespace metal;\n"
"constant ulong CRC64_POLY = 0xC96C5795D7870F42ul;\n"
"constant ulong CRC64_CHUNK_SIZE = 16384ul;\n"
"kernel void classify_json(\n"
"    device const uchar* in  [[buffer(0)]],\n"
"    device uint* outS       [[buffer(1)]],\n"
"    device uint* outQ       [[buffer(2)]],\n"
"    device uint* outB       [[buffer(3)]],\n"
"    constant uint& n        [[buffer(4)]],\n"
"    uint gid [[thread_position_in_grid]]) {\n"
"    uint base = gid * 32u;\n"
"    if (base >= n) return;\n"
"    uint mS=0, mQ=0, mB=0;\n"
"    #pragma unroll\n"
"    for (uint i = 0; i < 32 && base + i < n; ++i) {\n"
"        uchar c = in[base + i];\n"
"        mQ |= uint(c == 34) << i;\n"
"        mB |= uint(c == 92) << i;\n"
"        bool s = (c=='{'||c=='}'||c=='['||c==']'||c==':'||c==',');\n"
"        mS |= uint(s) << i;\n"
"    }\n"
"    outS[gid] = mS; outQ[gid] = mQ; outB[gid] = mB;\n"
"}\n"
"\n"
"kernel void crc64_chunks(\n"
"    device const uchar* in [[buffer(0)]],\n"
"    constant ulong& n      [[buffer(1)]],\n"
"    device ulong* out      [[buffer(2)]],\n"
"    uint gid [[thread_position_in_grid]]) {\n"
"    ulong start = (ulong)gid * CRC64_CHUNK_SIZE;\n"
"    if (start >= n) { return; }\n"
"    ulong end = (n - start < CRC64_CHUNK_SIZE) ? n : (start + CRC64_CHUNK_SIZE);\n"
"    ulong crc = 0ul;\n"
"    for (ulong i = start; i < end; ++i) {\n"
"        crc ^= (ulong)in[i];\n"
"        for (uint bit = 0u; bit < 8u; ++bit) {\n"
"            if ((crc & 1ul) != 0ul) {\n"
"                crc = (crc >> 1) ^ CRC64_POLY;\n"
"            } else {\n"
"                crc >>= 1;\n"
"            }\n"
"        }\n"
"    }\n"
"    out[gid] = crc;\n"
"}\n"
"\n"
"struct SequenceSpan { ulong start; ulong end; };\n"
"constant uchar FLAG_COMPACT_LEN = 0x02;\n"
"bool read_u64_le(device const uchar* in, ulong n, ulong offset, thread ulong& out) {\n"
"    if (offset > n || n - offset < 8ul) { return false; }\n"
"    ulong value = 0ul;\n"
"    for (uint i = 0u; i < 8u; ++i) { value |= ((ulong)in[offset + i]) << (8u * i); }\n"
"    out = value;\n"
"    return true;\n"
"}\n"
"ulong varint_len(ulong value) {\n"
"    ulong len = 1ul;\n"
"    while (value >= 0x80ul) { value >>= 7u; len += 1ul; }\n"
"    return len;\n"
"}\n"
"bool read_value_len(device const uchar* in, ulong n, ulong offset, uchar flags, thread ulong& len, thread ulong& headerLen) {\n"
"    if ((flags & FLAG_COMPACT_LEN) == 0) {\n"
"        if (!read_u64_le(in, n, offset, len)) { return false; }\n"
"        headerLen = 8ul;\n"
"        return true;\n"
"    }\n"
"    ulong result = 0ul;\n"
"    uint shift = 0u;\n"
"    for (ulong idx = 0ul; idx < 10ul; ++idx) {\n"
"        if (offset + idx >= n) { return false; }\n"
"        uchar byte = in[offset + idx];\n"
"        ulong payload = (ulong)(byte & 0x7f);\n"
"        if (shift == 63u && payload > 1ul) { return false; }\n"
"        result |= payload << shift;\n"
"        if ((byte & 0x80) == 0) {\n"
"            ulong used = idx + 1ul;\n"
"            if (used != varint_len(result)) { return false; }\n"
"            len = result;\n"
"            headerLen = used;\n"
"            return true;\n"
"        }\n"
"        shift += 7u;\n"
"    }\n"
"    return false;\n"
"}\n"
"kernel void sequence_length_prefixed(\n"
"    device const uchar* in [[buffer(0)]],\n"
"    constant ulong& n [[buffer(1)]],\n"
"    constant ulong& count [[buffer(2)]],\n"
"    constant uchar& flags [[buffer(3)]],\n"
"    device SequenceSpan* spans [[buffer(4)]],\n"
"    device ulong* used [[buffer(5)]],\n"
"    device atomic_uint* status [[buffer(6)]],\n"
"    uint gid [[thread_position_in_grid]]) {\n"
"    if (gid != 0u) { return; }\n"
"    ulong offset = 8ul;\n"
"    for (ulong idx = 0ul; idx < count; ++idx) {\n"
"        ulong elemLen = 0ul;\n"
"        ulong headerLen = 0ul;\n"
"        if (!read_value_len(in, n, offset, flags, elemLen, headerLen)) { atomic_store_explicit(status, 1u, memory_order_relaxed); return; }\n"
"        if (headerLen > n - offset) { atomic_store_explicit(status, 1u, memory_order_relaxed); return; }\n"
"        ulong start = offset + headerLen;\n"
"        if (start > n || elemLen > n - start) { atomic_store_explicit(status, 1u, memory_order_relaxed); return; }\n"
"        ulong end = start + elemLen;\n"
"        spans[idx].start = start;\n"
"        spans[idx].end = end;\n"
"        offset = end;\n"
"    }\n"
"    *used = offset;\n"
"}\n";

static const uint64_t CRC64_POLY = 0xC96C5795D7870F42ULL;
static const uint64_t CRC64_INIT = 0xFFFFFFFFFFFFFFFFULL;
static const uint64_t CRC64_XOR_OUT = 0xFFFFFFFFFFFFFFFFULL;
static const size_t CRC64_CHUNK_SIZE = 16ULL * 1024ULL;

typedef struct {
    size_t start;
    size_t end;
} NoritoSequenceSpanMetal;

static BOOL read_u64_le_host(const uint8_t* input, size_t input_len, size_t offset, uint64_t* out) {
    if (offset > input_len || input_len - offset < 8ULL) {
        return NO;
    }
    uint64_t value = 0;
    for (uint32_t i = 0; i < 8U; ++i) {
        value |= ((uint64_t)input[offset + i]) << (8U * i);
    }
    *out = value;
    return YES;
}

static uint64_t gf2_matrix_times(const uint64_t* mat, uint64_t vec) {
    uint64_t sum = 0;
    int idx = 0;
    while (vec != 0) {
        if (vec & 1U) {
            sum ^= mat[idx];
        }
        vec >>= 1;
        idx += 1;
    }
    return sum;
}

static void gf2_matrix_square(uint64_t* square, const uint64_t* mat) {
    for (int n = 0; n < 64; ++n) {
        square[n] = gf2_matrix_times(mat, mat[n]);
    }
}

static uint64_t crc64_shift(uint64_t crc1, size_t len2) {
    if (len2 == 0) {
        return crc1;
    }
    uint64_t mat[64];
    uint64_t square[64];
    uint64_t row = 1ULL;
    mat[0] = CRC64_POLY;
    for (int n = 1; n < 64; ++n) {
        mat[n] = row;
        row <<= 1;
    }

    size_t len = len2 * 8ULL;
    while (len != 0) {
        if (len & 1ULL) {
            crc1 = gf2_matrix_times(mat, crc1);
        }
        gf2_matrix_square(square, mat);
        for (int n = 0; n < 64; ++n) {
            mat[n] = square[n];
        }
        len >>= 1;
    }

    return crc1;
}

static uint64_t crc64_combine(uint64_t crc1, uint64_t crc2, size_t len2) {
    if (len2 == 0) {
        return crc1;
    }
    uint64_t shifted = crc64_shift(crc1, len2);
    return shifted ^ crc2;
}

static BOOL wait_for_command_buffer(id<MTLCommandBuffer> command) {
    static const NSTimeInterval kMetalCommandTimeoutSeconds = 10.0;
    NSDate* deadline = [NSDate dateWithTimeIntervalSinceNow:kMetalCommandTimeoutSeconds];
    while (true) {
        MTLCommandBufferStatus status = [command status];
        if (status == MTLCommandBufferStatusCompleted) {
            return [command error] == nil;
        }
        if (status == MTLCommandBufferStatusError) {
            return NO;
        }
        if ([deadline timeIntervalSinceNow] <= 0.0) {
            return NO;
        }
        [NSThread sleepForTimeInterval:0.001];
    }
}

// Keep only immutable Metal objects across calls. Switching devices or
// unloading this helper releases the library and all three pipelines.
static id<MTLLibrary> library;
static NSMutableDictionary<NSString*, id<MTLComputePipelineState>>* pipelines;

__attribute__((destructor))
static void release_pipelines(void) {
    @autoreleasepool {
        @synchronized (kMSLSource) {
            pipelines = nil;
            library = nil;
        }
    }
}

static int run_kernel(id<MTLDevice> device, NSString* name,
                      const uint8_t* input, size_t len, NSUInteger threads,
                      void (^bind)(id<MTLComputeCommandEncoder>)) {
    id<MTLComputePipelineState> pipeline;
    @synchronized (kMSLSource) {
        if (library.device != device) {
            pipelines = [NSMutableDictionary dictionary];
            library = [device newLibraryWithSource:kMSLSource options:nil error:NULL];
            if (!library) return 4;
        }
        pipeline = pipelines[name];
        if (!pipeline) {
            id<MTLFunction> fn = [library newFunctionWithName:name];
            if (!fn) return 5;
            pipeline = [device newComputePipelineStateWithFunction:fn error:NULL];
            if (!pipeline) return 6;
            pipelines[name] = pipeline;
        }
    }

    // Each call owns the queue and copies the input. A timeout cannot leave
    // the device using the caller's memory or a callback into this library.
    NSUInteger group = MIN(threads, MIN(pipeline.maxTotalThreadsPerThreadgroup, 256u));
    if (group == 0) return 6;
    if (len > device.maxBufferLength) return 8;
    id<MTLBuffer> bytes = [device newBufferWithBytes:input length:len options:MTLResourceStorageModeShared];
    if (!bytes) return 8;
    id<MTLCommandQueue> queue = [device newCommandQueue];
    id<MTLCommandBuffer> command = [queue commandBuffer];
    id<MTLComputeCommandEncoder> encoder = [command computeCommandEncoder];
    if (!encoder) return 7;
    [encoder setComputePipelineState:pipeline];
    [encoder setBuffer:bytes offset:0 atIndex:0];
    bind(encoder);
    [encoder dispatchThreads:MTLSizeMake(threads, 1, 1)
      threadsPerThreadgroup:MTLSizeMake(group, 1, 1)];
    [encoder endEncoding];
    [command commit];
    return wait_for_command_buffer(command) ? 0 : 4;
}

static id<MTLBuffer> output_buffer(id<MTLDevice> device, NSUInteger count, NSUInteger width) {
    if (count > device.maxBufferLength / width) return nil;
    return [device newBufferWithLength:count * width options:MTLResourceStorageModeShared];
}

// Preserve quote state and the parity of an escape run between 32-byte masks.
static int finalize_tape_from_masks(size_t n, const uint32_t* structure, const uint32_t* quotes,
                                    const uint32_t* backslashes, uint32_t* out,
                                    size_t capacity, size_t* out_len) {
    size_t need = 0;
    bool escaped = false;
    bool in_string = false;
    for (size_t pos = 0; pos < n; ++pos) {
        size_t block = pos / 32;
        uint32_t bit = 1u << (pos % 32);
        if (in_string && (backslashes[block] & bit)) {
            escaped = !escaped;
            continue;
        }
        bool quote = !escaped && (quotes[block] & bit);
        escaped = false;
        if (quote) {
            in_string = !in_string;
        } else if (in_string || !(structure[block] & bit)) {
            continue;
        }
        if (need < capacity) out[need] = (uint32_t)pos;
        ++need;
    }
    *out_len = need;
    return need > capacity ? 2 : 0;
}

int json_stage1_build_tape_metal_impl(const uint8_t* input_ptr,
                                      size_t input_len,
                                      uint32_t* out_offsets,
                                      size_t out_capacity,
                                      size_t* out_len) {
    if (!input_ptr || !out_offsets || !out_len) { return 1; }
    if (input_len > UINT32_MAX) { return 1; }
    if (input_len == 0) {
        *out_len = 0;
        return 0;
    }

    @autoreleasepool {
        id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
        if (!dev) return 3;
        NSUInteger blocks = (input_len + 31u) / 32u;
        id<MTLBuffer> structure = output_buffer(dev, blocks, sizeof(uint32_t));
        id<MTLBuffer> quotes = output_buffer(dev, blocks, sizeof(uint32_t));
        id<MTLBuffer> backslashes = output_buffer(dev, blocks, sizeof(uint32_t));
        if (!structure || !quotes || !backslashes) return 8;
        uint32_t n = (uint32_t)input_len;
        int rc = run_kernel(dev, @"classify_json", input_ptr, input_len, blocks,
                            ^(id<MTLComputeCommandEncoder> enc) {
            [enc setBuffer:structure offset:0 atIndex:1];
            [enc setBuffer:quotes offset:0 atIndex:2];
            [enc setBuffer:backslashes offset:0 atIndex:3];
            [enc setBytes:&n length:sizeof(n) atIndex:4];
        });
        if (rc != 0) return rc;
        return finalize_tape_from_masks(n, structure.contents, quotes.contents, backslashes.contents,
                                        out_offsets, out_capacity, out_len);
    }
}

int norito_sequence_plan_metal_impl(const uint8_t* input_ptr,
                                    size_t input_len,
                                    uint8_t flags,
                                    NoritoSequenceSpanMetal* out_spans,
                                    size_t out_capacity,
                                    size_t* out_count,
                                    size_t* out_used) {
    if (!input_ptr || !out_count || !out_used) { return 1; }
    if (out_capacity > 0 && !out_spans) { return 1; }

    uint64_t count64 = 0;
    if (!read_u64_le_host(input_ptr, input_len, 0, &count64) || count64 > (uint64_t)SIZE_MAX) {
        return 1;
    }
    size_t count = (size_t)count64;
    *out_count = count;
    *out_used = 0;
    if (count > out_capacity) {
        return 2;
    }
    if (count == 0) {
        *out_used = 8ULL;
        return 0;
    }

    @autoreleasepool {
        id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
        if (!dev) return 3;
        if (count > input_len - sizeof(count64)) return 1;
        id<MTLBuffer> spans = output_buffer(dev, count, sizeof(*out_spans));
        id<MTLBuffer> status = output_buffer(dev, 1, sizeof(uint32_t));
        id<MTLBuffer> used = output_buffer(dev, 1, sizeof(uint64_t));
        if (!spans || !status || !used) return 4;
        *(uint32_t*)status.contents = 0;
        *(uint64_t*)used.contents = 0;
        uint64_t n = input_len;
        int rc = run_kernel(dev, @"sequence_length_prefixed", input_ptr, input_len, 1,
                            ^(id<MTLComputeCommandEncoder> enc) {
            [enc setBytes:&n length:sizeof(n) atIndex:1];
            [enc setBytes:&count64 length:sizeof(count64) atIndex:2];
            [enc setBytes:&flags length:sizeof(flags) atIndex:3];
            [enc setBuffer:spans offset:0 atIndex:4];
            [enc setBuffer:used offset:0 atIndex:5];
            [enc setBuffer:status offset:0 atIndex:6];
        });
        if (rc != 0) return 4;
        if (*(uint32_t*)status.contents != 0) return 1;
        uint64_t used64 = *(uint64_t*)used.contents;
        if (used64 > input_len) return 1;
        *out_used = (size_t)used64;
        memcpy(out_spans, spans.contents, count * sizeof(*out_spans));
        return 0;
    }
}

int norito_crc64_metal_impl(const uint8_t* input_ptr,
                            size_t input_len,
                            uint64_t* out_crc) {
    if (!input_ptr || !out_crc) { return 1; }
    if (input_len == 0) {
        *out_crc = 0;
        return 0;
    }

    @autoreleasepool {
        id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
        if (!dev) return 3;
        NSUInteger chunks = 1 + (input_len - 1) / CRC64_CHUNK_SIZE;
        id<MTLBuffer> output = output_buffer(dev, chunks, sizeof(uint64_t));
        if (!output) return 10;
        uint64_t n = input_len;
        int rc = run_kernel(dev, @"crc64_chunks", input_ptr, input_len, chunks,
                            ^(id<MTLComputeCommandEncoder> enc) {
            [enc setBytes:&n length:sizeof(n) atIndex:1];
            [enc setBuffer:output offset:0 atIndex:2];
        });
        if (rc != 0) return rc;

        const uint64_t* parts = output.contents;
        uint64_t crc = CRC64_INIT;
        for (NSUInteger idx = 0; idx < chunks; ++idx) {
            size_t remaining = input_len - idx * CRC64_CHUNK_SIZE;
            crc = crc64_combine(crc, parts[idx], MIN(remaining, CRC64_CHUNK_SIZE));
        }
        *out_crc = crc ^ CRC64_XOR_OUT;
        return 0;
    }
}
