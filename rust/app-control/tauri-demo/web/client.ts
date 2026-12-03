import { invoke } from '@tauri-apps/api/core'
import { makeCommands } from '../../generated/inbox-control.generated.ts'
import type { AppFrame, DetailViewReceipt } from '../../generated/inbox-control.generated.ts'

export const inbox = makeCommands(invoke)

export const archiveFirstVisible = async (): Promise<AppFrame> => {
  const frame = await inbox.appSnapshot()
  const items = frame.queries.find(query => query.name === 'items')?.value
  const first = Array.isArray(items) ? items[0] : undefined
  if (first !== undefined) await inbox.archive({ id: first.id, from: 'list' })
  return inbox.appSnapshot()
}

export const renderedDetail = async (id: string): Promise<DetailViewReceipt> => inbox.detailView({ id })
