// Generated file - DO NOT EDIT
// Source: poll.js.genie.ts
// Generated from packages/@overeng/app-control/src/poll.ts; do not edit.
// Regenerate: devenv tasks run genie:run
// Bun 1.4.4; input sha256:1cfbe12258cc52e5e529628e304efeec0d41cb3eda76864e20b6c470551b3c8d
// packages/@overeng/app-control/src/poll.ts
var poll = (command, every, options = {}) => {
  if (Number.isFinite(every) === false || every <= 0)
    throw new RangeError("poll interval must be positive");
  let disposed = false;
  let running = false;
  const tick = async () => {
    if (disposed === true || running === true || options.whileVisible === true && typeof document !== "undefined" && document.hidden === true)
      return;
    running = true;
    try {
      await command();
    } catch (error) {
      if (options.onError !== undefined)
        options.onError(error);
      else
        console.error("appctl poll failed", error);
    } finally {
      running = false;
    }
  };
  const timer = setInterval(() => {
    tick();
  }, every);
  const focus = () => {
    tick();
  };
  if (options.whileVisible === true && typeof window !== "undefined") {
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", focus);
  }
  return {
    dispose() {
      if (disposed === true)
        return;
      disposed = true;
      clearInterval(timer);
      if (options.whileVisible === true && typeof window !== "undefined") {
        window.removeEventListener("focus", focus);
        document.removeEventListener("visibilitychange", focus);
      }
    }
  };
};
export {
  poll
};
