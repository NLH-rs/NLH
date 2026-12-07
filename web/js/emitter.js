export class Emitter {
  #handlers = new Set();

  on(handler) {
    this.#handlers.add(handler);
    return () => this.#handlers.delete(handler);
  }

  emit(...args) {
    for (const handler of [...this.#handlers]) handler(...args);
  }
}
