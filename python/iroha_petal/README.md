# iroha-petal

`iroha-petal` is the pure-Python implementation of **Petal Stream**, Iroha's
animated optical transport (a "streaming QR code" in the Sakura-storm look).
A sender shows a sequence of frames, each a portrait card (a square code with a
band of katakana tiles above and below it); a camera reads them; a payload (for
example, a peer message of up to about 12 KB) is reassembled.

The package is a function-by-function port of the Rust reference crate
[`crates/iroha_petal`](../../crates/iroha_petal) and depends only on the Python
standard library (no NumPy, no native extensions, no `iroha_python`). It
declares Python 3.10+ like the rest of the SDK and also runs on 3.9.

## The frame

A frame (format 6) is a black card of 1024 x 1668 design units: the square of
1024 x 1024 with a band of 322 units above and below it. The square has:

* four **sakura-blossom finders** in the canvas corners, with a pink centre and
  five pink stamens inside the solid light petals used for localisation.
* a **storm of 3,376 petals** on 34 concentric bands, each petal lit or dark,
  cut into four quarter-turn sectors; lit petals inside the SORA `天` are drawn
  white and the others pink, over a faint `天`, so the character shows through.
  Each sector with at least 360 lit petals uses a fixed shuffled order.
  The first 360 rotations carry the core. Up to 64 more carry parity.
  A turn of 0°, 45°, 90° or 135° conveys two bits.
* **three dotted rings** (88/100/108 slots at radii 405/440/475) whose lit dots
  carry data, plus fixed gate dots at 3, 6 and 9 o'clock.

Each band is a lattice of 10 rows by 35 columns of **katakana tiles** (rounded
squares of 25 units, corner radius 3, on a pitch of 29), less the cells near the
finders: 306 tiles a band (`kana_tiles`, band 0 above the square first, in
reading order). Each tile shows one of sixteen katakana, イロハニヘトワカレムノケアヒスン
(stroke polylines on a 32-unit grid, width 6.5, in a 23-unit glyph box), and is
light with an ink glyph or black with a coloured glyph. The ring dots and dark
tile glyphs shift from pink to ice as the rings and rows move outwards.
Eight tiles of each band are pilots with fixed symbols. Each of the other
298 data tiles shows one bit by its polarity and four by its katakana.

| lane | carrier | codeword | data | parity | atoms |
|------|---------|----------|------|--------|-------|
| `D` | ring dots, 240 bits | 30 B | 19 B | 11 B | 1, or the beacon on every 4th frame |
| `F0`-`F3` | the petals of one sector, 840 bits | 105 B | 83 B | 22 B | 5, or 4 and the rotating beacon |
| `T0`-`T3` | turns of 360–424 lit petals in one sector | 90–106 B | 68 B | 22–38 B | 4, then a 4-byte check |
| `P0`, `P1` | the polarity of 296 data tiles of one band | 37 B | 20 B | 17 B | 1, then a 4-byte check |
| `K0`, `K1` | the katakana of 298 data tiles of one band, 4 bits each | 149 B | 116 B | 33 B | 7, then a 4-byte check |

Each lane is one Reed-Solomon codeword over GF(256) (polynomial `0x11D`,
first root `alpha^0`), XOR-whitened with a fixed xorshift32 stream, carrying
16-byte atoms of a random linear fountain code over GF(2) (systematic first).
A turn lane rides on the field lane of its sector: once that field lane has
said which petals are lit, the turns of its carriers show the turn lane's
codeword (Gray-coded, two bits a petal). Its four atoms are repair atoms with ids
from 2³¹ (`turn_first_id`), and its CRC-32C check binds them to the tag, frame
and sector of the field lane they ride on (`turn_check`), so a turn lane read
under the wrong field lane is refused. The kana lanes have no header either:
their atoms are repair atoms with ids from 2³¹ + 2²⁰ (`kana_first_id`: 16 a
frame, the glyph lane's seven of a band before its polarity lane's one), and
their CRC-32C check binds them to the stream tag, the frame and the lane
(`kana_check`, with the lane code `0x10 | band << 1 | kind`). A frame carries up
to 52 atoms (832 bytes). One sector per frame carries a beacon in its fifth
slot. The selection from `field_beacon_sector(frame)` changes even when the
camera sees only every fourth frame. The ring repeats the beacon every fourth
frame. Both carry version `0x60`, kind, length and payload CRC-32C, followed by
a CRC-32C over the lane header, lane number (0–3 for fields, 4 for the ring)
and those nine bytes, then three zero bytes. A beacon requires a nonzero length
and the low byte of the payload CRC as its tag. A failed check discards the lane.

