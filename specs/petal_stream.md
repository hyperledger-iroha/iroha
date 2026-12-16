---
title: Petal Stream Transport
---

Petal Stream is the animated optical transport of Iroha. A sender shows a sequence of frames, each
a square code with a band of katakana tiles above and below it. A camera reads the visible parts
of the card and reassembles a payload. The sender can keep generating fresh repair data without
a return channel.

This document is normative for the wire format, the frame geometry and the receiver rules. The
reference implementation is the Rust crate `crates/iroha_petal`; the golden vectors in
`fixtures/petal/` are the cross-SDK conformance suite (§10). Where prose and code disagree, the
code and the fixtures win and this document is wrong.

## 1. Overview

A frame is a black card of 1024 × 1668 units: a square code of 1024 × 1024 with a band of katakana
tiles above and below it. The square carries three kinds of marks, two of which carry data and one
locates the code; the bands carry data too:

| Mark | What it is | Role |
| --- | --- | --- |
| **Sakura finders** | Four solid five-petal blossoms in the canvas corners | Locate the code in a camera frame and give the perspective; any three suffice when a thumb, a glare or the frame edge hides one. |
| **Petal field** | 3,376 petals on 34 concentric bands, each lit or dark, and turned | One bit per petal, in four sectors (lanes `F0`–`F3`). On top of each sector, 360 to 424 lit petals can be turned by 0°, 45°, 90° or 135° about their centres: two more bits each, one *turn lane* per sector (`T0`–`T3`). Petals inside the SORA `天` are drawn white, the others pink, over a faint `天`, so the character shows through the storm. |
| **Three dotted rings** | 88, 100 and 108 dot slots at radii 405, 440 and 475 | Which slots are lit carries 240 bits (lane `D`). Fixed *gates* at 3, 6 and 9 o'clock (none at 12) are always lit. |
| **Katakana bands** | 306 tiles above the square and 306 below it, each a rounded square showing one of sixteen katakana, light or dark | Eight tiles of each band are pilots with fixed symbols. Each of the other 298 shows one bit as its polarity (lanes `P0` above, `P1` below) and four bits as its katakana (lanes `K0`, `K1`). The bands lie in the part of an upright phone's camera frame that the square leaves unused. |

Each lane has its own Reed–Solomon protection over GF(256). Turn lanes carry additional parity when their sector has enough lit petals.

* lane `D` (big isolated dots) is the most robust: it survives defocus of 4 px at 720p and carries
  a beacon every fourth frame.
* The four field lanes carry 304 bytes of coded atoms and a rotating beacon on every frame.
  Reading brightness alone is sufficient to recover these bytes.
* the four turn lanes carry 64 more payload bytes per field lane, read from the shape of the lit
  petals once their field lane has said which petals are lit. A turned petal stays inside its own
  cell, so the turns cost the field nothing; a camera that resolves the petals' shapes (a 720p
  camera at arm's length) reads them as well, and a blurrier one reads the rest of the frame as
  before;
* the four kana lanes carry 128 more payload bytes per band, read from the katakana tiles where the
  square's pose, extended beyond the square and corrected by each band's pilots, places them. A
  phone held upright sees both bands; a camera that frames only the square reads the square as
  before.

Each field sector and the ring lane can independently synchronize and deliver a stream given enough
distinct readable frames. Turn and kana lanes add repair data once the square supplies a header.
The field sectors are pie slices, so a torn capture may yield sectors on either side of the tear.
A repeated frame can recover missed lanes. Repeating the same atoms never increases decoder rank.

Petal Stream does not carry `QrStreamFrame` or `IRQR` frames: it is a complete transport with its
own framing, forward error correction and payload integrity check. KAGEMUSHA payloads use the
`kind` byte of §5.3 with the same values as `IrohaPeerWireKindV1`, which are the KAGEMUSHA wallet V1
envelope message tags (1 Offer, 2 Request, 3 Payment, 4 Credited, 5 SessionControl, 6 PolicyData,
7 Lineage; [wallet wire record](kagemusha_wallet_wire_v1.md) §3.4), and carry the encoded `IPM1`
message as the payload. A Payment carrier is at most 12,182 bytes (84-byte `IPM1` header plus the
12,098-byte carrier), which the measurements in §8 use; Petal carries any such message whole (§5.5:
the default receiver limit is 65 536 bytes).

The only accepted layout is **format 6** (`0x60`).

## 2. Frame geometry (normative)

All coordinates are *design units* in the square's coordinates: the square spans `0 … 1024` on both
axes, origin at its top-left, `y` growing downward. The card adds a band of 322 units above the square
(`y = −322 … 0`) and one below it (`y = 1024 … 1346`): it is 1024 × 1668 units, and the square starts
322 units below its top edge. A renderer scales the card to any pixel width (recommended at least
512 px; 768–1080 px on phones). Angles are measured from the positive `x` axis and grow clockwise on
the screen.

### 2.1 Palette

| Name | RGB |
| --- | --- |
| background | `(0, 0, 0)` |
| light (finder petals, petals inside the `天`, light tiles) | `(255, 238, 255)` |
| pink (finder centres and stamens, petals outside the `天`, inner accents) | `(255, 168, 216)` |
| ice (outer accents) | `(136, 222, 255)` |
| backdrop (violet `天`) | `(38, 10, 78)` |
| ink (glyphs on light tiles) | `(17, 3, 32)` |

Rings and glyphs on dark tiles grade from pink near the field to ice at the outer edge.
For step `i` of `0 … n`, use integer division on each sRGB channel before antialiasing,
`(pink · (n − i) + ice · i + ⌊n / 2⌋) div n`. Each mark has one solid colour determined
by its position. All steps have luma 199 or 200 under §7, so a monochrome camera sees
nearly constant brightness across the gradient. Colour carries no payload bits.

Decoders assume that a lit petal and a dot are much brighter than the black canvas; they threshold
the light and the pink petals apart (§7 step 5), so the two colours need not match a fixed ratio. Do
not re-theme frames that are meant to be scanned.

### 2.2 Finders

Centres, clockwise from the top-left: `(72, 72)`, `(952, 72)`, `(952, 952)`, `(72, 952)`.
A finder is the union of a centre disc of radius 12 and five petal discs of radius 26 whose
centres lie 34 units from the finder centre at angles `-90° + 72°·k` (`k = 0..4`, the first petal
points up), drawn in the light colour. A notch of radius 6 centred 60 units from the finder centre
along each petal axis is cut out of the petal tips. Overlay the centre disc in pink and draw five
pink stamens, each a disc of radius 6 centred 26 units from the finder centre along a petal axis.
The solid silhouette stays lit throughout. A decoder may only rely on the finder being one large,
isolated, roughly round blob of diameter 120 units. Keep every
other bright object at least one finder diameter away from the finders (hide status bars and
similar UI).

### 2.3 The petal field

The field is 34 concentric **bands**. Band `j` (`0..33`) has radius `r_j = 16 + 11·j` and `n_j`
slots, from the table

```
n = 8, 12, 20, 24, 32, 36, 40, 48, 52, 56, 64, 68, 76, 80, 84, 92, 96, 104, 108, 112, 120,
    124, 128, 136, 140, 148, 152, 156, 164, 168, 172, 180, 184, 192
```

(`4 · round(2π r_j / 50)`: about one petal every 12.5 units; the table, not the formula, is
normative). Every `n_j` is a multiple of four. Slot `k` of band `j` is centred at angle
`θ = 2π (k + φ_j) / n_j` on the circle of radius `r_j` around `(512, 512)`, with `φ_j = 0` for even
and `½` for odd bands, so neighbouring bands interleave. Field cells are numbered band by band from
the centre out, slot by slot: cell `c` is slot `c − o_j` of the band `j` with `o_j ≤ c < o_{j+1}`,
where `o_j` is the sum of the slot counts of the bands before `j`. There are 3,376 cells.

**Sectors.** Sector `s` (`0..3`) holds slots `s·n_j/4 … (s+1)·n_j/4 − 1` of every band, so each
sector is a quarter turn of the field (sector 0 from 3 o'clock clockwise to 6 o'clock) and holds
844 cells. A sector's *bit order* is band by band from the centre out and, within a band, ascending
slot. The first 840 cells of a sector carry the 105 bytes of its lane (§3); the last four are spare
and always dark. The field, the sectors and the bit order map onto themselves under every quarter
turn.

**Petals.** A lit cell is drawn as a petal: an ellipse of half-length 6.0 along its *axis* and
half-width 3.73, centred on the cell, minus a notch (a disc of radius 1.12 centred 6.24 units along
the axis from the cell centre). The axis is the outward radial direction `θ` turned clockwise by the
cell's turn (§3.3), which is 0 for every petal that carries no turn bits. Renderers must draw the
notch: the turn reader's templates include it. A petal reaches at most 6.0 units from its centre
whichever way it is turned, and no two cell centres are closer than 11 units, so no petal reaches
into another cell's disc of radius 4.6 around its centre, which is all the field lanes sample. A
dark cell is not drawn.

**The `天`.** The 20 × 20 lattice whose cell `(col, row)` spans `[182 + 33·col, 182 + 33·(col+1))`
horizontally and likewise vertically carries the `天` mask, listed row 0 (top) first:

```
....############....
...##############...
..################..
.##################.
###..............###
###..............###
#########..#########
#########..#########
###..............###
###..............###
########....########
########....########
#######......#######
#######..##..#######
######..####..######
#####...####...#####
.###...######...###.
..###.########.###..
......########......
.....##########.....
```

A field cell whose centre lies in a `#` lattice cell is *light*: lit, it is drawn in the light
colour; every other lit petal is pink. The `#` lattice cells, clipped to the disc of radius 390
around the canvas centre, are drawn in the backdrop colour under the petals. The mask is
mirror-symmetric left to right and not top to bottom.

### 2.4 Rings, gates and guards

Ring `r ∈ {0, 1, 2}` has radius `405, 440, 475` and `N_r = 88, 100, 108` slots; slot `k` is centred
at angle `2π·k / N_r`, so slot 0 is at 3 o'clock, slot `N_r/4` at 6 o'clock, slot `N_r/2` at 9
o'clock. A lit slot is a dot of radius 9 at step `i = r`, `n = 2` of §2.1. From inside out the
colours are pink, lavender `(196, 195, 236)` and ice. Gate dots use their ring's colour too.

Three gates are always lit, with these dot counts for rings `(0, 1, 2)`:

