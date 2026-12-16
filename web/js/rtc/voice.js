// Table voice and video chat through the room's SFU (`src/voice`).
//
// Signalling: the first offer goes to `POST <path>` (`/v1/tables/<id>/voice`
// or `/v1/tournaments/<id>/tables/<n>/voice`) and the answer comes back in the
// response. After that the server renegotiates over the data channel ("nlh"):
//   server -> client  {type:"offer", sdp}   client -> server {type:"answer", sdp}
//   server -> client  {type:"peers", peers:[{player, mic, cam, tracks:[{mid, kind}]}]}
//   client -> server  {type:"state", mic, cam}
//   server -> client  {type:"bye", reason}
// Only the server makes offers after the first, so the two sides never offer
// at once.
//
// Privacy: joining only listens. The microphone and camera are requested by
// `setMic(true)` / `setCam(true)`, never before, and they are fully released
// (the device light goes off) when turned off. The outgoing transceivers exist
// from the start with no track, so turning a device on or off is a
// `replaceTrack` without renegotiation.

import * as api from '../core/api.js';
import { Emitter } from '../core/emitter.js';
import { t } from '../core/i18n.js';
import { VideoGate } from './video-gate.js';

const AUDIO = { echoCancellation: true, noiseSuppression: true, autoGainControl: true };
// Tiles at the table are at most ~140 CSS px wide (a larger view is a one-off
// spotlight), so 4:3 at 320x240 and 15 fps is plenty and cheap to encode.
const VIDEO = { width: { ideal: 320 }, height: { ideal: 240 }, aspectRatio: { ideal: 4 / 3 }, frameRate: { ideal: 15, max: 20 }, facingMode: 'user' };
const VIDEO_FALLBACK = { width: { ideal: 320 }, height: { ideal: 240 }, frameRate: { ideal: 15 } };
const VIDEO_BITRATE = 250_000;
const VIDEO_FPS = 15;
const SPEAK_ON = 0.035; // RMS of the time-domain signal, 0..1
const SPEAK_HOLD_MS = 350;
const RETRIES = [1000, 3000, 8000];
// A first connection that has no open data channel by then never got through
// (the server gives up at 20 s as well). Chrome needs ~30 s to report a failed ICE.
const CONNECT_TIMEOUT_MS = 15_000;

/** Whether this browser can take part (a secure context with WebRTC). */
export const voiceSupported = () => window.isSecureContext && typeof RTCPeerConnection === 'function' && Boolean(navigator.mediaDevices?.getUserMedia);

/** A readable message for a failed `getUserMedia`. `what` is 'microphone' or 'camera'. */
function deviceError(error, what) {
  if (error?.name === 'NotAllowedError' || error?.name === 'SecurityError') return t(`voice.${what}.blocked`);
  if (error?.name === 'NotFoundError' || error?.name === 'OverconstrainedError') return t(`voice.${what}.missing`);
  if (error?.name === 'NotReadableError') return t(`voice.${what}.busy`);
  return t(`voice.${what}.failed`);
}

class Meter {
  constructor(context, stream) {
    this.source = context.createMediaStreamSource(stream);
    this.analyser = context.createAnalyser();
    this.analyser.fftSize = 512;
    this.data = new Float32Array(this.analyser.fftSize);
    this.source.connect(this.analyser);
    this.until = 0;
  }

  /** Whether the stream is speaking now, with a short hold against flicker. */
  speaking(now) {
    this.analyser.getFloatTimeDomainData(this.data);
    let sum = 0;
    for (const x of this.data) sum += x * x;
    if (Math.sqrt(sum / this.data.length) >= SPEAK_ON) this.until = now + SPEAK_HOLD_MS;
    return now < this.until;
  }

  close() {
    this.source.disconnect();
  }
}

/**
 * One table's voice room. `changed` emits on any state, peer or device
 * change; `speaking` emits the set of speaking player ids (the local player
 * included) whenever it changes.
 */
