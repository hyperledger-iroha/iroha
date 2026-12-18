// Browser glue: a Canvas 2D frame player and a camera scanner.
//
// Nothing here touches DOM globals at import time; `document`,
// `OffscreenCanvas`, `requestAnimationFrame` and `performance` are looked up
// only when a player or scanner runs, and every one of them can be injected.

import { PetalLuma, rgbaToLumaInto } from "./image.js";
import { CANVAS, CARD_HEIGHT } from "./layout.js";
import { petalDrawList, resolvePalette } from "./render.js";
import { PetalScanSession, TRACK_WINDOW_MS } from "./session.js";

const TAU = 2 * Math.PI;

function css(color) {
  return `rgb(${color[0]}, ${color[1]}, ${color[2]})`;
}

function addCircle(context, shape) {
  context.moveTo(shape.x + shape.r, shape.y);
  context.arc(shape.x, shape.y, shape.r, 0, TAU);
}

/**
 * Where the outline of a petal leaves its ellipse for the notch, in the
 * petal's own frame (`x` along its axis): `t` is the ellipse parameter of the
 * intersection (`x = a cos t`, `y = b sin t`) and `phi` its angle seen from the
 * notch centre. `null` when the notch does not cut the ellipse's outline.
 */
function notchOutline(shape) {
  const a = shape.halfLength;
  const b = shape.halfWidth;
  const r = shape.notchRadius;
  const d = shape.notchDistance;
  // (a cos t - d)^2 + (b sin t)^2 = r^2 is a quadratic in cos t
  const qa = a * a - b * b;
  const qb = -2 * a * d;
  const qc = d * d + b * b - r * r;
  const roots = [];
  if (Math.abs(qa) < 1e-12) {
    roots.push(-qc / qb);
  } else {
    const discriminant = qb * qb - 4 * qa * qc;
    if (discriminant >= 0) {
      const root = Math.sqrt(discriminant);
      roots.push((-qb - root) / (2 * qa), (-qb + root) / (2 * qa));
    }
  }
  const cos = roots.find((value) => value > -1 && value < 1);
  if (!(r > 0) || cos === undefined) {
    return null;
  }
  const t = Math.acos(cos);
  return { t, phi: Math.atan2(b * Math.sin(t), a * cos - d) };
}

/**
 * Adds one petal to the current path, along its axis `petal.angle` (the
 * outward direction plus its turn): the ellipse the long way round from one
 * edge of the notch to the other, then the notch's inner arc back.
 */
function addPetal(context, petal, shape, outline) {
  const { x, y, angle } = petal;
  const a = shape.halfLength;
  const b = shape.halfWidth;
  const cos = Math.cos(angle);
  const sin = Math.sin(angle);
  if (outline === null) {
    context.moveTo(x + a * cos, y + a * sin);
    context.ellipse(x, y, a, b, angle, 0, TAU);
    return;
  }
  const { t, phi } = outline;
  const ux = a * Math.cos(t);
  const uy = b * Math.sin(t);
  context.moveTo(x + ux * cos - uy * sin, y + ux * sin + uy * cos);
  context.ellipse(x, y, a, b, angle, t, TAU - t);
  const d = shape.notchDistance;
  context.arc(x + d * cos, y + d * sin, shape.notchRadius, angle - phi, angle + phi, true);
  context.closePath();
}

/**
 * Adds a square of side `side` at `(x, y)` with corners rounded to radius `corner` to the current
 * path (clockwise, from the end of its top edge's left corner).
 */
function addRoundedSquare(context, x, y, side, corner) {
  context.moveTo(x + corner, y);
  context.arc(x + side - corner, y + corner, corner, -Math.PI / 2, 0);
  context.arc(x + side - corner, y + side - corner, corner, 0, Math.PI / 2);
  context.arc(x + corner, y + side - corner, corner, Math.PI / 2, Math.PI);
  context.arc(x + corner, y + corner, corner, Math.PI, (3 * Math.PI) / 2);
  context.closePath();
}

/** Draw-list marks share their colour objects across a ring or a mirrored pair of rows. */
function colorGroups(marks, key) {
  const groups = new Map();
  for (const mark of marks) {
    const color = mark[key];
    const group = groups.get(color);
    if (group) group.push(mark);
    else groups.set(color, [mark]);
  }
  return groups;
}

