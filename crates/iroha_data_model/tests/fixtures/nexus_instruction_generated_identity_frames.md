# Nexus instruction identity capture

The Rust test `capture_nexus_identity_frames_for_first_release_migration`
generates `nexus_instruction_generated_identity_frames.json` from the current types. It covers
11 records and 22 populated cases with committed accounts. Two independent
captures agreed. The SHA-256 digest is
`d9e0feb8ae0a07fcd53f1faa402d50bf291c1f7af2f7b44679c90a4ab043477d`.

The owner test checks typed declarations, both codec directions and complete
root, vector, option, map and instruction-box frames. The fixtures use synthetic
relay proof bytes. They establish wire compatibility within this build only.
