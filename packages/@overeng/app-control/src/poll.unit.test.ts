import { afterEach, expect, test, vi } from 'vitest'

import { enable } from './enable.ts'
import { poll } from './poll.ts'
import { Control } from './registry.ts'

afterEach(() => vi.useRealTimers())

test('enable owns polling without treating its schedule as pending work', async () => {
  vi.useFakeTimers()
  const command = vi.fn(async () => undefined)
  const dispose = vi.fn()
  const schedule = poll(command, 100)
  const scope = await enable(
    { control: new Control({ app: 'poll-test' }), dispose },
    { resources: [schedule] },
  )
  await vi.advanceTimersByTimeAsync(100)
  expect(command).toHaveBeenCalledTimes(1)
  await scope.dispose()
  await vi.advanceTimersByTimeAsync(200)
  expect(command).toHaveBeenCalledTimes(1)
  expect(dispose).toHaveBeenCalledTimes(1)
})

test('poll does not overlap a running tick', async () => {
  vi.useFakeTimers()
  const work = Promise.withResolvers<void>()
  const command = vi.fn(() => work.promise)
  const schedule = poll(command, 100)
  await vi.advanceTimersByTimeAsync(400)
  expect(command).toHaveBeenCalledTimes(1)
  work.resolve()
  await vi.advanceTimersByTimeAsync(100)
  expect(command).toHaveBeenCalledTimes(2)
  await schedule.dispose()
})
