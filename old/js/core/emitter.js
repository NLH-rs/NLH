// A tiny synchronous event emitter.

export class Emitter {
  #handlers = new Set();

  /** Adds `handler` and returns its unsubscribe function. */
  on(handler) {
    this.#handlers.add(handler);
    return () => this.#handlers.delete(handler);
  }

  emit(...args) {
    for (const handler of [...this.#handlers]) handler(...args);
  }
}
