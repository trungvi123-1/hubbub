// Sound and pictures of a call that goes through the server.
//
// Normally the browser takes care of everything between two devices. Where they cannot reach each other, the app does it:
// `calls/detour.rs` decides what is sent, encrypts it and passes it on, and this file talks to the microphone, the camera
// and the loudspeaker. It is only loaded when a call needs it.

const RATE = 48000;
const HEARD = { codec: "opus", sampleRate: RATE, numberOfChannels: 1 };
const SAID = { ...HEARD, bitrate: 32000, opus: { frameDuration: 20000, application: "voip", signal: "voice" } };
/** Nearly every browser that can do this knows the first one. The number goes with every picture. */
const KINDS = ["vp8", "avc1.420028"];
/** Microseconds, like in all of these interfaces. */
const now = () => Math.round(performance.now() * 1000);

const knows = async (tool, config) => {
  try {
    return (await globalThis[tool].isConfigSupported(config)).supported === true;
  } catch {
    return false;
  }
};

/** What this browser can do. Everybody can do without: then the app packs the sound, and there are no pictures. */
export async function skills() {
  const size = { width: 640, height: 360 };
  const [speaks, hears, ...rest] = await Promise.all([
    knows("AudioEncoder", SAID),
    knows("AudioDecoder", HEARD),
    ...KINDS.map((codec) => knows("VideoEncoder", { codec, ...size, bitrate: 400000, latencyMode: "realtime" })),
    ...KINDS.map((codec) => knows("VideoDecoder", { codec })),
  ]);
  const list = (from) => KINDS.map((_, i) => i).filter((i) => rest[from + i]);
  return { speaks, hears, shows: list(0), sees: list(KINDS.length) };
}

/**
 * `told` gets what is ready to be sent: `sound(slot, at, bytes)`, `samples(slot, at, samples)` where the browser cannot
 * pack sound, and `picture(slot, at, bytes, alone, kind)`. It is asked whether there is `room()` for another picture, and
 * hears a `beat()` 50 times per second while the microphone is muted. Timers are not that reliable in the background.
 */
export async function open(context, worklet, told) {
  await context.audioWorklet.addModule(worklet);
  return new Studio(context, told);
}

class Studio {
  constructor(context, told) {
    this.context = context;
    this.told = told;
    this.lenses = new Map();
    this.mouths = new Map();
    // Without this, an iPhone with its switch on silent plays nothing.
    if (navigator.audioSession) navigator.audioSession.type = "play-and-record";
    // Browsers keep pages quiet until somebody touches them, and an ordinary phone call interrupts this one.
    this.wake = () => ["suspended", "interrupted"].includes(context.state) && context.resume().catch(() => {});
    this.wake();
    context.addEventListener("statechange", this.wake);
    addEventListener("pointerdown", this.wake);
  }

  /** Takes the sound of a microphone (or of a shared screen), or nothing. */
  hear(slot, track, packs) {
    this.mouths.get(slot)?.();
    this.mouths.delete(slot);
    if (!track) return;
    const source = this.context.createMediaStreamSource(new MediaStream([track]));
    const mouth = new AudioWorkletNode(this.context, "mouth", { numberOfInputs: 1, numberOfOutputs: 1 });
    source.connect(mouth);
    // It stays silent. But what leads nowhere, some browsers do not run at all.
    mouth.connect(this.context.destination);
    const packer = packs && this.packer(slot);
    let clock = 0;
    mouth.port.onmessage = ({ data }) => {
      if (!track.enabled) return this.told.beat();
      const at = now();
      clock = Math.abs(clock + 20000 - at) > 200000 ? at : clock + 20000;
      if (packer?.state !== "configured") return this.told.samples(slot, clock, data);
      packer.encode(
        new AudioData({
          format: "f32-planar", sampleRate: RATE, numberOfFrames: data.length, numberOfChannels: 1, timestamp: clock, data,
        }),
      );
    };
    this.mouths.set(slot, () => {
      mouth.port.onmessage = null;
      source.disconnect();
      mouth.disconnect();
      if (packer && packer.state !== "closed") packer.close();
    });
  }

  packer(slot) {
    const packer = new AudioEncoder({
      output: (chunk) => {
        const bytes = new Uint8Array(chunk.byteLength);
        chunk.copyTo(bytes);
        this.told.sound(slot, chunk.timestamp, bytes);
      },
      error: (error) => console.warn("the sound could not be packed", error),
    });
    packer.configure(SAID);
    return packer;
  }

