// Installed in each page/frame before site scripts and in paused worker contexts.
(() => {
  if (Object.getOwnPropertyDescriptor(globalThis, 'WebSocket')?.configurable === false) return;
  class BlockedWebSocket {
    static CONNECTING=0; static OPEN=1; static CLOSING=2; static CLOSED=3;
    constructor() {
      globalThis.__joblaneBlocked('websocket');
      throw new DOMException('WebSockets are disabled in guarded runs.', 'SecurityError');
    }
  }
  Object.defineProperty(globalThis, 'WebSocket', {value:BlockedWebSocket,writable:false,configurable:false});
})();
