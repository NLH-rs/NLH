// A tiny synchronous event emitter.

export class Emitter {
  #handlers = new Set();

  /** Adds `handler`; returns a function that removes it. */
  on(handler) {
    this.#handlers.add(handler);
    return () => this.#handlers.delete(handler);
  }

  emit(...args) {
    for (const handler of [...this.#handlers]) handler(...args);
  }
}
