/** Browser APIs that jsdom lacks. Import this before the modules that need them. */
class Silent extends EventTarget {
  close() {}
  observe() {}
  unobserve() {}
  disconnect() {}
}

globalThis.EventSource ??= Silent as unknown as typeof EventSource;
globalThis.ResizeObserver ??= Silent as unknown as typeof ResizeObserver;
Element.prototype.scrollIntoView ??= () => {};
Element.prototype.hasPointerCapture ??= () => false;
window.matchMedia ??= () => Object.assign(new EventTarget(), { matches: false }) as MediaQueryList;
window.scrollTo = () => {};
