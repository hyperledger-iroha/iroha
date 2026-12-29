# Kotodama durable state-map fixtures

These versioned package-local sources are exact preimages extracted from the
externally named runtime tests. `catalog_v1.json` pins byte length, SHA-256,
ordering, owner test ID, and one `include_str!` consumer per asset. Update the
source, catalog, and guard atomically when a case intentionally changes.

The opening 833-line source at
`1db922ca891cf0f1ec8c8487b0975bc6a875c141` has SHA-256
`f01ccfb53fdac74a0fcc7f27dd3dcaedfc534c700a7350e9a704fe07824b9d8a`.
The audited 340-line source has SHA-256
`9050db95279dadbf4f554c38cf9876c45cbb6f15877e1593e18840be65794250`
and preserves all 25 external test wrappers. The ordered test-name hash is
`570eaf8bcfdb3922aac487788ce53238ec9ff7860a53b397651d0ab979644313`.
The 29 exact sources have catalog-inventory hash
`2f6168a0ddcc771c2daeb5b9f1b58a95ab7f50cdf375af16d0acf67ed391d60a`;
the catalog file itself has SHA-256
`3c0d5f6aa1e70d54c6fec6d6c74a9e156950a4c97fd215cecab465565ac60097`.
