import * as React from 'react'
import * as Aria from 'react-aria-components'

import type { ColorScheme, Entry, PublishedImage, PublishedScreenshot } from './contract.ts'
import {
  groupEntries,
  hasUnseen,
  initialSeen,
  type ChangelogSeen,
  type ChangelogSeenStore,
} from './seen.ts'

/**
 * Unstyled React view of a changelog plus hooks over a {@link ChangelogSeenStore}.
 *
 * The view owns structure, states and accessibility; the host owns styling (through
 * `classNames` or `data-changelog-part` selectors), copy (`labels`), text resolution for
 * localized products (`text`) and product-specific chrome (`renderMeta`, `renderFooter`). Build
 * identity is deliberately absent: the host shows it, never the list.
 */

/** Loading state of the host's manifest fetch. `Ready` carries the decoded manifest's entries. */
export type ChangelogLoad<E> =
  | { readonly _tag: 'Loading' }
  | { readonly _tag: 'Failed' }
  | { readonly _tag: 'Ready'; readonly entries: ReadonlyArray<E> }

/** Every user-visible string the view renders itself. */
export interface ChangelogLabels {
  readonly loading: string
  readonly failedTitle: string
  readonly failedBody: string
  readonly retry: string
  readonly emptyTitle: string
  readonly emptyBody: string
  /** Single group shown before the reader has ever acknowledged the changelog. */
  readonly firstVisit: string
  /** Group of entries added since the baseline cursor. */
  readonly fresh: string
  /** Group of already acknowledged entries. */
  readonly recent: string
  /** Accessible name of a screenshot's numbered callout list. */
  readonly callouts: string
}

/** Default English copy; hosts may override individual labels. */
export const defaultChangelogLabels: ChangelogLabels = {
  loading: 'Loading recent changes…',
  failedTitle: "Changes couldn't be loaded",
  failedBody: 'Nothing else is affected. Try loading the changelog again.',
  retry: 'Retry',
  emptyTitle: 'No changes yet',
  emptyBody: 'This build has no changelog entries.',
  firstVisit: 'Recent changes',
  fresh: 'New since you last looked',
  recent: 'Recent',
  callouts: 'Callouts',
}

/** Styling hooks; each part also carries `data-changelog-part="<part>"`. */
export type ChangelogPart =
  | 'root'
  | 'notice'
  | 'noticeTitle'
  | 'noticeBody'
  | 'retry'
  | 'group'
  | 'groupHeading'
  | 'list'
  | 'entry'
  | 'meta'
  | 'date'
  | 'title'
  | 'summary'
  | 'figure'
  | 'image'
  | 'callouts'

/** Optional class names keyed by the view's semantic parts. */
export type ChangelogClassNames = Partial<Record<ChangelogPart, string>>

/** Heading level of group headings and notice titles; entry titles sit one level deeper. */
export type ChangelogHeadingLevel = 2 | 3 | 4 | 5

/** Plain-string products may omit `text`; localized products must resolve their text type. */
export type ChangelogTextOption<Text> = [Text] extends [string]
  ? { readonly text?: ((value: Text) => string) | undefined }
  : { readonly text: (value: Text) => string }

/** Options of the built-in screenshot rendering. */
export interface ChangelogScreenshotOptions {
  /** Viewport name to show (e.g. `desktop`); defaults to the first published image's viewport. */
  readonly viewport?: string | undefined
  /**
   * Fixed scheme for hosts with their own theme switch. When omitted, both schemes are offered
   * and the browser picks one via `prefers-color-scheme`.
   */
  readonly colorScheme?: ColorScheme | undefined
  /** Maps a manifest-relative `src` to a URL (e.g. prefixing the manifest's base path). */
  readonly resolveSrc?: ((src: string) => string) | undefined
}