| Gate | Base slot `b` | Dots on rings 0, 1, 2 |
| --- | --- | --- |
| right (3 o'clock) | `0` | 1, 1, 3 |
| bottom (6 o'clock) | `N_r/4` | 2, 2, 2 |
| left (9 o'clock) | `N_r/2` | 1, 2, 2 |

One dot occupies slot `b`; two dots occupy `b, b+1`; three dots occupy `b-1, b, b+1` (indices modulo
`N_r`). The slot on either side of a gate group is a *guard* and is always dark. There is no gate at
12 o'clock. The 16 gate dots, 18 guards and the remaining 262 slots partition the 296 slots; the
first 240 remaining slots in flat order (ring 0 slots ascending, then ring 1, then ring 2) are the
**data slots**, numbered `0..239`; the last 22 remaining slots are spare and dark.

### 2.5 Katakana bands

Each band is a lattice of 10 rows by 35 columns with pitch 29, its columns starting at `x = 4.5`
(centred on the card); band 0's rows start at `y = −314` (8 units below the card's top edge) and band
1's at `y = 1048` (24 units below the square). The cell of row `r` and column `c` holds a **tile**: a
25 × 25 square with corners rounded to radius 3, inset 2 units into its cell, whose top-left corner is
`(6.5 + 29c, −312 + 29r)` in band 0 and `(6.5 + 29c, 1050 + 29r)` in band 1. A cell whose tile centre
lies closer than 198 units to a finder centre has no tile (a finder diameter of clearance from the
blossom's edge, plus the tile's half-diagonal), which leaves 306 tiles in each band. Tiles are
numbered band 0 first, each band in reading order (rows top first, columns left first); the list is
in the fixture.

Eight tiles of each band are **pilots** with fixed symbols; band 1's pilots mirror band 0's rows:

| Pilot | Band 0 (row, column) | Band 1 (row, column) | Glyph | Polarity |
| --- | --- | --- | --- | --- |
| 0 | (0, 0) | (9, 0) | ロ | light |
| 1 | (0, 17) | (9, 17) | ケ | dark |
| 2 | (0, 34) | (9, 34) | ヒ | light |
| 3 | (4, 0) | (5, 0) | ム | dark |
| 4 | (4, 34) | (5, 34) | ス | dark |
| 5 | (9, 8) | (0, 8) | ワ | light |
| 6 | (9, 17) | (0, 17) | ア | dark |
| 7 | (9, 26) | (0, 26) | カ | light |

The other 298 tiles of a band are its **data tiles**, numbered `0 … 297` in reading order.

**Glyphs.** A tile shows one of sixteen katakana, symbols `0 … 15`: イ ロ ハ ニ ヘ ト ワ カ レ ム ノ ケ ア
ヒ ス ン (members of the Iroha order that stay distinct under blur). Each glyph is a set of stroke
polylines on a 32 × 32 design grid (`y` down; the polylines are in the fixture) drawn with round caps
and joins of width 6.5: a design point is *inked* when it lies within 3.25 of a stroke segment. The
glyph box is the tile inset by 1 unit (23 × 23), so the tile-local point `(u, v)` (`0 … 25` from the
tile's top-left corner) is inked when it lies inside the rounded tile and the design point
`((u − 1)·32/23, (v − 1)·32/23)` is inked.

**Polarity.** A *light* tile is filled with the light colour and its glyph is drawn in ink. A *dark*
tile has a black background. Draw its glyph at step `i = 9 − r` in band 0 or `i = r` in band 1,
with `n = 9` (§2.1). The two bands mirror each other in colour. The gutters between tiles are black.

## 3. Lanes (normative)

### 3.1 Cells to bytes

* **Lane `D`**, 30 bytes: bit `b` is `1` iff data slot `b` is lit. Byte `j` holds bits `8j … 8j+7`,
  most significant bit first.
* **Lanes `F0`–`F3`**, 105 bytes each: bit `b` of lane `Fs` is `1` iff cell `b` of sector `s`'s bit
  order is lit. Byte `j` holds bits `8j … 8j+7`, most significant bit first.
* **Lanes `T0`–`T3`**, 90 to 106 bytes each, as specified in §3.3.
* **Lanes `P0`, `P1`** (polarity), 37 bytes each: bit `b` (`0 … 295`) of band `n`'s lane is `1` iff
  data tile `b` of band `n` is light; data tiles 296 and 297 are always light. Byte `j` holds bits
  `8j … 8j+7`, most significant bit first.
* **Lanes `K0`, `K1`** (glyphs), 149 bytes each: data tile `t` of band `n` shows the glyph whose
  symbol is nibble `t` of the lane: the high nibble of byte `⌊t/2⌋` for even `t`, the low nibble for
  odd `t`.

### 3.2 Codewords

The transmitted bytes of a lane are `(data ‖ parity) XOR whitening`. Turn lanes extend the core codeword as specified in §3.3.

| Lane | Codeword | Data | Parity | Corrects |
| --- | --- | --- | --- | --- |
| `D` | 30 B | 19 B | 11 B | 5 wrong bytes, or 11 erased |
| `F0`–`F3` | 105 B | 83 B | 22 B | 11 wrong bytes, or 22 erased |
| `T0`–`T3` | 90 + r B | 68 B | 22 + r B | ⌊(22 + r)/2⌋ wrong bytes, or 22 + r erased |
| `P0`, `P1` | 37 B | 20 B | 17 B | 8 wrong bytes, or 17 erased |
| `K0`, `K1` | 149 B | 116 B | 33 B | 16 wrong bytes, or 33 erased |

**Reed–Solomon.** GF(256) with primitive polynomial `x⁸+x⁴+x³+x²+1` (`0x11D`), `α = 2`. The generator is
`∏_{i=0}^{nsym-1}(x − αⁱ)` (first root `α⁰`), the code is systematic with the data bytes first and the
highest-degree coefficient first (the same field and conventions as QR Code). Decoders must support
errors and erasures (`2·errors + erasures ≤ nsym`) and must verify that the corrected word has zero
syndromes before accepting it.

**Whitening.** A fixed pseudo-random byte string is XORed over the codeword so that every frame is
statistically balanced whatever the payload is (about half the petals are lit). The generator is
xorshift32 (`x ^= x << 13; x ^= x >> 17; x ^= x << 5`, a zero seed becomes `0xDEADBEEF`); each output
byte is the top byte (`x >> 24`) of the state after an update. Seeds: `D = 0x444F5453`,
`Fs = 0x50455430 + s`, `Ts = 0x54524E30 + s`, `Pn = 0x504F4C30 + n` ("POL0", "POL1"),
`Kn = 0x4B414E30 + n` ("KAN0", "KAN1"). The first `word length` bytes of the sequence are used;
the sequences are in the fixture. A codeword read under the wrong sector's whitening fails its
check, so a decoder that reads the field in a wrong orientation reads nothing.

### 3.3 Turn lanes

Once a field lane is read, the decoder knows exactly which petals of its sector are lit, and the
turn lane on top of it uses them:

* **Carrier order.** Sector `s`'s carrier order is its 840 codeword cells (the first 840 of its bit
  order) shuffled by Fisher–Yates with xorshift32 seeded `0x4F524430 + s` ("ORD0" … "ORD3"): for `i`
  from 839 down to 1, positions `i` and `next_u32() mod (i + 1)` swap, where `next_u32()` is the
  state after an update (§3.2). The orders are in the fixture.
* **Carriers.** Count the lit cells `N` in the shuffled list. A sector with fewer than
  360 lit cells has no turn lane. Otherwise the first 360 carry the core, and the next
  `4r` carry extra parity where `r = min(16, ⌊N / 4⌋ − 90)`. The reader knows this count
  from the corrected field word. Partial bytes are never drawn.
* **Turns.** Carrier `j` (`0 ≤ j < 360 + 4r`) shows bits `2j` and `2j + 1` of the transmitted turn codeword
  (byte `⌊j/4⌋`, most significant bits first) as a two-bit label `L`. Its *turn position* is
  `p = L ^ (L >> 1)` (so `L` is the Gray code of `p`: neighbouring turns differ in one bit, 135° and
  0° included), and its petal is turned clockwise by `π·p/4` (0°, 45°, 90° or 135°) from its outward
  direction. Every other petal is unturned.
* **Core.** Apply RS(90, 68) to the four atoms and their check (§5.3). The core
  always contains 22 parity bytes. The lane word APIs and fixture field `turn_words`
  describe these 90 bytes after whitening.
* **Supplementary parity.** Before whitening, let `c` be the 90-byte core.
  For `0 ≤ i < 90` set `xᵢ = α^(105−i)` and `Dᵢ = ∏_{j=0}^{15} (xᵢ XOR α^j)`.
  Every factor is nonzero. Encode the 68 bytes `cᵢ / Dᵢ` with RS(106, 68), using
  the same field and first root as §3.2. Call this word `w`. Transmit
  `c ‖ w[90..90+r]` (exclusive upper bound), XORed with the first `90+r`
  bytes of the sector's continuous whitening sequence. Each group of four spare
  petals carries one extra byte, up to 16 extra bytes per sector.

The prefix of the extended word satisfies `wᵢ · Dᵢ = cᵢ` for all 90 coordinates.
To see why, define `D(x) = ∏_{j=0}^{15} (x XOR α^j)`. For `0 ≤ k < 22`,
`x^k D(x)` has degree at most 37. The corresponding linear combination of the
38 zero syndromes of `w` therefore vanishes. The suffix coordinates vanish
individually because they are roots of `D`. Removing the common factor
`α^(16k)` leaves the 22 core checks on the scaled prefix. The systematic
data determine a unique core. This lets the reader use exactly the same
core symbols with any number of extra bytes.

## 4. Atoms and the fountain code (normative)

A payload of `len` bytes (1 ≤ `len` ≤ 2²⁴−1) is cut into `K = ⌈len / 16⌉` **source atoms** of 16 bytes
(the last zero padded). The code is a rateless random linear code over GF(2). Encoded atom `id`
(`u32`):

* `id < K`: source atom `id` (systematic);
* otherwise the XOR of the source atoms selected by a pseudo-random mask:

  ```
  mix32(x): x ^= x >> 16; x *= 0x85EBCA6B; x ^= x >> 13; x *= 0xC2B2AE35; x ^= x >> 16   (u32)
  seed     = mix32((id * 0x9E3779B1) ^ crc ^ 0xA5A5A5A5)
  word[w]  = mix32(seed + (w + 1) * 0x9E3779B9)            (all arithmetic modulo 2³²)
  ```

  Mask bit `j` is bit `j mod 32` of `word[⌊j/32⌋]`; bits `≥ K` are cleared; an all-zero mask is
  replaced by the single bit `id mod K`. `crc` is the payload CRC-32C (§5.1). The mixer must not be
  replaced by a GF(2)-linear generator such as xorshift: all masks would then lie in a subspace of
  dimension ≤ 32 and the code could never complete for `K > 32`.

The Rust sender copies a systematic atom directly. For a repair atom it consumes one mask word
at a time, XORing the source at each set bit and clearing that bit with `word & (word − 1)`.
It tracks whether any bit was set so that selected atoms which XOR to zero still encode as zero.

A receiver recovers the payload by Gaussian elimination over GF(2) once it holds `K` linearly
independent atoms; about `K + 2` random atoms suffice. Verification is by the payload CRC-32C.

## 5. Stream layer (normative)

### 5.1 Identity

`crc` is CRC-32C (Castagnoli, reflected, init and final xor `0xFFFFFFFF`) of the payload. The one-byte
`tag` is `crc & 0xFF`. `kind` is an application byte (0 = unspecified).

### 5.2 Frames and atom ids

The 16-bit frame counter `f` wraps at 65 536. Each frame reserves the last 16-byte slot
of sector `b = 3 − ((f XOR (f >> 2)) AND 3)` for the field beacon. This visits all four
sectors in each aligned group of four frames and also visits every sector for each fixed
`f mod 4` over 16 frames. A camera sampling only odd frames can therefore acquire a stream.
The ring lane `D` carries its own beacon when `f mod 4 = 0`.

| Lane | First atom id, relative to `base = 20·f − ⌈f / 4⌉` | Atoms |
| --- | --- | --- |
| `Fs` with `s < b` | `5·s` | 5 |
| `Fb` | `5·b` | 4 |
| `Fs` with `s > b` | `5·s − 1` | 5 |
| `D` | 19 | 0 on ring beacon frames, otherwise 1 |

The field and ring ids are contiguous up to counter wrap. No beacon consumes an id.

The turn lane `Ts` of frame `f` carries four atoms with ids `2³¹ + 16·f + 4·s` to `2³¹ + 16·f + 4·s + 3`:
repair atoms only, in a range the field lanes and lane `D` never reach (their ids stay below
`20 · 65 536`). The square carries up to 36 atoms (576 bytes), 35.75 on average.

The kana lanes of frame `f` carry repair atoms from their own range above the turn lanes': lane `Kn`
seven atoms with ids `2³¹ + 2²⁰ + 16·f + 8·n` to `… + 6`, lane `Pn` one atom with id
`2³¹ + 2²⁰ + 16·f + 8·n + 7`. A card thus carries up to 52 atoms (832 bytes), 51.75 on average.

### 5.3 Lane data layouts (big-endian)

The field lanes and lane `D` start with a 3-byte header `tag:u8, frame:u16`.

* `Fb` carries four atoms followed by the beacon, 83 B including the header.
* The other three field lanes carry five atoms each, 83 B including the header.
* `D` carries either a beacon or a single atom, 19 B including the header.
* lanes `T0`–`T3`: four atoms (64 B), then `check:u32` → 68 B. A turn lane has no header of its own: it
  rides on the field lane of its sector, whose header names the stream and the frame, and `check` is
  the CRC-32C of `tag:u8, frame:u16, sector:u8` (that header and the sector) followed by the four
  atoms. A decoder accepts a turn lane only when the check matches the header of the field lane it was
  read on;
* lanes `P0`, `P1`: one atom, then `check:u32` → 20 B; lanes `K0`, `K1`: seven atoms (112 B), then
  `check:u32` → 116 B. A kana lane has no header: `check` is the CRC-32C of `tag:u8, frame:u16, lane:u8`
  followed by the atoms, where `lane` is `0x10 | n << 1 | kind` for band `n` (`kind` 0 for polarity, 1
  for glyphs). A decoder takes `tag` and `frame` from the square's lanes and accepts a kana lane under
  that frame, the one after it or the one before it (a rolling shutter or a stale display can show a
  band from a neighbouring frame); the frame whose check matches gives the atoms' ids.

Both beacon copies use the following 16-byte body.

| Offset | Size | Contents |
| --- | --- | --- |
| 0 | 1 | Format and layout profile `0x60` |
| 1 | 1 | Application `kind` |
| 2 | 3 | Nonzero payload length |
| 5 | 4 | CRC-32C of the original payload |
| 9 | 4 | CRC-32C of `tag:u8 ‖ frame:u16 ‖ lane:u8 ‖ beacon[0..9]` |
| 13 | 3 | Zero padding |

The check covers the header, the lane byte and offsets 0 through 8. The lane byte is the sector number
0–3 for a field copy and 4 for the ring copy. Reject the entire scheduled lane if the version,
nonzero length, low CRC byte (which must equal the tag), check or zero padding fails.
All other 16-byte slots are atoms, regardless of their contents.

### 5.4 Sender

The default is **up to 12 fps for one systematic pass, then up to 10 fps**. Starting from zero,
`N = ⌈4·K / 79⌉` consecutive cards send every source atom once across the field and
ring lanes. Later ids, all turns and all kana provide repair atoms. A receiver can finish
before the end of the pass as soon as it reaches full rank and verifies the payload CRC.
An acknowledgement needs its own stream.

Measure card deadlines from playback start on a monotonic clock. For zero-based card
index `i`, set `n = min(i, N)`. Its start time in seconds is

```text
(5·n + 6·(i − n) + floor(i / 4)) / 60
```

At 60 Hz each opening card lasts five refreshes and each recovery card lasts six.
Hold every fourth card (indices 3, 7, 11, …) for one extra refresh across both
passes. This shifts the timing relative to a slow camera that might otherwise
sample the same transition on every capture. A 33 ms exposure plus 20 ms rolling
readout fits inside the shortest 83 ms hold when the camera starts early enough.
The receiver can skip cards and collect independent atoms from later counters.

The sender has no feedback about the receiver's speed. The counter advances
modulo 65,536 from the chosen first counter. Wrapping does not restart the
opening or the hold pattern. A live sender keeps advancing until stopped.
An explicit rate stays fixed without the extra holds. The optical layout and
transmitted bytes are independent of the timing.

For a repeating export, reserve `R = 16·⌈(K + 16) / 64⌉` distinct recovery cards.
Each sector contributes at least four atoms per frame. The 16 extra equations allow for
linear dependence and rounding up completes a beacon cycle. Automatic playback exports
`N + R` consecutive counters so even a receiver missing the opening has a full recovery
pass. A fixed-rate export uses `R`. For 12,182 bytes, K is 762. The 39 opening cards
take 204 refreshes at 60 Hz (3.4 seconds) and the 208 recovery cards take 21⅔ seconds.
Each sector carries 988 atoms in those recovery cards alone. This budget targets payloads within the default
receiver limit. Persistent losses can still leave a recording with insufficient independent data.

### 5.5 Receiver (assembler)

* A valid ring or field beacon locks the receiver to `(kind, len, crc)`. Check the identity before
  offering the capture's atoms, preferring the rings. A merged field beacon can also acquire lock.
  Replacing a stream requires two consecutive sightings of the new identity at distinct frame
  counters. Copies on the same card and repeated captures count only once. On a switch, discard
  held evidence and restart the timeouts for the new stream.
* If a checked beacon identifies a different stream and the receiver declines to switch, skip
  the capture's remaining reads, even when the two streams share a one-byte tag.
* Before the first beacon, buffer distinct `(tag, atom id, 16 atom bytes)` triples in arrival order
  (default limit 512). Skip exact repeats without changing their position. At capacity, a new
  triple evicts the oldest. A limit of zero disables buffering. Once the stream is known,
  replay the retained atoms with its tag in order and discard the rest. Ignore atoms whose tag
  differs from the active stream.
* Beacons with `len = 0` or above the receiver's limit (default 65 536 bytes) are ignored. Memory and
  work are bounded by that limit (`K ≤ 4096` at the default).
* When the payload is solved its CRC-32C must match the beacon; if it does not, the elimination state
  is discarded and counted as an integrity failure while the stream continues.
* Turn lane atoms enter only through a turn lane whose check matches its field lane's header (§5.3).
* Kana lane atoms enter only through a kana lane whose check matches the stream tag and one of the
  frames tried (§5.3).
* A completed stream is delivered exactly once; further frames of the same stream are ignored.
* Sessions forget a partial stream after an idle timeout (default 30 s) or an absolute timeout (default 180 s).

### 5.6 Scan feedback

Report `searching` while no card is located and `synchronizing` when a card is visible without
an accepted beacon. After lock, show `receiving` and independent rank divided by K. If rank has
not increased for 1,500 ms since lock or the last increase, show `stalled` and guide the user to
reframe the whole card, adjust its angle to avoid glare and refocus. Preserve partial progress.
Resume on rank growth. Only a verified payload may show `complete`. Readable captures and
offered atoms include duplicates and are diagnostic counters.

## 6. Rendering

Any 2D API may draw a frame as long as geometry, polarity and colours match §2. The reference
software renderer (`render.rs`) supersamples the square, including boundary pixels. It shades
finders first, then ring dots, petals, the backdrop `天` and finally the background. The bands
normally use the same sampling grid, with each sample taking its tile's colour (§2.5) or the
background. SDKs additionally expose a platform-neutral
*draw list* (finder discs, notches and stamens, backdrop cells, lit petals with centre, angle (the outward
direction plus the turn) and colour, lit dots with ring colours, and tiles with their glyph and polarity over the sixteen
glyphs' stroke polylines) so a native canvas can play a stream without per-pixel work. Petals are
small (12 × 7.5 units) and tiles 25 units. Draw them antialiased, notches included, at 768 px
or more where space permits.

**Small displays.** At 320 px wide, a stroke spans only 1.46 display pixels.
The software renderers and Android canvas use finer antialiasing for the bands
when the gap between tiles spans at least one pixel and a stroke spans less
than two. For card width `w` in physical pixels, that means `4w ≥ 1024` and
`(23 × 6.5 / 32)w < 2048`, or integer widths 256 through 438. The square,
tile outlines, stroke paths and fully covered colours stay the same.

Use an 8 × 8 grid per display pixel. Let `s = w / 128` and let `fx, fy` be
the fractional parts of the card origin in pixels. In eighths of a pixel
relative to the floored origin, round the tile origin
`(s·x + 8fx, s·(y + 322) + 8fy)` to nearest, ties upward. Sample the
rounded tile and glyph at tile-local coordinates `((i + 0.5)/s, (j + 0.5)/s)`
for indices from zero through `ceil(25s) − 1`. Samples outside the tile
contribute zero. For each pixel, count samples inside the tile (`T`) and
inside the stroke (`I`). To retain brightness at partially covered edges,
use `W[c] = floor(4096 × (c / 64)^(5/8) + 0.5)`. For each RGB channel,
round the following sum to the nearest byte with `(sum + 2048) >> 12`.

* Dark tile — `accent × W[I] + background × (4096 − W[I])`, using the row's accent.
* Light tile — `light × W[T−I] + ink × (W[T] − W[T−I]) + background × (4096 − W[T])`.

Cache the coverage of the rounded tile and 16 glyphs across frames.
Android reuses two density-independent bitmap buffers at a fixed width,
fractional origin and palette. It uses vector strokes for scaled, rotated
or perspective canvases so the destination can resolve the detail.

Display guidance: full screen brightness, a black surround, the whole card visible (on a phone the
card's width fills the screen's width), no overlays within one finder diameter of the finders,
and the timing in §5.4. On a slow receiver, process the latest available luma plane
and drop stale captures. Collecting all the displayed cards is unnecessary (§8).

## 7. Decoding

A conforming decoder takes an 8-bit luma plane (the Y plane of an NV21/YUV camera frame, or luminance
computed as `(299R + 587G + 114B + 500) / 1000`) and must: locate the four finders, find the pose,
resolve orientation (four rotations, optionally mirrored), read the lanes and Reed–Solomon-decode
them. It must never report a lane whose Reed–Solomon check failed, and it must reject garbage
(noise, blank frames) without crashing.

The reference algorithm, which the golden captures are calibrated to:

1. **Finders.** Threshold against the mean of the square window of radius
   `clamp(short side / 8, 12, 64)` clipped to the image. The reference uses
   an integral image. The Kotlin reader maintains the same integer sums in
   sliding columns and tests pixels while labelling connected components.
   With `range = max(P99.5 − P2, 8)` over the luma percentiles, a pixel is lit when it exceeds the local mean by
   `max(s·range, 5)` and also exceeds `P2 + 0.2·range`, for sensitivities `s = 0.12, 0.22, 0.34`.
   Label 4-connected components. A finder candidate is a component with `size ≥ 14 px` (larger bounding-box side), area ≥ 100,
   fill (area / bounding box) 0.45–0.90 and principal-axis ratio ≥ 0.5, with no *other component of substance* (area ≥ 8 and
   at least 1.5 % of the candidate's area) whose centroid lies within 0.8 × its size. The *large* candidates are those of at
   least 0.55 × the largest; any set of candidates is ordered by size, largest first (ties in discovery order), and at most the
   first ten are combined. A *quad* is a combination of four that forms a convex quadrilateral with similar sizes
   (largest/smallest ≤ 1.9, longest/shortest side ≤ 2.6, mean side / mean size between 4.8 and 10.5); the one with the lowest
   score `(size ratio − 1) + (side ratio − 1) + |mean side / mean size − 7.33| / 7.33` wins. A *corner* is three candidates with
   sizes within 1.9, one of them (the vertex) with two legs whose lengths are within a factor 2, whose angle has
   `|cos| ≤ 0.5`, and whose mean length is 4.8–10.5 mean sizes; the lowest
   `(size ratio − 1) + (leg ratio − 1) + |cos| + |mean leg / mean size − 7.33| / 7.33` wins, and its fourth corner is the
   parallelogram point `a + c − vertex`. Finder centres are refined with an intensity-weighted centroid inside the blob
   (inferred corners are not).

   The decoder tries **candidate finder sets** in this order and keeps the first under which a lane decodes:
   1. for each sensitivity in turn, the quad of the large candidates;
   2. from the first sensitivity that has one, the corner of the large candidates completed by the nearest candidate of at least
      0.3 × the mean size within 0.3 mean legs of its parallelogram point (steep tilt makes the far finder small);
   3. from the first sensitivity that has one, the quad of all candidates;
   4. the corner of step 2 with its fourth finder **inferred** — hidden by a thumb, a glare or the edge of the frame.

   Only the sensitivities that are needed are computed: a clean frame costs one binarisation.
2. **Pose.** A pose maps the canvas onto the image in two steps: a homography onto undistorted pixels, then
   radial lens distortion about the image centre `c = (w/2, h/2)`: a pixel an undistorted camera sees at `u`
   is seen at `c + (u − c)·(1 + k·|u − c|² / s²)`, with `s = 0.8·max(w, h)` and distortion `k` (negative is
   barrel). The pose with distortion `k` through four image points is found by undistorting the points (six
   fixed-point rounds of `u = c + (p − c) / (1 + k·|u − c|²/s²)`, starting from `u = p`) and fitting the
   homography from the four canonical finder centres to them. Every orientation hypothesis (4 rotations, and 4
   mirrored) starts from `k = 0`.
   An inferred corner is first moved to where the three dotted rings line up best: the brightness summed over all 296 ring
   slots (five-point samples as in step 4) is maximised over a 13 × 13 grid in steps of 2 % of the mean leg around the
   parallelogram point, then over a 9 × 9 grid in steps of 0.5 % around the best point, under plain (`k = 0`) poses. The ring
   slots map onto themselves under every quarter turn and mirror (88, 100 and 108 are multiples of four), so this search fixes the
   geometry once for all orientations. Reference levels come from the finders (lit, nine samples of the solid core) and the
   black canvas 100 units inward of them (dark); a corner whose lit level is less than 12 above its dark level refuses the
   candidate. An inferred corner has no levels of its own: its lit and dark levels are the parallelogram extrapolation of the
   other three, clamped to their range, and must differ by 12 as well.
3. **Orientation.** Each hypothesis gets a *gate score*: the mean normalised sample of the gate dots minus that of the guards.
   Hypotheses are ranked by gate score. Try lane `D` under the best three whose gate score is at least 0.2; the first that
   decodes fixes the orientation, and the field is read under it (steps 5–6). Otherwise try all enabled orientations in score order,
   including mirrored ones when the gates are hidden. Start with the plain pose (step 5 without
   the local read). When that reads every field lane it wins; when it reads some, the distortion is searched (step 6). When it
   reads none, the top-ranked orientation still searches the distortion if its gate score is at least 0.2 (strong distortion can
   hide both lane `D` and the field), and otherwise runs the local read under its plain pose. Continue to the next hypothesis on failure. The
   first hypothesis that reads a field lane wins, with lane `D` read under its final pose. The decoded frame reports the
   inferred corner, if any, as its canonical index (0 top-left, 1 top-right, 2 bottom-right, 3 bottom-left of the upright
   code).
4. **Dots.** Sample each data slot (the mean of five points, the centre and four at ±2.88 units), normalise with the local
   lit/dark levels, and threshold per ring at the midpoint of that ring's gate and guard samples when they are more than 0.2
   apart (0.5 otherwise).
5. **Petals.** Sample each field cell (the mean of five points, the centre and four at ±1.84 units) and normalise it as
   `(v − dark) / (lit − dark)` with the lit/dark levels interpolated bilinearly between the four finders. For each field lane,
   take the levels of its 840 cells and compute a *two-means threshold* separately for its light cells and its pink cells (a
   class with fewer than 16 cells uses the threshold of all 840): start at the mean of the values, then move to the midpoint of
   the mean of the values above and the mean of the values at or below the threshold, at most eight times, stopping when it
   moves less than 10⁻⁴ or one side is empty (sums run in cell order). A cell above its class threshold is lit; a byte's
   confidence is the least `|level − threshold|` of its eight cells.

   For the *local read*, choose one correction per unread sector before retrying
   Reed–Solomon. Both use the original finder-normalised levels `x`.

   * For uneven light, rescale each cell so the means of the five lowest and
     five highest levels within 32 units, itself included, become 0 and 1.
     Use a minimum span of 0.05.
   * For blur, estimate the light spilling into cell `i` from cells `j ≠ i`.
     Let `wᵢⱼ = max(0, 16 − distance(i,j))` using centre distances in canvas units.
     In ascending cell index order, compute
     `xᵢ − 0.6 · (Σⱼ wᵢⱼ xⱼ / max(Σⱼ wᵢⱼ, 10⁻⁸))`.
   * For each candidate, fit one two-means threshold to the sector's 840 values
     in bit order. For deviations `d` from this threshold compute
     `Q = (Σ |d|)² / max(Σ d², 10⁻¹²)` in that order. Uniformly separated
     levels score higher, independent of overall contrast. Select blur correction
     only when its score is strictly higher. Apply the usual per-colour
     thresholds and confidence rules to the selected values. The choice
     does not affect the separation used to rank poses.
6. **Lens distortion.** When the plain pose leaves field lanes unread, the field is read again (step 5, without the local
   read) under the poses with distortion `k₀ + Δ` for `Δ = −0.03, −0.06, −0.09, −0.12, −0.16, +0.03` in turn and then the best
   `k ± 0.015`, where `k₀` is the starting distortion (0, or the previous frame's when tracking). A pose wins over the best so far
   when it decodes more field lanes, or as many with a larger mean `|level − threshold|` over the cells read; the search stops
   once all four lanes decode. The local read of step 5 then runs once, under the winning pose. A cheap lens moves the outer
   petals of a 480p capture by a third of their pitch while the finders that fix the homography sit far outside the field.
7. **Reed–Solomon with erasures.** Try the intact word first. If it fails decoding or a lane check,
   rank bytes by confidence, least confident first, with ties in position order (a stable sort).
   Retry with ⅛, ¼, ⅓ and ½ of the parity bytes as erasures, rounding down. Including the first
   try, the counts are 0, 1, 2, 3, 5 for lane `D` and 0, 2, 5, 7, 11 for a field lane.
   Lane `D` stops at ½ because with 11 parity bytes a further erasure step lets wrong codewords through (§11).
8. **Merging the captures of one shown frame.** At 30 fps a camera typically starts two or three captures per
   opening card and three or four per recovery card. Slower cameras may see a card once or miss it.
   Noise, display banding or hand shake can cost every capture a field lane. A scan session therefore keeps the
   *field evidence* of each capture that reads some lane but not all four field lanes of its frame: the normalised level of every
   field cell (step 5) under that capture's pose. The capture's shown frame is the `(tag, frame)` header (§5.3) that every lane
   decoded from it names; a capture whose lanes name different frames (torn by a frame change) is not kept. Evidence is kept for
   the last 6 shown frames and at most 4 captures each (a further capture replaces the oldest; about 27 KB per capture), and is
   dropped once all four field lanes of the frame are read. Replacing an already active stream identity clears held evidence and
   completed-lane flags, even when the new stream shares its 8-bit tag and frame counter. Accepting the first beacon keeps valid
   pre-beacon evidence. From the second capture of a frame on, the session averages the held levels cell by cell (summed in
   capture order, then divided by the number of captures) and reads the field lanes not yet read from the mean as in steps 5 and 7,
   local read included. The session offers a merged lane only when its own header names the frame it was merged for, and counts
   merges and merged lanes apart from single-capture lanes. Merging one capture reads exactly what that capture read alone.
9. **Turn lanes.** The turn lanes are read from a capture whose field lanes decoded on their own (merged lanes are not used)
   and whose bands read no kana lane or which has time to spare (step 10). A scan session tries a turn lane once per shown frame: it remembers the last 24 `(tag, frame, sector)` it tried, read or
   not (the four sectors of the last 6 shown frames, cleared with the held evidence when the stream changes), and passes
   those sectors over. Reading turns costs a slow phone core several times a frame's decode (§8), so after a try that reads
   no turn lane the session passes over the next captures that would try one: one capture after the first such try in a row,
   two after the second, and so on up to 8, until a try reads a lane (which resets the count). The order within a capture:
   sectors already tried are passed over; when none is left nothing happens; when captures are still to be passed over, one
   is used up and nothing happens; otherwise every remaining decoded sector is recorded as tried and then read.
   1. *Carriers.* The lit cells of every decoded sector come from re-encoding its field lane (§3), and its carriers from §3.3.
      The carriers of every decoded sector are decided below, so that each carrier's neighbours are modelled at their own
      turns; only the sectors not passed over are decoded in step 8.
   2. *Windows.* A carrier's window is 13 × 13 samples one canvas unit apart in its petal's outward frame: `a` along the outward
      direction `θ`, `b` across it, `a, b = −6 … 6`, stored by rows of `b` and columns of `a`. With `o` the image point of the
      window's centre and `u = pose(centre + (cos θ, sin θ)) − o`, `v = pose(centre + (−sin θ, cos θ)) − o`, sample `(a, b)` is the
      bilinear luma at `(o + b·v) + a·u`. A window is *normalised*: its 17th smallest sample (the 10th percentile of 169)
      becomes 0 and its 166th smallest (the 98th) becomes 1 (a span below one grey level counts as one), clamped to −0.2 … 1.2.
   3. *Warp.* The pose is good enough for brightness but not for shapes: a lens model or homography error of a unit moves a
      petal against its window. For every 17th carrier (carriers `0, 17, 34, …` in order, sector by sector) the normalised
      window centred on the cell gives a *centroid*: every sample weighs `clamp(level, 0, 1) · g(a − eₐ) · g(b − e_b)` with
      `g(t) = exp(−t² / (2·2.6²))`, from `(eₐ, e_b) = (0, 0)` recomputed three times (stopping when the weights sum to zero).
      The centroid's canvas offset `(eₐ cos θ − e_b sin θ, eₐ sin θ + e_b cos θ)` is fitted, per axis, by the least-squares
      cubic in `x = (X − 512)/384`, `y = (Y − 512)/384` at the cell centres `(X, Y)`, with the monomials
      `1, x, y, x², xy, y², x³, x²y, xy², y³` (normal equations summed in sample order, 10⁻⁶ added to the diagonal,
      Gauss–Jordan elimination with partial pivoting, a pivot below 10⁻¹² skipping its column). Each corrected window is
      sampled at its cell centre plus the fitted offset and normalised. The blur fit needs only the sampled carriers and
      their lit carrier neighbours. The remaining windows can wait until the fitted blur passes step 6.
   4. *Templates and kernels.* The template of blur `σ` (`σ = 1.0, 1.4, 1.9, 2.5, 3.2, 4.0` canvas units) is the unturned
      petal of §2.3 tabulated on 73 × 73 cells: cell `(i, j)` covers `along = −9 + i/4`, `across = −9 + j/4`, and its coverage is
      the share of the 4 × 4 points `(along + (m − 1.5)/16, across + (n − 1.5)/16)` inside the petal. The coverage is blurred by
      a Gaussian truncated at `⌈3σ / 0.25⌉` cells (weights `exp(−(k/4)² / (2σ²))` normalised by their sum, cells outside the
      table counting as zero), first along `i`, then along `j`. A template value is the bilinear interpolation of the table, and
      0 outside `−9 ≤ along, across < 9`. The *kernel* of turn position `p` is the template on the window grid turned by
      `φ = π·p/4`, weighted: `w(a, b) · T(a cos φ + b sin φ, −a sin φ + b cos φ)` with `w(a, b) = exp(−(a² + b²) / (2·3.6²))`.
      A window's *score* for `p` is the sum of window × kernel; its best position is the highest score (ties to the lower `p`),
      and its *lead* is the best score minus the next highest. The Rust reader tabulates the four rotated templates and
      accumulates all four scores in one pass over the window, summing each in grid order.
   5. *Neighbours.* The lit cells (of decoded sectors) within 19 units of a carrier, itself excluded, are its neighbours. A
      neighbour is modelled by the template turned to its own axis (its outward direction plus its turn, 0 when it carries
      none), added to or subtracted from a window at the grid points within 9.5 units of the neighbour's centre.
   6. *Blur.* For every 17th carrier and each blur in turn, the model is the carrier's template at its best position plus its
      neighbours at theirs (each carrier neighbour at the best position of its own window, under the same blur), and the
      sample scores `Σ w·x·m / max(√(Σ w·m² · Σ w·x²), 10⁻⁹)` over the window `x` and the model `m`. The blur with the largest
      sum fits best (ties to the sharper). From a fitted blur of 3.2 on, the camera cannot resolve the turns and the reader
      stops.
   7. *Turns.* Under the next wider blur than the fitted one (4.0 stays 4.0), every carrier takes the best position of its own
      window; then, carrier by carrier in order, it takes the best position of its window minus its neighbours at their latest
      positions, with that window's lead as its confidence.
   8. *Codeword.* The positions give the labels `p ^ (p >> 1)`, packed as in §3.3, and a byte's confidence is the least of its
      four carriers'. First try only the core with 0, 2, 5, 7 and 11 erasures.
      If no candidate passes and `r > 0`, undo whitening, divide each of the 90 core bytes
      by `Dᵢ` (§3.3) and keep the `r` available suffix bytes at their original scale.
      Decode RS(106, 68) with the missing `16 − r` suffix bytes always erased.
      Rank only observed bytes, using step 7 with `22 + r` parity bytes to choose
      additional erasures. Multiply the first 68 corrected bytes by their `Dᵢ`.
      Both passes require zero syndromes and the CRC for this sector and field
      header (§5.3). Diagnostic erasure and correction counts exclude unsent bytes.
   9. *Directional blur.* If the sector still fails, reuse the four final scores
      per carrier from step 9.7. Split the sector into four arcs by assigning a
      cell in band `b` and slot `s` to
      `floor((2s + (b mod 2)) · 8 / BAND_SLOTS[b]) mod 4`. For each arc, take
      the mean of each position's score over its carriers in transmission order,
      including the available suffix. Subtract those four means from each
      carrier's scores in that arc. Choose positions and leads again, breaking
      ties toward the lower position, and repack as in step 9.8. Keep the
      original neighbour fit and diagnostic observations. Retry the punctured
      RS(106, 68) code even when `r = 0`, with 0, `⌊(22+r)/4⌋`, then
      `⌊(22+r)/2⌋` additional erasures. Keep the same missing suffix,
      zero-syndrome and header-bound CRC requirements.
   10. *Light spill.* Only if step 9.9 fails, compensate for neighbours
       contributing more light than their templates predict. For each carrier
       and position let `I` and `F` be the step 9.7 scores before and after
       subtracting neighbours, using the same blur. Correlation is linear, so
       `I − F` is the modelled contribution. Repeat the arc centring and
       ranking of step 9.9 on `1.875 · F − 0.875 · I`. This uses the original
       samples and neighbour decisions. Sum the resulting carrier leads and
       their squares in transmission order to obtain `S` and `Q` over all
       `N = 4 · (90 + r)` carriers. Require `S > 0` and `4S² ≥ 3NQ` so a few
       strong responses cannot dominate the sector. Only then try the
       punctured code once, erasing the `16 − r` missing bytes and the
       `⌊(22+r)/4⌋` least confident observed bytes, even for `r = 0`.
       Apply the same syndrome and CRC checks as in step 9.8.
10. **Kana lanes.** The bands are read from a capture whose square decoded, under the `(tag, frame)` header its lanes name.
   A scan session reads each band once per shown frame: it remembers the last 12 `(tag, frame, band)` it tried and passes
   those bands over, and after a try that reads no kana lane it passes over the next captures that would try one, as for the
   turn lanes (step 9) but with its own count (at most 8). A session processes identity and field merges first.
   After verifying the payload CRC, skip any remaining band and turn work. Otherwise try the bands
   before the turns. A capture with no readable kana lane can try the turns immediately, subject to
   duplicate suppression and back-off.

   When a band succeeds, schedule turns using the following budget in milliseconds.

   * Let `S` be the time spent on location or tracking, lane intake, merging and bands.
     Estimate the turn cost `T` from the last turn read, initially `2·S`. Use a monotonic
     work clock or the corresponding simulated costs.
   * Use a zero interval before the first capture, after any non-increasing timestamp,
     or for a gap longer than 500 ms. Cap each other interval at 200 ms. A reset
     clears the history. Let `a, b, c` be the last three intervals, newest first.
   * Full searches use `B = 1000/30`. For a tracked capture, let `m = min(a,b,c)`,
     `spread = max(a,b,c) − m` and
     `B = max(1000/30, 0.90·min(a,b), min(180, 0.95·m − spread))`.
     Two 100 ms gaps give 90 ms. Three give 95 ms, with the observed variation
     deducted from that allowance. One slow interval alone never raises the budget.
   * Try turns if `S + T ≤ B`. When `B > 1000/30` and the previous capture made no turn
     attempt, also allow a read if `S + T ≤ 1.5·B` and `2·S + T ≤ 2·B`. This allows a
     slower camera to spread one turn read over two intervals while reserving the
     next capture's estimated base work. Otherwise defer turns to a later capture.
     The estimate can be wrong. Camera adapters should keep only the latest capture
     when busy. This scheduling rule changes neither lane checks nor acceptance.

   1. *Placing.* The square's pose, applied to points beyond the square, places every tile. A tile one of whose corners maps
      outside the image is not read.
   2. *Samples.* A tile is sampled at a grid of points, moved by the tile's shift: the pose maps the tile's centre `o` (its
      top-left corner plus 12.5 units on both axes, plus the shift) and the points one unit right of it and one unit below it,
      `o + u` and `o + v` in the image, and grid point `(a, b)`, measured from the tile's centre, is the bilinear luma at
      `(o + b·v) + a·u`. The fine grid has 12 × 12 points `a, b = (i + ½)·25/12 − 12.5`, the coarse grid 6 × 6 points
      `(i + ½)·25/6 − 12.5` (rows `b` outer, columns `a` inner). The samples are taken minus their mean; that mean is the
      tile's *level* and the sum of their squares its *energy*.

      **Paired read for narrow glyphs.** Before the pilot search, measure
      the projected width and height of the central 23-unit glyph box.
      Apply the decoded pose to `(512 ± 11.5, 512)` and `(512, 512 ± 11.5)`.
      If the sum of squared spans lies in `[50, 112.5]` (root mean square
      side 5–7.5 px), try the following once per requested band. This uses
      the observed scale, independent of sender width or camera settings.
      Return early only with two verified lanes. Otherwise discard this
      attempt and continue at step 3. Diagnostic tile observations always
      use the pilot fit.

      * Use the coarse grid with zero shift. Round each raw luma sample
        `v` to `floor(v + 0.5)` before any centring. If more than 33 glyph
        bytes have a missing tile, stop this attempt. Use each tile's sum
        of 36 samples as its level for the two-means polarity recovery in
        step 8, with the same erasures, allowed frames and CRC check.
      * Re-encode the verified polarity word. Include the last two light
        tiles and use the four neighbour bits from step 10. For each
        polarity separately, let `S` and `N` be the sum and count of all
        samples on visible data tiles of that polarity. Stop if either
        count is zero. Subtract `floor((S + N/2)/N)` from each sample of
        its group. A stroke's area affects the tile mean even when blur
        hides the edges. Centring across the group preserves that signal.
      * For each visible tile form a vector of the 36 centred integers in
        row order, the left, right, above and below bits and a trailing 1.
        Multiply it by the polarity's 41 × 16 signed integer matrix in
        `crates/iroha_petal/src/kana/weights.rs`. The 16 scores and their
        differences fit signed 32-bit integers. Choose the first maximum.
        For lead `d` over the runner-up use `d²/(d² + 65536)` with the
        square computed in double precision. Use the byte weights,
        erasure schedule and exact-frame check of step 9. Apply its
        uncertainty limit of 48 to every byte decode. For the first two
        scores, keep predictions through uncertainty 68. Above 48 they
        can still predict neighbouring strokes but skip byte decoding.
        Above 68 abandon this paired read.

      * If the first word does not verify and its predictions are available,
        reuse its first guesses for a second score. Freeze
        those guesses before erasure or correction. No further sampling is
        needed. Group visible data tiles by verified polarity and by column
        ranges 0–11, 12–23 and 24–34 in the current band. For the polarity's
        161 × 16 matrix `REFINED`, write `R[j]` for zero-based row `j`.
        Let `x` be the tile's 36 centred samples, `m` the four neighbour
        bits in the order above, and `g` the original guess.
      * Each tile contributes the vector
        `Σ x[p] R[105+p] + R[141+g] + Σ m[j] R[157+j]` to its group.
        Sum first, divide by the number of visible tiles in that group
        and truncate each entry toward zero. Empty groups contribute zero.
        The 36 tap sums can be projected once per group.
      * Compute the tile's new score vector with rows 0–40 in the same
        order as the first score. Add the group mean vector. For each
        adjacent visible data tile in direction `j` with first guess `h`,
        add `R[41+16j+h]` for light or subtract it for dark. Pilots, holes
        and clipped neighbours supply no guesses. The verified mask still
        includes pilots and clipped tiles. Apply the same maximum, lead,
        uncertainty, Reed–Solomon and CRC rules. A guess never verifies a lane.

      **Optical correction for uncertain glyphs.** If the second complete
      word has uncertainty at most 68 and does not verify, freeze
      its predictions and confidences. Use all visible data tiles to
      estimate how the observed strokes vary across this band. Keep each
      decision with confidence at least 0.9 (integer lead ≥ 768), including
      its original confidence. Rescore the other visible tiles once.
      Missing tiles remain missing. Use the same erasure counts and
      exact-frame check through uncertainty 48. Above 48 and through 52
      skip the byte trials but retain the scores for the binary solve.
      Above 52 stop this paired read. The pilot search remains available
      on failure.

      * Sum the four centred samples in each disjoint 2 × 2 block to get
        nine values `z` in row order. For prediction `g` and mask `m`, the
        residual vector is `E = 8z − P[g] − Σ m[j] P[16+j]`, where `P` is
        the polarity's 20 × 9 table `PROFILES`. This uses 1/32 luma units.
      * For each polarity and each of the nine components, use coordinates
        `u = column − 17`, `v = 2·row − 9`. With `n` visible tiles estimate
        each slope independently. For `a` equal to `u` or `v`, compute
        `bₐ = 16(n Σ(aE) − Σa ΣE) / (n Σ(a²) − (Σa)²)`, taking zero on a
        flat axis. Set `b₀ = (16 ΣE − bᵤ Σu − bᵥ Σv) / n`. Use signed 64-bit
        intermediates and truncate each division toward zero.
      * Evaluate `r = (b₀ + u bᵤ + v bᵥ) / 16` at the tile, rounding to
        nearest with ties toward positive infinity from here on. Clamp
        each component to [−512, 512]. With `t = Σr`, compute six factors
        in order from the 3 × 3 grid and band pedestals `D` (dark), `L`
        (light). Use `t/72`, (bottom row sum − top row sum)/36, (right
        column sum − left column sum)/24, `(9r[4] − t)/72`, `2(L − D − 50)`
        and either `(D − 133)/2` for dark or `(L − 182)/2` for light.
        Round each and clamp to [−32, 32].
      * Multiply the following vector by the tile polarity's 204 × 16
        `OPTICAL` table. Rows 0–35 take the original centred samples,
        36–44 take `r`, and 45–80 take each adjacent tile's own nine
        `z` values in mask order (zero for missing data). Rows 81–134
        take `z[p] · factor[k] / 32`, rounded, with `p` outer and `k`
        inner. Rows 135–138 take the mask bits. Rows 139–202 take the
        four signed one-hot neighbour predictions as in the second score,
        now using its frozen guesses. Row 203 supplies the intercept.

      **Resolve ambiguous glyphs with parity.** Only if the optical word
      has uncertainty at most 52 and no byte trial verified it, compute
      the remaining optical score rows using the same frozen predictions.
      This last step uses no additional image samples. A missing tile has
      16 zero scores. Use the first maximum in each row as the hard glyph.

      1. For each alternative glyph, take its score gap `d` from the maximum.
         Keep only raw gaps below 6144. The third ranking uses the key
         under **Spatial correction**. For the other rankings use
         `min(6143, floor((d × scale + 32) / 64))`. The default scale is
         64. Apply the first matching rule below on visible tiles.

         * On the first ranking, when the best optical score exceeds the
           runner-up by 1–1023, use 61 on a verified light tile and 67 on
           a verified dark tile. For close scores the same gap is weaker
           evidence on a light tile.
         * On the fourth ranking, use 40 when all four neighbours match
           the centre polarity, the maximum score after spill correction
           is below 4096 and at least 12 of 16 scores are strictly positive.
           This gives more weight to alternatives when the response is
           weak and there is little local contrast.
         * Otherwise on the fourth ranking, use 48 if the left and right
           neighbours are both light (`mask & 3 == 3`), the maximum score
           is below 6144, the gap to the runner-up is 1024–1535 and the
           second and third scores differ by less than 32. Blurred strokes
           between two light tiles can leave several plausible readings
           behind the winner. Count scores strictly above `runner − 32`,
           including the winner, and stop at three. A larger winning margin
           keeps the original key even when the alternatives tie.

         These keys preserve zero gaps and leave the hard glyph and
         solution costs unchanged. Missing tiles retain their zero keys.
         Sort by increasing key, then data tile index, then alternative glyph
         index. The candidate change is the XOR of the two glyph indices,
         shifted into the tile's nibble. Within each tile skip changes
         already in the binary span of cheaper changes
         (including earlier ties). A missing tile contributes four independent
         bits. Stop at 742 changes or when the list ends.
      2. Unwhiten the hard word. For byte position `i` and byte change `d`,
         form a 256-bit column from the first 32 syndrome bytes
         `d · α^((148−i)j)`, for `j = 0…31` in the field of §3.2. The target
         is the XOR of these columns for the unwhitened bytes. XORing any
         selection of changes into the word adds their columns to the
         target, so the desired selection must sum to the target.
      3. Use binary Gaussian elimination on the first 230 columns (or all
         if fewer). Stop on a dependent pivot. Reduce the target by the
         same basis. A full basis leaves 26 residual bits. If the residual
         is zero, take this one solution to step 6. Otherwise reduce up to
         512 extra columns in order, numbering them from zero. At column
         `j`, try its residual alone, then its XOR with each earlier extra
         residual in increasing order. Take the first match to step 6.
         Indexing by residual covers 512 singles and 130,816 pairs in at
         most 512 lookups.
      4. Only when step 3 has no solution, consider a list of at most 32
         exact matches across steps 4 and 5, in the order given. First try
         triples `i < j < k` of extra columns. For each `j` from 1 through
         319 or the last available index, whichever is smaller, visit `i`
         from 0 through `j−1`. Look up the target residual XOR the residuals
         of `i` and `j`, visiting **all** matching `k > j` in increasing
         order within the budget. The third index can reach 511.
      5. Use the remaining slots for quadruples `i < j < k < l` with
         `k < 384`. Indices start at zero and `l` can reach 511. Each
         ranking distributes its pair budget differently. The spatial
         ranking keeps a separate window for two changes that both
         appear farther down the list. The other two corrected rankings
         widen the first index for small `j` while retaining pairs with
         one early change for larger `j`.

         | Ranking | Allowed pairs, also requiring `i < j` | Maximum pairs |
         | --- | --- | ---: |
         | Optical | `i < 96` for `j < 192` | 13,776 |
         | Recalibrated | `i < 128` for `j < 160`, then `i < 48` for `160 ≤ j < 192` | 13,760 |
         | Spatial | `i < 104` for `j < 160`, `i < 16` for `160 ≤ j < 192`, or `192 ≤ i < j < 256` | 13,708 |
         | Light spill | `i < 128` for `j < 152`, `i < 80` for `152 ≤ j < 176`, or `i < 40` for `176 ≤ j < 192` | 13,760 |

         Visit `k` in increasing order from 2. Before each step, add
         the eligible pairs with `j = k−1` to an index of the XOR of
         their residuals, in increasing `i` order. Visit `l > k` in
         increasing order. Look up the target
         residual XOR the residuals of `k` and `l`. Visit matching pairs
         in decreasing `j`, then decreasing `i` order. This requires at
         most 13,776 stored pairs and 121,667 suffix lookups. Compare all
         residual bits on a hit. A shared traversal of steps 4 and 5 must
         preserve triple priority and the single 32-match budget.
      6. For each solution in order, reconstruct its glyphs `c[i]`. Compute
         the cost `Σ (max(s[i]) − s[i,c[i]])` using that ranking's rows
         and the final glyphs after all XORs. A cost below 65,536 selects
         the word immediately. Otherwise keep the **first** costly word
         and its hard word in reserve across rankings. Continue through
         the list until selection or exhaustion. If still undecided, try
         the next ranking. A dependent pivot stops the search. When no
         low-cost word was selected, take the reserved word, if any.
      7. Use at most four rankings. Apply steps 1–6 first to the optical
         scores. For the second ranking select the 17 × 16 `RECALIBRATED`
         matrix `W` for the tile's verified polarity. Use the full original
         row `s` to compute each score
         `s′[g] = W[16,g] + floor((128 + Σ s[k] W[k,g]) / 256)`.
         The third ranking uses the spatial correction below on `s′`.
         The fourth corrects for residual light spill using the third
         ranking's scores. All four use the same limits. Missing rows
         stay zero and contribute no statistics. None of these steps
         samples the image again.
      8. Verify **one** selected word. Require all 33 syndrome bytes to be
         zero without further correction, then check the CRC-32C against
         the verified polarity tag, exact counter and glyph lane. Neither
         the final root nor the CRC participates in selection. A failed
         check ends this attempt. Report zero byte erasures and count
         distinct changed bytes relative to the selected ranking's hard
         word. The pilot search remains available.

      **Spatial correction.** A stroke can look weaker near one end of
      the band than at its centre. Estimate the variation separately for
      each polarity using the visible tiles in this band. Use signed
      64-bit intermediates, truncating division toward zero unless a floor
      is specified. Write `Q(t) = floor((t + 128)/256)`.

      * At each tile let `g` be the first maximum of `s′`. Subtract row
        `g` of the polarity's 16 × 16 `EXPECTED` table from `s′` and clamp
        each component to [−32768, 32767]. Also record the gap between
        the two highest scores, capped at 2048. A tied maximum has gap zero.
      * For each residual component `e` and each axis
        `a ∈ {u, v, uv, u², v²}` with `u = column − 17`, `v = 2·row − 9`,
        compute `bₐ = 256(n Σ(ae) − Σa Σe) / (n Σ(a²) − (Σa)²)`.
        Use zero for a constant axis. For `n > 0`, set
        `b₀ = (256 Σe − Σₐ (bₐ Σa)) / n`. Compute slopes `dᵤ, dᵥ` for
        the gap by the same rule on the two linear axes only.
      * At each tile compute `h = (nu − Σu)dᵤ + (nv − Σv)dᵥ`.
        Clamp `256 + h / max(1, Σgap)` to [128, 384] to get gain `G`.
        Use `L = G` for dark tiles and `L = (9G + 4)/8` for light tiles.
        For each score, clamp `Q(b₀ + Σₐ a bₐ)` to [−32768, 32767]
        to obtain its bias `B`. The corrected score is `Q((s′ − B)L)`.

      On the third ranking only, account for other plausible readings
      that differ by the same XOR. For the corrected score row `s`, let
      `b` be the first maximum and `j` an eligible alternative. A zero
      gap keeps key zero, including on a missing tile. For a positive
      gap `d = s[b] − s[j]` use the following rule.

      * For each `k` other than `b` and `j`, let `m = b XOR j XOR k`.
        The change from `b` to `j` also takes `k` to `m`. Consider the
        pair only when `s[k] ≥ s[j] ≥ s[m]`.
      * Let `H(x) = max(0, 320 − x)`. Compute
        `H(s[j] − s[m]) − H(s[b] − s[k])`. A close alternative to
        `j` promotes the change and a close alternative to `b` delays it.
        Keep the signed value `a` of greatest absolute magnitude, breaking
        ties by smallest `k`. Use zero if there is no such pair.
      * The key is `clamp(d − trunc(a/4), 1, 6143)`. Taking one pair
        bounds the adjustment to 80 and avoids counting correlated
        readings repeatedly. Keep the original corrected scores for the
        hard glyph, the cost in step 6 and the fourth ranking.

      **Residual light spill.** At heavy blur, the score error can depend
      on which neighbours are lit and whether they agree with the centre
      tile. Estimate this effect from visible data tiles in the same band,
      pooling both polarities. All operations below are componentwise
      over 16 scores and fit in signed 32-bit integers.

      * For each visible tile take the first maximum `g` of its spatially
        corrected scores `S`. Subtract row `g` of its polarity's `EXPECTED`
        table from `S`. Clamp the resulting errors to [−3072, 3072].
      * Use the four verified mask bits in left, right, up, down order.
        The next four bits indicate agreement between each of those bits
        and the centre tile's polarity. Use the existing mask even at the
        band edges and next to pilots or clipped tiles.
      * Compute the global mean `M` of the errors and two means for each
        of the eight bits, grouping by its value. A mean of `n` tiles is
        `trunc(256 Σerror / n)` toward zero. Empty groups are unused.
        The largest numerator is `298 × 3072 × 256` in magnitude.
      * For each tile, select the eight means matching its bits. Let
        `A` be the sum of its four neighbour means less `4M` and `B` the
        sum of its four agreement means less `4M`. The new score is
        `S − floor((3A + 6B + 512) / 1024)`. Tiles with the same polarity
        and mask share a correction, so the reader needs at most 32
        distinct corrections per band.

      The matrices implement regularized linear discriminant analysis.
      The offline fit estimates 16 glyph means and four additive neighbour
      profiles jointly per polarity. It adds 1/32 of the average residual
      variance to the covariance diagonal. For glyph mean `m` and regularized
      covariance `C`, the 36 coefficients are `w = C⁻¹m`. Subtract each
      lit neighbour's profile dotted with `w` and add `−dot(m,w)/2`.
      Remove the common offset across each row and round to units of 1/256.
      The first fit uses 192 independent simulated captures at widths 295, 320
      and 384 px, with separate payload, pose and noise sequences from §8.
      The second fit uses 360 additional captures at those widths with a
      mixture of the modern and older optics. It joins the 36 samples to
      twice the mean residual in the group after subtracting the expected
      profiles of the first guesses and their neighbour masks. The four
      adjacent guesses enter the regression as signed one-hot vectors.
      Folding the profile subtraction into the coefficients gives rows
      105–160. On the same 360 captures the optical fit uses the second
      score's predictions. The ridge penalty uses residuals divided by 8
      and adjacent sums divided by 4. The fit reverses this scaling before
      quantization.

      For recalibration, use the bands from those 360 captures whose
      mixed optical word has uncertainty above 28. This is a training
      criterion only. Fit a separate 16-class discriminant per polarity
      on the complete optical score vectors divided by 256, without
      additional neighbour inputs. The ridge is 1/128 of the mean
      within-class variance. Centre and quantize the 16 coefficient rows
      and the intercept as above. On the same selected samples, apply the
      quantized recalibration and average the 16 resulting scores by true
      glyph and polarity. Round each mean to the nearest integer, breaking
      ties toward positive infinity, to obtain `EXPECTED`. The receiver
      indexes this table by its own prediction. The generator checks the
      signed 32-bit bounds on dot products, packed intercepts and score
      differences. All six readers use the same tables.

   3. *Templates.* For every blur, two coverage rasters of a tile: points `−4 + a/2` units (`a = 0 … 66`) on both axes, each
      the share of its 4 × 4 sub-points `(m − 1.5)/8` units around it that lie inside the rounded tile (the *inside*) or on the
      glyph's strokes (the glyph's *ink*), blurred by a Gaussian of `σ` (taps every ½ unit out to `⌈3σ / ½⌉`, weights
      `exp(−d² / (2σ²))` normalised by their sum, points outside counting as zero; rows first), sampled bilinearly at the
      fine grid points and mean-centred. A dark tile's template is the ink, a light tile's is the inside less the ink, point
      by point; each also has a unit-length copy (divided by its length, at least 10⁻¹²). The blurs are
      `σ = 1.0, 1.6, 2.4, 3.4, 4.8` units. The *coarse templates* are the same under `σ = 3.4` at the coarse grid points,
      unit length. Probes of both are in the fixture.
   4. *Pilots.* The *correlation* of samples `x` with a unit template `t` is `Σ x·t / √energy` (0 when the energy is at most
      10⁻⁹). Every pilot in view is searched on the coarse grid under its coarse template at the shifts `(2·dx, 2·dy)` units
      within its reach: 4 units plus 10 for every 290 units its centre lies beyond the square's edge (above `y = 0` or below
      `y = 1024`), at most 12 more, for the lens distortion the pose extends beyond the square. Shifts run `dy` outer and `dx`
      inner, both ascending, and a later shift wins only with a larger correlation; a pilot is kept when its best is at least
      0.35, and with fewer than two kept the band is not read. On the fine grid, the band's blur is the one under which the
      kept pilots, each at the best of its shift and the eight shifts one unit around it, correlate best in sum (ties to the
      sharper). Each kept pilot is then refined under that blur from its coarse shift to the best of the eight shifts around
      it at steps of 1, ½ and ¼ unit in turn; a pilot whose final correlation is below 0.5 is dropped, and with fewer than two
      left the band is not read.
   5. *Shift field.* The band's shift at a tile centre `(X, Y)` is, per axis, `a₀ + a₁·x + a₂·y` with `x = (X − 512)/512` and
      `y = (Y − ȳ)/145` around the pilots' mean `ȳ`, fitted to the pilots' shifts by least squares (normal equations,
      Gauss–Jordan elimination with partial pivoting); with fewer than three pilots, or a pivot below 10⁻⁹, it is the pilots'
      mean shift.
   6. *Polarity.* A tile's level is the mean of its samples. The light pilots' levels and the dark pilots' levels are each
      fitted by a least-squares line in `x` (a constant when they share one `x`; a band without a light or without a dark
      pilot is not read). The threshold at a tile is the midpoint of the two lines there and half their difference is the
      half-contrast; a tile where the half-contrast is at most one grey level is not read. A tile is light when its level
      exceeds the threshold, with `|level − threshold| / half-contrast` as its confidence.
   7. *Glyphs.* Under the band's blur, with `A = Σ x·inside` and `B = Σ x·ink` over the fine samples `x` and the mean-centred
      templates, a glyph's light-tile correlation is `(A − B) / |inside − ink| / √energy` and its dark-tile correlation
      `B / |ink| / √energy` (both 0 when the energy is at most 10⁻⁹). A tile's glyph is the one whose better polarity
      correlates best (ties to the lower symbol), with that correlation minus the next glyph's as its confidence.
   8. *Codewords.* The polarity bits and glyph nibbles form the lanes' words (§3.1); a byte's confidence is the least of its
      tiles'. An unread tile contributes zero bits and zero confidence. Try the least confident
      bytes as erasures in the order 0, 2, 4, 5, 8, 13 for polarity and 0, 4, 8, 11, 16 for glyphs.
      Each candidate needs zero syndromes and a matching check (§5.3). Test the square's frame,
      then its successor, then its predecessor, with counter wrap.
      If polarity fails, fit the two-means threshold of step 5 to the raw
      levels of the visible polarity tiles in data order, excluding missing
      tiles and the two fixed light tiles. Skip this retry if none are visible.
      A level above this threshold is light. Use the absolute distance from
      the threshold as confidence, with the same byte minimum and missing-tile
      rules. Retry polarity with 0, 7 and 13 erasures and the same frame checks.
   9. *Soft decisions.* Only if the glyph lane failed and the polarity lane passed, re-encode
      the polarity data including parity and whitening. This selects the correct light or dark
      correlations from step 7 for each tile. The final two tiles are always light.
      Given the sixteen selected scores `s₀ … s₁₅`, choose the first symbol with maximum
      score `b` and compute the reliability weight in symbol order using the following expression.

      ```text
      p = 1 / Σ_g exp((s_g − b) · 8 / (1.01 − b))
      ```

      A missing tile has glyph zero and weight zero. Form the word again using these
      glyphs. Give each byte the product of its two weights. Stop if the sum of
      `1 − weight` over bytes in order exceeds 48. Otherwise retry with 7, 15, 23 and 29
      erasures in ascending weight order, breaking ties by byte position. Require zero
      syndromes and a CRC matching the **exact frame of the verified polarity lane**.
      The scores are reused from the same image. No additional camera capture is required.
   10. *Final glyph sampling pass.* If both glyph reads failed and polarity verified,
       count bytes with either tile missing. Skip the retry when this exceeds
       33 or the mean original glyph lead over present tiles is below the
       threshold for the fitted blur. Sample at half the fitted shift from
       step 5, since light from adjacent tiles can bias the pilot positions.
       Use the verified polarity of each tile and the original blur index.

       For σ below 4.8 design units the minimum lead is 0.06. Sample rows
       and columns 2 through 9 of the 12 × 12 grid, indexing from zero.
       Crop the 16 templates to the same 64 positions, subtract each cropped
       mean and normalize to unit length. Centre the samples and correlate
       as in step 7, including the zero-energy rule. Use the step 9 weights.

       At σ 4.8 use the 6 × 6 grid across the entire tile. Let `L` be the
       mean original lead. Skip this pass for `L < 11/256`. Use these rules
       in order, stopping at the first verified word.

       | Mean lead | Scoring order |
       | --- | --- |
       | `11/256 ≤ L < 3/64` | Neighbour correction only |
       | `3/64 ≤ L < 1/16` | Edge suppression, then neighbour correction on failure |
       | `L ≥ 1/16` | Edge suppression only |

       **Edge suppression.** Neighbours can brighten one edge or both opposing
       edges. Model the contribution from each edge as proportional to
       `4^(−distance)` in grid steps. The following two orthogonal vectors
       are the centred sum and difference of opposite profiles, scaled to
       integers. They have zero mean, so the four row and column projections
       are mutually orthogonal.

       ```text
       even = [38, −13, −25, −25, −13, 38]
       odd  = [341, 84, 16, −16, −84, −341]
       ```

       For each glyph, average disjoint 2 × 2 blocks of the 12 × 12 template
       at the fitted blur. Subtract the mean of these 36 values to obtain
       `t`. Start with `v = t` and retain 1/16 of each edge component. For
       each vector `u` above in order, sum over all 36 positions in row order.

       ```text
       dx = Σ t[y,x] · u[x]
       dy = Σ t[y,x] · u[y]
       scale = (15/16) / (6 · dot(u,u))
       v[y,x] -= (dx · u[x] + dy · u[y]) · scale
       ```

       Store `v / sqrt(dot(v,t))` once. Score each glyph by the dot product
       of these weights and the mean-centred samples. Choose the first maximum.
       For sample energy `E` and lead `d` over the runner-up, use the weight
       `d² / (d² + E/4096)`. A normalized lead of 1/64 gives half confidence.
       For `E ≤ 1e−9`, return glyph zero with zero weight.

       **Neighbour correction.** Reuse the same centred samples and energy.
       If the first scoring rule stopped early, sample the remaining visible
       tiles as needed. Start from the 2 × 2 block averages above. Smooth
       horizontally and then vertically with `[1, 3, 1] / 5`, extending the
       nearest value at each end, before subtracting the mean. Apply the
       same projection and normalization with these axes for `3^(−distance)`
       and replace the numerator `15/16` in `scale` with `3/4`.

       ```text
       even = [23, −7, −16, −16, −7, 23]
       odd  = [121, 39, 9, −9, −39, −121]
       ```

       On the physical lattice let `l, r, a, b` be 1 for a light tile to
       the left, right, above or below the current tile, respectively.
       Set them to 0 for dark or absent neighbours. Use the fixed pilot
       signs and re-encoded polarity bits even for clipped tiles. The last
       two data tiles are light. For each glyph with normalized weights
       `w`, subtract the predicted contribution to the raw score. The
       amplitude `A` is 12 luma levels for a light centre and 18 for dark.

       ```text
       spill[y,x] = l/3^x + r/3^(5−x) + a/3^y + b/3^(5−y)
       bias = Σ spill[y,x] · A · w[y,x]
       score = dot(samples,w) − bias
       ```

       Precompute the biases for all 16 patterns and each centre polarity.
       Choose the first maximum. Use `d² / (d² + E/16384)` for the corrected
       lead with the same zero-energy rule. Tied scores have zero weight.

       For each score set, repeat the byte weighting, uncertainty limit, erasure
       schedule and exact-frame checks of step 9. Diagnostics retain the first
       tile decisions. Kotlin can reject a full-grid trial early using
       `max(0, 1 + x/64)^64 ≤ exp(x)` in the step 9 denominator. This gives
       an upper bound on confidence. It only skips a trial if the resulting
       lower bound on uncertainty exceeds 48 by more than 1e−8. The bound
       never contributes to ranking bytes or accepting a word.

**Tracking.** A scan session that decoded a frame reads the next ones by following that pose instead of searching the
whole image, as long as the pose is at most 500 ms old. Each corner finder is re-found from where the previous pose puts it:
an intensity-weighted centroid over a disc of twice the finder's expected diameter (nothing else bright is that close to a
corner finder), then centroids over the finder's own disc, at most five, until the centre moves less than ¼ px; a finder
with less than 20 levels of contrast in its disc, or ending more than 0.75 diameters from where it was expected, is lost.
The mean movement of the corners that were followed predicts the others. A corner inferred in the previous frame is seen
again only when its blossom is re-found within ¼ diameter of that prediction (a bright thumb beside it must not count).
With one corner missing, it is placed at the prediction and refined against the rings as in step 2; with two missing, or
when no lane decodes, the frame goes through the full search. The orientation is kept; the distortion search of step 6 starts
from the previous frame's distortion.

The constants above are what the ports use; they may be tuned together with the fixtures. Decoding is not bit-reproducible
across platforms (it uses the platform's `sin`, `cos`, `exp` and `atan2`): conformance means the golden captures decode to the
recorded lanes, never that two platforms produce identical floating-point intermediates. The turn and kana readers' templates
are in the fixture as probes (§10) so that a port can check its tables.

## 8. Qualification

**Format 6 regression checks.** The 12,182-byte transfer test exercises each sector alone,
loses 16 consecutive frames, and duplicates each surviving capture. It also tests a receiver
seeing only odd frames, and the three-sector case with the rings but without turns or kana.
Each case must deliver the exact bytes in one recovery loop. The single-sector test
also discards the whole opening before losing the 16-card burst.

The timing test sweeps 100 starting phases at 6, 8, 10, 12, 15, 20, 24 and 30 fps.
For a 33 ms exposure and 20 ms rolling readout, each tested phase gives at least
two captures entirely within individual cards during the first two seconds of
each pass. A separate full-size replay at 65,536 bytes recovered from each sector
alone after losing the 208 opening cards and cards 40–55 of the 1,040-card
recovery pass.

**Coding checks.** For each extension length from 0 to 16 bytes and each sector,
the turn tests recover at the error bound `⌊(22 + r)/2⌋` and reject a different frame.
With 10 extra bytes the tests also recover 14 unknown errors and four known erasures.
The core is independently decodable even when the extra positions are damaged.

The recovery test renders a 900-byte stream at 768 px with 2× supersampling.
The table records the earlier comparison of receiver corrections, before
the bounded list search. It uses eight conditions with 120 poses each. These include upright worst 480p, 480p with
blur 1.2 and 1.4 px, 720p with blur 2.2 and 2.6 px, upright legacy 720p with
blur 1.8 and 1.3 px, and legacy 720p at arbitrary rotation. Both readers use
the extended turn encoder and soft glyph decisions. The revised reader adds
the field, turn and polarity corrections in §7 and the blur-dependent glyph retry.

| Lane | Trials 120–239 before | Revised | Trials 240–359 before | Revised |
| --- | ---: | ---: | ---: | ---: |
| Field | 3,745 | 3,822 | 3,740 | 3,813 |
| Turn | 808 | 916 | 762 | 881 |
| Polarity | 1,748 | 1,807 | 1,756 | 1,816 |
| Glyph | 995 | 1,483 | 1,008 | 1,479 |

The additional reads matched the displayed bytes. Across both sets the
neighbour correction kept all 2,928 glyph bands verified with edge suppression
and added 28. The paired read added six more. Trials 240–359 were held out
for validation. The worst 480p setting still yielded no turns or glyphs.

Step 9.10 alone added 150 turn lanes, raising the two
sets from 846 to 916 and from 801 to 881. On the 240 legacy 720p captures
at arbitrary rotation, the reader recovered 820 of 960 turn lanes, up
from 708. Trial 229 at 150.5° now reads all four, including sector 1.
The following release test checks the revised counts and decoded bytes.

```sh
cargo test --release -p iroha_petal --example qualify recovery_matrix -- --ignored --nocapture
```

**Katakana resolution.** Each glyph occupies a box of side `23W/1024`, with
stroke width `6.5/32` of that side, for a front-facing square of width `W`.
The 12 × 12 sampling grid interpolates the captured pixels. A nominal 8.4 px
box leaves about 1.7 camera pixels across a stroke. The reader chooses among
16 fixed shapes. A verified glyph lane contributes 112 bytes of repair
atoms. The light/dark lane can contribute another 16 bytes independently.
The qualification tool compares the frame header and all 116 decoded
glyph bytes, including the check, with the displayed data.

In this simulation, 60 upright poses per setting gave 120 glyph bands,
including clipped bands and failed reads. The profiles use noise 5 and up
to 12° tilt. The fill target specifies square width relative to the short
side before fitting the corners. The box sizes are averages at the
square centre. Projected sizes vary across the card. Each column uses the
same 768 px source and images. The last column includes the paired read
and its binary solve before the pilot fit and retains all subsequent
attempts on failure.

| Simulated capture | Glyph box | Blur σ | Interior only | Edge suppression | Neighbour correction | With paired read |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 480p, 60% fill | 6.4 px | 1.2 px | 88 | 115 | 115 | 120 |
| 480p, 60% fill | 6.4 px | 1.6 px | 0 | 24 | 47 | 120 |
| 480p, 80% fill | 8.4 px | 1.2 px | 103 | 103 | 103 | 103 |
| 480p, 80% fill | 8.4 px | 1.6 px | 62 | 93 | 95 | 95 |

Run `cargo run --release -p iroha_petal --example qualify -- 60 upright`
to reproduce the current rates. `K%` counts glyph lanes and `P%` counts
polarity lanes. Each has two opportunities per capture. `kana%` combines
all four. In the worst 480p preset, polarity passed on 112 of 120 bands
while no glyph band verified. A completed transfer alone cannot establish
glyph readability.

The release test checks the polarity and glyph counts for each row separately
at sender widths of 768 and 320 px.

```sh
cargo test --release -p iroha_petal --example qualify glyph_recovery_at_480p -- --ignored
```

For the same four profiles with new poses at 768 px (trials 1600–1719),
the paired read raised verified glyph bands from 728 to 902 out of 960.
At 60% fill with σ 1.6, the count rose from 69 to 240 out of 240. For
another 150 poses under that blur (trials 13000–13149), the count rose
from 98 to 300 out of 300 at 768 px and from 8 to 217 at 480 px. Both
sender widths gave 300 verified polarity bands. The revised pair
windows left every lane unchanged at both widths.

The Kotlin reader centres samples while accumulating the first template
product. It scores pairs of visible tiles against the same ink weights,
retaining each sum's original order. Before the binary solve was added,
an Android 14 ARM64 emulator replayed
the 180 heavy 60% captures from the 768 px sender ten times, alternating
reader order. The median paired CPU ratio per frame was 0.938. The pooled
95th percentile fell from 6.52 to 5.94 ms across 1,792 timed pairs after
excluding eight zero-duration measurements. Each call used a persistent
`PetalKanaReader` with a decoded square and both bands enabled. Input
loading, square detection, rendering and camera latency were outside
the timing. Physical cameras, displays and older devices still need
qualification.

A binary (1192, 928) LDPC prototype with an interleaver and a glyph mapping
trained on likely confusions helped with blur. It lost six previously readable
glyph lanes on torn images. For a contiguous 16-byte inversion at each of 134
offsets, it recovered none at 12 or 32 iterations. RS(149, 116) recovered
all 134. The selected mapping keeps each glyph within a single nibble.
Changing the labels of visually similar glyphs can reduce bit errors without
reducing the number of erroneous bytes that Reed–Solomon must repair.

**Sender resolution.** The display must preserve strokes before the camera
can sample them. Give the full card as many physical pixels as fit. Enlarging
a low-resolution bitmap cannot restore lost strokes. To vary the reference
renderer independently of camera resolution, run

```sh
cargo run --release -p iroha_petal --example qualify -- 60 '480p upright fill 0.6' --sender-width 320
```

The first line reports sender pixels. The table's `px/glyph` reports camera
pixels. The default sender width is 768 px with 2× supersampling.

At 320 px the following counts compare a fixed pair window
(`i < 96`, `j < 192` on every ranking) with the windows in §7.
Both use the §6 renderer, the same captures, fixed coefficients,
230 pivots and a limit of 32 exact matches per ranking.

| Simulated capture | Blur σ | Trials 0–59, out of 120 | Trials 1600–1689, out of 180 |
| --- | ---: | ---: | ---: |
| 480p, 60% fill | 1.2 px | 120 → 120 | 180 → 180 |
| 480p, 60% fill | 1.6 px | 120 → 120 | 180 → 180 |
| 480p, 80% fill | 1.2 px | 103 → 103 | 165 → 165 |
| 480p, 80% fill | 1.6 px | 90 → 90 | 155 → 155 |

The ignored `narrow_glyphs_with_older_camera_optics` test uses a separate
15,411-byte stream at 60% fill, 640 × 480, σ 1.6 and up to 12° tilt.
The test covers the first two profiles below. Two further stress runs
used the same poses. The last column reports a separate set of poses.

| Optics | Trials 6100–6199, out of 200 | Trials 9400–9519, out of 240 |
| --- | ---: | ---: |
| Standard, noise 5 | 200 → 200 | 240 → 240 |
| Older sensor, barrel distortion, bloom, sharpening and noise 6 | 199 → 199 | 233 → 233 |
| Noise 6, lens −0.04, bloom 0.06, gradient 0.12, sharpening 0.2 | 200 → 200 | 238 → 238 |
| Motion 1.8 px, exposure 0.72–1.28, ambient 0.01–0.08 | 136 → 136 | 178 → 178 |

All six readers agreed on the 1,120 lane masks from trials 0–59 at
320 px and both columns of the stress table. All 4,262 accepted lanes
matched the transmitted headers and payloads. No prior success was lost.

Two further replays varied blur on the older optics at 60% fill,
holding the poses fixed across settings. The first used trials
20132–20211 and 8,192 bytes from xorshift32 with seed 5916729. The
second used trials 28500–28659 and 12,182 bytes with seed 2718281.
Every previously verified lane survived.

| Blur σ | Glyph bands / 160 | Glyph bands / 320 |
| --- | ---: | ---: |
| 1.5 px | 118 → 118 | 230 → 230 |
| 1.6 px | 150 → 150 | 316 → 317 |
| 1.7 px | 136 → 136 | 270 → 270 |
| 1.8 px | 102 → 102 | 210 → 210 |

Six independent streams used the older optics at σ 1.6 and 60% fill.
Each contributed 256 poses. The release test
`narrow_sender_keeps_both_glyph_bands_under_heavy_blur` checks the second
stream. The test `narrow_sender_preserves_each_verified_band_on_fresh_poses`
checks each verified band of the last four streams on its original pose.

| Trials | Payload bytes | Seed | Glyphs / 512 | Both glyphs / 256 | Polarities / 512 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 36000–36255 | 9,371 | 31415926 | 501 → 501 | 245 → 245 | 511 → 511 |
| 40500–40755 | 6,403 | 20261216 | 497 → 497 | 241 → 241 | 512 → 512 |
| 48300–48555 | 10,937 | 16180339 | 503 → 503 | 247 → 247 | 512 → 512 |
| 51900–52155 | 12,233 | 14142135 | 497 → 498 | 242 → 243 | 512 → 512 |
| 58700–58955 | 9,349 | 17320508 | 497 → 498 | 241 → 242 | 512 → 512 |
| 82500–82755 | 8,701 | 24494897 | 504 → 504 | 249 → 249 | 512 → 512 |

A separate replay varied fill from 58% to 62% and blur σ from
1.55 to 1.75 px on 512 older-optics poses. Trials 63200–63711 used
11,807 bytes with seed 22360679, drawing fill and then blur uniformly
after the gradient angle, before fitting the pose. Verified glyphs rose
from 924 to 925 of 1,024 and polarities stayed at 1,012 of 1,024.
Trial 63246 gained the lower glyph band at 61.29% fill and σ 1.70. The test
`narrow_sender_recovers_both_bands_with_variable_fill_and_blur` checks
both pairs on that capture and on trials 63301 and 63416.

The shared 640 × 480 luma planes in `fixtures/petal` exercise the
narrow reader. In `narrow_320_480p.y`, trial 1 shows frame 41881. In
`narrow_320_legacy.y`, trial 6182 of the separate stream shows frame
36937. Both glyph words require the second score there. After dimming
each unsigned sample to `floor(9v/10)`, the upper glyph word also needs
the optical correction. At `floor(4v/5)` the binary solve changes 23
and 19 bytes in the upper and lower glyph words. At `14·floor(v/14)`
it changes 19 and 23. With steps of 16 and 18 instead of 14 it changes
20 and 25, then 19 and 27. Step 16 needs changes beyond the first 160
extra columns in both bands. Step 18 needs two extra columns in the
lower band. Quantizing at step 18 and then multiplying by 95/100 with
truncation changes 22 and 30 bytes. The lower band needs four extra
columns on the first ranking. Step 9 at 81% brightness requires recalibration
(23 and 30 changes). Step 10 at 79% needs four extra columns in both
bands (26 and 27 changes).
With spatial correction, step 19 at full brightness gives 43 and 34
changes. Step 15 at 79% gives 38 and 39. Step 19 at 95% gives 41 and
32. At step 18 and 90% the neighbour correction restores the lower band
(23 and 26 changes). At step 19 and 98% or 91% the lower band needs
the fourteenth or fifth match of the spatial ranking, respectively
(44 and 32 changes, then 44 and 30). At step 17 and 78% the paired
ranking recovers the lower band on its second match (30 and 33 changes).
Each reader checks all four words. The Rust qualification tests recreate
these two planes from the reference sender and simulator.

`narrow_320_android.y` uses the Android bitmap for frame 15447 of the
900-byte stream and older-optics trial 8084 below. All four words verify
with 0, 20, 2 and 41 corrected bytes in P0, K0, P1 and K1 and no erasures.
The lower glyph band needs the near-tied alternatives on the fourth ranking.

`narrow_320_spatial.y` uses the same Android renderer and stream,
frame 44150 and trial 2058. The upper glyph band requires changes
204, 252, 296 and 447 after the 230 pivots on the spatial ranking.
The four words have 0, 34, 0 and 16 corrected bytes respectively.
Only K1 uses erasures (seven).

A Rust and Kotlin sweep of `narrow_320_legacy.y` covered 500 variants.
For steps 1–19 it rounded each sample down to a multiple of the step,
then scaled to each integer percentage from 76 through 100, rounding
down again. Another 25 variants used the unquantized samples at 4%
through 100% in increments of 4%. Both implementations agreed on every
lane and every glyph correction and erasure count. The new reader recovered
935 glyph bands, up from 934. At step 14 and 79% the spill ranking now
restores K1 (32 and 22 changes). At step 15 and 77%
the second optical match succeeded (28 and 39 changes). At step 19 and
86% the eleventh match after spill correction recovered the lower band
(38 changes). The upper glyph band remained unread.

A second sweep rounded to the nearest step before scaling, then rounded
to the nearest integer and clamped at 255. For step `s` and percentage
`p`, use `min(255, floor((s × floor((v + floor(s/2))/s) × p + 50)/100))`.
Steps 8–25 and percentages 72–100 gave 522 variants. Verified glyph
bands rose from 886 to 889. Both versions verified all 1,044 polarity
bands. At step 25 and
82%, limiting the winning margin to 1535 preserves K0 (35 corrections,
no erasures). K1 remains unread.

```sh
cargo test --release -p iroha_petal --example qualify narrow_ -- --include-ignored
cargo test --release -p iroha_petal --lib narrow_discriminants_match_calibration -- --ignored
python3 scripts/petal_weights.py --check
```

A separate Android 14 emulator study of the sender used
`PetalCanvasRenderer` on an ARGB_8888 bitmap at each width, with the 900-byte stream and upright poses
0–23 from `qualify`. The clean column uses direct bitmap readback. The other
columns project those Android bitmaps through the four 480p profiles above
and the legacy 720p profile at 80% fill with up to 15° tilt. Each entry
counts verified glyph bands out of 48. A width of 295 px approximates the
full card fitted to an unpadded 320 × 480 display.

| Width | Stroke | Clean | 480p 60% σ 1.2 | 480p 60% σ 1.6 | 480p 80% σ 1.2 | 480p 80% σ 1.6 | 720p σ 1.3 |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 160 px | 0.73 px | 0 | 0 | 0 | 0 | 0 | 0 |
| 192 px | 0.88 px | 39 | 0 | 0 | 0 | 0 | 0 |
| 256 px | 1.17 px | 48 | 40 | 6 | 36 | 28 | 44 |
| 295 px | 1.35 px | 48 | 45 | 16 | 37 | 34 | 44 |
| 320 px | 1.46 px | 48 | 45 | 16 | 37 | 34 | 46 |
| 384 px | 1.75 px | 48 | 46 | 18 | 37 | 34 | 48 |
| 480 px | 2.19 px | 48 | 43 | 13 | 37 | 29 | 47 |
| 768 px | 3.50 px | 48 | 45 | 21 | 37 | 33 | 48 |

At 320 px, 60% fill and σ 1.6, Android recovered 16 glyph bands out of
48, up from one with vector strokes. In 120 additional poses per 480p
profile (trials 2048–2167), that setting went from 2 to 55 of 240.
It gained 54 glyph bands and lost one. Polarity went from 234 to 235
of 240, gaining five and losing four. Across all four profiles the new
poses yielded 680 of 960 glyph bands, up from 504. The Android and Rust
decoders agreed on lane masks across all 1,440 simulated captures.
Every accepted lane matched its frame and bytes.

**Android glyph recovery.** The 320 px Android bitmap sender stayed
fixed. An Android 14 ARM64 emulator replayed the same 640 × 480 captures
at 60% fill and σ 1.6, before and after the decoder changes.
The first 384 poses use trials 0–23, 2048–2167, 4096–4215 and 8000–8119.
The last 120 use trials 12288–12407. Each uses the 900-byte stream.

| Optics | First 384, glyphs / 768 | Last 120, glyphs / 240 | All glyphs / 1008 | All polarities / 1008 |
| --- | ---: | ---: | ---: | ---: |
| Standard, noise 5 | 767 → 767 | 240 → 240 | 1007 → 1007 | 1008 → 1008 |
| Older, noise 6 | 755 → 756 | 237 → 237 | 992 → 993 | 1008 → 1008 |

Under older optics both glyph bands verified in 490 of 504 poses,
up from 489. Trial 2058 gained the upper glyph band. At least one
band verified in 503 poses in both runs. Including the three other 480p
settings and 24 legacy 720p controls, Android and Rust agreed on all
1,584 lane masks. All 6,138 accepted lanes matched the transmitted
header and bytes. No previously verified lane was lost.

A trace of the 1,008 older-optics bands found 368 binary searches.
Of these, 64 reached recalibration, 37 reached spatial correction and
24 reached neighbour correction. The four rankings recovered 304, 27,
13 and ten bands respectively. Fourteen searches did not yield a
verified band. One more missing band never reached binary search.

Trial 2131 finished one ranking earlier, and trial 2058 verified on
the spatial ranking. Across the 504 poses Kotlin evaluated 493 rankings,
down from 495. It examined 303,939 alternatives and prepared 252,142
independent changes, down from 305,720 and 253,562 respectively.
These counts cover only the binary search.

Additional older-optics trials projected the same 504 Android bitmaps
in their original order, cycling twice in each of the first two sets
and four times in the third. The generator consumed the frame draw but
retained the bitmap's frame counter. Each set gained one glyph band.
Trials 127986 and 152441 exposed misses during development and helped
set the bounds for widely separated changes. These poses exercise the
design and do not provide an independent estimate of phone performance.

| Trials | Glyphs | Both glyphs | Polarities in both versions |
| --- | ---: | ---: | ---: |
| 96200–97207 | 1962 → 1963 / 2016 | 955 → 956 / 1008 | 2014 / 2016 |
| 127008–128015 | 1969 → 1970 / 2016 | 961 → 962 / 1008 | 2016 / 2016 |
| 151000–153015 | 3937 → 3938 / 4032 | 1924 → 1925 / 2016 | 4028 / 4032 |

The 9,168 simulated captures at 320 px comprise 1,120 reference and
stress cases, the 320 and 640 blur sweeps, 5,040 Android bitmap captures,
six 256-pose streams and 512 poses with varying fill and blur. They
yielded 35,636 verified lanes, up from 35,628. K0 was new in trials
2058, 28529, 52016, 58705, 96572, 127426 and 151067. K1 was new in
trial 63246. Every verified header and payload matched the sender.
No prior read was lost. The 1,022 brightness and quantization variants
above are separate and gained four more glyph bands. Rust and Kotlin
agreed on all 10,190 masks. All six readers checked the Android
regression frames. For cross-reader replays, unchanged results could
be reused when a capture never reached the modified search.

The Android emulator replayed 8,192 bytes sampled every 200 ms from
time zero. At 60% fill and σ 1.6, both versions verified the transfer in
15 captures (2.8 simulated seconds) under older and standard optics.
Both recovered 115 glyph bands and all 120 polarity bands from the
60 older-optics captures read independently. Both needed 15 captures
at 60% fill and σ 1.2 and 16 in both 80% profiles. Each setting used
one simulated playback.

Both readers verified all 24 distinct skip patterns on the older-optics
playback at the same timestamps. Phases number samples from zero.

| Sampling pattern | Phases | Completion, s |
| --- | --- | --- |
| Omit one sample | 0–15 | 2.8–3.2 |
| Omit every third | 0, 1, 2 | 4.4, 4.4, 4.2 |
| Omit alternate samples | 0, 1 | 5.8, 6.0 |
| Keep only every third | 0, 1, 2 | 8.4, 8.6, 8.8 |

Two further Kotlin/JVM checks used the same 60 older-optics captures.
All 162 scans verified the original metadata and payload without an
integrity failure. Both versions finished on the same capture in every
scan. These overlapping windows share one playback.

* At 5 fps, starting a new scan at each sample from 0 through 40 gave
  41 completions in 15 captures. At 2.5 fps, starts 0–20 gave 16
  completions in 15 captures and five in 16 captures.
* Dropping 30 of 60 samples at random in each of 100 schedules gave
  79 completions in 15 captures and 21 in 16. Mean time was 5.776 s.
  For schedule `j = 1…100`, seed xorshift32 with
  `0x15174eb3 XOR (j × 0x9e3779b9 mod 2³²)`. Start with indices 0–59
  and swap entry `i` with `i + next_u32() mod (60−i)` for `i = 0…29`.
  Drop the first 30 entries and replay the rest in timestamp order.

A Kotlin/JVM replay of ten other 8,192-byte streams used the 320 px
reference renderer and independent older-optics poses at 60% fill and
σ 1.6. For each seed `70700 + 100i`, `i = 0…9`, xorshift32 supplied
the payload. Sample `n = 0…59` used trial `seed + n` and the automatic
playback counter at `n/5` seconds. Scans began at samples 0, 7 and 17.
At 5 fps, 29 scans took 15 captures and one took 16. At 2.5 fps all
30 took 15 captures. Both versions verified every payload on the same
capture with the same glyph and polarity counts. Trial 71033 requires
the spill ranking to consider the pair (64, 164) with suffix (202, 285).
The replay checks this frame in two of the 2.5 fps scans.

The Kotlin decoder bounds the projected band before testing individual
tile corners. It rounds and sums each compact sample as it interpolates.
It evaluates the 16 dot products in four groups of three and two pairs,
packing each group into a 64-bit integer. The three signed fields have
21, 21 and 22 bits. Offsets in the lower fields prevent carries between
the final sums. The tests bound each field from its feature limits and
the absolute coefficients. Recalibration uses pairs of signed 32-bit
accumulators. The Kotlin solver shares a table of the 67 binary
subspaces of a nibble. Each entry tells whether a change is independent
and, if so, which subspace it produces. Packing syndrome columns in
two-bit groups lets the solver form any nibble change with two lookups.
The subspace table adds 4,288 bytes and the grouped columns add 38,144
bytes, shared across readers. To test both score inequalities in the
spatial ranking, Kotlin checks the sign of the bitwise OR of the two
differences. For a positive gap, `k = j` fails this check and `k = b`
contributes zero. For each complete group of four pivots,
Kotlin tabulates the effect of eliminating all 16 possible input
patterns. The 57 groups occupy 29,184 bytes. Incomplete groups retain
individual pivot operations. The solver projects each syndrome byte
onto the 26 bits remaining after 230 independent pivots. It collects
the initial 230 changes first, then resumes in batches of 32 only if
needed. It retains the current gap bucket and each tile's subspace
between batches, preserving the order even across ties. Singles and
pairs share an index so the same suffix lookup covers triples and
quadruples. A membership filter checks four suffixes together. Each
64-bit bucket stores bits starting at the sign bit. A left shift by the
low six bits of a hash places its flag in the sign bit, so a single
sign check on the combined result can skip four misses. On a possible
hit, the solver reuses the first matching hash in suffix order. It checks
all 26 bits on every hit, evaluates triples in order and defers up to
32 matching quadruples. Only the budget left by triples is available
for quadruples. Combining the extra moves before reduction saves
repeated work when reconstructing a candidate. Reverse substitution
keeps the four 64-bit coefficient words in local variables.
The reader reuses the projection, index buffers, reserved word and
two sets of spatial statistics across bands. It allocates the
neighbour statistics only on the first use of the fourth ranking.
It bins the tile errors by the five bits of polarity and mask, then
computes the means from these 32 bins.
The index allocates a 128 KiB membership filter, 24,896 two-byte
links and 128 four-byte slots for deferred matches on first use.
The regular pairs occupy row `j`, column `i` in 192 rows of 128 links.
For spatial pairs with `192 ≤ i < j < 256`, Kotlin uses row `j−192`,
column `i−128`. These columns exceed the row index, so no regular pair
can occupy those slots. The reader also stores the previous winning
glyph and its clipped lead in each tile's unused zero-difference slot
to avoid searching the score row again during spatial correction.
It reuses the next winner during the spill correction.

For full-sized finder windows Kotlin tabulates the largest passing integer
sum for each brightness level. It checks the boundary with the original
floating-point comparison. Interior pixels need one integer comparison.
Clipped windows use the direct mean. Bilinear samples inside the image
read four adjacent pixels directly. Border samples retain clamping.
The reader also scores all five pilot blurs in one pass through the samples.
The dot, field and kana readers rank only the prefix of least confident
bytes that the erasure schedule can use. They update the original
syndromes for each newly erased byte. Local field contrast uses only
the five smallest and five largest brightness levels per neighbourhood.
Kotlin maintains those ends in ascending order using the raw bits mapped
to signed integer keys. It preserves the original summation order and
the distinction between positive and negative zero.

Thread CPU measurements on the Android 14 ARM64 emulator and OpenJDK
21 cover square detection, header selection and kana reading. They
exclude setup, loading luma planes and comparing decoded data. Each
warmed Android run used 24 warm-ups, then alternated ABBA and BAAB by
pose, with two full decodes per block. The second run reversed the
starting order. The dedicated comparison of the 15 previously incomplete
poses used four cycles per run. OpenJDK 21 used two passes over the
1,584 poses with 96 warm-ups. Its dedicated comparison used 48 warm-ups
and eight cycles per run.

The table shows CPU per decode after averaging positive paired timings
within each pose. The last column gives the median ratio of new to
previous CPU per pose. The 95% bootstrap intervals use 5,000 resamples
of the poses with seed 43. They do not capture variation between runs
or devices. All poses counted toward accuracy.

| Runtime and poses | Median CPU, ms | 95th percentile, ms | Paired ratio |
| --- | ---: | ---: | ---: |
| Android, older optics | 12.254 → 12.085 | 18.815 → 17.978 | 0.992 (0.968–1.016) |
| Android, 15 previously incomplete poses | 26.849 → 24.260 | 30.998 → 31.651 | 1.008 (0.928–1.125) |
| OpenJDK 21, older optics | 8.482 → 8.484 | 12.128 → 12.204 | 1.010 (0.978–1.031) |
| OpenJDK 21, 15 previously incomplete poses | 10.340 → 9.285 | 12.845 → 12.151 | 0.911 (0.880–0.922) |
| OpenJDK 21, all poses | 7.212 → 7.289 | 11.672 → 11.718 | 1.025 (1.015–1.034) |

All 1,008 warmed Android timing pairs had positive durations.
The paired ratios were 0.996 (0.962–1.048) in the first run and
0.985 (0.963–1.001) in the second. The pooled estimate is consistent
with a small speedup or slowdown.

In the dedicated Android replay all 120 pairs had positive timings.
The 95th percentile in that group is the slowest pose. Trial 2058,
the newly readable pose, averaged 28.471 → 24.260 ms across eight
pairs. Emulator timing varied with host load and cannot establish
speed on an older handset.

On OpenJDK 21, the 1,584-pose comparison gave a paired ratio of 1.030
(1.018–1.038) for the unchanged square decoder and 0.992 (0.987–0.997)
for kana reading alone. A second comparison shared all unchanged
decoder code and selected the solver at runtime. With this setup
the paired ratio for the full read was 1.002 (0.996–1.007) across
all poses and 0.999 (0.982–1.017) for older optics. For kana alone,
the ratio on older optics was 1.000 (0.991–1.006).

A separate check isolated the solver starting with saved optical scores.
It included recalibration, spatial and spill correction as needed, and
retained early exits. It excluded image sampling and final verification.
The 392 score sets came from the 368 older-optics and 24 standard-optics
bands that reached binary search. The smaller set covered 25 difficult
bands. Each process warmed up on 64 sets, and the second process on
each runtime reversed the starting order. OpenJDK 21 used three cycles
per process and ten solves per block for the mixed set. For the difficult
set Android used three cycles and 20 solves per block, and OpenJDK 21
used eight cycles and four solves per block.

| Runtime and score sets | Valid pairs | Median CPU per solve, ms | Paired ratio |
| --- | ---: | ---: | ---: |
| Android, 25 | 150 / 150 | 4.041 → 3.603 | 0.954 (0.853–1.041) |
| OpenJDK 21, 25 | 400 / 400 | 1.352 → 1.327 | 1.008 (0.954–1.069) |
| OpenJDK 21, 392 | 2,352 / 2,352 | 0.084 → 0.087 | 1.013 (1.006–1.020) |

On the mixed set the median paired time increased by 1.3%, while
summed CPU time fell by 2.1%. These figures weight the slower searches
differently. The playback comparisons above measure completion on
scheduled captures.

In the earlier sender comparison, encoding and drawing a 320 px frame
after warm-up took 4.67 → 2.82 ms of median CPU time across 600 pairs.
Building the coverage cache increased first-frame CPU time including
setup from 20.32 to 33.45 ms over 13 fresh processes per renderer.
These bitmap measurements exclude the display, camera and GPU. Minimum
screen width and throughput on older phones remain unqualified.

**Slow-camera simulation.** These runs predate the tile-interior retry.
Times are mean simulated seconds to verify 12,182 bytes from counter zero. Both runs used the same payload, camera seeds,
33 ms exposure, 20 ms rolling readout and §5.4 playback. The Cortex-A55
cost model processes the newest capture when the decoder becomes free.
Both runs use the extended turn encoder, soft glyph reader and steady-interval
rule. The revised reader also applies the receiver corrections in §7. Both
recovered all 50 transfers, five per profile and rate, with no false deliveries.

| Capture fps | Legacy 720p before | Legacy 720p revised | Worst 480p before | Worst 480p revised |
| ---: | ---: | ---: | ---: | ---: |
| 5 | 3.65 | 3.62 | 10.70 | 9.01 |
| 6 | 3.00 | 2.96 | 9.28 | 7.81 |
| 10 | 2.11 | 2.07 | 5.39 | 4.50 |
| 12 | 2.08 | 2.04 | 4.82 | 4.11 |
| 15 | 2.09 | 2.07 | 4.27 | 3.40 |

The table holds work costs fixed. In a separate sensitivity run, increasing
**every** modeled decoder cost by 20% for the revised reader still completed
all 50 transfers. At 10 fps, the worst 480p mean was 4.53 s and the legacy
720p mean rose to 2.41 s as fewer turns fit the work budget.

To isolate the effect of lower processing costs on that slower model, a
second sweep reduced tracking and band costs by 10% and turn cost by 5%.
Search and merge stayed at 126 and 12 ms. All 50 transfers completed with
no false deliveries. At 10 fps the legacy mean fell from 2.41 to 2.22 s
and the worst 480p mean changed from 4.53 to 4.52 s. These cost changes
are simulation inputs. Physical device times remain unmeasured.

When joining at counter 53, an 8 fps camera with 45 ms exposure and 25 ms
readout completed all three trials on each profile, averaging 2.59 s on
legacy 720p and 5.89 s on worst 480p.

With the rings and bands hidden, a 6 fps camera joining at counter 17 with a 4 ms
exposure recovered the payload in all three trials on each of two profiles.
The modern profile averaged 3.50 s. On the soft profile, the extra turn
reads reduced the mean from 6.67 s to 5.83 s at the same modelled costs.

**Fast-camera trade-off.** With a 30 fps virtual camera, 16.7 ms exposure, no
rolling readout and the desktop work model, five trials per profile averaged
1.23 s (modern), 1.23 s (legacy), 1.68 s (soft) and 3.07 s (worst). All
completed. A faster opening can reduce latency for a sharp camera. The sender
uses the slower schedule by default because it cannot measure the receiving
camera's exposure or capture rate. Physical camera latency and failure rates
remain open.

**Historical measurements.** The remaining tables record the format 5 simulation baseline before
the palette and transmission changes. Their byte rates and completion times describe those
measurements only.
The shared captures in §10 use the current colours. The simulator in `crates/iroha_petal/src/sim.rs`
models perspective and rotation, lens distortion, area integration, defocus blur, bloom, auto-exposure clipping,
ambient light and gradients, vignetting, sensor noise, sharpening, 8-bit quantisation, frame blending and tearing.
Physical devices still need qualification. The simulator captures luma only, with in-camera sharpening but no
denoising, display subpixels or video compression, which the turn and kana lanes depend on more than the field lanes do.

**The phone held upright.** The sending phone shows the card upright and the receiving phone is held upright too, so the
card's long side runs along the long side of the camera sensor: in the sensor's landscape frame the card is turned by
about 90° or 270°, the square fills most of the frame's height and the bands lie beside it along the frame's width. The
simulated camera frames the square as it did for format 3. Rows marked *upright* turn the card by 90° or 270° ± 15°; there
a modern 720p camera sees about 7.0 px per petal pitch (12.5 canvas units) and 14 px per tile, the harshest 480p preset 4.4
and 8.8. The other rows turn the camera by any angle, as format 3 was measured (6.4 and 4.0 px per petal pitch); at angles
where a band lies across the frame's short side it is cut off, and about four kana lanes in ten are out of view.

Per-frame decode rates (`qualify`, 40 random poses per row, tilt up to 12°, the modern and legacy cameras' up to 15° and the
harshest preset's up to 22°). "Field", "Turn" and "Kana" are the shares of the four field lanes, the four turn lanes and the
four kana lanes read; "B/frame" the payload bytes a capture yields (80 per field lane, 64 per turn lane, 16 for lane `D` on
three frames in four, 16 per polarity lane and 112 per glyph lane), and "Bands" the part of them the kana lanes carry.
"B/frame" less "Bands" is what the square alone yields, format 3's figure for the same captures:

| Condition | Any lane | `D` | Field | Turn | Kana | B/frame | Bands |
| --- | --- | --- | --- | --- | --- | --- | --- |
| upright, modern 720p | 100 % | 100 % | 100 % | 100 % | 100 % | 844 | 256 |
| upright, legacy 720p (σ 1.3 px, noise 6, tilt 15°, barrel distortion) | 100 % | 100 % | 100 % | 85 % | 98 % | 797 | 248 |
| upright, soft 720p (σ 1.8 px, noise 6) | 100 % | 100 % | 100 % | 0 % | 100 % | 588 | 256 |
| upright, harshest preset (480p, σ 1.7, hand shake, tilt 22°, bloom, ambient 10 %, barrel) | 100 % | 100 % | 73 % | 0 % | 31 % | 266 | 20 |
| modern 720p | 100 % | 100 % | 100 % | 100 % | 63 % | 736 | 148 |
| legacy 720p | 100 % | 100 % | 100 % | 54 % | 64 % | 620 | 149 |
| 480p, fill 0.5–0.9, σ 1.2 px (2.9–4.2 px per petal) | 100 % | 100 % | 100 % | 0–1 % | 42–53 % | 362–424 | 30–92 |
| 720p blur σ 0.7 / 1.0 / 1.4 / 1.8 / 2.2 px | 100 % | 100 % | 100 % | 100 / 99 / 42 / 0 / 0 % | 62 / 62 / 62 / 57 / 41 % | 736 / 734 / 589 / 455 / 389 | 148 / 148 / 148 / 123 / 57 |
| 720p defocus σ 2.6 / 3.2 / 4.0 px | 100 % | 100 % | 96 / 38 / 0 % | 0 % | 31 / 21 / 4 % | 345 / 145 / 15 | 27 / 13 / 3 |
| 480p defocus σ 2.0 / 2.6 / 3.2 px | 100 % | 100 % | 44 / 0 / 0 % | 0 % | 18 / 3 / 0 % | 163 / 14 / 12 | 11 / 2 / 0 |
| 720p noise 3 / 6 / 9 / 13 levels, σ 1.2 px | 100 % | 100 % | 100 % | 87 / 81 / 68 / 51 % | 62 % | 702 / 686 / 653 / 611 | 148 |
| 720p tilt ≤ 0° / 15° / 25° / 35° / 45°, σ 1.2 px | 100 / 100 / 100 / 100 / 82 % | same | same | 92 / 79 / 58 / 38 / 23 % | 62 / 64 / 66 / 65 / 50 % | 717 / 684 / 636 / 580 / 444 | 148 / 149 / 155 / 152 / 111 |
| harshest preset | 100 % | 100 % | 40 % | 0 % | 16 % | 150 | 10 |

Upright, the bands add 256 bytes to every frame of the sharp and the soft 720p camera and 248 to the older one's: 44 % more
than the 588 bytes the sharp camera reads from the square, and 77 % more than the soft camera's 332, since it cannot read the
turns. A tile spans two petal pitches, so the kana lanes read where the turns do not: through 1.8 px of blur, 13 levels of
noise and 35° of tilt, as far as the bands are in view. Like the field, they give way to defocus, and the harshest 480p
preset reads only polarity lanes, about three in five of them (20 bytes a frame). At other angles the bands add about 150
bytes a frame on a 720p camera and 30–90 on a 480p one.

Light, motion and framing that are not nominal (`stress` example, 24 upright poses per cell; each cell lists a modern 720p /
a legacy 720p / the harshest 480p camera, a range spanning the row's conditions in order; light levels are fractions of the
lit level; hand shake is a linear blur of the given length):

| Condition | Any lane | `D` | Field | Turn | Kana | B/frame | Bands |
| --- | --- | --- | --- | --- | --- | --- | --- |
| veiling light 0.2 / 0.35 / 0.5 | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 72–12 % | 100 / 85–23 / 0 % | 100 / 95–91 / 29–4 % | 844 / 783–605 / 261–55 | 256 / 233–214 / 19–3 |
| auto-exposure gain half the right one | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 61 % | 100 / 82 / 0 % | 100 / 96 / 22 % | 844 / 780 / 223 | 256 / 237 / 14 |
| auto-exposure gain 1.5× / 2× too high | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 79–80 % | 100 / 88–30 / 0 % | 100 / 96–88 / 33–22 % | 844 / 793–609 / 287–283 | 256 / 237–200 / 21–14 |
| auto-exposure gain 3× too high | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 0 % | 100 / 0 / 0 % | 100 / 34 / 0 % | 844 / 354 / 12 | 256 / 22 / 0 |
| illumination gradient half the lit level | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 69 % | 100 / 83 / 0 % | 100 / 95 / 28 % | 844 / 778 / 250 | 256 / 233 / 18 |
| illumination gradient equal to the lit level | 100 / 100 / 33 % | 100 / 100 / 29 % | 100 / 100 / 6 % | 100 / 27 / 0 % | 100 / 67 / 0 % | 844 / 532 / 24 | 256 / 131 / 0 |
| glare 0.5 × lit, σ 120 px | 100 / 100 / 92 % | 100 / 100 / 71 % | 100 / 100 / 33 % | 100 / 83 / 0 % | 94 / 85 / 11 % | 836 / 772 / 122 | 248 / 227 / 7 |
| glare 1.0 × lit, σ 120 px | 100 / 100 / 29 % | 79 / 71 / 0 % | 100 / 82 / 7 % | 100 / 60 / 0 % | 85 / 79 / 6 % | 828 / 649 / 27 | 243 / 223 / 4 |
| glare 0.8 × lit, σ 40 px | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 48 % | 100 / 90 / 0 % | 98 / 96 / 30 % | 843 / 803 / 185 | 255 / 241 / 19 |
| banding (display PWM) 30 % deep, 30 px period | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 20 % | 100 / 85 / 0 % | 100 / 86 / 3 % | 844 / 746 / 77 | 256 / 195 / 2 |
| banding 50 % deep, 30 px period | 100 / 100 / 29 % | 100 / 100 / 29 % | 100 / 100 / 0 % | 100 / 65 / 0 % | 98 / 30 / 0 % | 839 / 553 / 4 | 251 / 55 / 0 |
| banding 50 % deep, 80 px period | 100 / 96 / 17 % | 100 / 83 / 4 % | 52 / 47 / 5 % | 28 / 4 / 0 % | 41 / 9 / 0 % | 377 / 213 / 17 | 126 / 42 / 0 |
| hand shake 2 px | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 61 % | 36 / 0 / 0 % | 100 / 77 / 28 % | 681 / 485 / 227 | 256 / 153 / 18 |
| hand shake 4 px | 100 / 100 / 100 % | 100 / 100 / 100 % | 100 / 100 / 40 % | 23 / 0 / 0 % | 98 / 67 / 20 % | 637 / 439 / 151 | 247 / 107 / 13 |
| hand shake 9 px | 100 / 100 / 100 % | 100 / 100 / 100 % | 95 / 92 / 0 % | 0 % | 50 / 48 / 1 % | 351 / 336 / 13 | 36 / 31 / 1 |
| hand shake 14 px | 100 / 100 / 96 % | 100 / 100 / 96 % | 0 / 0 / 0 % | 0 % | 30 / 22 / 0 % | 31 / 26 / 12 | 19 / 14 / 0 |
| a thumb over one corner blossom | 100 / 100 / 46 % | 100 / 100 / 46 % | 100 / 100 / 38 % | 100 / 93 / 0 % | 100 / 92 / 9 % | 844 / 788 / 132 | 256 / 219 / 6 |
| a glare spot on one corner blossom | 100 / 100 / 96 % | 100 / 100 / 96 % | 100 / 100 / 48 % | 96 / 42 / 0 % | 100 / 95 / 26 % | 833 / 671 / 182 | 256 / 233 / 17 |
| one corner outside the frame (the card turned about 45°) | 100 / 100 / 58 % | 100 / 100 / 58 % | 100 / 100 / 10 % | 100 / 65 / 0 % | 50 / 50 / 10 % | 716 / 625 / 47 | 128 / 128 / 7 |

The kana lanes stand up to the light as the field does. Veiling light, an auto-exposure gain from half to twice the right one,
a gradient half the lit level, glare and a covered blossom leave the sharp camera 85–100 % of them and the older camera
79–96 %, while its turns read in 23–93 %; the harshest 480p preset reads only polarity lanes, about half of them. Three times
over-exposure leaves the older camera a third of its kana lanes and none of its turns; a gradient as strong as the lit level
leaves it two thirds of them and a quarter of its turns. Banding is the bands' weak spot: 50 % deep at a 30 px period it
leaves the older camera 30 % of its kana lanes but 65 % of its turns, and at an 80 px period it takes about half or more of
every kind of lane on every camera. Hand shake is where the bands do most: 2 and 4 px of motion blur leave the sharp camera
all or almost all of its kana lanes against a third and a quarter of its turns, and the older camera three in four and two
in three against none; at 9 px both polarity lanes still read in almost every frame. With one corner outside the frame the
card is turned by about 45° in these poses, and one band is out of view.

End to end (`stream_sim`: 30 fps camera, 1/60 s exposure with blending/tearing, the phone held upright, 8 trials per row,
received through a scan session that tracks the pose; seconds to complete, mean) for the largest KAGEMUSHA Payment (12,182
bytes) and, after the slash, a Request-sized message (2,132 bytes). The slower cameras deliver only that many frames a second
to a decoder that reads each of them; the session judges its spare time on the reference decoder's costs on one desktop
core (the decode-cost table below), so every capture has time for its turn lanes after its bands (a slow decoder's own cost
is modelled below). The rolling shutters expose the rows one after another over the readout time, and upright the rows run
along the card, so a frame change sweeps across its width. Rows with three figures list the sharp, older and soft 720p
cameras:

| Camera | 8 fps | 10 fps | 12 fps | 15 fps |
| --- | --- | --- | --- | --- |
| sharp 720p | 1.77 / 0.25 s | 1.39 / 0.19 s | 1.19 / 0.16 s | 0.93 / 0.12 s |
| older 720p | 1.82 / 0.25 s | 1.49 / 0.19 s | 1.25 / 0.18 s | 1.01 / 0.12 s |
| soft 720p | 2.64 / 0.40 s | 2.05 / 0.29 s | 1.76 / 0.26 s | 1.32 / 0.19 s |
| harshest 480p preset | 4.55 / 0.75 s | 3.74 / 0.62 s | 3.20 / 0.52 s | 2.55 / 0.42 s |
| 720p, a camera giving the decoder only 20 frames a second | 1.78 / 1.89 / 2.58 s | 1.46 / 1.55 / 2.05 s | 1.18 / 1.24 / 1.74 s | 0.96 / 0.97 / 1.40 s |
| 720p, a camera giving the decoder only 15 frames a second | 1.76 / 1.84 / 2.55 s | 1.40 / 1.48 / 2.02 s | 1.20 / 1.25 / 1.75 s | 0.93 / 1.00 / 1.33 s |
| 720p, a camera giving the decoder only 10 frames a second | 1.78 / 1.90 / 2.61 s | 1.40 / 1.48 / 2.00 s | 1.49 / 1.62 / 2.26 s | 1.41 / 1.49 / 2.01 s |
| 720p, rolling shutter, 20 ms readout, 8 ms exposure | 1.80 / 1.83 / 2.73 s | not run | 1.23 / 1.32 / 1.85 s | 0.93 / 0.97 / 1.33 s |
| 720p, rolling shutter, 30 ms readout, 16 ms exposure | 1.85 / 1.88 / 2.80 s | not run | 1.25 / 1.29 / 1.89 s | 0.96 / 1.05 / 1.40 s |
| 720p held at any angle | not run | not run | 1.36 / 1.53 / 2.34 s | not run |
| format 3, the three 720p cameras at any angle | 2.46 / 2.73 / 4.46 s | 1.99 / 2.39 / 3.57 s | 1.65 / 1.87 / 2.98 s | 1.32 / 1.53 / 2.38 s |
| format 3, the three 720p cameras, Request | 0.33 / 0.40 / 0.71 s | 0.26 / 0.34 / 0.56 s | 0.23 / 0.29 / 0.48 s | 0.18 / 0.22 / 0.38 s |
| format 3, harshest 480p preset | 6.32 / 1.08 s | 5.70 / 1.04 s | 5.76 / 1.02 s | 6.31 / 1.29 s |
| animated QR (Apple Vision), 720p cameras | 6.4 / 1.2 s | 5.1 s | 4.3 s | 3.4 s |

Every trial completed and none delivered a wrong payload. At the 12 fps setting a Payment takes 1.19 s on a sharp camera,
1.25 s on an older one and 1.76 s on a soft one, against 1.65, 1.87 and 2.98 s for format 3 and 6.4 s for the apps' animated
QR at its 8 fps; a Request takes 0.16–0.26 s. The three 720p cameras read 44–46 kana lanes a second of the 48 that 12 fps
shows; the harshest 480p preset reads 12 and completes in 3.20 s. The bands keep their lead under both rolling shutters
(1.23–1.25 s on the sharp camera, 1.85–1.89 s on the soft one and 3.22–3.27 s on the harshest preset at 12 fps). Held at any
angle, the harshest preset took 5.20 s on average and 3.37 s in the median, against 5.76 s on average for format 3.

A camera that gives the decoder fewer frames a second costs the turn lanes most: at 15 camera frames a second most frames
shown at 12 fps are captured once. A decoder this fast has the time to read a capture's turn lanes after its bands (§7
step 10), so the sharp and older cameras complete in 1.20 and 1.25 s there, where a session that left every shown frame's turn
lanes to a later capture took 1.58 and 1.62 s; with 10 camera frames a second they take 1.49 and 1.62 s instead of 2.12 and
2.19 s, and 1.41 and 1.49 s instead of 2.02 and 2.09 s when the screen shows 15 frames a second. A slow phone core has no such
time, and there the bands first are the faster schedule (below).

The QR row is the same cameras and timeline watching the apps' animated QR stream: `IRQR` frames as ZXing draws them at ECC M,
version 13, 256-byte shards with Cauchy Reed–Solomon parity, the QR box 1.25 times the petal canvas, carrying the message body
without its 84-byte header (12,098 and 2,048 bytes), read by Apple Vision's barcode detector (`VNDetectBarcodesRequest`; modern
and legacy cameras, 6 trials per rate above 8 fps; the soft camera matches at 8 fps). On the harshest 480p preset one QR trial
in eight completed within 90 s.

Paired trials measure what the bands add: the same trials (payloads, poses, display phases and noise) with the cards' bands
shown and blacked out (`stream_sim --hide-bands`, what the square alone yields, as format 3 does). Each cell gives the mean
seconds to complete a Payment at 12 fps with the bands / with them hidden, then how many trials the bands made faster,
left the same or made slower:

| Camera | Upright (24 trials) | Upright, rolling shutter 30 ms, 16 ms exposure (16) | Any angle (16) |
| --- | --- | --- | --- |
| sharp 720p | 1.18 / 1.66 s, 24–0–0 | 1.25 / 1.67 s, 16–0–0 | 1.35 / 1.66 s, 12–4–0 |
| older 720p | 1.24 / 1.77 s, 24–0–0 | 1.29 / 1.75 s, 16–0–0 | 1.60 / 2.03 s, 12–4–0 |
| soft 720p | 1.75 / 2.98 s, 24–0–0 | 1.89 / 2.99 s, 16–0–0 | 2.37 / 2.98 s, 12–4–0 |
| harshest 480p preset | 3.30 / 3.47 s, 23–1–0 | 3.55 / 3.70 s, 13–3–0 | 11.7 / 13.5 s (median 4.07 both), 11–5–0 |

No trial was slower with the bands, and none delivered a wrong payload. Held upright, the bands cut a Payment's transfer by
29–30 % on the sharp and older cameras (about 0.5 s) and by 41 % on the soft one (1.2 s), under the 30 ms rolling shutter by
25–37 %, and on the harshest 480p preset by 4–5 %. At any angle they cut it by about a fifth, and a quarter to a third of the
trials, whose bands the frame cut off, took the same time.

Decode cost (`decode_cost` example; one thread of an Apple M4 Max, the fastest of 18 runs while other work kept the machine
busy; upright captures, kana lanes of both bands):

| Capture | Full search | Tracked | Turn lanes | Kana lanes | Merge of 3 captures |
| --- | --- | --- | --- | --- | --- |
| modern 720p | 5.1 ms | 0.5 ms | 4.7 ms | 2.0 ms | 0.6 ms |
| legacy 720p, barrel distortion | 4.9 ms | 0.5 ms | 5.0 ms | 2.1 ms | 0.7 ms |
| modern 1080p | 11.9 ms | 0.8 ms | 4.9 ms | 2.2 ms | 0.7 ms |
| 480p, blur 1.2 px | 2.1 ms | 0.4 ms | 3.5 ms | 1.9 ms | 0.6 ms |
| modern 720p, a thumb over a blossom | 15.3 ms | 2.5 ms | 4.8 ms | 2.0 ms | 0.7 ms |

Reading the turn lanes costs about ten times a tracked frame's decode, and the kana lanes of both bands about four times. A
scan session therefore tries each turn lane and each band once per shown frame, reads the bands first and the turn lanes on
the same capture only when it has time to spare, and backs off on a camera whose turns or bands it cannot read (§7 steps 9
and 10). On a desktop the Kotlin and Swift ports read a capture's turn lanes in 5–9 ms, and the Swift port its bands in 1–4
ms; ports are expected to stay within a factor of 20 of the reference.

On a phone, format 3 was measured on a Pixel 6 held to its four Cortex-A55 cores at 1.8 GHz (`taskset 0f`; the core type that
budget 4 GB phones pair with a few faster ones), running the Kotlin SDK on ART, which decoded the camera frames of simulated
trials (12,182 bytes, one pose) through a scan session that, as CameraX's analyser does, takes only the newest camera frame
whenever it is free. A capture cost about 16 ms, and about 80 ms when it tried turn lanes. The Payment completed in 1.82 s on
the sharp camera (13–15 camera frames a second decoded), 2.50 s on the older one (13 a second) and 3.08 s on the soft one
(26 a second, the back-off passing most of its tries over; 3.36 s without it). The frames came from the simulator: no camera
or display was in this loop.

Format 5 was measured the same way, on one upright trial of each camera (three replays each). On those cores a tracked
capture costs about 14 ms, a full search about 100 ms, the turn lanes 75 ms and the kana lanes of both bands 35–37 ms with
the reader of §7 step 10, whose first version took 75–83 ms. A session that tried the turn lanes and the bands on the same
capture spent about 165 ms on it, twice the 83 ms a frame is shown at 12 fps: it decoded only 6–9 camera frames a second,
missed shown frames, and completed the Payment in 2.51, 2.61 and 2.65 s on the sharp, older and soft cameras, slower than
format 3 on the sharp one. With the bands first (§7 step 10) the session decodes 14–15 camera frames a second on the sharp
and older cameras and 18–20 on the soft one, and the Payment completes in 1.67–1.87 s on the sharp camera, 1.90–2.07 s on
the older one and 1.79–1.94 s on the soft one, against 1.82, 2.50 and 3.08 s with format 3. A decoder that keeps up with
every camera frame completes the same trials in 1.17, 1.27 and 1.73 s. With the turn lanes read on a capture that has time
to spare (§7 step 10) no capture on those cores had the time, and the Payment took 1.71–1.78, 1.85–2.02 and 1.94–2.12 s, the
same schedule within the runs' spread of about 0.2 s. On all of the phone's cores, which decode every camera frame (a
tracked capture 1.5 ms, the turn lanes 9 ms, both bands 6 ms), 14–15 captures per trial read both, and the Payment took 1.15
and 1.25 s on the sharp and older cameras against 1.18 and 1.28 s with the turn lanes always left to a later capture, and
1.74 s on the soft camera either way.

The simulator models those cores (`stream_sim --phone a55`: a full search 105 ms, a tracked capture 14.5 ms, the turn lanes
75 ms, a band 15 ms and a merge 10 ms, the newest camera frame taken whenever the decoder is free; 24 upright trials of each
camera). The Payment takes 1.74, 1.83, 1.90 and 3.94 s on the sharp, older, soft and harshest cameras with the bands first,
where no capture has time to spare for the turn lanes as well;
2.03, 2.13, 2.00 and 3.92 s when every capture reads both turns and bands; 2.04, 2.19, 3.09 and 3.84 s with format 3's session,
which reads no band; and 2.25, 2.39, 3.33 and 4.15 s with the bands blacked out, the band tries that read nothing costing their
time until the back-off passes them over.

Run the evidence yourself:

```
cargo run --release -p iroha_petal --example qualify -- 40            # per-frame matrix
cargo run --release -p iroha_petal --example stress -- 24             # light, motion and hidden-corner matrix
cargo run --release -p iroha_petal --example stream_sim -- 5 12182 auto
for fps in 5 6 10 12 15; do
  cargo run --release -p iroha_petal --example stream_sim -- 5 12182 auto legacy,worst --camera-fps "$fps" --exposure-ms 33 --readout-ms 20 --phone a55
done
cargo run --release -p iroha_petal --example stream_sim -- 3 12182 auto legacy,worst --camera-fps 8 --first-frame 53 --exposure-ms 45 --readout-ms 25 --phone a55
cargo run --release -p iroha_petal --example stream_sim -- 3 12182 auto modern,soft --camera-fps 6 --first-frame 17 --hide-rings --hide-bands --exposure-ms 4
cargo run --release -p iroha_petal --example stream_sim -- 24 12182 12 --hide-bands   # the same trials, square alone
cargo run --release -p iroha_petal --example stream_sim -- 8 12182 12 modern,legacy,soft --camera-fps 10
cargo run --release -p iroha_petal --example stream_sim -- 8 12182 12 --readout-ms 30 --exposure-ms 16
cargo run --release -p iroha_petal --example stream_sim -- 8 12182 12 --any-rotation
cargo run --release -p iroha_petal --example stream_sim -- 24 12182 12 --phone a55   # a slow phone core's decode costs
cargo run --release -p iroha_petal --example decode_cost              # decode time, turn and kana lanes included
iroha offline petal simulate --camera legacy --bytes 12182 --fps 12   # end to end, through the CLI
```

## 9. CLI

```
iroha offline petal encode   --input payload.bin --output out/ --kind 3 [--frames N] [--size 1024] [--fps 12] [--format png|gif]
iroha offline petal decode   --input-dir out/ --output payload.out
iroha offline petal inspect  --input out/frame_0000.png
iroha offline petal simulate --camera modern|legacy|soft|worst --bytes 12182 [--fps 12] --trials 4
```

`encode` writes cards `--size` pixels wide (1024 × 1668 at the default) as `frame_0000.png …` (or one looping `stream.gif`
with the `offline-visual-codecs` feature) and `manifest.json` (`iroha.offline.petal.encode.v6`). `decode` reads PNG frames in
file-name order and reports independent rank, scan phase, framing guidance and lane counts.
For recorded transfers, `first_lock_at_frame` is zero-based. Compare `frames_advancing` with
`frames_readable` and `frames_stalled` to spot repeated captures. `merge_attempts`,
`merged_field_lanes` and `integrity_failures` separate recovery work from integrity resets.
A zero or omitted `--frames` uses §5.4. Play the manifest's `frame_durations_ms` in order.
Each delay is the difference between consecutive deadlines rounded to milliseconds for PNG
or centiseconds for GIF. The manifest gives the nominal `fps` for the first `opening_frames`
cards and `recovery_fps` thereafter. An explicit `--fps` fixes both rates and sets `opening_frames`
to zero. The payload rate estimate uses the duration of a complete systematic pass.
`simulate` follows §5.4 and reports the nominal opening rate as `display_fps`.
The `decode` rate describes input capture timestamps.
`inspect` prints which lanes, turn lanes and kana lanes decode, the blur the turn reader fits, the orientation, the
lens distortion and the beacon of one frame. `simulate` holds the receiving phone upright (§8).

## 10. Fixtures and conformance

* `fixtures/petal/petal_stream_v6.json` — constants, layout tables (finders, band slots, every sector's cell order and
  carrier order, the `天` mask and the light cells, rings, data, gate and guard slots, every katakana tile as
  `[band, row, column, x, y, pilot]` with −1 for a data tile, the pilots' symbols), the sixteen glyphs' characters and stroke
  polylines, palette, CRC-32C, xorshift32/`mix32`, whitening (lanes `D`, `F0`–`F3`, `T0`–`T3`, `P0`, `K0`, `P1`, `K1`),
  Reed–Solomon vectors, fountain masks, the atom-id schedules of the field, turn and kana lanes, probes of the turn
  reader's templates (`turn_reader`: every blur at six points) and of the kana reader's templates (`kana_reader`: every
  blur at six grid points), and for three streams (`tiny`, `one-pass`, `wrap`) the lane data and core words of every
  lane (the kana lanes in the order `P0`, `K0`, `P1`, `K1`), the lit dots, the lit petals, the
  turn position of every cell including supplementary parity (`turns`, one digit per cell), and every tile's glyph (`kana_glyphs`, one hex digit per tile)
  and polarity (`kana_light_hex`, one bit per tile) of every listed frame. Encoders must reproduce all of it bit for bit,
  and a port's templates must match the probes to 10⁻¹².
* `fixtures/petal/petal_captures_v6.json` — sixteen degraded camera luma planes (zlib + base64, row-major 8-bit) of cards
  of the `one-pass` stream with `must_decode` lanes, the lanes the reference decoder reads (`reference_decoded`),
  `must_turn` and `reference_turned` for the turn lanes (§7 step 9, read with no sector passed over), `must_kana` and
  `reference_kana` for the kana lanes (§7 step 10, both bands read, under the header the capture's lanes name), the expected
  lane data (`turn_data` for the turn lanes, `kana_data` for the kana lanes in the order `P0`, `K0`, `P1`, `K1`), a
  `mirrored` flag and the `inferred_corner` (null, or the canonical index of a hidden corner blossom); two tracking pairs
  (`tracks`: a first frame to decode and a second frame to read by tracking its pose, with `must_track`,
  `reference_tracked`, `must_turn`, `reference_turned`, `reference_kana` and `inferred_corner`); one merge set (`merges`:
  four 480p captures of one shown frame under one pose, each with its own sensor noise, with per-capture `must_decode` and
  `reference_decoded`, `must_merge` for the field lanes the merge of §7 step 8 must recover although no capture reads them
  alone, and `reference_merged`); one mixed set (`mixed_merges`: four captures whose rings show `frame` and whose petal
  field shows `petals_frame`, with `reference_merged` for what the merge of their field evidence reads); and two negatives.
  Lanes are named by letters: `D` and the sector digits `0`–`3` (a turn lane by the digit of its field lane), and the kana
  lanes by `P0`, `K0`, `P1`, `K1`. A decoder must read the required lanes, must never return a lane with wrong data, must
  reject the negatives, and conforming ports reproduce `reference_decoded`, `reference_turned`, `reference_kana`,
  `reference_tracked`, `reference_merged` and the inferred corners exactly. A scan session fed the captures of a merge set
  in order (30 fps) must recover its `must_merge` lanes, and fed a mixed set it must merge but never offer a lane, since the
  merged lanes name `petals_frame`. The captures cover a sharp and a rotated camera, an older soft camera with barrel
  distortion, two blurred 480p cameras, a mirrored front camera, over-exposure, veiling light, a shadow band that only the
  local read gets through, a covered blossom and a corner outside the frame (both inferred), a cheap lens whose barrel
  distortion the decoder must search for, and four phones held upright (a sharp, an older and a soft 720p camera and a
  480p one), which see both bands: the sharp, older and soft ones read all four kana lanes and the 480p one `P0`, `P1` and
  `K1`. The soft 720p capture also reads turns `T0`, `T1` and `T2` after the
  light spill correction. The clean card and the veiled capture read all four kana lanes too. The tilted captures read the band in view.
* Regenerate with `cargo run -p iroha_petal --example gen_fixtures -- fixtures/petal/petal_stream_v6.json` and
  `cargo run --release -p iroha_petal --example gen_captures -- fixtures/petal/petal_captures_v6.json`; `cargo test -p iroha_petal`
  fails if the files and the reference drift apart.
* The four `fixtures/petal/narrow_320_*.y` files are raw 640 × 480
  row-major luma planes, one unsigned byte per pixel. Section 8 lists
  the source streams, frames and expected corrections. Two Android
  planes preserve `PetalCanvasRenderer` bitmaps projected through the
  simulator. Only the two reference-renderer planes can be recreated
  directly by the Rust qualification tests.

Implementations: Rust (`crates/iroha_petal`, `iroha offline petal`), Swift (`IrohaSwift`), Kotlin/Java (`kotlin/core-jvm`,
`kotlin/client-android`), JavaScript (`javascript/iroha_js`), Python (`python/iroha_petal`), C# (`csharp`).

## 11. Security considerations

* Frames are untrusted input. Decoders bound their work (`max_pixels` 12 MP, payload limit, bounded buffers) and never panic
  on malformed images; garbage fixtures are part of the suite.
* Reed–Solomon decoding with erasures can accept a word that is not a transmission: measured on uniformly random words with
  random byte confidences, one decoding of lane `D` accepts 3 in 40 000 (0.0075 %) and of a field lane none in 40 000. (Lane `D`
  used to try a seventh erasure; that accepted 0.4 % of random words.) The stream layer absorbs what is left: lane headers carry
  the stream tag (a stranger passes with probability 1/256) and the payload CRC-32C is verified before delivery, so a false
  accept can cause an integrity reset. Both beacon copies also check their metadata, physical lane and header. A turn lane has 22 to 38 parity bytes
  and must also match the CRC bound to its field header and sector. A kana candidate must
  match the check for its tag, counter and lane. Each additional trial is another chance
  for a spurious match. Limit turn trials to five core, five extended, three
  directionally corrected and one conditional light spill attempt. Limit
  each polarity read to six ordinary and three refitted attempts. Each
  ordinary glyph read gets five attempts. Each weighted glyph word gets
  up to four erasure trials. The narrow read can also check one binary
  solution per band. Both weighted and binary attempts require the exact
  verified polarity counter. Never relax the final payload check.
* The payload CRC-32C and the Reed–Solomon codes detect corruption, not forgery. A screen in front of the camera can always show
  garbage or a different stream; the application must authenticate the payload (KAGEMUSHA messages carry their own proofs and
  signatures) and must not treat a completed Petal stream as authentic.
* A visible stream is readable by anyone who films it. Encrypt payloads that must stay private before streaming them.
* A stream that never completes (jamming) only wastes the user's time; sessions time out.

## 12. Open work

* TODO: physical-device qualification of the matrices in §8, including the OLED/PWM and rolling-shutter effects, the
  exposure-compensation guidance, and both automatic and fixed 12 fps playback with a real camera on an older 4 GB Android phone.
* TODO: check the katakana bands with real cameras and screens: how people frame the card (the square or the whole card),
  the bands' exposure on OLED and LCD screens, and banding, the bands' weak spot in simulation (§8).
* TODO: check the turn lanes with real cameras and screens. The simulator has no denoising, display subpixels or video
  compression, and a phone's noise reduction and sharpening may smear or ring the petal outlines the turn reader matches;
  hand shake of 2 px already costs two thirds of them in simulation. A camera that cannot read turns still reads the field
  and the bands, as the soft camera of §8 does, with the scan session's back-off limiting the cost of failed tries.