export class VoiceRoom {
  changed = new Emitter();
  speaking = new Emitter();
  /** 'idle' | 'connecting' | 'connected' | 'failed' */
  state = 'idle';
  error = '';
  /** Whether `error` says the voice server could not be reached at all (as opposed to a drop). */
  unreachable = false;
  /** Whether 'connecting' is a reconnect after a working connection dropped (else the first attempt). */
  reconnecting = false;
  mic = false;
  cam = false;
  /** player id -> { mic, cam } as announced by the server. */
  peers = new Map();

  #path;
  #me;
  #pc = null;
  #channel = null;
  #audioSender = null;
  #videoSender = null;
  #micTrack = null;
  #camTrack = null;
  #localVideo = null;
  #streams = new Map(); // mid -> MediaStream
  #mids = new Map(); // mid -> { player, kind }
  #audio = new Map(); // player -> <audio>
  #video = new Map(); // player -> <video>
  #meters = new Map(); // player -> Meter
  #context = null;
  #speakingNow = new Set();
  #timer = 0;
  #sink = null;
  #blocked = new Set(); // media elements whose playback the browser refused
  #queue = Promise.resolve();
  #wanted = false;
  #attempt = 0;
  #retry = 0;
  #opened = false; // the data channel has opened since join()
  #connectTimer = 0;
  #observer = null;
  #offscreen = new Set(); // video elements the observer reports out of view
  #videoGate = new VideoGate({
    wanted: () => this.wantsVideo(),
    send: (enabled) => this.#send({ type: 'video', enabled }),
  });
  #pending = { mic: 0, cam: 0 }; // bumped on every request, so a stale getUserMedia is dropped

  /** `path`: the signalling endpoint; `me`: the local player's id. */
  constructor({ path, me }) {
    this.#path = path;
    this.#me = me;
    // Closing the tab closes the data channel, so the others see us leave at
    // once instead of after the server's liveness timeout.
    window.addEventListener('pagehide', this.#onPageHide);
    window.addEventListener('pageshow', this.#onPageShow);
    window.addEventListener('online', this.#onOnline);
    document.addEventListener('visibilitychange', this.#syncPlayback);
    if (typeof IntersectionObserver === 'function') this.#observer = new IntersectionObserver(this.#onIntersect);
  }

  /** The network is back: do not wait out the rest of a retry delay. */
  #onOnline = () => {
    if (!this.#wanted || this.state === 'connected' || !this.#retry) return;
    clearTimeout(this.#retry);
    this.#retry = 0;
    this.#connect();
  };

  // Tiles that are hidden (a background tab, scrolled or covered away) are
  // paused instead of decoded and painted for nobody.
  #onIntersect = (entries) => {
    for (const { target, isIntersecting } of entries) {
      if (isIntersecting) this.#offscreen.delete(target);
      else this.#offscreen.add(target);
      this.#sync(target);
    }
    this.#videoGate.update();
  };

  #syncPlayback = () => {
    for (const el of [...this.#video.values(), this.#localVideo]) if (el) this.#sync(el);
    this.#videoGate.update();
  };

  #sync(el) {
    if (!el.srcObject) return;
    if (this.wantsPlayback(el)) {
      if (el.paused) this.#play(el);
    } else if (!el.paused) el.pause();
  }

  /** Whether a camera tile should be playing now: the page is visible and the tile is in view. */
  wantsPlayback(el) {
    return !document.hidden && !this.#offscreen.has(el);
  }

  /** Whether any remote camera tile can be seen now; else the server may stop sending video. */
  wantsVideo() {
    if (document.hidden) return false;
    for (const [player, el] of this.#video) {
      if (this.peers.get(player)?.cam && el.srcObject && !this.#offscreen.has(el)) return true;
    }
    return false;
  }

  #onPageHide = () => this.#pc?.close();

  // Back from the back/forward cache: the closed connection is reopened.
  #onPageShow = (event) => {
    if (event.persisted && this.#wanted) this.#connect();
  };

  get active() {
    return this.state === 'connecting' || this.state === 'connected';
  }

  /** The video element for `player` while their camera is on, else null. */
  videoFor(player) {
    if (player === this.#me) return this.cam ? this.#localVideo : null;
    if (!this.peers.get(player)?.cam) return null;
    const video = this.#video.get(player);
    return video?.srcObject ? video : null;
  }

  /** Joins the room as a listener. Call it from a user gesture (autoplay). */
  async join() {
    this.#wanted = true;
    if (this.active) return;
    this.#opened = false;
    this.#attempt = 0;
    this.#context ??= new AudioContext();
    this.#wake();
    await this.#connect();
  }

  /** Leaves the room and releases the devices. */
  leave() {
    this.#wanted = false;
    clearTimeout(this.#retry);
    this.#retry = 0;
    this.#pending.mic += 1;
    this.#pending.cam += 1;
    this.#opened = false;
    this.#stopTrack('mic');
    this.#stopTrack('cam');
    this.#teardown();
    this.#set('idle');
  }

  /** Turns the microphone on (asking for permission) or off. */
  async setMic(on) {
    if (on && !this.active) await this.join();
    if (on === this.mic) return;
    if (on) {
      const ticket = ++this.#pending.mic;
      let stream;
      try {
        stream = await navigator.mediaDevices.getUserMedia({ audio: AUDIO });
      } catch (error) {
        throw new Error(deviceError(error, 'microphone'), { cause: error });
      }
      // Turned off again, or the room left, while the browser asked: release it.
      if (ticket !== this.#pending.mic || !this.#wanted) {
        for (const track of stream.getTracks()) track.stop();
        return;
      }
      this.#micTrack = stream.getAudioTracks()[0];
      this.#micTrack.onended = () => this.#deviceLost('mic');
      this.#meters.get(this.#me)?.close();
      if (this.#context) this.#meters.set(this.#me, new Meter(this.#context, stream));
      await this.#audioSender?.replaceTrack(this.#micTrack);
      this.mic = true;
    } else {
      this.#pending.mic += 1;
      this.#stopTrack('mic');
    }
    this.#announce();
    this.changed.emit();
  }

  /** Turns the camera on (asking for permission) or off. */
  async setCam(on) {
    if (on && !this.active) await this.join();
    if (on === this.cam) return;
    if (on) {
      const ticket = ++this.#pending.cam;
      let stream;
      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: VIDEO }).catch((error) => {
          // A camera that cannot do 4:3 or this frame rate still works with looser wishes.
          if (error?.name !== 'OverconstrainedError') throw error;
          return navigator.mediaDevices.getUserMedia({ video: VIDEO_FALLBACK });
        });
      } catch (error) {
        throw new Error(deviceError(error, 'camera'), { cause: error });
      }
      if (ticket !== this.#pending.cam || !this.#wanted) {
        for (const track of stream.getTracks()) track.stop();
        return;
      }
      this.#camTrack = stream.getVideoTracks()[0];
      this.#camTrack.onended = () => this.#deviceLost('cam');
      this.#camTrack.contentHint = 'motion';
      this.#localVideo ??= this.#videoElement(true);
      this.#localVideo.srcObject = stream;
      await this.#videoSender?.replaceTrack(this.#camTrack);
      await this.#limitVideo();
      this.cam = true;
    } else {
      this.#pending.cam += 1;
      this.#stopTrack('cam');
    }
    this.#announce();
    this.changed.emit();
  }

  /** Unplugged, or revoked by the browser: show the device as off and tell the others. */
  #deviceLost(which) {
    if (which === 'mic' ? !this.#micTrack : !this.#camTrack) return;
    this.#stopTrack(which);
    this.#announce();
    this.changed.emit();
  }

  /** Leaves and forgets every element; the room cannot be used again. */
  destroy() {
    this.leave();
    this.#context?.close().catch(() => {});
    this.#context = null;
    this.#sink?.remove();
    this.#sink = null;
    this.#blocked.clear();
    document.removeEventListener('pointerdown', this.#unblock, { capture: true });
    document.removeEventListener('keydown', this.#unblock, { capture: true });
    window.removeEventListener('pagehide', this.#onPageHide);
    window.removeEventListener('pageshow', this.#onPageShow);
    window.removeEventListener('online', this.#onOnline);
    document.removeEventListener('visibilitychange', this.#syncPlayback);
    this.#videoGate.cancel();
    this.#observer?.disconnect();
    this.#observer = null;
    this.#offscreen.clear();
    this.#localVideo?.remove();
    this.#localVideo = null;
  }

  /**
   * Starts the meters' audio context. Without a user gesture (a tournament
   * move rejoins by itself) the browser keeps it suspended until the next tap.
   */
  #wake() {
    const context = this.#context;
    if (!context || context.state !== 'suspended') return;
    context.resume().catch(() => {});
    if (context.state === 'suspended') {
      const retry = () => context.state === 'suspended' && context.resume().catch(() => {});
      document.addEventListener('pointerdown', retry, { once: true, capture: true });
      document.addEventListener('keydown', retry, { once: true, capture: true });
    }
  }

  #set(state, error = '', unreachable = false) {
    this.state = state;
    this.error = error;
    this.unreachable = unreachable;
    this.reconnecting = state === 'connecting' && this.#opened;
    this.changed.emit();
  }

  async #connect() {
    this.#teardown();
    this.#set('connecting');
    const pc = new RTCPeerConnection({ bundlePolicy: 'max-bundle', rtcpMuxPolicy: 'require' });
    this.#pc = pc;
    this.#audioSender = pc.addTransceiver('audio', { direction: 'sendonly' }).sender;
    this.#videoSender = pc.addTransceiver('video', { direction: 'sendonly' }).sender;
    if (this.#micTrack) await this.#audioSender.replaceTrack(this.#micTrack);
    if (this.#camTrack) await this.#videoSender.replaceTrack(this.#camTrack);
    const channel = pc.createDataChannel('nlh', { ordered: true });
    this.#channel = channel;
    channel.onopen = () => {
      clearTimeout(this.#connectTimer);
      this.#opened = true;
      this.#attempt = 0;
      this.#set('connected');
      this.#announce();
      this.#videoGate.reset();
    };
    channel.onmessage = (event) => this.#onMessage(event.data);
    channel.onclose = () => {
      if (this.#pc === pc) this.#dropped();
    };
    pc.ontrack = (event) => this.#onTrack(event);
    pc.onconnectionstatechange = () => {
      if (this.#pc === pc && pc.connectionState === 'failed') this.#dropped();
    };
    clearTimeout(this.#connectTimer);
    this.#connectTimer = setTimeout(() => {
      if (this.#pc === pc && !this.#opened) this.#dropped();
    }, CONNECT_TIMEOUT_MS);
    try {
      await pc.setLocalDescription(await pc.createOffer());
      const reply = await api.post(this.#path, { sdp: pc.localDescription.sdp });
      if (this.#pc !== pc) return;
      await pc.setRemoteDescription({ type: 'answer', sdp: reply.sdp });
      if (this.cam) await this.#limitVideo();
    } catch (error) {
      if (this.#pc !== pc) return;
      this.#teardown();
      // Not allowed here (not seated, disabled, ...): do not retry.
      if (error instanceof api.ApiError && error.status >= 400 && error.status < 500) {
        this.#wanted = false;
        this.#stopTrack('mic');
        this.#stopTrack('cam');
        this.#set('failed', error.message);
        return;
      }
      this.#lost(error.message);
    }
  }

  /**
   * The peer connection failed or closed. Before the data channel ever opened
   * the network cannot reach the server (UDP and TCP both blocked, say): retrying
   * the same path is pointless, so say so. Afterwards it is a drop: reconnect.
   */
  #dropped() {
    if (this.#opened) {
      this.#lost();
      return;
    }
    this.#teardown();
    this.#wanted = false;
    this.#stopTrack('mic');
    this.#stopTrack('cam');
    this.#set('failed', t('voice.unreachable'), true);
  }

  /** The connection dropped: retry a few times while the user still wants it. */
  #lost(message = t('voice.disconnected')) {
    this.#teardown();
    if (!this.#wanted || this.#attempt >= RETRIES.length) {
      this.#wanted = false;
      this.#stopTrack('mic');
      this.#stopTrack('cam');
      this.#set('failed', message);
      return;
    }
    this.#set('connecting');
    clearTimeout(this.#retry);
    this.#retry = setTimeout(() => {
      if (this.#wanted) this.#connect();
    }, RETRIES[this.#attempt++]);
  }

  #teardown() {
    clearTimeout(this.#connectTimer);
    this.#videoGate.cancel();
    const pc = this.#pc;
    this.#pc = null;
    this.#channel = null;
    this.#audioSender = null;
    this.#videoSender = null;
    pc?.close();
    clearInterval(this.#timer);
    this.#timer = 0;
    for (const [player, meter] of this.#meters) {
      if (player !== this.#me) {
        meter.close();
        this.#meters.delete(player);
      }
    }
    for (const el of [...this.#audio.values(), ...this.#video.values()]) {
      this.#observer?.unobserve(el);
      this.#offscreen.delete(el);
      el.srcObject = null;
      el.remove();
    }
    this.#audio.clear();
    this.#video.clear();
    this.#streams.clear();
    this.#mids.clear();
    this.peers.clear();
    this.#emitSpeaking(new Set());
  }

  #stopTrack(which) {
    if (which === 'mic') {
      if (this.#micTrack) this.#micTrack.onended = null;
      this.#micTrack?.stop();
      this.#micTrack = null;
      this.#meters.get(this.#me)?.close();
      this.#meters.delete(this.#me);
      this.#audioSender?.replaceTrack(null).catch(() => {});
      this.mic = false;
    } else {
      if (this.#camTrack) this.#camTrack.onended = null;
      this.#camTrack?.stop();
      this.#camTrack = null;
      if (this.#localVideo) this.#localVideo.srcObject = null;
      this.#videoSender?.replaceTrack(null).catch(() => {});
      this.cam = false;
    }
  }

  /** Caps the outgoing video: small tiles do not need more. */
  async #limitVideo() {
    const sender = this.#videoSender;
    if (!sender) return;
    const params = sender.getParameters();
    if (!params.encodings?.length) return;
    const [encoding] = params.encodings;
    encoding.maxBitrate = VIDEO_BITRATE;
    encoding.maxFramerate = VIDEO_FPS;
    // The capture already is tile sized; never upscale or send more than that.
    encoding.scaleResolutionDownBy = Math.max(1, encoding.scaleResolutionDownBy ?? 1);
    params.degradationPreference = 'maintain-framerate';
    await sender.setParameters(params).catch(() => {});
  }

  /** Sends `message` when the data channel is open; returns whether it was. */
  #send(message) {
    if (this.#channel?.readyState !== 'open') return false;
    this.#channel.send(JSON.stringify(message));
    return true;
  }

  #announce() {
    this.#send({ type: 'state', mic: this.mic, cam: this.cam });
    this.#ensureMeterLoop();
  }

  #onMessage(data) {
    let message;
    try {
      message = JSON.parse(data);
    } catch {
      return;
    }
    if (message.type === 'offer') this.#queue = this.#queue.then(() => this.#answer(message.sdp)).catch(() => this.#lost());
    else if (message.type === 'peers') this.#onPeers(message.peers ?? []);
    else if (message.type === 'bye') {
      this.#wanted = false;
      this.leave();
    }
  }

  async #answer(sdp) {
    const pc = this.#pc;
    if (!pc) return;
    await pc.setRemoteDescription({ type: 'offer', sdp });
    await pc.setLocalDescription(await pc.createAnswer());
    if (this.#pc === pc) this.#send({ type: 'answer', sdp: pc.localDescription.sdp });
  }

  #onTrack(event) {
    const mid = event.transceiver?.mid;
    if (!mid) return;
    this.#streams.set(mid, event.streams[0] ?? new MediaStream([event.track]));
    this.#attach();
  }

  #onPeers(list) {
    this.peers.clear();
    this.#mids.clear();
    for (const peer of list) {
      if (peer.player === this.#me) continue;
      this.peers.set(peer.player, { mic: Boolean(peer.mic), cam: Boolean(peer.cam) });
      for (const track of peer.tracks ?? []) this.#mids.set(track.mid, { player: peer.player, kind: track.kind });
    }
    this.#attach();
    this.changed.emit();
  }

  /** Gives every known stream its element and meter, and drops the stale ones. */
  #attach() {
    const live = { audio: new Set(), video: new Set() };
    for (const [mid, { player, kind }] of this.#mids) {
      const stream = this.#streams.get(mid);
      if (!stream || (kind !== 'audio' && kind !== 'video')) continue;
      live[kind].add(player);
      const elements = kind === 'audio' ? this.#audio : this.#video;
      let el = elements.get(player);
      if (!el) {
        el = kind === 'audio' ? this.#audioElement() : this.#videoElement(false);
        elements.set(player, el);
      }
      if (el.srcObject !== stream) {
        el.srcObject = stream;
        this.#play(el);
        if (kind === 'audio' && this.#context) {
          this.#meters.get(player)?.close();
          this.#meters.set(player, new Meter(this.#context, stream));
        }
      }
    }
    for (const kind of ['audio', 'video']) {
      const elements = kind === 'audio' ? this.#audio : this.#video;
      for (const [player, el] of elements) {
        if (live[kind].has(player)) continue;
        this.#observer?.unobserve(el);
        this.#offscreen.delete(el);
        el.srcObject = null;
        el.remove();
        elements.delete(player);
        if (kind === 'audio') {
          this.#meters.get(player)?.close();
          this.#meters.delete(player);
        }
      }
    }
    this.#ensureMeterLoop();
    this.#videoGate.update();
  }

  /**
   * Starts playback. A browser that blocks it (autoplay rules, mostly on
   * phones when the remote track arrives after the tap that joined) gets
   * another try on the next tap or key, so the voices are not silent.
   */
  #play(el) {
    el.play().catch(() => {
      if (this.#blocked.has(el)) return;
      this.#blocked.add(el);
      if (this.#blocked.size === 1) {
        document.addEventListener('pointerdown', this.#unblock, { capture: true });
        document.addEventListener('keydown', this.#unblock, { capture: true });
      }
    });
  }

  #unblock = () => {
    const els = [...this.#blocked];
    this.#blocked.clear();
    document.removeEventListener('pointerdown', this.#unblock, { capture: true });
    document.removeEventListener('keydown', this.#unblock, { capture: true });
    this.#context?.resume().catch(() => {});
    for (const el of els) if (el.isConnected && el.srcObject) this.#play(el);
  };

  #audioElement() {
    if (!this.#sink) {
      this.#sink = document.createElement('div');
      this.#sink.className = 'voice-sink';
      this.#sink.hidden = true;
      document.body.append(this.#sink);
    }
    const el = document.createElement('audio');
    el.autoplay = true;
    this.#sink.append(el);
    return el;
  }

  #videoElement(local) {
    const el = document.createElement('video');
    el.autoplay = true;
    el.muted = true; // sound plays through the <audio> element
    el.playsInline = true;
    el.className = `seat-video-el${local ? ' is-local' : ''}`;
    el.setAttribute('aria-hidden', 'true');
    this.#observer?.observe(el);
    return el;
  }

  #ensureMeterLoop() {
    if (this.#timer || !this.#meters.size) return;
    this.#timer = setInterval(() => {
      if (!this.#meters.size) {
        clearInterval(this.#timer);
        this.#timer = 0;
        this.#emitSpeaking(new Set());
        return;
      }
      const now = performance.now();
      const speaking = new Set();
      for (const [player, meter] of this.#meters) {
        const muted = player === this.#me ? !this.mic : !this.peers.get(player)?.mic;
        if (!muted && meter.speaking(now)) speaking.add(player);
      }
      this.#emitSpeaking(speaking);
    }, 100);
  }

  #emitSpeaking(next) {
    const same = next.size === this.#speakingNow.size && [...next].every((p) => this.#speakingNow.has(p));
    if (same) return;
    this.#speakingNow = next;
    this.speaking.emit(next);
  }
}