/** `Text`/`Fields` default to plain strings and no fields when the state has no entries to infer from. */
export type ChangelogViewProps<Text = string, Fields = object> = ChangelogTextOption<Text> & {
  readonly state: ChangelogLoad<Entry<Text, Fields>>
  /**
   * Cursor the list is diffed against. Capture it once when the list mounts (see
   * {@link useChangelogBaseline}) so acknowledging while open does not regroup the list.
   */
  readonly baseline?: ChangelogSeen | undefined
  readonly onRetry: () => void
  /** Receives the first readable heading: the first entry's title or the empty notice's title. */
  readonly firstEntryRef?: React.Ref<HTMLHeadingElement> | undefined
  readonly labels?: Partial<ChangelogLabels> | undefined
  readonly headingLevel?: ChangelogHeadingLevel | undefined
  readonly classNames?: ChangelogClassNames | undefined
  /** Visible date text; the `<time dateTime>` always carries the ISO date. Defaults to it. */
  readonly formatDate?: ((date: string) => React.ReactNode) | undefined
  /** Product chrome beside the date (kind, tags, contributors, …). */
  readonly renderMeta?: ((entry: Entry<Text, Fields>) => React.ReactNode) | undefined
  /** Product chrome after the summary (links, …). */
  readonly renderFooter?: ((entry: Entry<Text, Fields>) => React.ReactNode) | undefined
  /** Replaces the built-in screenshot; return `null` to hide screenshots. */
  readonly renderScreenshot?: ((entry: Entry<Text, Fields>) => React.ReactNode) | undefined
  readonly screenshot?: ChangelogScreenshotOptions | undefined
}

/** Published screenshot content, text resolver and optional presentation overrides. */
export interface ChangelogScreenshotProps<Text> extends ChangelogScreenshotOptions {
  readonly screenshot: PublishedScreenshot<Text>
  readonly text: (value: Text) => string
  readonly calloutsLabel?: string | undefined
  readonly classNames?: ChangelogClassNames | undefined
}

/**
 * A published screenshot with its numbered callouts as real text. Intrinsic `width`/`height`
 * reserve the box before the lazy image loads; give the `image` part `max-inline-size: 100%;
 * block-size: auto` to scale it down without layout shift.
 */
export const ChangelogScreenshot = <Text,>({
  screenshot,
  text,
  calloutsLabel = defaultChangelogLabels.callouts,
  classNames,
  resolveSrc = resolveImageSrc,
  ...options
}: ChangelogScreenshotProps<Text>) => {
  const picked = pickImages({ images: screenshot.images, options: options })
  if (picked === undefined) return null
  const { fallback, dark } = picked
  return (
    <figure {...part({ name: 'figure', classNames: classNames })}>
      <picture>
        {dark === undefined ? null : (
          <source
            media="(prefers-color-scheme: dark)"
            srcSet={resolveSrc(dark.src)}
            width={dark.width}
            height={dark.height}
          />
        )}
        <img
          {...part({ name: 'image', classNames: classNames })}
          src={resolveSrc(fallback.src)}
          width={fallback.width}
          height={fallback.height}
          alt={text(screenshot.alt)}
          loading="lazy"
          decoding="async"
        />
      </picture>
      {screenshot.callouts.length === 0 ? null : (
        <figcaption>
          <ol aria-label={calloutsLabel} {...part({ name: 'callouts', classNames: classNames })}>
            {screenshot.callouts.map((callout) => (
              <li key={callout.n} value={callout.n}>
                {text(callout.caption)}
              </li>
            ))}
          </ol>
        </figcaption>
      )}
    </figure>
  )
}

/**
 * The changelog list with loading, failure and empty states. Grouping uses manifest membership
 * against `baseline` only, never versions or dates: a first visit shows one group; a returning
 * reader sees new entries first, then the rest.
 */
