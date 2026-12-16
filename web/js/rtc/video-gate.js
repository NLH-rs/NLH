// Tells the voice server whether this client wants the others' video at all.
// The server forwards video until told otherwise, so a hidden tab or camera
// tiles that are all off screen should say `enabled: false` and `true` again
// when a tile shows up. Changes are debounced (scrolling flickers) and only
// sent when they differ from what the server last heard.

export const VIDEO_DEBOUNCE_MS = 300;

export class VideoGate {
  #wanted;
  #send;
  #delay;
  #sent = true; // what the server believes: it forwards video by default
  #timer = 0;

  /**
   * `wanted()`: whether any remote video tile is visible now.
   * `send(enabled)`: delivers the message; returns false when the channel is not open.
   */
  constructor({ wanted, send, delay = VIDEO_DEBOUNCE_MS }) {
    this.#wanted = wanted;
    this.#send = send;
    this.#delay = delay;
  }

  /** Something that decides visibility changed: settle after the debounce. */
  update() {
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => {
      this.#timer = 0;
      this.#flush();
    }, this.#delay);
  }

  /** A new connection starts with the server's default (video on); catch up if the page is hidden. */
  reset() {
    this.#sent = true;
    this.update();
  }

  /** Stops pending work (the connection closed or the room was left). */
  cancel() {
    clearTimeout(this.#timer);
    this.#timer = 0;
    this.#sent = true;
  }

  #flush() {
    const enabled = Boolean(this.#wanted());
    if (enabled === this.#sent) return;
    if (this.#send(enabled) !== false) this.#sent = enabled;
  }
}
