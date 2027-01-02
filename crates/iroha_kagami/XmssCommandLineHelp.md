## `kagami xmss`

Enroll a local XMSS validator before signing genesis

**Usage:** `kagami xmss <COMMAND>`

###### **Subcommands:**

* `enroll` — Generate fresh private custody and print one public genesis row



## `kagami xmss enroll`

Generate fresh private custody and print one public genesis row

**Usage:** `kagami xmss enroll [OPTIONS] --issuer-dir <ISSUER_DIR> --validator-public-key <VALIDATOR_PUBLIC_KEY> --tree-depth <TREE_DEPTH>`

###### **Options:**

* `--issuer-dir <ISSUER_DIR>` — Absolute, new private directory owned by this validator
* `--validator-public-key <VALIDATOR_PUBLIC_KEY>` — Exact ML-DSA-65 public key of the validator
* `--tree-depth <TREE_DEPTH>` — Last covered block is 2^(depth - 1)
* `--threads <THREADS>` — Maximum key generation workers for this validator

  Default value: `1`