export const ChangelogView = <Text = string, Fields = object>(
  props: ChangelogViewProps<Text, Fields>,
) => {
  const { state, baseline = initialSeen, onRetry, firstEntryRef, classNames } = props
  const rootRef = React.useRef<HTMLDivElement>(null)
  const labels = { ...defaultChangelogLabels, ...props.labels }
  const level = props.headingLevel ?? 2
  const context: RenderContext<Text, Fields> = {
    props,
    // `ChangelogTextOption` only lets `text` be omitted when `Text` is a string.
    text: props.text ?? ((value) => value as string),
    labels,
    level,
  }

  const content = (() => {
    switch (state._tag) {
      case 'Loading':
        return (
          <div role="status" {...part({ name: 'notice', classNames: classNames })}>
            {labels.loading}
          </div>
        )
      case 'Failed':
        return (
          <div role="alert" {...part({ name: 'notice', classNames: classNames })}>
            <Heading level={level} {...part({ name: 'noticeTitle', classNames: classNames })}>
              {labels.failedTitle}
            </Heading>
            <p {...part({ name: 'noticeBody', classNames: classNames })}>{labels.failedBody}</p>
            <Aria.Button
              {...part({ name: 'retry', classNames: classNames })}
              onPress={() => {
                // Retry unmounts its own control; keep focus inside the host (dialog, popover)
                // so Escape and the tab sequence still work.
                rootRef.current?.focus()
                onRetry()
              }}
            >
              {labels.retry}
            </Aria.Button>
          </div>
        )
      case 'Ready': {
        if (state.entries.length === 0) {
          return (
            <div {...part({ name: 'notice', classNames: classNames })}>
              <Heading
                level={level}
                ref={firstEntryRef}
                {...part({ name: 'noticeTitle', classNames: classNames })}
              >
                {labels.emptyTitle}
              </Heading>
              <p {...part({ name: 'noticeBody', classNames: classNames })}>{labels.emptyBody}</p>
            </div>
          )
        }
        const groups = groupEntries({ entries: state.entries, baseline: baseline })
        if (groups._tag === 'FirstVisit') {
          return (
            <Group
              kind="firstVisit"
              title={labels.firstVisit}
              entries={groups.entries}
              firstEntryRef={firstEntryRef}
              context={context}
            />
          )
        }
        const { fresh, recent } = groups
        return (
          <>
            {fresh.length === 0 ? null : (
              <Group
                kind="fresh"
                title={labels.fresh}
                entries={fresh}
                firstEntryRef={firstEntryRef}
                context={context}
              />
            )}
            {recent.length === 0 ? null : (
              <Group
                kind="recent"
                title={labels.recent}
                entries={recent}
                firstEntryRef={fresh.length === 0 ? firstEntryRef : undefined}
                context={context}
              />
            )}
          </>
        )
      }
    }
  })()

  return (
    <div
      ref={rootRef}
      tabIndex={-1}
      aria-busy={state._tag === 'Loading'}
      {...part({ name: 'root', classNames: classNames })}
    >
      {content}
    </div>
  )
}

/** Live cursor; re-renders on acknowledgements in this tab and storage events from others. */
export const useChangelogSeen = (store: ChangelogSeenStore): ChangelogSeen =>
  React.useSyncExternalStore(store.subscribe, store.read, serverSeen)

/** Whether any of this build's entry ids is unacknowledged; drives unread dots and badges. */
export const useChangelogUnseen = ({
  store,
  entryIds,
}: {
  readonly store: ChangelogSeenStore
  readonly entryIds: ReadonlyArray<string>
}): boolean => hasUnseen({ entryIds, seen: useChangelogSeen(store) })

/**
 * The cursor as it was when the list mounted, for {@link ChangelogView}'s `baseline`, so
 * acknowledging while the list is open does not regroup what the reader is looking at.
 */
export const useChangelogBaseline = (store: ChangelogSeenStore): ChangelogSeen =>
  React.useState(store.read)[0]

type Heading = 'h2' | 'h3' | 'h4' | 'h5' | 'h6'
const heading = (level: number): Heading => `h${Math.min(Math.max(level, 2), 6)}` as Heading

const Heading = ({
  level,
  ...props
}: React.ComponentPropsWithRef<'h2'> & {
  readonly level: number
}) => React.createElement(heading(level), props)

const resolveImageSrc = (src: string): string => src

