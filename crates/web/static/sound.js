// Runs on the browser's sound thread, for calls that go through the server. See `studio.js`.
"use strict";

const RATE = 48000;
/// 20 ms, the length of one packet.
const PACKET = 960;

/** Cuts what the microphone hears into packets. */
class Mouth extends AudioWorkletProcessor {
  constructor() {
    super();
    this.packet = new Float32Array(PACKET);
    this.used = 0;
    // Some devices insist on a rate of their own. Then the samples in between are worked out.
    this.step = sampleRate / RATE;
    this.at = 0;
    this.last = 0;
  }

  process([input]) {
    const [first, second] = input;
    if (!first) return true;
    const { length } = first;
    const sample = (i) => (i < 0 ? this.last : second ? (first[i] + second[i]) / 2 : first[i]);
    for (; this.at < length; this.at += this.step) {
      const right = Math.floor(this.at);
      const part = this.at - right;
      this.packet[this.used++] = part ? sample(right - 1) * (1 - part) + sample(right) * part : sample(right);
      if (this.used === PACKET) {
        this.port.postMessage(this.packet, [this.packet.buffer]);
        this.packet = new Float32Array(PACKET);
        this.used = 0;
      }
    }
    this.at -= length;
    this.last = sample(length - 1);
    return true;
  }
}

/**
 * Plays what comes in. Networks deliver unevenly, so it keeps a small store and starts only when that is filled. The store
 * grows when something came too late, and shrinks again while everything goes well.
 */
class Speaker extends AudioWorkletProcessor {
  constructor() {
    super();
    this.waiting = [];
    this.at = 0;
    /// All of these are in seconds.
    this.have = 0;
    this.wanted = 0.06;
    this.emptyAt = 0;
    this.playing = false;
    this.calm = 0;
    /// Starting or stopping from one sample to the next would click.
    this.rise = 0;
    this.tail = 0;
    this.port.onmessage = ({ data }) => this.take(data);
  }

  take({ samples, rate }) {
    if (this.emptyAt) {
      // After a longer pause, they were quiet on purpose.
      const late = currentTime - this.emptyAt;
      if (late < 0.5) this.wanted = Math.min(0.35, this.wanted + Math.min(0.1, late));
      this.emptyAt = 0;
    }
    // Too much in store: first the pauses between words get shorter, where nobody notices.
    if (this.playing && this.have > this.wanted + 0.04 && samples.every((sample) => Math.abs(sample) < 0.004)) return;
    this.waiting.push({ samples, step: rate / sampleRate });
    this.have += samples.length / rate;
    // Far behind: nobody wants to hear what was said half a second ago.
    while (this.have > this.wanted + 0.4 && this.waiting.length > 2) {
      const old = this.waiting.shift();
      this.have -= (old.samples.length - this.at) / (old.step * sampleRate);
      this.at = 0;
    }
  }

  process(_, [output]) {
    const [out] = output;
    if (!this.playing && this.have >= this.wanted) [this.playing, this.rise] = [true, 0];
    let i = 0;
    if (this.playing) {
      // What is left of too much is played a little faster.
      const pace = 1 + Math.min(0.06, Math.max(0, this.have - this.wanted - 0.08) * 0.3);
      for (; i < out.length && this.waiting.length; i++) {
        const { samples, step } = this.waiting[0];
        const left = Math.floor(this.at);
        const part = this.at - left;
        const next = left + 1 < samples.length ? samples[left + 1] : (this.waiting[1]?.samples[0] ?? samples[left]);
        this.tail = (samples[left] * (1 - part) + next * part) * Math.min(1, ++this.rise / 96);
        out[i] = this.tail;
        this.at += step * pace;
        if (this.at >= samples.length) {
          this.at -= samples.length;
          this.waiting.shift();
        }
      }
      this.have = Math.max(0, this.have - (i * pace) / sampleRate);
      if (i < out.length) {
        [this.playing, this.have, this.calm, this.emptyAt] = [false, 0, 0, currentTime];
      } else if (++this.calm > 4000) {
        // About ten seconds without a gap.
        this.wanted = Math.max(0.05, this.wanted * 0.8);
        this.calm = 0;
      }
    }
    for (; i < out.length; i++) out[i] = this.tail *= 0.96;
    return true;
  }
}

registerProcessor("mouth", Mouth);
registerProcessor("speaker", Speaker);
