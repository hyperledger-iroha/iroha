# Soracloud scaffold assets

These files are the byte-exact templates emitted by `iroha soracloud app init`
and related scaffold commands. Keeping the payloads as native Vue, JavaScript,
Kotodama, JSON, shell, and Markdown assets avoids feeding their contents through
Rust parsing and macro expansion on every CLI build.

Parameterized assets use markers beginning with `__SORACLOUD_TEMPLATE_`.
`render_soracloud_template` replaces those markers in one pass; values inserted
by callers are never interpreted as template syntax.
