# Static MCP tool catalog

`static_manual_tools.json` stores the immutable descriptions, methods, paths,
and input schemas for 128 purpose-built MCP tools. Torii embeds this
package-local asset with exactly one `include_str!` consumer and parses it once
when the lazily initialized tool registry is built. Security-sensitive effects
remain derived by `manual_tool_effect_from_name`, and the current route-catalog
projection and operator-effect guards still validate the combined registry.

The extraction source preimage is revision
`1db922ca891cf0f1ec8c8487b0975bc6a875c141`: in `build_tool_specs` order,
concatenate each selected function name, a newline, and its exact function
definition, separating records with one newline. Its 142 selected definitions
were byte-identical to donor base `d130c985`. The current asset retains 128 of
those records; Connect session creation/status and ISO 20022 tools use
code-native builders so their strict schemas stay coupled to dispatch. The
original 159,708-byte preimage has SHA-256
`6b84d28fa804703ee149fb12f90dbd06d65e5ec2b355755d908685a6deb22cb3`.

Asset pins:

- byte length: `125446`
- entry count and unique-name count: `128`
- SHA-256: `5d437ab8ccd8356c15561752f4ce82541e017ddd4621a22ff076768c345aa9ff`
- BLAKE3: `7f1cd225fcd5b3fad5d512a7bc8c523aca5247dd7465a71814c8a1350d9ab02d`
- newline-delimited name-order SHA-256:
  `beeadd39a69a4bb0ebf7a992b25aa7f74c465d01ebed7d3b1f41801e82b6f270`
- newline-delimited name-order BLAKE3:
  `0e88ba115f85908cd1fae0595947e187db8fd9ced148b5412e04c9cc77543e90`

The JSON file remains under `src/`, so ordinary Cargo source packaging includes
it with the consuming module. Any catalog edit must update these pins and the
focused inventory test together.