  /** Takes the pictures of a camera or a screen, or nothing. `aim` has to follow before anything is sent. */
  show(slot, track) {
    this.lenses.get(slot)?.close();
    this.lenses.delete(slot);
    if (track) this.lenses.set(slot, new Lens(slot, track, this.told));
  }

  /** How good the pictures may be: which kind, how many bits per second, how long the longer edge, how many per second. */
  aim(slot, kind, bits, edge, rate) {
    this.lenses.get(slot)?.aim({ kind, bits, edge, rate });
  }

  /** The next picture has to stand on its own, because somebody missed one. */
  again(slot) {
    const lens = this.lenses.get(slot);
    if (lens) lens.alone = true;
  }

  guest() {
    return new Guest(this.context);
  }

  close() {
    if (navigator.audioSession) navigator.audioSession.type = "auto";
    this.context.removeEventListener("statechange", this.wake);
    removeEventListener("pointerdown", this.wake);
    for (const stop of this.mouths.values()) stop();
    for (const lens of this.lenses.values()) lens.close();
  }
}

/** Turns a camera or a screen into small pictures. */
class Lens {
  constructor(slot, track, told) {
    this.slot = slot;
    this.track = track;
    this.told = told;
    this.goal = null;
    this.alone = true;
    this.shape = "";
    this.last = 0;
    this.lastAlone = 0;
    this.open = true;
    // Desktops hand out the pictures themselves, even while the page is in the background. Phones turn them upright only
    // when they are drawn, so there it takes the way over a canvas.
    if ("MediaStreamTrackProcessor" in globalThis && !/Android/.test(navigator.userAgent)) this.read();
    else this.watch();
  }

  aim(goal) {
    this.goal = goal;
  }

  /** Whether it is time for another picture, and the packer is not busy with the ones before. */
  ready() {
    const { goal, packer } = this;
    if (!goal || !goal.bits || (packer && packer.encodeQueueSize > 1)) return false;
    // Cameras are not exact. Waiting for the full time would skip every other picture.
    return now() - this.last > 0.7e6 / goal.rate && this.told.room();
  }

  async read() {
    const reader = new MediaStreamTrackProcessor({ track: this.track }).readable.getReader();
    while (this.open) {
      const { done, value } = await reader.read().catch(() => ({ done: true }));
      if (done) break;
      if (this.ready()) this.pack(value, value.displayWidth, value.displayHeight);
      value.close();
    }
    reader.cancel().catch(() => {});
  }

  watch() {
    const video = document.createElement("video");
    video.muted = video.playsInline = true;
    // Hidden from people, but not from the browser: it does not bother with what is not on the page.
    video.style.cssText = "position:fixed;left:0;top:0;width:2px;height:2px;opacity:0;pointer-events:none";
    video.srcObject = new MediaStream([this.track]);
    document.body.append(video);
    this.video = video;
    video.play().catch(() => {});
    const canvas = document.createElement("canvas");
    const paint = canvas.getContext("2d", { alpha: false });
    const look = () => {
      if (!this.open) return;
      if (video.videoWidth && this.ready()) {
        const [width, height] = this.fit(video.videoWidth, video.videoHeight);
        if (canvas.width !== width || canvas.height !== height) [canvas.width, canvas.height] = [width, height];
        paint.drawImage(video, 0, 0, width, height);
        const frame = new VideoFrame(canvas, { timestamp: now() });
        this.pack(frame, width, height);
        frame.close();
      }
      if (video.requestVideoFrameCallback) video.requestVideoFrameCallback(look);
      else setTimeout(look, 40);
    };
    look();
  }

  /** The size to send, with the same shape. Packers only take even numbers. */
  fit(width, height) {
    const smaller = Math.min(1, this.goal.edge / Math.max(width, height));
    return [width, height].map((v) => Math.max(2, Math.round((v * smaller) / 2) * 2));
  }

  pack(frame, fullWidth, fullHeight) {
    const { goal } = this;
    const [width, height] = this.fit(fullWidth, fullHeight);
    const shape = `${goal.kind} ${width}x${height}`;
    if (this.packer?.state !== "configured") {
      this.packer = new VideoEncoder({
        output: (chunk) => {
          const bytes = new Uint8Array(chunk.byteLength);
          chunk.copyTo(bytes);
          this.told.picture(this.slot, chunk.timestamp, bytes, chunk.type === "key", this.kind);
        },
        error: (error) => console.warn("the pictures could not be packed", error),
      });
      this.shape = "";
    }
    if (this.shape !== shape || this.bits !== goal.bits) {
      if (this.shape !== shape) this.alone = true;
      [this.shape, this.bits, this.kind] = [shape, goal.bits, goal.kind];
      this.packer.configure({
        codec: KINDS[goal.kind], width, height, bitrate: goal.bits, framerate: goal.rate, latencyMode: "realtime",
        ...(goal.kind === 1 && { avc: { format: "annexb" } }),
      });
    }
    this.last = now();
    // Every now and then one that stands on its own, in case somebody lost the thread without noticing.
    const keyFrame = this.alone || this.last - this.lastAlone > 1e7;
    if (keyFrame) [this.alone, this.lastAlone] = [false, this.last];
    const own = new VideoFrame(frame, { timestamp: this.last });
    this.packer.encode(own, { keyFrame });
    own.close();
  }

