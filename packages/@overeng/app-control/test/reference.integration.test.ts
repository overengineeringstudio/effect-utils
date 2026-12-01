import { test } from 'vitest'

import { runConformance } from './conformance.ts'
import { createInbox } from './reference/inbox.ts'

test('real effect-atom Inbox passes black-box 3.1-realism-2 with J4 snapshots', async () => {
  const app = createInbox()
  try {
    await runConformance({
      request: (request) => app.control.handle(request),
      dispose: () => app.close(),
    })
  } finally {
    await app.close()
  }
}, 15_000)
