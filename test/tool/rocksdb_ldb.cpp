/**
 * SPDX-License-Identifier: Apache-2.0
 */

#include <rocksdb/ldb_tool.h>

int main(int argc, char **argv) {
  return rocksdb::LDBTool{}.RunAndReturn(argc, argv);
}