function nativePathType(context) {
  const { Path2D, CanvasRenderingContext2D, OffscreenCanvasRenderingContext2D } = globalThis;
  if (typeof Path2D !== "function" || typeof Path2D.prototype?.addPath !== "function") return null;
  const native =
    (typeof CanvasRenderingContext2D === "function" && context instanceof CanvasRenderingContext2D) ||
    (typeof OffscreenCanvasRenderingContext2D === "function" && context instanceof OffscreenCanvasRenderingContext2D);
  return native ? Path2D : null;
}

// Appending a rotated ellipse can transform the entire path built so far.
// Build short runs to bound that cost, then fill once per colour so that
// overlapping marks share the same antialiasing and winding rule.
function fillMarks(context, Path, marks, select, add) {
  if (Path === null) {
    context.beginPath();
    for (const mark of marks) {
      if (select(mark)) add(context, mark);
    }
    context.fill();
    return;
  }
  const compound = new Path();
  let part = new Path();
  let count = 0;
  for (const mark of marks) {
    if (!select(mark)) continue;
    add(part, mark);
    count += 1;
    if (count === 8) {
      compound.addPath(part);
      part = new Path();
      count = 0;
    }
  }
  if (count > 0) compound.addPath(part);
  context.fill(compound);
}

/** Fill light tiles, then stroke the glyphs with round caps and joins in their row colours or ink. */
function drawTiles(context, drawList, Path) {
  const { palette, tile: shape } = drawList;
  context.fillStyle = css(palette.light);
  fillMarks(context, Path, drawList.kanaTiles,
    (tile) => tile.light,
    (path, tile) => addRoundedSquare(path, tile.x, tile.y, shape.side, shape.corner));
  context.lineWidth = shape.strokeWidth;
  context.lineCap = "round";
  context.lineJoin = "round";
  for (const [ink, tiles] of colorGroups(drawList.kanaTiles, "ink")) {
    context.strokeStyle = css(ink);
    context.beginPath();
    for (const tile of tiles) {
      for (const stroke of shape.glyphs[tile.glyph]) {
        context.moveTo(tile.x + stroke[0][0], tile.y + stroke[0][1]);
        for (let point = 1; point < stroke.length; point += 1) {
          context.lineTo(tile.x + stroke[point][0], tile.y + stroke[point][1]);
        }
      }
    }
    context.stroke();
  }
}

/**
 * Draws a `petalDrawList` result onto a Canvas 2D context (or any object
 * with the same path API): the whole card, its 1024-unit width scaled to
 * `size` pixels (it is `size * 1668 / 1024` pixels tall) with its top-left
 * corner at `(x, y)`, the square starting 322 units below the card's top
 * edge. Petals are drawn turned (half-length 6 and half-width 3.73 along their
 * axis), with the notch of radius 1.12 at 6.24 along the axis that tells a
 * petal from one turned by half a turn; the katakana tiles above and below the
 * square are rounded squares of side 25 (corner radius 3), light tiles filled,
 * with their glyphs stroked (width 6.5 * 23 / 32, round caps and joins) in ink
 * on light tiles and pink through ice on dark ones. Everything is antialiased (Canvas 2D
 * fills and strokes paths antialiased; keep the card at 768 pixels wide or
 * more so the turns and glyphs show).
 *
 * @param {CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D} context
 * @param {ReturnType<typeof petalDrawList>} drawList
 * @param {{x?: number, y?: number, size?: number}} [options] `size` (the card's width) defaults
 *   to the widest card the canvas holds
 */
