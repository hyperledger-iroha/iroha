#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <stdint.h>
#include <string.h>

enum {
    RC_OK = 0,
    RC_INVALID = 1,
    RC_NO_SPACE = 2,
    RC_GPU_UNAVAILABLE = 3,
    RC_ZSTD = 4,
};

typedef struct {
    uint32_t len;
    uint32_t chunk_size;
    uint32_t min_match;
    uint32_t max_match;
    uint32_t seq_capacity;
} GpuZstdParams;

typedef struct {
    uint32_t lit_len;
    uint32_t match_len;
    uint32_t offset;
    uint32_t reserved;
} GpuZstdSequence;

static NSString *const kKernelSource =
    @"#include <metal_stdlib>\n"
    "using namespace metal;\n"
    "struct GpuZstdSequence { uint lit_len; uint match_len; uint offset; uint reserved; };\n"
    "struct GpuZstdParams { uint len; uint chunk_size; uint min_match; uint max_match; uint seq_capacity; };\n"
    "constant constexpr uint BITSTREAM_MAX_BITS = 56u;\n"
    "struct BitWriter { ulong buffer; uint count; device uchar* out; uint out_len; uint out_pos; };\n"
    "inline void bitwriter_init(thread BitWriter& w, device uchar* out, uint out_len) {\n"
    "    w.buffer = 0ul;\n"
    "    w.count = 0u;\n"
    "    w.out = out;\n"
    "    w.out_len = out_len;\n"
    "    w.out_pos = 0u;\n"
    "}\n"
    "inline bool bitwriter_write_bits(thread BitWriter& w, ulong value, uint bits) {\n"
    "    if (bits > BITSTREAM_MAX_BITS) return false;\n"
    "    if (bits > 0u && bits < 64u && (value >> bits) != 0ul) return false;\n"
    "    if (bits == 0u) return true;\n"
    "    w.buffer |= (value << w.count);\n"
    "    w.count += bits;\n"
    "    while (w.count >= 8u) {\n"
    "        if (w.out_pos >= w.out_len) return false;\n"
    "        w.out[w.out_pos++] = uchar(w.buffer & 0xfful);\n"
    "        w.buffer >>= 8u;\n"
    "        w.count -= 8u;\n"
    "    }\n"
    "    return true;\n"
    "}\n"
    "inline bool bitwriter_flush_byte_aligned(thread BitWriter& w) {\n"
    "    if (w.count == 0u) return true;\n"
    "    if (w.out_pos >= w.out_len) return false;\n"
    "    w.out[w.out_pos++] = uchar(w.buffer & 0xfful);\n"
    "    w.buffer = 0ul;\n"
    "    w.count = 0u;\n"
    "    return true;\n"
    "}\n"
    "struct BitReaderRev { device const uchar* in; ulong bit_pos; };\n"
    "inline void bitreader_rev_init(thread BitReaderRev& r, device const uchar* in, ulong bit_len) {\n"
    "    r.in = in;\n"
    "    r.bit_pos = bit_len;\n"
    "}\n"
    "inline bool bitreader_rev_read_bits(thread BitReaderRev& r, uint bits, thread ulong& out) {\n"
    "    if (bits > BITSTREAM_MAX_BITS) return false;\n"
    "    if (bits == 0u) { out = 0ul; return true; }\n"
    "    if (bits > r.bit_pos) return false;\n"
    "    ulong value = 0ul;\n"
    "    for (uint i = 0; i < bits; ++i) {\n"
    "        ulong idx = --r.bit_pos;\n"
    "        uint byte_idx = uint(idx >> 3);\n"
    "        uint bit_idx = uint(idx & 7ul);\n"
    "        ulong bit = (ulong(r.in[byte_idx]) >> bit_idx) & 1ul;\n"
    "        uint shift = bits - 1u - i;\n"
    "        value |= (bit << shift);\n"
    "    }\n"
    "    out = value;\n"
    "    return true;\n"
    "}\n"
    "constant constexpr uint HUFFMAN_SYMBOLS = 256u;\n"
    "constant constexpr uint HUFFMAN_MAX_NODES = 512u;\n"
    "// Zstd numbers codes longest first, with ascending symbols within a length.\n"
    "inline bool huff_assign_codes(thread const uchar* lengths, thread ulong* codes) {\n"
    "    thread uint next[BITSTREAM_MAX_BITS + 1u] = {};\n"
    "    uint symbols = 0;\n"
    "    for (uint sym = 0; sym < HUFFMAN_SYMBOLS; ++sym) {\n"
    "        uint len = lengths[sym];\n"
    "        if (len > BITSTREAM_MAX_BITS) return false;\n"
    "        if (len != 0u) {\n"
    "            ++next[len];\n"
    "            ++symbols;\n"
    "        }\n"
    "    }\n"
    "    if (symbols == 0u || (symbols == 1u && next[1] != 1u)) return false;\n"
    "    uint base = 0;\n"
    "    for (uint len = BITSTREAM_MAX_BITS; len > 0; --len) {\n"
    "        uint count = next[len];\n"
    "        next[len] = base;\n"
    "        base += count;\n"
    "        // Every level of a complete tree merges into pairs of children.\n"
    "        if (symbols > 1u && (base & 1u)) return false;\n"
    "        base >>= 1u;\n"
    "    }\n"
    "    if (symbols > 1u && base != 1u) return false;\n"
    "    for (uint sym = 0; sym < HUFFMAN_SYMBOLS; ++sym) {\n"
    "        uint len = lengths[sym];\n"
    "        if (len != 0u) codes[sym] = next[len]++;\n"
    "    }\n"
    "    return true;\n"
    "}\n"
    "inline bool huff_cmp_node(uint a, uint b, thread const uint* weights, thread const ushort* node_id) {\n"
    "    if (weights[a] != weights[b]) return weights[a] < weights[b];\n"
    "    if (node_id[a] != node_id[b]) return node_id[a] < node_id[b];\n"
    "    return a < b;\n"
    "}\n"
    "inline bool huff_select_two_smallest(thread const int* parent, thread const uint* weights,\n"
    "                                     thread const ushort* node_id, uint node_count,\n"
    "                                     thread uint& first, thread uint& second) {\n"
    "    first = second = node_count;\n"
    "    for (uint i = 0; i < node_count; ++i) {\n"
    "        if (parent[i] >= 0) continue;\n"
    "        if (first == node_count || huff_cmp_node(i, first, weights, node_id)) {\n"
    "            second = first;\n"
    "            first = i;\n"
    "        } else if (second == node_count || huff_cmp_node(i, second, weights, node_id)) {\n"
    "            second = i;\n"
    "        }\n"
    "    }\n"
    "    return second != node_count;\n"
    "}\n"
    "kernel void gpuzstd_huff_encode(\n"
    "    device const uchar* in [[buffer(0)]],\n"
    "    device uchar* out [[buffer(1)]],\n"
    "    device uchar* out_lengths [[buffer(2)]],\n"
    "    device uint* out_size [[buffer(3)]],\n"
    "    device uint* out_status [[buffer(4)]],\n"
    "    constant uint& in_len [[buffer(5)]],\n"
    "    constant uint& out_capacity [[buffer(6)]],\n"
    "    uint gid [[thread_position_in_grid]]) {\n"
    "    if (gid != 0) return;\n"
    "    for (uint i = 0; i < HUFFMAN_SYMBOLS; ++i) {\n"
    "        out_lengths[i] = 0;\n"
    "    }\n"
    "    out_size[0] = 0;\n"
    "    out_status[0] = 0;\n"
    "    if (in_len == 0) return;\n"
    "    thread uint counts[HUFFMAN_SYMBOLS] = {};\n"
    "    for (uint i = 0; i < in_len; ++i) {\n"
    "        counts[in[i]] += 1;\n"
    "    }\n"
    "    thread uint weights[HUFFMAN_MAX_NODES];\n"
    "    thread int parent[HUFFMAN_MAX_NODES];\n"
    "    thread ushort node_id[HUFFMAN_MAX_NODES];\n"
    "    for (uint i = 0; i < HUFFMAN_MAX_NODES; ++i) {\n"
    "        parent[i] = -1;\n"
    "    }\n"
    "    uint leaf_count = 0;\n"
    "    for (uint sym = 0; sym < HUFFMAN_SYMBOLS; ++sym) {\n"
    "        if (counts[sym] == 0) continue;\n"
    "        uint idx = leaf_count++;\n"
    "        weights[idx] = counts[sym];\n"
    "        node_id[idx] = ushort(sym);\n"
    "    }\n"
    "    thread uchar lengths[HUFFMAN_SYMBOLS] = {};\n"
    "    uint node_count = leaf_count;\n"
    "    uint remaining = leaf_count;\n"
    "    while (remaining > 1) {\n"
    "        uint first = 0;\n"
    "        uint second = 0;\n"
    "        if (!huff_select_two_smallest(parent, weights, node_id, node_count, first, second)) {\n"
    "            out_status[0] = 1;\n"
    "            return;\n"
    "        }\n"
    "        uint new_idx = node_count++;\n"
    "        if (new_idx >= HUFFMAN_MAX_NODES) {\n"
    "            out_status[0] = 1;\n"
    "            return;\n"
    "        }\n"
    "        weights[new_idx] = weights[first] + weights[second];\n"
    "        node_id[new_idx] = min(node_id[first], node_id[second]);\n"
    "        parent[first] = int(new_idx);\n"
    "        parent[second] = int(new_idx);\n"
    "        remaining -= 1;\n"
    "    }\n"
    "    for (uint leaf = 0; leaf < leaf_count; ++leaf) {\n"
    "        uint sym = node_id[leaf];\n"
    "        uchar depth = 0;\n"
    "        for (int p = parent[leaf]; p >= 0; p = parent[uint(p)]) {\n"
    "            depth += 1;\n"
    "        }\n"
    "        if (depth == 0) depth = 1;\n"
    "        lengths[sym] = depth;\n"
    "        out_lengths[sym] = depth;\n"
    "    }\n"
    "    thread ulong codes[HUFFMAN_SYMBOLS];\n"
    "    if (!huff_assign_codes(lengths, codes)) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    BitWriter writer;\n"
    "    bitwriter_init(writer, out, out_capacity);\n"
    "    for (uint idx = in_len; idx > 0; --idx) {\n"
    "        uchar sym = in[idx - 1];\n"
    "        uchar len = lengths[sym];\n"
    "        ulong sym_code = codes[sym];\n"
    "        if (!bitwriter_write_bits(writer, sym_code, len)) {\n"
    "            out_status[0] = 2;\n"
    "            return;\n"
    "        }\n"
    "    }\n"
    "    if (!bitwriter_write_bits(writer, 1ul, 1u)) {\n"
    "        out_status[0] = 2;\n"
    "        return;\n"
    "    }\n"
    "    if (!bitwriter_flush_byte_aligned(writer)) {\n"
    "        out_status[0] = 2;\n"
    "        return;\n"
    "    }\n"
    "    out_size[0] = writer.out_pos;\n"
    "}\n"
    "kernel void gpuzstd_huff_decode(\n"
    "    device const uchar* encoded [[buffer(0)]],\n"
    "    device const uchar* in_lengths [[buffer(1)]],\n"
    "    device uchar* out [[buffer(2)]],\n"
    "    device uint* out_status [[buffer(3)]],\n"
    "    constant uint& encoded_len [[buffer(4)]],\n"
    "    constant uint& out_len [[buffer(5)]],\n"
    "    uint gid [[thread_position_in_grid]]) {\n"
    "    if (gid != 0) return;\n"
    "    out_status[0] = 0;\n"
    "    if (out_len == 0) return;\n"
    "    if (encoded_len == 0u || encoded[encoded_len - 1u] == 0u) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    thread uchar lengths[HUFFMAN_SYMBOLS];\n"
    "    for (uint i = 0; i < HUFFMAN_SYMBOLS; ++i) lengths[i] = in_lengths[i];\n"
    "    thread ulong codes[HUFFMAN_SYMBOLS];\n"
    "    if (!huff_assign_codes(lengths, codes)) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    thread int children[HUFFMAN_MAX_NODES][2];\n"
    "    thread short symbol[HUFFMAN_MAX_NODES];\n"
    "    for (uint i = 0; i < HUFFMAN_MAX_NODES; ++i) {\n"
    "        children[i][0] = children[i][1] = -1;\n"
    "        symbol[i] = -1;\n"
    "    }\n"
    "    uint node_count = 1;\n"
    "    for (uint sym = 0; sym < HUFFMAN_SYMBOLS; ++sym) {\n"
    "        if (lengths[sym] == 0u) continue;\n"
    "        uint node = 0;\n"
    "        for (uint shift = lengths[sym]; shift > 0; --shift) {\n"
    "            uint bit = uint((codes[sym] >> (shift - 1u)) & 1ul);\n"
    "            thread int& next = children[node][bit];\n"
    "            if (next < 0) {\n"
    "                if (node_count >= HUFFMAN_MAX_NODES) {\n"
    "                    out_status[0] = 1;\n"
    "                    return;\n"
    "                }\n"
    "                next = int(node_count++);\n"
    "            }\n"
    "            node = uint(next);\n"
    "        }\n"
    "        symbol[node] = short(sym);\n"
    "    }\n"
    "    // Skip the end marker and its padding, then read codes MSB-first.\n"
    "    uint marker = 31u - clz(uint(encoded[encoded_len - 1u]));\n"
    "    BitReaderRev reader;\n"
    "    bitreader_rev_init(reader, encoded, ulong(encoded_len - 1u) * 8ul + marker);\n"
    "    for (uint out_idx = 0; out_idx < out_len; ++out_idx) {\n"
    "        uint node = 0;\n"
    "        while (symbol[node] < 0) {\n"
    "            ulong bit = 0ul;\n"
    "            if (!bitreader_rev_read_bits(reader, 1u, bit)) {\n"
    "                out_status[0] = 1;\n"
    "                return;\n"
    "            }\n"
    "            int next = children[node][uint(bit)];\n"
    "            if (next < 0) {\n"
    "                out_status[0] = 1;\n"
    "                return;\n"
    "            }\n"
    "            node = uint(next);\n"
    "        }\n"
    "        out[out_idx] = uchar(symbol[node]);\n"
    "    }\n"
    "    if (reader.bit_pos != 0ul) out_status[0] = 1;\n"
    "}\n"
    "constant constexpr uint FSE_MAX_SYMBOLS = 256u;\n"
    "constant constexpr uint FSE_MAX_TABLE_LOG = 12u;\n"
    "constant constexpr uint FSE_MAX_TABLE_SIZE = 1u << FSE_MAX_TABLE_LOG;\n"
    "inline uint fse_highbit(uint v) {\n"
    "    uint hb = 0u;\n"
    "    while (v > 1u) {\n"
    "        v >>= 1u;\n"
    "        hb += 1u;\n"
    "    }\n"
    "    return hb;\n"
    "}\n"
    "kernel void gpuzstd_fse_encode(\n"
    "    device const ushort* symbols [[buffer(0)]],\n"
    "    device const short* normalized [[buffer(1)]],\n"
    "    device uchar* out_bytes [[buffer(2)]],\n"
    "    device uint* out_size [[buffer(3)]],\n"
    "    device uint* out_status [[buffer(4)]],\n"
    "    constant uint& symbols_len [[buffer(5)]],\n"
    "    constant uint& normalized_len [[buffer(6)]],\n"
    "    constant uint& max_symbol [[buffer(7)]],\n"
    "    constant uint& table_log [[buffer(8)]],\n"
    "    constant uint& out_capacity [[buffer(9)]],\n"
    "    uint gid [[thread_position_in_grid]]) {\n"
    "    if (gid != 0) return;\n"
    "    out_status[0] = 0;\n"
    "    out_size[0] = 0;\n"
    "    if (out_capacity < 4u) {\n"
    "        out_status[0] = 2;\n"
    "        return;\n"
    "    }\n"
    "    if (symbols_len == 0) {\n"
    "        out_bytes[0] = 0u;\n"
    "        out_bytes[1] = 0u;\n"
    "        out_bytes[2] = 0u;\n"
    "        out_bytes[3] = 0u;\n"
    "        out_size[0] = 4u;\n"
    "        return;\n"
    "    }\n"
    "    if (table_log > FSE_MAX_TABLE_LOG || max_symbol >= normalized_len) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    uint table_size = 1u << table_log;\n"
    "    if (table_size > FSE_MAX_TABLE_SIZE) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    uint table_mask = table_size - 1u;\n"
    "    uint step = (table_size >> 1) + (table_size >> 3) + 3u;\n"
    "    thread ushort table_symbol[FSE_MAX_TABLE_SIZE];\n"
    "    for (uint i = 0; i < table_size; ++i) table_symbol[i] = 0;\n"
    "    uint position = 0u;\n"
    "    uint total = 0u;\n"
    "    for (uint sym = 0; sym <= max_symbol; ++sym) {\n"
    "        int count = normalized[sym];\n"
    "        if (count <= 0) continue;\n"
    "        total += uint(count);\n"
    "        for (int i = 0; i < count; ++i) {\n"
    "            table_symbol[position] = ushort(sym);\n"
    "            position = (position + step) & table_mask;\n"
    "        }\n"
    "    }\n"
    "    if (position != 0u || total != table_size) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    thread uint cumul[FSE_MAX_SYMBOLS + 1];\n"
    "    cumul[0] = 0u;\n"
    "    for (uint sym = 0; sym <= max_symbol; ++sym) {\n"
    "        int count = normalized[sym];\n"
    "        cumul[sym + 1] = cumul[sym] + uint(max(count, 0));\n"
    "    }\n"
    "    thread ushort state_table[FSE_MAX_TABLE_SIZE];\n"
    "    thread uint cumul_pos[FSE_MAX_SYMBOLS + 1];\n"
    "    for (uint i = 0; i <= max_symbol + 1; ++i) {\n"
    "        cumul_pos[i] = cumul[i];\n"
    "    }\n"
    "    for (uint u = 0; u < table_size; ++u) {\n"
    "        uint sym = uint(table_symbol[u]);\n"
    "        uint idx = cumul_pos[sym]++;\n"
    "        state_table[idx] = ushort(table_size + u);\n"
    "    }\n"
    "    thread int delta_find_state[FSE_MAX_SYMBOLS];\n"
    "    thread uint delta_nb_bits[FSE_MAX_SYMBOLS];\n"
    "    uint total_states = 0u;\n"
    "    for (uint sym = 0; sym <= max_symbol; ++sym) {\n"
    "        int count = normalized[sym];\n"
    "        if (count <= 0) {\n"
    "            delta_nb_bits[sym] = ((table_log + 1u) << 16) - table_size;\n"
    "            delta_find_state[sym] = 0;\n"
    "            continue;\n"
    "        }\n"
    "        if (count == 1) {\n"
    "            delta_nb_bits[sym] = (table_log << 16) - table_size;\n"
    "            delta_find_state[sym] = int(total_states) - 1;\n"
    "            total_states += 1u;\n"
    "            continue;\n"
    "        }\n"
    "        uint max_bits_out = table_log - fse_highbit(uint(count - 1));\n"
    "        uint min_state_plus = uint(count) << max_bits_out;\n"
    "        delta_nb_bits[sym] = (max_bits_out << 16) - min_state_plus;\n"
    "        delta_find_state[sym] = int(total_states) - count;\n"
    "        total_states += uint(count);\n"
    "    }\n"
    "    BitWriter writer;\n"
    "    bitwriter_init(writer, out_bytes + 4, out_capacity - 4);\n"
    "    uint state = table_size;\n"
    "    uint total_bits = 0u;\n"
    "    for (uint idx = symbols_len; idx > 0; --idx) {\n"
    "        uint sym = uint(symbols[idx - 1]);\n"
    "        if (sym > max_symbol) {\n"
    "            out_status[0] = 1;\n"
    "            return;\n"
    "        }\n"
    "        uint nb_bits_out = (state + delta_nb_bits[sym]) >> 16;\n"
    "        uint next_total = total_bits + nb_bits_out;\n"
    "        if (next_total < total_bits) {\n"
    "            out_status[0] = 1;\n"
    "            return;\n"
    "        }\n"
    "        total_bits = next_total;\n"
    "        ulong mask = nb_bits_out == 0u ? 0ul : ((1ul << nb_bits_out) - 1ul);\n"
    "        if (!bitwriter_write_bits(writer, ulong(state) & mask, nb_bits_out)) {\n"
    "            out_status[0] = 2;\n"
    "            return;\n"
    "        }\n"
    "        int next = int(state >> nb_bits_out) + delta_find_state[sym];\n"
    "        if (next < 0 || uint(next) >= table_size) {\n"
    "            out_status[0] = 1;\n"
    "            return;\n"
    "        }\n"
    "        state = uint(state_table[uint(next)]);\n"
    "    }\n"
    "    ulong flush_mask = table_log == 0u ? 0ul : ((1ul << table_log) - 1ul);\n"
    "    if (total_bits + table_log < total_bits) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    total_bits += table_log;\n"
    "    if (!bitwriter_write_bits(writer, ulong(state) & flush_mask, table_log)) {\n"
    "        out_status[0] = 2;\n"
    "        return;\n"
    "    }\n"
    "    if (!bitwriter_flush_byte_aligned(writer)) {\n"
    "        out_status[0] = 2;\n"
    "        return;\n"
    "    }\n"
    "    out_bytes[0] = uchar(total_bits & 0xffu);\n"
    "    out_bytes[1] = uchar((total_bits >> 8) & 0xffu);\n"
    "    out_bytes[2] = uchar((total_bits >> 16) & 0xffu);\n"
    "    out_bytes[3] = uchar((total_bits >> 24) & 0xffu);\n"
    "    out_size[0] = writer.out_pos + 4u;\n"
    "}\n"
    "kernel void gpuzstd_fse_decode(\n"
    "    device const uchar* encoded [[buffer(0)]],\n"
    "    device const short* normalized [[buffer(1)]],\n"
    "    device ushort* out_symbols [[buffer(2)]],\n"
    "    device uint* out_status [[buffer(3)]],\n"
    "    constant uint& encoded_len [[buffer(4)]],\n"
    "    constant uint& normalized_len [[buffer(5)]],\n"
    "    constant uint& max_symbol [[buffer(6)]],\n"
    "    constant uint& table_log [[buffer(7)]],\n"
    "    constant uint& out_len [[buffer(8)]],\n"
    "    uint gid [[thread_position_in_grid]]) {\n"
    "    if (gid != 0) return;\n"
    "    out_status[0] = 0;\n"
    "    if (out_len == 0) return;\n"
    "    if (encoded_len < 4u) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    uint bit_len = uint(encoded[0]) | (uint(encoded[1]) << 8) | (uint(encoded[2]) << 16) | (uint(encoded[3]) << 24);\n"
    "    device const uchar* payload = encoded + 4;\n"
    "    uint payload_len = encoded_len - 4u;\n"
    "    if (bit_len > payload_len * 8u) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    if (table_log > FSE_MAX_TABLE_LOG || max_symbol >= normalized_len) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    uint table_size = 1u << table_log;\n"
    "    if (table_size > FSE_MAX_TABLE_SIZE) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    uint table_mask = table_size - 1u;\n"
    "    uint step = (table_size >> 1) + (table_size >> 3) + 3u;\n"
    "    thread ushort table_symbol[FSE_MAX_TABLE_SIZE];\n"
    "    for (uint i = 0; i < table_size; ++i) table_symbol[i] = 0;\n"
    "    uint position = 0u;\n"
    "    uint total = 0u;\n"
    "    for (uint sym = 0; sym <= max_symbol; ++sym) {\n"
    "        int count = normalized[sym];\n"
    "        if (count <= 0) continue;\n"
    "        total += uint(count);\n"
    "        for (int i = 0; i < count; ++i) {\n"
    "            table_symbol[position] = ushort(sym);\n"
    "            position = (position + step) & table_mask;\n"
    "        }\n"
    "    }\n"
    "    if (position != 0u || total != table_size) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    thread uint symbol_next[FSE_MAX_SYMBOLS];\n"
    "    for (uint sym = 0; sym <= max_symbol; ++sym) {\n"
    "        int count = normalized[sym];\n"
    "        symbol_next[sym] = uint(max(count, 0));\n"
    "    }\n"
    "    thread ushort decode_symbol[FSE_MAX_TABLE_SIZE];\n"
    "    thread uchar decode_nb_bits[FSE_MAX_TABLE_SIZE];\n"
    "    thread uint decode_new_state[FSE_MAX_TABLE_SIZE];\n"
    "    for (uint u = 0; u < table_size; ++u) {\n"
    "        uint sym = uint(table_symbol[u]);\n"
    "        uint next_state = symbol_next[sym]++;\n"
    "        uint nb_bits = table_log - fse_highbit(next_state);\n"
    "        uint new_state = (next_state << nb_bits) - table_size;\n"
    "        decode_symbol[u] = ushort(sym);\n"
    "        decode_nb_bits[u] = uchar(nb_bits);\n"
    "        decode_new_state[u] = new_state;\n"
    "    }\n"
    "    BitReaderRev reader;\n"
    "    bitreader_rev_init(reader, payload, bit_len);\n"
    "    ulong state = 0ul;\n"
    "    if (!bitreader_rev_read_bits(reader, table_log, state)) {\n"
    "        out_status[0] = 1;\n"
    "        return;\n"
    "    }\n"
    "    for (uint idx = 0; idx < out_len; ++idx) {\n"
    "        if (state >= table_size) {\n"
    "            out_status[0] = 1;\n"
    "            return;\n"
    "        }\n"
    "        uint st = uint(state);\n"
    "        ushort sym = decode_symbol[st];\n"
    "        out_symbols[idx] = sym;\n"
    "        uint nb_bits = decode_nb_bits[st];\n"
    "        ulong bits = 0ul;\n"
    "        if (!bitreader_rev_read_bits(reader, nb_bits, bits)) {\n"
    "            out_status[0] = 1;\n"
    "            return;\n"
    "        }\n"
    "        state = ulong(decode_new_state[st] + uint(bits));\n"
    "    }\n"
    "}\n"
    "constant constexpr uint HASH_SIZE = 4096;\n"
    "inline uint hash4(const device uchar* in, uint pos) {\n"
    "    uint v = uint(in[pos]) | (uint(in[pos + 1]) << 8) | (uint(in[pos + 2]) << 16) | (uint(in[pos + 3]) << 24);\n"
    "    v ^= v >> 16;\n"
    "    v *= 0x7feb352d;\n"
    "    v ^= v >> 15;\n"
    "    v *= 0x846ca68b;\n"
    "    v ^= v >> 16;\n"
    "    return v;\n"
    "}\n"
    "// Each threadgroup owns one chunk and one hash table. Both passes walk the\n"
    "// same local positions. The write pass may only use its counted output range.\n"
    "inline void scan_sequences(device const uchar* input, constant GpuZstdParams& params,\n"
    "                           uint gid, threadgroup uint* hash_table, device uint* counts,\n"
    "                           device const uint* offsets, device GpuZstdSequence* sequences) {\n"
    "    ulong start = ulong(gid) * params.chunk_size;\n"
    "    if (start >= params.len || params.chunk_size == 0u) return;\n"
    "    uint remaining = params.len - uint(start);\n"
    "    uint len = min(remaining, params.chunk_size);\n"
    "    device const uchar* chunk = input + start;\n"
    "    uint next = 0;\n"
    "    uint limit = 0;\n"
    "    if (sequences != nullptr) {\n"
    "        next = offsets[gid];\n"
    "        limit = remaining > len ? offsets[gid + 1u] : params.seq_capacity;\n"
    "        if (next >= limit || limit > params.seq_capacity) return;\n"
    "    }\n"
    "    // len is outside the chunk, so only earlier positions can be matches.\n"
    "    for (uint i = 0; i < HASH_SIZE; ++i) hash_table[i] = len;\n"
    "    uint pos = 0;\n"
    "    uint lit_start = 0;\n"
    "    uint min_match = max(1u, params.min_match);\n"
    "    while (len - pos >= max(4u, min_match)) {\n"
    "        uint h = hash4(chunk, pos) & (HASH_SIZE - 1u);\n"
    "        uint previous = hash_table[h];\n"
    "        hash_table[h] = pos;\n"
    "        uint matched = 0;\n"
    "        if (previous < pos) {\n"
    "            uint bound = min(params.max_match, len - pos);\n"
    "            while (matched < bound && chunk[previous + matched] == chunk[pos + matched]) {\n"
    "                ++matched;\n"
    "            }\n"
    "        }\n"
    "        if (matched < min_match) {\n"
    "            ++pos;\n"
    "            continue;\n"
    "        }\n"
    "        if (sequences != nullptr) {\n"
    "            // Reserve the final slot for the tail or an error for the host.\n"
    "            if (next >= limit - 1u) {\n"
    "                sequences[limit - 1u].reserved = 2u; // RC_NO_SPACE\n"
    "                return;\n"
    "            }\n"
    "            sequences[next] = GpuZstdSequence{pos - lit_start, matched, pos - previous, 0u};\n"
    "        }\n"
    "        ++next;\n"
    "        pos += matched;\n"
    "        lit_start = pos;\n"
    "    }\n"
    "    // Every chunk ends with one literal-only record, even after an exact match.\n"
    "    if (sequences == nullptr) {\n"
    "        counts[gid] = next + 1u;\n"
    "    } else if (next != limit - 1u) {\n"
    "        sequences[limit - 1u].reserved = 1u; // RC_INVALID\n"
    "    } else {\n"
    "        sequences[next] = GpuZstdSequence{len - lit_start, 0u, 0u, 0u};\n"
    "    }\n"
    "}\n"
    "kernel void gpuzstd_count_sequences(\n"
    "    device const uchar* in [[buffer(0)]],\n"
    "    device uint* out_counts [[buffer(1)]],\n"
    "    constant GpuZstdParams& params [[buffer(2)]],\n"
    "    uint gid [[thread_position_in_grid]]) {\n"
    "    threadgroup uint hash_table[HASH_SIZE];\n"
    "    scan_sequences(in, params, gid, hash_table, out_counts, nullptr, nullptr);\n"
    "}\n"
    "kernel void gpuzstd_write_sequences(\n"
    "    device const uchar* in [[buffer(0)]],\n"
    "    device const uint* offsets [[buffer(1)]],\n"
    "    device GpuZstdSequence* out_seqs [[buffer(2)]],\n"
    "    constant GpuZstdParams& params [[buffer(3)]],\n"
    "    uint gid [[thread_position_in_grid]]) {\n"
    "    threadgroup uint hash_table[HASH_SIZE];\n"
    "    scan_sequences(in, params, gid, hash_table, nullptr, offsets, out_seqs);\n"
    "}\n";