  close() {
    this.open = false;
    this.video?.remove();
    if (this.packer && this.packer.state !== "closed") this.packer.close();
  }
}

/** Somebody at the other end: what they say comes out of the loudspeaker, what they show appears on two canvases. */
class Guest {
  constructor(context) {
    this.context = context;
    this.speakers = new Map();
    this.unpackers = new Map();
    this.eyes = new Map();
    this.loud = 0;
  }

  speaker(slot) {
    let speaker = this.speakers.get(slot);
    if (!speaker) {
      speaker = new AudioWorkletNode(this.context, "speaker", { numberOfInputs: 0, outputChannelCount: [1] });
      speaker.connect(this.context.destination);
      this.speakers.set(slot, speaker);
    }
    return speaker;
  }

  /** Plays samples as they are. */
  play(slot, samples, rate) {
    if (slot === 0) {
      let sum = 0;
      for (const sample of samples) sum += sample * sample;
      this.loud = Math.max(Math.sqrt(sum / samples.length), this.loud * 0.85);
    }
    this.speaker(slot).port.postMessage({ samples, rate }, [samples.buffer]);
  }

  /** Unpacks sound and plays it. */
  sound(slot, at, bytes) {
    let unpacker = this.unpackers.get(slot);
    if (unpacker?.state !== "configured") {
      unpacker = new AudioDecoder({
        output: (data) => {
          const samples = new Float32Array(data.numberOfFrames);
          data.copyTo(samples, { planeIndex: 0, format: "f32-planar" });
          this.play(slot, samples, data.sampleRate);
          data.close();
        },
        error: (error) => console.warn("the sound could not be unpacked", error),
      });
      unpacker.configure(HEARD);
      this.unpackers.set(slot, unpacker);
    }
    unpacker.decode(new EncodedAudioChunk({ type: "key", timestamp: at, duration: 20000, data: bytes }));
  }

  /** The canvas for the camera or the screen. */
  canvas(slot) {
    return this.eye(slot).canvas;
  }

  eye(slot) {
    let eye = this.eyes.get(slot);
    if (!eye) {
      const canvas = document.createElement("canvas");
      eye = { canvas, paint: canvas.getContext("2d", { alpha: false }) };
      this.eyes.set(slot, eye);
    }
    return eye;
  }

  /** Shows a picture. Returns `false` when it cannot go on before one that stands on its own. */
  picture(slot, alone, kind, at, bytes) {
    const eye = this.eye(slot);
    if (eye.unpacker?.state !== "configured" || eye.kind !== kind) {
      if (!alone) return false;
      if (eye.unpacker && eye.unpacker.state !== "closed") eye.unpacker.close();
      eye.kind = kind;
      eye.unpacker = new VideoDecoder({
        output: (frame) => {
          const { canvas, paint } = eye;
          const [width, height] = [frame.displayWidth, frame.displayHeight];
          if (canvas.width !== width || canvas.height !== height) [canvas.width, canvas.height] = [width, height];
          paint.drawImage(frame, 0, 0, width, height);
          frame.close();
        },
        error: (error) => console.warn("the pictures could not be unpacked", error),
      });
      eye.unpacker.configure({ codec: KINDS[kind], optimizeForLatency: true });
    }
    // A slow device that falls behind starts over with the next picture that stands on its own.
    if (!alone && eye.unpacker.decodeQueueSize > 10) return false;
    try {
      eye.unpacker.decode(new EncodedVideoChunk({ type: alone ? "key" : "delta", timestamp: at, data: bytes }));
    } catch {
      return false;
    }
    return true;
  }

  /** How loud they are right now, from 0 to 1. */
  level() {
    this.loud *= 0.7;
    return this.loud;
  }

  close() {
    for (const speaker of this.speakers.values()) speaker.disconnect();
    for (const unpacker of this.unpackers.values()) if (unpacker.state !== "closed") unpacker.close();
    for (const { unpacker } of this.eyes.values()) if (unpacker && unpacker.state !== "closed") unpacker.close();
  }
}
