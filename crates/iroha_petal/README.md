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

The first 360 lit petals in each sector's shuffled order carry a 90-byte core.
Each subsequent group of four adds a parity byte, up to 16 bytes per sector.
`turns::carriers` returns the core positions. `turns::physical_carriers` includes
the extra parity drawn by `FrameCells::set_turns`. The decoder tries the core,
then the available parity. If both fail, it subtracts each orientation's mean
score over short arcs to compensate for directional blur. If that fails,
it estimates stronger light spill from the same template scores. It tries
once more only if the winning scores have consistent leads across the sector.

For unread field sectors, the decoder chooses between correcting uneven
lighting and subtracting light from nearby petals before a single retry.

For glyphs projected at 5–7.5 camera pixels, the band reader first samples a
6 × 6 grid at the square pose. It measures brightness relative to tiles of
the same verified polarity and scores strokes and neighbour light together.
The reader can reuse these samples to estimate local brightness, spill from
nearby strokes and varying blur. The reader uses Reed–Solomon parity to
search for likely glyph changes. When optical scores are close, the reader
uses the tile's verified colour to order alternatives. If no match fits the
image, the reader can recalibrate the scores and correct for contrast across
the band. It then ranks changes using pairs of plausible glyphs that differ
by the same bits. The last ranking estimates light spread from nearby tiles.
It tries alternatives earlier on weak tiles surrounded by the same colour.
It also checks for two nearly tied alternatives when the tiles on both sides
are light. Each ranking checks a different range of pairs when searching
for four changes. The spatial ranking reserves room for two changes
farther down the list. For combinations of three or four changes that fit
the remaining parity bits, the reader uses the image scores to choose
among up to 32 matches per ranking. It checks all 33 parity bytes and the
frame-bound CRC on one selected word. Only a complete, frame-matched
pair skips the pilot search.
Run `python3 scripts/petal_weights.py --check` from
the workspace root to verify the SDK copies of the fixed coefficients.

When the pilot threshold fails, the band reader estimates the light and dark
levels directly from the visible polarity tiles. A verified polarity lets it
score all sixteen glyphs per tile again. A failed glyph word with sufficient
contrast between candidates can retry on the central 8 × 8 samples. At
the strongest fitted blur the retry uses a 6 × 6 grid across the tile and
templates that downweight light from neighbouring tiles. For weak bands the
reader can reuse these samples and subtract the light predicted by each
neighbour's verified polarity. All retries require the same frame-bound CRC.

Run `cargo run --release -p iroha_petal --example qualify -- 60 upright`
to check glyph recovery (`K%`) separately from tile polarity (`P%`) at
several projected sizes. The simulator checks every accepted band against
the displayed data and counts both bands even when the camera clips one.
Append `--sender-width 320` to rasterize the reference artwork at 320
physical pixels instead of 768. The first line gives the sender's glyph
and stroke sizes. The table reports the projected size in camera pixels.

Every frame carries a beacon in a rotating petal sector. The rings repeat it every fourth
frame. Both copies bind the metadata to the header and physical lane with CRC-32C. The receiver
buffers distinct atoms before lock. A single sector can acquire and finish a transfer.

Use `StreamEncoder::playback()` to schedule consecutive cards against a monotonic clock.
Opening cards run at up to 12 fps and recovery cards at up to 10 fps. Every fourth
card across both passes gets an extra 1/60 s so a slow camera can avoid repeated
transitions. At 12,182 bytes the 39 opening cards take 3.4 seconds. The receiver can
finish earlier or skip cards and recover from later counters. `Playback::fixed(fps)`
selects an exact rate throughout. For a finite animation, add `playback.opening_frames()` to the
`encoder.recommended_loop_frames()` recovery budget. Live senders keep advancing the counter.

Use `render::StreamRenderer` for repeated draws. It prepares geometry once for widths up
to 1024 px divisible by 64. Large and irregular sizes use the direct software renderer.
The two paths produce identical RGB pixels at the same size, supersampling and palette.
At card widths of 256–438 px, `StreamRenderer` also caches 8 × 8 subpixel
coverage for the katakana bands, including at irregular sizes. The square
keeps the requested supersampling. See [rendering and qualification](../../specs/petal_stream.md#6-rendering).

Pass monotonic capture timestamps to `ScanSession::push`. A tracked camera with
two slow capture intervals can spend more time reading the petal turns. Three
steady intervals reduce the jitter reserve, with a 180 ms budget ceiling. A single
dropped capture does not increase the budget. Keep only the latest capture while
busy. After verification the scanner skips remaining band and turn reads.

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
cargo run --release -p iroha_petal --example stream_sim -- 8 12182 auto # largest KAGEMUSHA Payment at automatic pacing
cargo run --release -p iroha_petal --example stream_sim -- 5 12182 auto legacy,worst --camera-fps 10 --exposure-ms 33 --readout-ms 20 --phone a55   # slow decoder, rolling shutter
cargo run --release -p iroha_petal --example decode_cost                 # single-threaded decode time
cargo run -p iroha_petal --example gen_fixtures -- fixtures/petal/petal_stream_v6.json
cargo run --release -p iroha_petal --example gen_captures -- fixtures/petal/petal_captures_v6.json
```

`fixtures/petal/*_v6.json` are the cross-SDK conformance suite; `tests/fixtures.rs` and `tests/captures.rs`
fail if they drift from this implementation. The `iroha offline petal` commands in `iroha_cli` are thin wrappers.
