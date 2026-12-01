import { makeCommands } from './generated/inbox-control.generated.ts'
import type {
  ArchiveInput,
  DetailViewReceipt,
  Invoke,
  ItemDetailReceipt,
  OpenReceipt,
  SnapshotEntry,
  SyncReceipt,
} from './generated/inbox-control.generated.ts'

declare const invoke: Invoke
const app = makeCommands(invoke)
type Equal<TLeft, TRight> = (<TValue>() => TValue extends TLeft ? 1 : 2) extends (<TValue>() => TValue extends TRight ? 1 : 2) ? true : false
type Assert<TValue extends true> = TValue
type Output<TFunction extends (...args: never[]) => unknown> = Awaited<ReturnType<TFunction>>

export type ArchiveInputIsDomainShape = Assert<Equal<ArchiveInput, { from: 'list' | 'detail'; id: string }>>
export type OpenMethodKeepsItsNamedContract = Assert<Equal<Output<typeof app.open>, OpenReceipt>>
export type UnitResultIsNull = Assert<Equal<OpenReceipt['result'], null>>
export type SyncReturnsTaskReference = Assert<Equal<SyncReceipt['result'], { id: number; name: string }>>
export type SnapshotRetainsTypedDetail = Assert<Equal<Extract<SnapshotEntry, { name: 'itemDetail' }>['value'], ItemDetailReceipt['value']>>
export type SnapshotRetainsParameterizedInput = Assert<Equal<Extract<SnapshotEntry, { name: 'detailView' }>['input'], { id: string }>>
export type GeneratedRefetchHasQueryInput = Assert<Equal<Parameters<typeof app.refetchDetail>, [{ id: string }]>>
export type ProjectedDetailPreservesAsyncContract = Assert<Equal<DetailViewReceipt, ItemDetailReceipt>>
export type ProjectedMethodHasOnlyOriginalInput = Assert<Equal<Parameters<typeof app.detailView>, [{ id: string }]>>
