# iroha_petal

Reference implementation of **Petal Stream** format 6, Iroha's animated optical transport.
Four sakura blossoms with pink centres and stamens mark the corners of a square. Inside it,
three dotted rings surround 3,376 petals, white over the violet SORA `天` and pink elsewhere.
Two bands of 306 katakana tiles frame the square above and below. Ring dots and glyphs on
black tiles grade from pink to ice blue towards the edges of the card. Their brightness
varies by just one level in the reference luma conversion.

Each card carries up to 832 bytes of coded atoms, averaging 828 bytes per frame.
The ring dots carry one lane. The field carries four lanes in the lit positions and four more
in the petals' turns (0°, 45°, 90° or 135°). Each band carries a polarity lane (light or dark)
and a glyph lane (one of sixteen katakana). See [the specification](../../specs/petal_stream.md)
for the wire format, geometry, receiver rules and simulator measurements.

Every frame carries a beacon in a rotating petal sector. The rings repeat it every fourth
frame. Both copies bind the metadata to the header and physical lane with CRC-32C. The receiver
buffers distinct atoms before lock. A single sector can acquire and finish a transfer.
A live sender should continue advancing the frame counter. For a repeating recording use
`StreamEncoder::recommended_loop_frames()` to budget fresh repair atoms.

Use `ScanOutcome.phase` and `ScanPhase::guidance()` with `progress.rank / progress.source_atoms`
after lock. A 1.5-second pause in rank growth triggers framing guidance. Only CRC-verified
payloads reach `Complete`.

The crate is `std`-only and has no runtime dependencies.

| Module | Purpose |
| --- | --- |
| `rs`, `crc`, `prng` | GF(256) Reed–Solomon with erasures, CRC-32C, xorshift32 |
| `layout` | normative geometry: the 34 petal bands and their four sectors, the `天` mask, rings, finders, and the card's katakana tiles and pilots |
| `glyphs` | the sixteen katakana as stroke polylines |
| `lanes`, `fountain`, `stream` | the lane codewords (`D` and `F0`–`F3`), the GF(2) fountain code, `StreamEncoder` / `StreamAssembler` |
| `turns` | the turn lanes (`T0`–`T3`): carrier order, turn codewords and their repair atoms, and the turn reader |
| `kana` | the kana lanes (`P0`, `K0`, `P1`, `K1`): tile symbols, codewords bound to the stream tag, frame and lane, and the band reader |
| `render` | software renderer for cards (SDKs also expose a vector draw list) |
| `geometry`, `locate`, `decode`, `session` | camera luma → finders (three are enough) → pose (with lens distortion) → lanes; `ScanSession` tracks the pose between frames, merges the captures of one shown frame and reads each band and turn lane once, the bands first and the turn lanes on the same capture when it has time to spare |
| `sim`, `qualify` | deterministic camera simulator and end-to-end stream trials |

```text
cargo test -p iroha_petal                                   # unit tests + golden fixtures + golden captures
cargo run --release -p iroha_petal --example preview -- /tmp/petal.png   # sample card
cargo run --release -p iroha_petal --example qualify -- 40  # per-frame decode matrix over camera conditions
cargo run --release -p iroha_petal --example stress -- 24   # light, motion and hidden-corner stress
cargo run --release -p iroha_petal --example stream_sim -- 8 12182 12   # end to end, the largest KAGEMUSHA Payment at 12 fps
cargo run --release -p iroha_petal --example stream_sim -- 8 12182 12 modern --camera-fps 10 --readout-ms 20   # slow decoder, rolling shutter
cargo run --release -p iroha_petal --example decode_cost                 # single-threaded decode time
cargo run -p iroha_petal --example gen_fixtures -- fixtures/petal/petal_stream_v6.json
cargo run --release -p iroha_petal --example gen_captures -- fixtures/petal/petal_captures_v6.json
```

`fixtures/petal/*_v6.json` are the cross-SDK conformance suite; `tests/fixtures.rs` and `tests/captures.rs`
fail if they drift from this implementation. The `iroha offline petal` commands in `iroha_cli` are thin wrappers.
