import type { Disposable } from './registry.ts'

/** A schedule is not work: only command tasks started by a tick participate in idle. */
// eslint-disable-next-line overeng/named-args -- Preserve the public command, interval, and options API.
export const poll = (
  command: () => Promise<unknown>,
  every: number,
  options: { whileVisible?: boolean; onError?: (error: unknown) => void } = {},
): Disposable => {
  if (Number.isFinite(every) === false || every <= 0)
    throw new RangeError('poll interval must be positive')
  let disposed = false
  let running = false
  const tick = async () => {
    if (
      disposed === true ||
      running === true ||
      (options.whileVisible === true && typeof document !== 'undefined' && document.hidden === true)
    )
      return
    running = true
    try {
      await command()
    } catch (error) {
      if (options.onError !== undefined) options.onError(error)
      else console.error('appctl poll failed', error)
    } finally {
      running = false
    }
  }
  const timer = setInterval(() => {
    void tick()
  }, every)
  const focus = () => {
    void tick()
  }
  if (options.whileVisible === true && typeof window !== 'undefined') {
    window.addEventListener('focus', focus)
    document.addEventListener('visibilitychange', focus)
  }
  return {
    dispose() {
      if (disposed === true) return
      disposed = true
      clearInterval(timer)
      if (options.whileVisible === true && typeof window !== 'undefined') {
        window.removeEventListener('focus', focus)
        document.removeEventListener('visibilitychange', focus)
      }
    },
  }
}
