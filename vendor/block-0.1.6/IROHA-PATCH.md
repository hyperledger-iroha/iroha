# Iroha dependency patch

The [block 0.1.6](https://crates.io/crates/block/0.1.6) archive has SHA-256
`0d8c1fef690941d3e7788d328517591fecc684c084084702d6ff1641e993699a`.
The manifest declares Steven Sheldon's MIT license. The archive omits a
license file, so this copy includes the MIT text with his attribution.

Apple's `Block.h` declares `_NSConcreteStackBlock` as 32 pointers. Use that
inhabited type and take the symbol's raw address for the block header.
The previous empty enum made the external static invalid. All foreign
declarations spell out the C ABI and the manifest records the 2015 edition.

The published archive omits the local `objc_test_utils` development package.
The six upstream tests use local test helpers that call the Blocks runtime
through `ConcreteBlock::copy` and invoke blocks with `Block::call`.

Remove this patch once both Metal and its callers use an upstream release
with the corrected declaration.