// All six kernels live in one library. Cache only immutable pipeline state,
// never a command buffer or a caller's data. Retry after a failed compilation.
static id<MTLComputePipelineState> pipeline_for(id<MTLDevice> device, NSString *name) {
    static id<MTLLibrary> library;
    static NSMutableDictionary<NSString *, id<MTLComputePipelineState>> *pipelines;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        pipelines = [NSMutableDictionary dictionary];
    });
    @synchronized (pipelines) {
        if (library.device != device) {
            [pipelines removeAllObjects];
            library = [device newLibraryWithSource:kKernelSource options:nil error:NULL];
        }
        id<MTLComputePipelineState> pipeline = pipelines[name];
        if (!pipeline) {
            id<MTLFunction> function = [library newFunctionWithName:name];
            if (!function) {
                return nil;
            }
            pipeline = [device newComputePipelineStateWithFunction:function error:NULL];
            if (pipeline) {
                pipelines[name] = pipeline;
            }
        }
        return pipeline;
    }
}

static BOOL wait_for_command_buffer(id<MTLCommandBuffer> command) {
    static const NSTimeInterval kGpuCommandTimeoutSeconds = 10.0;
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:kGpuCommandTimeoutSeconds];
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

static int run_kernel(id<MTLDevice> device,
                      NSString *name,
                      NSUInteger threads,
                      NSArray<id<MTLBuffer>> *buffers) {
    id<MTLComputePipelineState> pipeline = pipeline_for(device, name);
    if (!pipeline) {
        // A shader error on a present device must fail hardware parity tests.
        return RC_ZSTD;
    }
    id<MTLCommandQueue> queue = [device newCommandQueue];
    id<MTLCommandBuffer> command = [queue commandBuffer];
    id<MTLComputeCommandEncoder> encoder = [command computeCommandEncoder];
    if (!encoder) {
        return RC_GPU_UNAVAILABLE;
    }
    [encoder setComputePipelineState:pipeline];
    for (NSUInteger i = 0; i < buffers.count; ++i) {
        [encoder setBuffer:buffers[i] offset:0 atIndex:i];
    }
    [encoder dispatchThreads:MTLSizeMake(threads, 1, 1)
       threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
    [encoder endEncoding];
    [command commit];
    return wait_for_command_buffer(command) ? RC_OK : RC_GPU_UNAVAILABLE;
}

__attribute__((visibility("default")))
int gpuzstd_metal_count_sequences(const uint8_t *input,
                                  size_t len,
                                  uint32_t chunk_size,
                                  uint32_t min_match,
                                  uint32_t max_match,
                                  uint32_t *out_counts,
                                  uint32_t counts_len) {
    if (input == NULL || out_counts == NULL) {
        return RC_INVALID;
    }
    if (len > UINT32_MAX) {
        return RC_INVALID;
    }
    if (len == 0) {
        if (counts_len > 0) {
            memset(out_counts, 0, counts_len * sizeof(uint32_t));
        }
        return RC_OK;
    }
    if (chunk_size == 0) {
        return RC_INVALID;
    }
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) {
            return RC_GPU_UNAVAILABLE;
        }
        uint64_t chunk_count64 = (len + chunk_size - 1) / chunk_size;
        if (chunk_count64 > counts_len) {
            return RC_NO_SPACE;
        }
        uint32_t chunk_count = (uint32_t)chunk_count64;
        GpuZstdParams params = {
            .len = (uint32_t)len,
            .chunk_size = chunk_size,
            .min_match = min_match,
            .max_match = max_match,
            .seq_capacity = 0,
        };
        id<MTLBuffer> input_buf =
            [device newBufferWithBytes:input length:len options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_buf =
            [device newBufferWithLength:chunk_count * sizeof(uint32_t)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> params_buf =
            [device newBufferWithBytes:&params length:sizeof(params) options:MTLResourceStorageModeShared];
        if (!input_buf || !out_buf || !params_buf) {
            return RC_GPU_UNAVAILABLE;
        }
        int rc = run_kernel(device, @"gpuzstd_count_sequences", chunk_count,
                            @[input_buf, out_buf, params_buf]);
        if (rc != RC_OK) {
            return rc;
        }
        memcpy(out_counts, out_buf.contents, chunk_count * sizeof(uint32_t));
        return RC_OK;
    }
}

__attribute__((visibility("default")))
int gpuzstd_metal_write_sequences(const uint8_t *input,
                                  size_t len,
                                  uint32_t chunk_size,
                                  uint32_t min_match,
                                  uint32_t max_match,
                                  const uint32_t *offsets,
                                  uint32_t offsets_len,
                                  GpuZstdSequence *out_seqs,
                                  uint32_t seq_capacity) {
    if (input == NULL || out_seqs == NULL || offsets == NULL) {
        return RC_INVALID;
    }
    if (len > UINT32_MAX) {
        return RC_INVALID;
    }
    if (len == 0) {
        return RC_OK;
    }
    if (chunk_size == 0) {
        return RC_INVALID;
    }
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) {
            return RC_GPU_UNAVAILABLE;
        }
        uint64_t chunk_count64 = (len + chunk_size - 1) / chunk_size;
        if (chunk_count64 > offsets_len || offsets[0] != 0) {
            return RC_INVALID;
        }
        uint32_t chunk_count = (uint32_t)chunk_count64;
        // Each chunk owns a nonempty range ending just before the next one.
        for (uint32_t i = 1; i < chunk_count; ++i) {
            if (offsets[i - 1] >= offsets[i]) {
                return RC_INVALID;
            }
        }
        if (offsets[chunk_count - 1] >= seq_capacity) {
            return RC_NO_SPACE;
        }
        GpuZstdParams params = {
            .len = (uint32_t)len,
            .chunk_size = chunk_size,
            .min_match = min_match,
            .max_match = max_match,
            .seq_capacity = seq_capacity,
        };
        id<MTLBuffer> input_buf =
            [device newBufferWithBytes:input length:len options:MTLResourceStorageModeShared];
        id<MTLBuffer> offsets_buf =
            [device newBufferWithBytes:offsets
                                 length:chunk_count * sizeof(uint32_t)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_buf =
            [device newBufferWithLength:seq_capacity * sizeof(GpuZstdSequence)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> params_buf =
            [device newBufferWithBytes:&params length:sizeof(params) options:MTLResourceStorageModeShared];
        if (!input_buf || !offsets_buf || !out_buf || !params_buf) {
            return RC_GPU_UNAVAILABLE;
        }
        int rc = run_kernel(device, @"gpuzstd_write_sequences", chunk_count,
                            @[input_buf, offsets_buf, out_buf, params_buf]);
        if (rc != RC_OK) {
            return rc;
        }
        // The shader reserves each range's final slot for the literal tail
        // or an error. Never publish an incomplete range to the caller.
        const GpuZstdSequence *records = out_buf.contents;
        for (uint32_t i = 0; i < chunk_count; ++i) {
            uint32_t end = i + 1 < chunk_count ? offsets[i + 1] : seq_capacity;
            uint32_t status = records[end - 1].reserved;
            if (status != RC_OK) {
                return status == RC_NO_SPACE ? RC_NO_SPACE : RC_INVALID;
            }
        }
        memcpy(out_seqs, records, seq_capacity * sizeof(GpuZstdSequence));
        return RC_OK;
    }
}

__attribute__((visibility("default")))
int gpuzstd_metal_huff_encode(const uint8_t *input,
                              size_t len,
                              uint8_t *out_bytes,
                              size_t out_capacity,
                              size_t *out_len,
                              uint8_t *out_lengths,
                              size_t lengths_len) {
    if (!input || !out_bytes || !out_len || !out_lengths) {
        return RC_INVALID;
    }
    if (lengths_len < 256) {
        return RC_INVALID;
    }
    if (len > UINT32_MAX || out_capacity > UINT32_MAX) {
        return RC_INVALID;
    }
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) {
            return RC_GPU_UNAVAILABLE;
        }
        // Metal cannot allocate zero-length buffers.
        if (len == 0) {
            memset(out_lengths, 0, 256);
            *out_len = 0;
            return RC_OK;
        }
        if (out_capacity == 0) {
            return RC_NO_SPACE;
        }
        uint32_t in_len32 = (uint32_t)len;
        uint32_t out_cap32 = (uint32_t)out_capacity;
        id<MTLBuffer> in_buf =
            [device newBufferWithBytes:input length:len options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_buf =
            [device newBufferWithLength:out_capacity options:MTLResourceStorageModeShared];
        id<MTLBuffer> lengths_buf =
            [device newBufferWithLength:256 options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_size_buf =
            [device newBufferWithLength:sizeof(uint32_t) options:MTLResourceStorageModeShared];
        id<MTLBuffer> status_buf =
            [device newBufferWithLength:sizeof(uint32_t) options:MTLResourceStorageModeShared];
        id<MTLBuffer> in_len_buf =
            [device newBufferWithBytes:&in_len32 length:sizeof(in_len32) options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_cap_buf =
            [device newBufferWithBytes:&out_cap32 length:sizeof(out_cap32) options:MTLResourceStorageModeShared];
        if (!in_buf || !out_buf || !lengths_buf || !out_size_buf || !status_buf || !in_len_buf ||
            !out_cap_buf) {
            return RC_GPU_UNAVAILABLE;
        }
        int rc = run_kernel(device, @"gpuzstd_huff_encode", 1,
                            @[in_buf, out_buf, lengths_buf, out_size_buf,
                               status_buf, in_len_buf, out_cap_buf]);
        if (rc != RC_OK) {
            return rc;
        }
        uint32_t status = *(uint32_t *)status_buf.contents;
        uint32_t out_size = *(uint32_t *)out_size_buf.contents;
        if (status != 0) {
            return status == 2 ? RC_NO_SPACE : RC_INVALID;
        }
        if (out_size > out_capacity) {
            return RC_NO_SPACE;
        }
        memcpy(out_bytes, out_buf.contents, out_size);
        memcpy(out_lengths, lengths_buf.contents, 256);
        *out_len = out_size;
    }
    return RC_OK;
}

__attribute__((visibility("default")))
int gpuzstd_metal_huff_decode(const uint8_t *encoded,
                              size_t encoded_len,
                              const uint8_t *lengths,
                              size_t lengths_len,
                              uint8_t *out_bytes,
                              size_t out_len) {
    if (!encoded || !lengths || !out_bytes) {
        return RC_INVALID;
    }
    if (lengths_len < 256) {
        return RC_INVALID;
    }
    if (encoded_len > UINT32_MAX || out_len > UINT32_MAX) {
        return RC_INVALID;
    }
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) {
            return RC_GPU_UNAVAILABLE;
        }
        if (out_len == 0) {
            return RC_OK;
        }
        if (encoded_len == 0) {
            return RC_INVALID;
        }
        uint32_t encoded_len32 = (uint32_t)encoded_len;
        uint32_t out_len32 = (uint32_t)out_len;
        id<MTLBuffer> encoded_buf =
            [device newBufferWithBytes:encoded
                                 length:encoded_len
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> lengths_buf =
            [device newBufferWithBytes:lengths length:256 options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_buf =
            [device newBufferWithLength:out_len options:MTLResourceStorageModeShared];
        id<MTLBuffer> status_buf =
            [device newBufferWithLength:sizeof(uint32_t) options:MTLResourceStorageModeShared];
        id<MTLBuffer> encoded_len_buf =
            [device newBufferWithBytes:&encoded_len32
                                 length:sizeof(encoded_len32)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_len_buf =
            [device newBufferWithBytes:&out_len32 length:sizeof(out_len32) options:MTLResourceStorageModeShared];
        if (!encoded_buf || !lengths_buf || !out_buf || !status_buf || !encoded_len_buf || !out_len_buf) {
            return RC_GPU_UNAVAILABLE;
        }
        int rc = run_kernel(device, @"gpuzstd_huff_decode", 1,
                            @[encoded_buf, lengths_buf, out_buf, status_buf,
                               encoded_len_buf, out_len_buf]);
        if (rc != RC_OK) {
            return rc;
        }
        uint32_t status = *(uint32_t *)status_buf.contents;
        if (status != 0) {
            return RC_INVALID;
        }
        memcpy(out_bytes, out_buf.contents, out_len);
    }
    return RC_OK;
}

__attribute__((visibility("default")))
int gpuzstd_metal_fse_encode(const uint16_t *symbols,
                             size_t symbols_len,
                             const int16_t *normalized,
                             size_t normalized_len,
                             uint32_t max_symbol,
                             uint32_t table_log,
                             uint8_t *out_bytes,
                             size_t out_capacity,
                             size_t *out_len) {
    if (!symbols || !normalized || !out_bytes || !out_len) {
        return RC_INVALID;
    }
    if (symbols_len > UINT32_MAX || normalized_len > UINT32_MAX || out_capacity > UINT32_MAX) {
        return RC_INVALID;
    }
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) {
            return RC_GPU_UNAVAILABLE;
        }
        uint32_t symbols_len32 = (uint32_t)symbols_len;
        uint32_t normalized_len32 = (uint32_t)normalized_len;
        uint32_t out_cap32 = (uint32_t)out_capacity;
        id<MTLBuffer> symbols_buf =
            [device newBufferWithBytes:symbols
                                 length:symbols_len * sizeof(uint16_t)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> normalized_buf =
            [device newBufferWithBytes:normalized
                                 length:normalized_len * sizeof(int16_t)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_buf =
            [device newBufferWithLength:out_capacity options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_size_buf =
            [device newBufferWithLength:sizeof(uint32_t) options:MTLResourceStorageModeShared];
        id<MTLBuffer> status_buf =
            [device newBufferWithLength:sizeof(uint32_t) options:MTLResourceStorageModeShared];
        id<MTLBuffer> symbols_len_buf =
            [device newBufferWithBytes:&symbols_len32
                                 length:sizeof(symbols_len32)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> normalized_len_buf =
            [device newBufferWithBytes:&normalized_len32
                                 length:sizeof(normalized_len32)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> max_symbol_buf =
            [device newBufferWithBytes:&max_symbol length:sizeof(max_symbol) options:MTLResourceStorageModeShared];
        id<MTLBuffer> table_log_buf =
            [device newBufferWithBytes:&table_log length:sizeof(table_log) options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_cap_buf =
            [device newBufferWithBytes:&out_cap32 length:sizeof(out_cap32) options:MTLResourceStorageModeShared];
        if (!symbols_buf || !normalized_buf || !out_buf || !out_size_buf || !status_buf ||
            !symbols_len_buf || !normalized_len_buf || !max_symbol_buf || !table_log_buf ||
            !out_cap_buf) {
            return RC_GPU_UNAVAILABLE;
        }
        int rc = run_kernel(device, @"gpuzstd_fse_encode", 1,
                            @[symbols_buf, normalized_buf, out_buf, out_size_buf,
                               status_buf, symbols_len_buf, normalized_len_buf, max_symbol_buf,
                               table_log_buf, out_cap_buf]);
        if (rc != RC_OK) {
            return rc;
        }
        uint32_t status = *(uint32_t *)status_buf.contents;
        uint32_t out_size = *(uint32_t *)out_size_buf.contents;
        if (status != 0) {
            return status == 2 ? RC_NO_SPACE : RC_INVALID;
        }
        if (out_size > out_capacity) {
            return RC_NO_SPACE;
        }
        memcpy(out_bytes, out_buf.contents, out_size);
        *out_len = out_size;
    }
    return RC_OK;
}

__attribute__((visibility("default")))
int gpuzstd_metal_fse_decode(const uint8_t *encoded,
                             size_t encoded_len,
                             const int16_t *normalized,
                             size_t normalized_len,
                             uint32_t max_symbol,
                             uint32_t table_log,
                             uint16_t *out_symbols,
                             size_t out_len) {
    if (!encoded || !normalized || !out_symbols) {
        return RC_INVALID;
    }
    if (encoded_len > UINT32_MAX || normalized_len > UINT32_MAX || out_len > UINT32_MAX) {
        return RC_INVALID;
    }
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) {
            return RC_GPU_UNAVAILABLE;
        }
        uint32_t encoded_len32 = (uint32_t)encoded_len;
        uint32_t normalized_len32 = (uint32_t)normalized_len;
        uint32_t out_len32 = (uint32_t)out_len;
        id<MTLBuffer> encoded_buf =
            [device newBufferWithBytes:encoded
                                 length:encoded_len
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> normalized_buf =
            [device newBufferWithBytes:normalized
                                 length:normalized_len * sizeof(int16_t)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_buf =
            [device newBufferWithLength:out_len * sizeof(uint16_t)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> status_buf =
            [device newBufferWithLength:sizeof(uint32_t) options:MTLResourceStorageModeShared];
        id<MTLBuffer> encoded_len_buf =
            [device newBufferWithBytes:&encoded_len32
                                 length:sizeof(encoded_len32)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> normalized_len_buf =
            [device newBufferWithBytes:&normalized_len32
                                 length:sizeof(normalized_len32)
                                options:MTLResourceStorageModeShared];
        id<MTLBuffer> max_symbol_buf =
            [device newBufferWithBytes:&max_symbol length:sizeof(max_symbol) options:MTLResourceStorageModeShared];
        id<MTLBuffer> table_log_buf =
            [device newBufferWithBytes:&table_log length:sizeof(table_log) options:MTLResourceStorageModeShared];
        id<MTLBuffer> out_len_buf =
            [device newBufferWithBytes:&out_len32 length:sizeof(out_len32) options:MTLResourceStorageModeShared];
        if (!encoded_buf || !normalized_buf || !out_buf || !status_buf || !encoded_len_buf ||
            !normalized_len_buf || !max_symbol_buf || !table_log_buf || !out_len_buf) {
            return RC_GPU_UNAVAILABLE;
        }
        int rc = run_kernel(device, @"gpuzstd_fse_decode", 1,
                            @[encoded_buf, normalized_buf, out_buf, status_buf,
                               encoded_len_buf, normalized_len_buf, max_symbol_buf, table_log_buf,
                               out_len_buf]);
        if (rc != RC_OK) {
            return rc;
        }
        uint32_t status = *(uint32_t *)status_buf.contents;
        if (status != 0) {
            return RC_INVALID;
        }
        memcpy(out_symbols, out_buf.contents, out_len * sizeof(uint16_t));
    }
    return RC_OK;
}