`DecodedFrame.beacon()` prefers the ring and otherwise returns the first checked
field beacon. `StreamAssembler.push_atoms` consumes a packet's beacon before its
atoms. The receiver switches streams only after seeing a different identity on
two consecutive beacons with distinct counters. A rejected beacon also
blocks further repairs from the capture, even if the short stream tags match.
A completed payload must pass its own CRC-32C check. Before the first beacon,
the assembler holds up to 512 distinct atoms by default. A repeat of the same
tag, atom ID and 16 bytes leaves the queue and its eviction order unchanged.
Reports name the lanes `D` and
`0`-`3` (the field sectors; a turn lane by the digit of its field lane) and the
kana lanes `P0`, `K0`, `P1`, `K1`.

## Install

```bash
python3 -m pip install ./python/iroha_petal
```

## Sending

```python
from iroha_petal import RenderOptions, StreamEncoder, draw_list, render_frame

encoder = StreamEncoder(payload, kind=1)
for frame in range(encoder.systematic_frames() + encoder.recommended_loop_frames()):
    cells = encoder.cells(frame)
    rgb = render_frame(cells, RenderOptions(size=768, supersample=2))  # Rgb, the card, 768x1251
    shapes = draw_list(cells)  # finders, backdrop, lit petals, lit dots, tiles for vector backends
    svg = shapes.to_svg(768)
```

For live playback, display card `i` at `start + encoder.playback_ticks(i) / 60`
on a monotonic clock in seconds. Wrap the transmitted counter at 65,536 and
keep the elapsed index `i` increasing. Opening cards run at up to 12 fps
and recovery cards at up to 10 fps. Every fourth card across both passes
lasts an extra 1/60 s to help slower cameras avoid repeated transitions.
At 12,182 bytes the first 39 cards take 3.4 seconds. Keep an explicitly
selected rate fixed.

For finite exports, add a full recovery loop after the systematic pass.
`recommended_loop_frames()` budgets four atoms per frame from a single
sector plus 16 extra equations, rounded up to a 16-frame cycle. A 12,182-byte
payload gets 39 opening frames and 208 recovery frames, 247 in total.
Repeating a short loop cannot replace atoms that are never visible.

`StreamEncoder.cells` returns the `FrameCells` of a frame, lit, turned and with
its katakana tiles: `dots`, `petals`, `turns` (the turn position, 0-3, of every
field cell; 0 for dark petals and for lit petals that carry no turn bits) and
`kana` (a `KanaSymbol(glyph, light)` for every tile, in `kana_tiles` order).
`FrameCells.from_words` builds unturned cells from the lane codewords, with only
the pilots set among the tiles; `with_turns(words)` returns them with the
carriers showing the four cores and extra parity. `with_kana(words)` sets the
data tiles showing the four kana codewords (`P0`, `K0`, `P1`, `K1`), and
`turn_word(sector)`, `polarity_word(cells.kana, band)` and
`glyph_word(cells.kana, band)` pack them back. `lane_data` and `words` return a
`LaneData` with `d`, `fields`, `turns` and `kana`. `turn_word` and `words`
return just the 90-byte core for each turn lane.