export function drawPetalFrame(context, drawList, options = {}) {
  const x = options.x ?? 0;
  const y = options.y ?? 0;
  const size = options.size ?? defaultSize(context);
  if (typeof size !== "number" || !(size > 0)) {
    throw new TypeError("draw size must be a positive number");
  }
  const { palette } = drawList;
  const Path = nativePathType(context);
  const scale = size / drawList.canvas;
  context.save();
  context.translate(x, y);
  context.scale(scale, scale);
  context.fillStyle = css(palette.background);
  context.fillRect(0, 0, drawList.canvas, drawList.cardHeight);
  // square coordinates from here on: the bands lie above and below the square
  context.translate(0, drawList.squareTop);
  // the faint 天 under the petals, clipped to the backdrop disc
  const { backdrop } = drawList;
  context.save();
  context.beginPath();
  addCircle(context, backdrop);
  context.clip();
  context.fillStyle = css(palette.backdrop);
  context.beginPath();
  for (const cell of backdrop.cells) context.rect(cell.x, cell.y, cell.size, cell.size);
  context.fill();
  context.restore();
  // lit petals: the light ones inside the 天, then the pink ones
  const shape = drawList.petal;
  const outline = notchOutline(shape);
  for (const light of [true, false]) {
    context.fillStyle = css(light ? palette.light : palette.pink);
    fillMarks(context, Path, drawList.petals,
      (petal) => petal.light === light,
      (path, petal) => addPetal(path, petal, shape, outline));
  }
  // lit ring dots, one path per ring
  for (const [fill, dots] of colorGroups(drawList.dots, "fill")) {
    context.fillStyle = css(fill);
    context.beginPath();
    for (const dot of dots) addCircle(context, dot);
    context.fill();
  }
  // finders: core and petals in the light colour, then the petal notches and accents
  context.fillStyle = css(palette.light);
  context.beginPath();
  for (const finder of drawList.finders) {
    addCircle(context, finder.core);
    for (const petal of finder.petals) addCircle(context, petal);
  }
  context.fill();
  context.fillStyle = css(palette.background);
  context.beginPath();
  for (const finder of drawList.finders) {
    for (const notch of finder.notches) addCircle(context, notch);
  }
  context.fill();
  context.fillStyle = css(palette.pink);
  context.beginPath();
  for (const finder of drawList.finders) {
    for (const accent of finder.accents) addCircle(context, accent);
  }
  context.fill();
  // the katakana bands above and below the square
  drawTiles(context, drawList, Path);
  context.restore();
}

/** The width of the widest card a context's canvas holds (1024 without a canvas). */
function defaultSize(context) {
  const canvas = context && context.canvas;
  if (canvas && typeof canvas.width === "number" && typeof canvas.height === "number") {
    return Math.min(canvas.width, (canvas.height * CANVAS) / CARD_HEIGHT);
  }
  return CANVAS;
}

/**
 * Frame shown `elapsedMs` after `startFrame` was displayed at `fps` frames
 * per second (the counter wraps at 65536).
 */
export function petalPlayerFrame(startFrame, elapsedMs, fps) {
  if (!Number.isInteger(startFrame) || startFrame < 0) {
    throw new TypeError("startFrame must be a non-negative integer");
  }
  if (typeof fps !== "number" || !(fps > 0) || !Number.isFinite(fps)) {
    throw new TypeError("fps must be a positive number");
  }
  const elapsed = typeof elapsedMs === "number" && elapsedMs > 0 ? elapsedMs : 0;
  return (startFrame + Math.floor((elapsed * fps) / 1000)) % 65536;
}

/**
 * Size of the downscaled analysis image: the camera frame scaled so its long
 * side is at most `maxSide` pixels (never upscaled).
 *
 * @returns {{width: number, height: number}}
 */
