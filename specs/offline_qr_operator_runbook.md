## Offline QR Operator Runbook

This runbook defines practical `ecc`/dimension/fps presets for camera-noisy
environments when using offline QR transport.

### Recommended presets

| Environment | Style | ECC | Dimension | FPS | Chunk size | Parity group | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Controlled lighting, short range | `sakura` | `M` | `360` | `12` | `360` | `0` | Highest throughput, minimal redundancy. |
| Typical mobile camera noise | `sakura-storm` | `Q` | `512` | `12` | `336` | `4` | Preferred balanced preset (`~3 KB/s`) for mixed devices. |
| High glare, motion blur, low-end cameras | `sakura-storm` | `H` | `640` | `8` | `280` | `6` | Lower throughput, strongest decode resilience. |

### Encode/decode checklist

1. Encode with explicit transport knobs.
2. Validate with scanner-loop capture before rollout.
3. Pin the same style profile in SDK playback helpers to keep preview parity.

Example:

```bash
iroha offline qr encode \
  --style sakura-storm \
  --ecc Q \
  --dimension 512 \
  --fps 12 \
  --chunk-size 336 \
  --parity-group 3 \
  --in payload.bin \
  --out out_dir
```

### Scanner-loop validation (sakura-storm 3 KB/s profile)

Use the same transport profile across all capture paths:

- `chunk_size=336`
- `parity_group=3`
- `fps=12`
- `style=sakura-storm`

Validation targets:

- iOS: `OfflineQrStreamCameraSession` + `OfflineQrStreamScanSession`
- Android: `OfflineQrStreamCameraXScanner` + `OfflineQrStream.ScanSession`
- Browser/JS: `scanQrStreamFrames(...)` + `OfflineQrStreamScanSession`

Acceptance:

- Full payload reconstruction succeeds with one dropped data frame per parity group.
- No checksum/payload-hash mismatches in the normal capture loop.

### Petal Stream (custom optical transport)

Use `iroha offline petal` when both devices support [Petal Stream](petal_stream.md).
Omit `--fps` for automatic playback. Opening cards run at up to 12 fps and recovery
cards at up to 10 fps. Every fourth card stays visible for another 1/60 second.
A receiver can miss cards and continue collecting data from later ones.
Use the full automatic loop when exporting a recording for an unknown camera.

```bash
iroha offline petal simulate --camera legacy --bytes 12182 --trials 4
iroha offline petal encode --input payment.bin --output out/ --kind 2 --format gif
```

For slower Android receivers, test the actual camera and display together.
[The simulation results](petal_stream.md#8-qualification) include low capture rates,
rolling readout and a Cortex-A55 decoder model. An explicit `--fps` fixes the
display rate and disables the extra holds. Keep the whole card visible with full
screen brightness and a dark surround. The reader can infer one missing corner
blossom from the other three.

On the scanning phone, use a 1280×720 preview where the device keeps up, and lower the exposure by about one stop (two on old
cameras) or lock it once the code is in view: automatic exposure over-exposes a mostly black screen. The decoder copes with
2–3× over-exposure, veiling light and shadows at 720p, but a correct exposure keeps every lane. Tilt the screen away from
windows and lamps: a deep glare hides whatever it covers.