`render_frame` reproduces the reference software renderer pixel for pixel: the
card, `size` pixels wide and `card_height_px(size)` (`size * 1668 / 1024`,
rounded) tall, its square `SQUARE_TOP` (322) units below the top edge.
At widths of 256–438 px it samples the katakana bands on an 8 × 8 grid
per pixel while keeping the requested supersampling for the square.
`render_square` renders the square alone (what tests on bare squares use).
`draw_list` describes the same card for vector backends, in square coordinates
(the band above the square has negative `y`): finders (five light petals,
five background notches, then the pink core and stamens), the backdrop (every
`#` cell of the `天` mask lattice as a 33-unit square, clipped to the disc of
radius 390 about the centre), the lit petals (field cell, centre, axis angle and
light or pink colour; each an ellipse of half-length 6 along its axis, the
outward direction plus its turn, and half-width 3.73, minus a notch of radius
1.12 centred 6.24 units along the axis), lit dots (radius 9, `DotShape.color`) and
every katakana tile (its top-left corner, glyph, polarity and glyph colour).
A light tile is a filled square of 25 units with corner radius 3. Glyph strokes,
`kana_glyph_strokes(glyph)`, are polylines in tile units drawn with round caps
and joins of width `6.5 * 23 / 32` in `KanaTileShape.glyph_color`. Every stroke
lies inside its rounded tile, so no clip is needed. The notch
must be drawn: it tells a petal from one turned by half a turn, and the turn
reader's templates include it. `to_svg` draws the whole card: every petal as
one notched outline (`DrawList.petal_outline`), placed and turned with `<use>`,
and every glyph once in `<defs>`, stroked over its tile with `<use>`; petals are
small (12 x 7.5 units) and tiles 25 units, so draw them antialiased, at 768
pixels or more. The default palette is background `(0, 0, 0)`, light
`(255, 238, 255)`, pink `(255, 168, 216)`, ice `(136, 222, 255)`, backdrop
`(38, 10, 78)` and ink `(17, 3, 32)`. Pre-render frames or use a native canvas
when the software renderer cannot sustain the playback rate. On a phone,
the card's width fills the screen's width.

## Receiving

```python
from iroha_petal import ScanSession

session = ScanSession()
# for every camera frame: the luma (Y) plane with its row stride
outcome = session.push_plane(width, height, stride, y_plane, now_ms)
if outcome.completed is not None:
    payload = outcome.completed.payload
```

`ScanSession.push(Luma(...), now_ms)` accepts a ready `Luma`. The session
decodes the frame (`decode_frame`), feeds every readable lane into a
`StreamAssembler`, forgets half-received streams after the idle (30 s) and
absolute (180 s) timeouts, and delivers the CRC-verified payload exactly once.
Use `outcome.phase` to distinguish searching, synchronizing, receiving, stalled
and complete. Show `outcome.progress.rank` out of `outcome.progress.source_atoms`
and `outcome.guidance`. A locked session stalls after 1,500 ms without a rank
increase. A stream change restarts the timers and clears old merge evidence.

After a frame decodes, the next frames are first read by tracking its pose
(`track_frame`) while it is at most `TRACK_WINDOW_MS` (500 ms) old, which skips
the finder search; a full decode runs when tracking fails. `session.stats()`
counts frames read, located and readable, lane `D` successes (`lane_d`), field
lanes read (`field_lanes`, up to four per frame), frames
`tracked`, and frames read with a hidden corner blossom (`inferred`, which an
app can turn into the hint "one corner blossom is hidden").
Lower-level entry points: `decode_frame(luma)` raises `DecodeError` with a
`DecodeErrorKind`, `decode_frame_at(luma, pose)` reads a frame with a
known `Pose`, `track_frame(luma, previous)` follows a previous `DecodedFrame` (or
returns `None`), and `DecodedFrame.feed(assembler)` offers one frame's atoms to
an assembler. `DecodedFrame.lanes` names the lanes that decoded (`"D0123"`) and
`DecodedFrame.lane(Lane.F2)` returns one lane's result. `decode_frame(..., max_side=N)`
optionally box-filters large images first (off by default) and still reports the
pose in original pixels.

