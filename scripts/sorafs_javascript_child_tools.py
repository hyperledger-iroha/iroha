"""Exact reviewed private child tool selection, separate from the191-file core.

These fixed source hashes are review inputs, not caller-provided approvals.
Candidate/toolchain/source cleanliness and execution authority remain parent-owned.
"""
CHILD_TOOL_SHA256 = (
    ('sorafs_javascript_child.mjs', 'a16ef21f1b821610ff768e7e1cd2c5aec30e65103252a62b94546af6a0723566'),
    ('sorafs_javascript_child_entry.mjs', '4069786bf3b9d782a840af35e430f8ca37f4abdfed7697b75f94d2f0f87df89b'),
    ('sorafs_javascript_child_files.mjs', 'e7308e4d997d2a759555024e16193eafe2267ad286849e77a2397fe714c19dfe'),
    ('sorafs_javascript_child_input.mjs', '79d9a3b0c70f12b69a39a401baa1a6dce717b6b385161c12ee6efca11ce52202'),
    ('sorafs_javascript_child_loads.mjs', 'b69112bf278c6341b36380cc74b60fdae0ad286ffebdb98bddc7b8ee3b72a28b'),
    ('sorafs_javascript_child_session.mjs', '342289bd100feed37c943c444e5460c554e40f47f106feb16fcf617c5e85d4d4'),
    ('sorafs_javascript_native_cache.mjs', '504ffaa891127e9eb4839baecb0fb51b70d782a0eeea0d96485747152b0bc39d'),
    ('sorafs_javascript_test_events.mjs', '3b099ca8679767f868930ed69fbf73965563cc38c50b0d37d7b2e5a250c5efe2'),
)