export function petalScanSize(width, height, maxSide = 1280) {
  if (!Number.isInteger(width) || width <= 0 || !Number.isInteger(height) || height <= 0) {
    throw new TypeError("frame width and height must be positive integers");
  }
  if (!Number.isInteger(maxSide) || maxSide <= 0) {
    throw new TypeError("maxSide must be a positive integer");
  }
  const longSide = Math.max(width, height);
  if (longSide <= maxSide) {
    return { width, height };
  }
  const scale = maxSide / longSide;
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

function defaultNow() {
  const performance = globalThis.performance;
  return performance && typeof performance.now === "function" ? performance.now() : Date.now();
}

function frameScheduler(requestFrame, cancelFrame) {
  const request = requestFrame ?? globalThis.requestAnimationFrame;
  const cancel = cancelFrame ?? globalThis.cancelAnimationFrame;
  if (typeof request !== "function") {
    throw new TypeError("requestAnimationFrame is not available; pass one in the options");
  }
  return {
    request: (callback) => request.call(globalThis, callback),
    cancel: (handle) => {
      if (typeof cancel === "function") cancel.call(globalThis, handle);
    },
  };
}

// Each card lasts five 60 Hz ticks during the first pass and six thereafter.
// Every fourth card lasts one extra tick, including across the transition,
// so that a slow camera need not keep sampling the same point in a frame.
function automaticIndex(elapsedMs, openingFrames) {
  // A sub-microsecond error from subtracting rAF timestamps must not hold
  // the old card for an entire extra refresh.
  const ticks = Math.floor(((elapsedMs + 0.001) * 60) / 1000);
  const opening = ticks < 5 * openingFrames + Math.floor(openingFrames / 4);
  // On the recovery timeline the opening cards saved one tick each.
  // Invert the mean duration, then correct for the fractional tick dropped
  // by floor(index / 4). The estimate can be at most one frame behind.
  const adjusted = opening ? ticks : ticks + openingFrames;
  const duration = opening ? 5 : 6;
  const index = Math.floor((4 * adjusted) / (4 * duration + 1));
  const next = index + 1;
  return duration * next + Math.floor(next / 4) <= adjusted ? next : index;
}

/**
 * Plays a Petal stream on a Canvas 2D context with `requestAnimationFrame`.
 * By default the first systematic pass runs at up to 12 fps, followed by
 * fresh recovery frames at up to 10 fps. Every fourth card throughout
 * playback gets an extra 60 Hz tick to avoid camera phase lock. An explicit
 * `fps` fixes the rate throughout. Every frame shows the square with its
 * katakana bands. The card width `size` defaults to the widest the canvas
 * holds. On a phone, let the card fill the screen's width.
 */
export class PetalStreamPlayer {
  /**
   * @param {{encoder: {cells(frame: number): import("./lanes.js").PetalFrameCells, systematicFrames?(): number},
   *   context: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D,
   *   fps?: number, size?: number, x?: number, y?: number, palette?: object,
   *   startFrame?: number, onFrame?: (frame: number) => void,
   *   requestAnimationFrame?: (callback: (time: number) => void) => unknown,
   *   cancelAnimationFrame?: (handle: unknown) => void}} options
   */
  constructor(options) {
    if (options === null || typeof options !== "object") {
      throw new TypeError("player options must be an object");
    }
    const { encoder, context } = options;
    if (encoder === null || typeof encoder !== "object" || typeof encoder.cells !== "function") {
      throw new TypeError("player encoder must provide cells(frame)");
    }
    if (context === null || typeof context !== "object") {
      throw new TypeError("player context must be a Canvas 2D context");
    }
    this._encoder = encoder;
    this._context = context;
    this._fps = options.fps ?? 12;
    petalPlayerFrame(0, 0, this._fps);
    this._openingFrames =
      options.fps === undefined && typeof encoder.systematicFrames === "function" ? encoder.systematicFrames() : 0;
    if (!Number.isSafeInteger(this._openingFrames) || this._openingFrames < 0) {
      throw new TypeError("systematicFrames() must return a non-negative integer");
    }
    this._activeMs = 0;
    this._size = options.size;
    this._x = options.x ?? 0;
    this._y = options.y ?? 0;
    this._palette = resolvePalette(options.palette);
    this._frame = petalPlayerFrame(options.startFrame ?? 0, 0, this._fps);
    this._drawn = false;
    this._onFrame = options.onFrame;
    this._requestFrame = options.requestAnimationFrame;
    this._cancelFrame = options.cancelAnimationFrame;
    this._scheduler = null;
    this._handle = null;
    this._playing = false;
    this._base = this._frame;
    this._origin = null;
  }

  /** The frame number currently on screen. */
  get frame() {
    return this._frame;
  }

  /** Whether the player is animating. */
  get playing() {
    return this._playing;
  }

  /** Draws `frame` immediately. */
  drawFrame(frame) {
    const number = petalPlayerFrame(frame, 0, this._fps);
    const drawList = petalDrawList(this._encoder.cells(number), { palette: this._palette });
    drawPetalFrame(this._context, drawList, { x: this._x, y: this._y, size: this._size });
    this._frame = number;
    this._drawn = true;
    if (typeof this._onFrame === "function") {
      this._onFrame(number);
    }
  }

  /** Starts (or resumes) the animation from the frame on screen. */
  start() {
    if (this._playing) {
      return;
    }
    this._scheduler = frameScheduler(this._requestFrame, this._cancelFrame);
    this._playing = true;
    this._base = this._frame;
    this._elapsedAtStart = this._activeMs;
    this._indexAtStart = automaticIndex(this._activeMs, this._openingFrames);
    this._origin = null;
    this._handle = this._scheduler.request((time) => this._tick(time));
  }

  /** Stops the animation; the last frame stays on screen. */
  stop() {
    this._playing = false;
    if (this._handle !== null && this._scheduler !== null) {
      this._scheduler.cancel(this._handle);
    }
    this._handle = null;
  }

  _tick(time) {
    if (!this._playing) {
      return;
    }
    const now = Number.isFinite(time) ? time : defaultNow();
    if (this._origin === null) {
      this._origin = now;
    }
    const elapsed = Math.max(0, now - this._origin);
    // The opening pass starts once, independently of the starting counter,
    // wrapping, and time spent paused. Preserve a partly displayed long card.
    this._activeMs = this._elapsedAtStart + elapsed;
    const frame = this._openingFrames > 0
      ? (this._base + automaticIndex(this._activeMs, this._openingFrames) - this._indexAtStart) % 65536
      : petalPlayerFrame(this._base, elapsed, this._fps);
    if (!this._drawn || frame !== this._frame) {
      this.drawFrame(frame);
    }
    if (this._playing) {
      this._handle = this._scheduler.request((next) => this._tick(next));
    }
  }
}

function defaultCanvas(width, height) {
  if (typeof OffscreenCanvas === "function") {
    return new OffscreenCanvas(width, height);
  }
  if (typeof document === "object" && document !== null && typeof document.createElement === "function") {
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    return canvas;
  }
  throw new TypeError("no canvas implementation is available; pass createCanvas in the options");
}

// On a slow camera the same exposure can span a dozen animation callbacks.
// currentTime may advance throughout. Only skip reads with a real frame count.
function playbackFrameCount(video) {
  try {
    const count = video.getVideoPlaybackQuality?.()?.totalVideoFrames;
    return Number.isSafeInteger(count) && count > 0 ? count : null;
  } catch {
    // Some browsers do not expose playback statistics for camera streams.
    return null;
  }
}

/**
 * Reads Petal frames from a camera.
 *
 * Takes a `MediaStream` or an `HTMLVideoElement`, grabs frames with
 * `requestVideoFrameCallback` (falling back to `requestAnimationFrame`),
 * downsizes each to at most `maxSide` pixels on the long side on an offscreen
 * canvas, converts it to Rec. 601 luma and feeds a {@link PetalScanSession},
 * which follows the code from frame to frame once it decoded and reads it
 * with one corner blossom hidden. Optional `feedback` elements show framing
 * guidance and independent atoms received. `onProgress` receives each frame's outcome
 * and the session's counters: `stats.tracked` counts frames read by tracking,
 * and `stats.inferred` grows while a corner blossom is hidden (a hint such as
 * "one corner blossom is hidden" helps the user uncover it). A phone held
 * upright sees the card's katakana bands as well, which the session reads
 * (`outcome.kana`, `stats.kanaLanes`).
 *
 * The scanner does not change the camera's settings; set the stream up like
 * this (evidence: `specs/petal_stream.md` section 8):
 *
 * - Resolution: ask `getUserMedia` for about 1280x720
 *   (`video: {facingMode: "environment", width: {ideal: 1280}, height: {ideal: 720}}`).
 *   The default `maxSide` of 1280 already matches it. Only drop to 640 when
 *   the device cannot sustain about 5 decoded frames per second, because at
 *   480p a little defocus already costs the petal field (lane `D` carries on).
 * - Exposure: automatic exposure over-exposes a mostly black screen. Where the
 *   browser supports it, apply an exposure compensation of about -1 EV to the
 *   video track: feature-detect `track.getCapabilities().exposureCompensation`,
 *   then call `track.applyConstraints({advanced: [{exposureCompensation: -1}]})`
 *   (Chrome on Android exposes it). The decoder tolerates the over-exposure
 *   that is left, but it should not be asked to.
 */
export class PetalCameraScanner {
  /**
   * @param {{video?: HTMLVideoElement, stream?: MediaStream, session?: PetalScanSession,
   *   limits?: object, maxSide?: number, stopOnComplete?: boolean,
   *   feedback?: {status: HTMLElement, progress: HTMLProgressElement},
   *   onProgress?: (outcome: object, stats: object) => void, onComplete?: (completed: object) => void,
   *   onError?: (error: unknown) => void,
   *   createCanvas?: (width: number, height: number) => {width: number, height: number, getContext: Function},
   *   requestAnimationFrame?: (callback: (time: number) => void) => unknown,
   *   cancelAnimationFrame?: (handle: unknown) => void, now?: () => number}} options
   */
  constructor(options) {
    if (options === null || typeof options !== "object") {
      throw new TypeError("scanner options must be an object");
    }
    if (options.video === undefined && options.stream === undefined) {
      throw new TypeError("scanner needs a video element or a media stream");
    }
    this._video = options.video ?? null;
    this._stream = options.stream ?? null;
    this._ownsVideo = false;
    this._session = options.session ?? new PetalScanSession(options.limits);
    if (!(this._session instanceof PetalScanSession)) {
      throw new TypeError("scanner session must be a PetalScanSession");
    }
    this._maxSide = options.maxSide ?? 1280;
    petalScanSize(1, 1, this._maxSide);
    this._stopOnComplete = options.stopOnComplete ?? true;
    this._feedback = options.feedback;
    this._onProgress = options.onProgress;
    this._onComplete = options.onComplete;
    this._onError = options.onError;
    this._createCanvas = options.createCanvas ?? defaultCanvas;
    this._requestFrame = options.requestAnimationFrame;
    this._cancelFrame = options.cancelAnimationFrame;
    this._now = options.now ?? defaultNow;
    this._canvas = null;
    this._context = null;
    this._luma = null;
    this._scanning = false;
    this._starting = null;
    this._generation = 0;
    this._pending = null;
  }

  /** The scan session receiving the frames. */
  get session() {
    return this._session;
  }

  /** The video element frames are read from (created from the stream on `start`). */
  get video() {
    return this._video;
  }

  /** Whether the scanner is reading frames. */
  get scanning() {
    return this._scanning;
  }

  /** Attaches the stream (when given), starts playback and begins scanning. */
  start() {
    if (this._scanning) {
      return Promise.resolve();
    }
    if (this._starting !== null) {
      return this._starting;
    }
    const generation = this._generation;
    const starting = this._attach().then(
      () => {
        if (this._starting === starting) this._starting = null;
        // a stop() while playback was starting wins
        if (generation === this._generation && !this._scanning) {
          this._scanning = true;
          this._lastRead = null;
          // When play() resolves, the first exposure can already be visible.
          // Read it on the next paint instead of waiting a full camera period.
          const canPaint = typeof (this._requestFrame ?? globalThis.requestAnimationFrame) === "function";
          this._schedule(canPaint && this._video.readyState >= 2);
        }
      },
      (error) => {
        if (this._starting === starting) this._starting = null;
        throw error;
      },
    );
    this._starting = starting;
    return starting;
  }

  async _attach() {
    if (this._video === null) {
      if (typeof document !== "object" || document === null) {
        throw new TypeError("no document is available to create a video element; pass video in the options");
      }
      const video = document.createElement("video");
      video.muted = true;
      video.playsInline = true;
      video.setAttribute("playsinline", "");
      this._video = video;
      this._ownsVideo = true;
    }
    if (this._stream !== null && this._video.srcObject !== this._stream) {
      this._video.srcObject = this._stream;
    }
    const attached = this._ownsVideo || this._stream !== null;
    if (attached && this._video.paused !== false && typeof this._video.play === "function") {
      await this._video.play();
    }
  }

  /** Stops scanning; a video element created by the scanner is released. */
  stop() {
    this._generation += 1;
    this._starting = null;
    this._scanning = false;
    const pending = this._pending;
    this._pending = null;
    if (pending !== null) {
      if (pending.video && typeof this._video.cancelVideoFrameCallback === "function") {
        this._video.cancelVideoFrameCallback(pending.handle);
      } else if (!pending.video) {
        pending.scheduler.cancel(pending.handle);
      }
    }
    if (this._ownsVideo && this._video !== null) {
      if (typeof this._video.pause === "function") this._video.pause();
      this._video.srcObject = null;
    }
  }

  _schedule(readReadyFrame = false) {
    if (!this._scanning) {
      return;
    }
    const video = this._video;
    if (!readReadyFrame && typeof video.requestVideoFrameCallback === "function") {
      const handle = video.requestVideoFrameCallback(() => this._onVideoFrame());
      this._pending = { video: true, handle };
    } else {
      const scheduler = frameScheduler(this._requestFrame, this._cancelFrame);
      const handle = scheduler.request((time) => this._onVideoFrame(Number.isFinite(time) ? time : this._now()));
      this._pending = { video: false, handle, scheduler };
    }
  }

  _onVideoFrame(time) {
    const polling = this._pending?.video === false;
    this._pending = null;
    if (!this._scanning) {
      return;
    }
    try {
      const count = polling ? playbackFrameCount(this._video) : null;
      // A browser may freeze a nonzero playback counter on a live stream.
      // Recheck the image once per tracking window even if it never moves.
      const last = this._lastRead;
      if (count === null || count !== last?.count || time < last.at || time - last.at >= TRACK_WINDOW_MS) {
        const outcome = this.scanFrame();
        // Leave one more paint for a turn read deferred by the band work.
        // The session remembers the bands, so the retry cannot defer again.
        const retry = outcome !== null && !outcome.progress.complete && outcome.kana !== "" && outcome.turned === "";
        this._lastRead = count === null || outcome === null || retry ? null : { count, at: time };
      }
    } catch (error) {
      if (typeof this._onError === "function") {
        this._onError(error);
      } else {
        this.stop();
        throw error;
      }
    }
    this._schedule();
  }

  /**
   * Grabs the current video frame and offers it to the session. Returns the
   * session outcome, or `null` while the video has no frame yet.
   */
  scanFrame() {
    const video = this._video;
    if (video === null) {
      return null;
    }
    const sourceWidth = video.videoWidth;
    const sourceHeight = video.videoHeight;
    if (!Number.isInteger(sourceWidth) || !Number.isInteger(sourceHeight) || sourceWidth <= 0 || sourceHeight <= 0) {
      return null;
    }
    const { width, height } = petalScanSize(sourceWidth, sourceHeight, this._maxSide);
    const context = this._contextFor(width, height);
    context.drawImage(video, 0, 0, width, height);
    const pixels = context.getImageData(0, 0, width, height);
    if (this._luma === null || this._luma.width !== width || this._luma.height !== height) {
      this._luma = new PetalLuma(width, height);
    }
    rgbaToLumaInto(pixels.data, width, height, width * 4, this._luma.data);
    const outcome = this._session.push(this._luma, this._now());
    if (this._feedback) {
      const { status, progress } = this._feedback;
      // Avoid repeating unchanged announcements in a live status region.
      if (status.textContent !== outcome.guidance) status.textContent = outcome.guidance;
      if (outcome.progress.sourceAtoms === 0) {
        progress.removeAttribute("value");
      } else {
        progress.max = outcome.progress.sourceAtoms;
        progress.value = outcome.progress.rank;
      }
    }
    if (typeof this._onProgress === "function") {
      this._onProgress(outcome, this._session.stats());
    }
    if (outcome.completed !== null) {
      if (this._stopOnComplete) {
        this.stop();
      }
      if (typeof this._onComplete === "function") {
        this._onComplete(outcome.completed);
      }
    }
    return outcome;
  }

  _contextFor(width, height) {
    if (this._canvas === null) {
      this._canvas = this._createCanvas(width, height);
    }
    const canvas = this._canvas;
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
      this._context = null;
    }
    if (this._context === null) {
      this._context = canvas.getContext("2d", { willReadFrequently: true });
      if (this._context === null) {
        throw new TypeError("canvas does not provide a 2D context");
      }
    }
    return this._context;
  }
}