A `Pose` maps the canvas onto the image in two steps: a homography onto
undistorted pixels, then radial lens distortion `k` about the image centre
(`Pose.distortion`; negative is barrel). Every orientation hypothesis starts from
a plain pose (`k = 0`), and tracking starts from the previous frame's distortion.

When a thumb, a glare or the edge of the frame hides one corner blossom, three
large blossoms that form a corner still locate the code: the fourth corner is
inferred as a parallelogram point, moved to where the three dotted rings line up
best, and its light and dark levels are extrapolated from the other three
corners. `DecodedFrame.inferred_corner` reports it as the canonical index
(0 top-left, 1 top-right, 2 bottom-right, 3 bottom-left of the upright code), and
`locate_candidates(luma)` lists the finder sets a decoder tries, in order. The
orientation hypotheses are ranked by the ring gates; lane `D` fixes the
orientation. If the rings are unreadable, field decoding tries every allowed
rotation and reflection in gate-score order. Tracking re-finds each
blossom near where the previous pose puts it; a
blossom inferred in the previous frame counts as seen again only when it is found
within a quarter diameter of where the other three say it is.

Every petal is one bit, read by its brightness alone: the mean of five samples
across the petal, normalised by the light and dark levels measured at the four
finders. Each field lane takes a two-means threshold of its own, separately for
the light petals inside the `天` and the pink ones, and the bytes whose bits sit
closest to their threshold become the first Reed-Solomon erasures. A field lane
that fails gets a second read. Local contrast correction uses the darkest
and brightest petals within 32 units to reduce glare and shadows. Blur
correction subtracts light from neighbouring petals within 16 units. The
decoder picks the better-separated levels per sector and retries only those.
When the plain pose leaves a field lane unread, the lens distortion is
searched (`k` from -0.16 to +0.03, then refined): a cheap lens's barrel
distortion moves the outer petals of a 480p capture by a third of their pitch.

A scan session also averages repeated captures of one shown frame when a field
lane is missing. Every decoded lane must agree on its tag and frame counter.
It holds at most six shown frames and four captures per frame, keeps each
capture's field evidence (`field_evidence`: every petal's level under that
capture's own pose and finder levels), reads the missing field lanes from the
cell-by-cell mean of the held captures (`merge_fields`), and offers a recovered
lane only when its header matches that frame. `ScanOutcome.merged` names newly
recovered lanes; `ScanStats.merges` and `merged_lanes` count attempts and recovery.
Reset and receive timeouts clear the held evidence.

Every field lane a capture decodes also lets the session read the turn lane on
top of it (`read_turns`), once per shown frame: the session remembers the last
24 turn lanes it tried (`TURN_MEMORY`), read or not, and does not look at those
petals again. The turn reader costs a slow phone core several times a frame's
decode, so after a try that reads no turn lane (a camera too soft or too shaky
for the turns) the session passes over the next captures that would try one,
one more after every such try, at most `TURN_BACKOFF` (8), until a try reads a
lane again. `ScanOutcome.turned` lists the turn lanes read from a capture (the
sector digits of their field lanes); `ScanStats.turn_tries` and `turn_lanes`
count the turn lanes tried and read. Reset and a stream switch clear the turn
lanes tried and the back-off.

The session tries each band once per shown frame. It remembers the last
12 attempts (`KANA_MEMORY`) and backs off for at most eight eligible captures
(`KANA_BACKOFF`) after misses. A capture with no readable band can try the
turn lanes immediately. After a successful band read the session uses
`CAPTURE_BUDGET_MS` as its baseline. Tracking two slow intervals lets it
spend more time on turns, sometimes spreading a turn read over two intervals.
Three steady intervals can raise the budget to 95% of the shortest interval
minus their spread, up to 180 ms.
Pass monotonic capture timestamps and drop stale frames while busy.
The session stops reading repair lanes once the payload verifies.

