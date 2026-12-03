import { test } from 'vitest'

import { runConformance, SUITE_VERSION } from './conformance.ts'
import { createInbox } from './reference/inbox.ts'

test(`real effect-atom Inbox passes black-box ${SUITE_VERSION}`, async () => {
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