const part = ({
  name,
  classNames,
}: {
  readonly name: ChangelogPart
  readonly classNames: ChangelogClassNames | undefined
}) => {
  const className = classNames?.[name]
  return {
    'data-changelog-part': name,
    ...(className === undefined ? {} : { className }),
  }
}

/** Picks the images of one viewport, in the requested scheme or both for `prefers-color-scheme`. */
const pickImages = ({
  images,
  options: { viewport, colorScheme },
}: {
  readonly images: ReadonlyArray<PublishedImage>
  readonly options: ChangelogScreenshotOptions
}):
  | { readonly fallback: PublishedImage; readonly dark: PublishedImage | undefined }
  | undefined => {
  const name = viewport ?? images[0]?.viewport
  const candidates = images.filter((image) => image.viewport === name)
  const light = candidates.find((image) => image.scheme === 'light')
  const dark = candidates.find((image) => image.scheme === 'dark')
  if (colorScheme !== undefined) {
    const fixed = (colorScheme === 'dark' ? dark : light) ?? light ?? dark
    return fixed === undefined ? undefined : { fallback: fixed, dark: undefined }
  }
  const fallback = light ?? dark
  return fallback === undefined
    ? undefined
    : { fallback, dark: light === undefined ? undefined : dark }
}

interface RenderContext<Text, Fields> {
  readonly props: ChangelogViewProps<Text, Fields>
  readonly text: (value: Text) => string
  readonly labels: ChangelogLabels
  readonly level: number
}

const EntryItem = <Text, Fields>({
  entry,
  titleRef,
  context: { props, text, labels, level },
}: {
  readonly entry: Entry<Text, Fields>
  readonly titleRef: React.Ref<HTMLHeadingElement> | undefined
  readonly context: RenderContext<Text, Fields>
}) => {
  const meta = props.renderMeta?.(entry)
  const footer = props.renderFooter?.(entry)
  const screenshot =
    props.renderScreenshot !== undefined ? (
      props.renderScreenshot(entry)
    ) : entry.screenshot === undefined ? null : (
      <ChangelogScreenshot
        screenshot={entry.screenshot}
        text={text}
        calloutsLabel={labels.callouts}
        classNames={props.classNames}
        {...props.screenshot}
      />
    )
  return (
    <li data-changelog-entry={entry.id} {...part({ name: 'entry', classNames: props.classNames })}>
      <div {...part({ name: 'meta', classNames: props.classNames })}>
        <time dateTime={entry.date} {...part({ name: 'date', classNames: props.classNames })}>
          {props.formatDate === undefined ? entry.date : props.formatDate(entry.date)}
        </time>
        {meta}
      </div>
      <Heading
        level={level + 1}
        ref={titleRef}
        {...part({ name: 'title', classNames: props.classNames })}
      >
        {text(entry.title)}
      </Heading>
      <p {...part({ name: 'summary', classNames: props.classNames })}>{text(entry.summary)}</p>
      {screenshot}
      {footer}
    </li>
  )
}

const Group = <Text, Fields>({
  kind,
  title,
  entries,
  firstEntryRef,
  context,
}: {
  readonly kind: 'firstVisit' | 'fresh' | 'recent'
  readonly title: string
  readonly entries: ReadonlyArray<Entry<Text, Fields>>
  readonly firstEntryRef: React.Ref<HTMLHeadingElement> | undefined
  readonly context: RenderContext<Text, Fields>
}) => {
  const headingId = React.useId()
  const { classNames } = context.props
  return (
    <section
      aria-labelledby={headingId}
      data-changelog-group={kind}
      {...part({ name: 'group', classNames: classNames })}
    >
      <Heading
        level={context.level}
        id={headingId}
        {...part({ name: 'groupHeading', classNames: classNames })}
      >
        {title}
      </Heading>
      <ol {...part({ name: 'list', classNames: classNames })}>
        {entries.map((entry, index) => (
          <EntryItem
            key={entry.id}
            entry={entry}
            titleRef={index === 0 ? firstEntryRef : undefined}
            context={context}
          />
        ))}
      </ol>
    </section>
  )
}

const serverSeen = (): ChangelogSeen => initialSeen