The session measures work with `time.perf_counter`. Tests can supply a
`work_cost` function to `ScanSession` to model a device. `ScanStats.spare_turns`
counts captures that tried turns after reading a band. File decoding has
no camera deadline. `ScanOutcome.kana` names the kana lanes read from a
capture (`P0K0P1K1` for all four), and `ScanStats.kana_tries` and `kana_lanes`
count the bands tried and the kana lanes read.

The turn reader samples every carrier petal on a 13 x 13 window in its own
outward frame, after correcting the pose by a cubic fitted to the carriers'
centroids, fits the camera's blur (the Gaussian under which the carriers and their
lit neighbours explain the windows best), and decides each turn against blurred
petal templates with the lit neighbours subtracted at their own turns.
`carriers` returns the 360 core positions. `physical_carriers` includes up to
16 extra groups of four, one per additional parity byte. The reader tries
the RS(90, 68) core first. On failure it can use the extra parity to decode
RS(106, 68) with all unsent bytes erased. If the lane still fails, the
reader splits the sector into four arcs and subtracts each orientation's
mean score in the arc. It retries the punctured code using these corrected
scores. If that fails, the reader estimates stronger light spill from the
original and corrected scores. Consistent leads across the sector permit one
more attempt. All attempts require the check bound to the field header and
sector. From a fitted blur of 3.2 canvas units on (a soft or
distant camera) it reads no turn lanes, and the field lanes and lane `D` carry
the stream as before. `observed_turns` reports the fitted blur and every
carrier's decision for diagnostics, and `turn_template` the reader's templates.
The turn lane codec is exported as well: `carrier_order`, `carriers`,
`turn_data`, `turn_packet`, `turn_check`, `turn_first_id`, `turn_whitening`,
`encode_turn_lane`, `decode_turn_lane_counted`, `carrier_position`, `turn_angle`,
`turn_label` and `turn_position`.

The band reader (`read_kana(luma, frame, header, skip)`) places every tile with
the square's pose, extended beyond the square. For glyphs projected at
5–7.5 px it tries a 6 × 6 grid with integer weights. The reader can reuse
these samples to estimate local brightness, spill from nearby strokes and
varying blur. The reader uses Reed–Solomon parity to search for likely glyph
changes. When optical scores are close, the reader uses the tile's verified
colour to order alternatives. If no match fits the image, the reader can
recalibrate the scores and correct for contrast across the band. It then
ranks changes using pairs of plausible glyphs that differ by the same bits.
The last ranking estimates light spread from nearby tiles. It tries
alternatives earlier on weak tiles surrounded by the same colour. It also
checks for two nearly tied alternatives when the tiles on both sides are
light. Each ranking checks a different range of pairs when searching for
four changes. For three or four changes, the reader uses the image scores
to choose among up to 32 parity matches per ranking. It checks all 33
parity bytes and the frame-bound CRC on one selected word. A complete
pair from the same frame skips the pilot search.
The full read locates each band's pilots on a 6 × 6 grid, then refines their
positions on a 12 × 12 grid. Search reach starts at 4 units near the square
and increases with distance. The pilots determine template blur (σ 1.0–4.8
units), an affine correction to tile positions and the threshold for light and
dark tiles. Each data tile then takes the polarity its mean level shows and
the katakana whose light or dark template correlates best. The margins
determine the byte confidences.
The reader tries 0, 2, 4, 5, 8 and
13 erasures for polarity and 0, 4, 8, 11 and 16 for glyphs. Each check
binds the data to the square's frame or an adjacent frame. If polarity
fails, the reader fits a new two-means threshold to the visible polarity
tiles and retries with 0, 7 and 13 erasures. When polarity
passes and glyphs fail, the reader reconstructs the polarity bits and
scores each glyph using all sixteen correlations for that polarity. It
can try 7, 15, 23 and 29 erasures under the verified polarity frame only.
If these trials fail, the reader can retry on the central 8 × 8 samples.
At the strongest fitted blur it uses a 6 × 6 grid across each tile and
templates that downweight light from neighbours. For weak bands it can
reuse those samples to subtract the light predicted by the four neighbours'
verified polarities. Each retry requires the same frame and checksum checks.
It returns a `KanaResult` (the lane
data and the header the check matched) or `None` per lane, in the order `P0`,
`K0`, `P1`, `K1`; `kana_packet(result.header, lane, result.result.data)` turns
one into atoms. `observe_band` reports every tile's decision for diagnostics, and
`template_probe` and `coarse_template_probe` the reader's templates. The kana
lane codec is exported as well: `KanaLane` (`band`, `kind`, `code`, sizes and
`whitening`), `kana_data`, `kana_packet`, `kana_check`, `kana_first_id`,
`encode_kana_lane`, `decode_kana_lane_counted`, `pilot_symbols`,
`set_kana_symbols`, `polarity_word` and `glyph_word`; `glyphs` holds the
katakana (`GLYPH_CHARS`, `STROKES`, `is_inked`) and `layout` the card
(`CARD_HEIGHT`, `SQUARE_TOP`, `kana_tiles`, `kana_tile_at`, `kana_inside`,
`kana_inked` and the pilots).

