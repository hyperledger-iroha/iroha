/**
 * SPDX-License-Identifier: Apache-2.0
 */
#include <iostream>
#include <numeric>
#include <string_view>

#include "ametsuchi/impl/flat_file_block_storage_factory.hpp"
#include "ametsuchi/impl/in_memory_block_storage.hpp"
#include "ametsuchi/impl/storage_base.hpp"
#include "backend/protobuf/proto_block_json_converter.hpp"
#include "framework/test_logger.hpp"

// Run each mode in a fresh process under /usr/bin/time -v. Decode the same
// historical blocks in both runs; only the number of retained blocks differs.
int main(int argc, char **argv) {
  using namespace iroha::ametsuchi;
  using shared_model::interface::types::HeightType;
  if (argc != 2 || (std::string_view(argv[1]) != "bounded"
                    && std::string_view(argv[1]) != "single-batch")) {
    std::cerr << "usage: bm_committed_block_reads bounded|single-batch\n";
    return 2;
  }
  auto opened = FlatFileBlockStorageFactory(
      [] { return BLOCK_CORPUS; },
      std::make_shared<shared_model::proto::ProtoBlockJsonConverter>(),
      getTestLoggerManager()).create();
  if (iroha::expected::hasError(opened)) {
    std::cerr << opened.assumeError() << '\n';
    return 1;
  }
  const auto &store = *opened.assumeValue();
  const auto count = store.size();
  if (count != 4999) {
    std::cerr << "Expected 4999 historical blocks, found " << count << '\n';
    return 1;
  }
  HeightType visited = 0;
  size_t bytes = 0;
  const CommitCallback observe = [&](auto block) {
    if (block->height() != ++visited)
      throw std::runtime_error("out-of-order block");
    bytes += block->blob().size();
  };
  if (std::string_view(argv[1]) == "bounded") {
    const InMemoryBlockStorage empty;
    auto result = notifyCommittedBlocks(store, empty, 0, count, observe);
    if (iroha::expected::hasError(result)) {
      std::cerr << result.assumeError() << '\n';
      return 1;
    }
  } else {
    std::vector<HeightType> heights(count);
    std::iota(heights.begin(), heights.end(), HeightType{1});
    for (auto &[height, block] : store.fetchBlocks(heights))
      observe(std::move(block));
  }
  std::cout << "visited=" << visited << " protobuf_bytes=" << bytes << '\n';
  return visited == count ? 0 : 1;
}
