# Manual MCP tool catalog

`manual_tools.json` is the checked-in declaration for Torii's purpose-built
`connect.*` and `iroha.*` MCP tools. Keeping static descriptions and input
schemas as data avoids expanding hundreds of `norito::json!` invocations in
every Torii build. `mcp.rs` parses the embedded document once and still derives
the security-sensitive tool effect from the tool name and authoritative route
catalog.

`catalog_projection_override` is an explicit security boundary. Set it to
`true` only when the purpose-built dispatcher intentionally wraps an operation
that is not exposed as a generic catalog MCP projection. Keep it `false` for
aliases that must follow the catalog projection exactly.

When changing a manual tool, update its entry here together with the dispatcher
and route catalog. The MCP registry tests enforce the entry count, unique names,
schema shape, policy classification, and catalog projection.