## Command line

```bash
python3 -m iroha_petal encode --input payload.bin --output frames/ [--kind N] [--frames N] [--size 768] [--format png|pgm|svg]
python3 -m iroha_petal decode --input-dir frames/ --output payload.out   # or repeated --input FILE, any order
python3 -m iroha_petal inspect frames/frame_0004.png
```

`encode` writes cards `--size` pixels wide (768 x 1251 by default) as
`frame_0000.png`, ... using `systematic_frames() + recommended_loop_frames()`
by default. Use `--frames` to set the total explicitly. `decode` reads
PNG (8-bit grey, grey + alpha, RGB, RGBA, palette; non-interlaced) and binary
PGM/PPM frames, downscales frames larger than `--max-side` (default 1280),
timestamps the files `--frame-interval-ms` apart (default 83, the recovery
cadence) and reports the phase and framing guidance after every capture. Rank
appears once a beacon supplies the required number of atoms. Even with
`--quiet`, an incomplete scan ends with the last phase and guidance.
The per-frame report lists the lanes read (`D` and the sector digits `0`-`3`),
marks frames read by tracking and frames with a hidden corner blossom, recovered
field lanes, the turn lanes and the kana lanes read, prints the session counters
(lane `D` frames, field lanes, turn lanes, kana lanes, merges and merged field
lanes), and exits with status 1 if the stream is incomplete. `inspect` prints
the orientation, a hidden (inferred) corner, the lens distortion, the
homography, every lane, turn lane and kana lane that decodes (a kana lane with
the frame its check matched) and the blur the turn reader fits. There is no
network or camera access.

## Modules

| module | contents |
|--------|----------|
| `crc`, `prng`, `rs` | CRC-32C, xorshift32, GF(256) Reed-Solomon with errors-and-erasures decoding |
| `layout` | card geometry: petal bands and sectors, the `天` mask and light petals, ring slot roles, finder and petal shapes, the katakana tiles and pilots of the bands |
| `glyphs` | the sixteen katakana: stroke polylines, `is_inked`, `inked_flags` |
| `lanes`, `fountain`, `stream` | lane codecs and `FrameCells`, fountain code, `StreamEncoder`, `StreamAssembler` |
| `turns` | turn lanes: carrier order, the turn lane codec, `read_turns`, `observed_turns`, `turn_template` |
| `kana` | kana lanes: the lane codec, tile symbols, `read_kana`, `observe_band`, `template_probe`, `coarse_template_probe` |
| `image`, `locate`, `decode` | `Luma`, `Rgb`, `Homography`, `Pose`, finder candidates and following, `decode_frame`, `decode_frame_at`, `track_frame`, `field_evidence`, `merge_fields` |
| `render`, `session`, `pngio`, `cli` | renderer and draw list, `ScanSession`, PNG/PGM I/O, command line |

