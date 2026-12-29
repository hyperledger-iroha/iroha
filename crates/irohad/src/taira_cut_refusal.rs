//! A node never carries the one-time source at A of the original Taira network.
//!
//! The program `taira-cut-run` executes and votes for two blocks on that source. It turns on the
//! Cargo feature `taira-cut` of `iroha_core`. Cargo unifies features inside one build, so a build
//! that selects a node together with that program would give the node the same source. Such a
//! build stops here. Build the program of the cut in a Cargo run of its own.
//!
//! TODO: delete this file with the feature after the adoption.

const _: () = assert!(
    !iroha_core::sumeragi::node::TAIRA_CUT_SOURCE,
    "a node must not be built with the feature `taira-cut` of `iroha_core`: build \
     `taira-cut-run` in a separate Cargo run"
);