## Conformance

The tests check every section of the shared golden vectors
`fixtures/petal/petal_stream_v6.json` (the carrier orders, the katakana tiles,
pilots and glyph strokes, the `T0`-`T3` and `P0`, `K0`, `P1`, `K1` whitening, the
turn and kana atom ids, both readers' template probes, which the tables match
exactly, and every listed frame's turn and kana lane data, codewords, turn
positions and tile glyphs and polarities included) and decode every golden
capture in `fixtures/petal/petal_captures_v6.json`. All sixteen captures decode
with exactly the lanes the reference read (`reference_decoded`) and the
recorded inferred corner (`hidden-corner-540p`: 3, `cut-corner-720p`: 2), never
with wrong data; both tracking pairs follow the first frame's pose into the
second with exactly the lanes and inferred corner the reference tracked
(`reference_tracked`); every capture and both tracking pairs read exactly the
turn lanes the reference read (`reference_turned`). The overexposed capture
now recovers all four, including sector 1 with 23 corrections and 9 erasures.
The shadow band needs 1 to 8 corrections. The veiled capture recovers sector 2.
The light spill correction recovers sectors 0, 1 and 2 on `upright-soft-720p`.
The kana checks compare the recorded lanes (`reference_kana`) and bytes,
including all four lanes on the three upright 720p phones and both polarity
lanes on `soft-480p-blur1.9`. The upright 480p phone also recovers `K1`.
The negatives are rejected. Field lane 3 of `shadow-band-540p` is read only through the local
read, and the field lanes of `barrel-480p` only under the distorted pose the
search finds (`k = -0.12`). The renderer reproduces the `clean-512` capture (a
whole card) byte for byte and the reference's CRC-32C of three cards at 512, 300
and 777 pixels. The noisy merge set recovers exactly the field lanes the
reference merged (`reference_merged`, `0123`), which no capture reads alone, and
a session offers each of them once by the third capture. The mixed-frame set recovers lanes whose
header names another shown frame and verifies that a session refuses to offer
their atoms. Fed the reference's 40 000 random words per lane, the Reed-Solomon
erasure schedule accepts exactly the same three words of lane `D` and none of a
field lane (the tests run the first 10 000 and 1 000).

The decoder keeps the reference's constants, order of operations and IEEE
double arithmetic, including the order of every floating-point sum, the
single-precision ring-slot centres and petal constants and Rust's `total_cmp`
ordering, so it reads the same lanes from the same pixels, in the level read and
in the local read alike, and the turn and band readers decide the same turns,
polarities and katakana. The fast paths (box sums over rows, run-based component
labelling, the bucketed neighbourhood table, the shape-by-shape renderer,
integer row averaging and row-at-a-time glyph classification) are tested against
literal ports of the reference.

The stream encoder packs the payload once in groups of eight 16-byte atoms.
It reads systematic atoms directly. To form a repair atom, it selects source
atoms with a shared table of 256 masks and combines them with XOR. This table
contains no payload data. Each step handles one 32-bit mask word and four
packed groups, even for large inputs.

The renderer caches the most recent backdrop and finder grid up to 16 MiB.
It also reuses the sample offsets for each petal orientation and the exact
stroke spans of each glyph. These geometry caches contain no payload bytes.
The kana reader builds its blur tables only at the raster coordinates that
feed the fine and coarse sample grids.
The order of floating-point operations at each sampled point stays unchanged.

Most opening cards have 83 ms to render and display. The pure Python rasterizer
can take longer, even with warm caches. For live playback, pre-render the first
pass or use `draw_list` with a native canvas. On the receiver, measure the
first capture separately from steady tracking. The turn and kana readers
build their tables on first use and sample each carrier window on demand.

## Tests

```bash
cd python/iroha_petal
python3 -m unittest discover -s tests
python3 -m pytest tests          # when pytest is installed
```
