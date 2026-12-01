import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'

import type { Entry } from './contract.ts'
import { ChangelogView, type ChangelogLoad } from './react.tsx'
import { initialSeen } from './seen.ts'

type Kind = 'feature' | 'fix'
const entries: ReadonlyArray<Entry<string, { readonly kind?: Kind | undefined }>> = [
  {
    id: '2026-10-11-context',
    date: '2026-10-11',
    title: 'Context usage',
    summary: 'Context usage is visible in the sidebar.',
    kind: 'feature',
    screenshot: {
      alt: 'Sidebar with the context meter',
      images: [
        { viewport: 'desktop', scheme: 'light', src: 'context-light.png', width: 640, height: 360 },
        { viewport: 'desktop', scheme: 'dark', src: 'context-dark.png', width: 640, height: 360 },
      ],
      callouts: [{ n: 1, caption: 'Context meter' }],
    },
  },
  {
    id: '2026-10-10-preview',
    date: '2026-10-10',
    title: 'Preview workflow',
    summary: 'Preview controls are available.',
  },
  {
    id: '2026-10-09-tree',
    date: '2026-10-09',
    title: 'Tree alignment',
    summary: 'Nested rows now align consistently.',
    kind: 'fix',
  },
]
const ready: ChangelogLoad<(typeof entries)[number]> = { _tag: 'Ready', entries }
const noop = () => undefined

describe('ChangelogView', () => {
  it('first visit never claims a since-last-visit diff', () => {
    const html = renderToStaticMarkup(
      <ChangelogView state={ready} baseline={initialSeen} onRetry={noop} />,
    )
    expect(html).toContain('Recent changes')
    expect(html).not.toContain('New since you last looked')
    expect(html).toMatch(/<time datetime="2026-10-11"/i)
  })

  it('places new entries before acknowledged ones', () => {
    const html = renderToStaticMarkup(
      <ChangelogView
        state={ready}
        baseline={{ visited: true, entryIds: ['2026-10-09-tree'] }}
        onRetry={noop}
      />,
    )
    expect(html.indexOf('New since you last looked')).toBeLessThan(html.indexOf('>Recent<'))
    expect(html.indexOf('Preview workflow')).toBeLessThan(html.indexOf('Tree alignment'))
    expect(html).toMatch(/<section aria-labelledby="([^"]+)"[^>]*><h2 id="\1"/)
  })

  it('renders product slots, labels, heading level and class hooks', () => {
    const html = renderToStaticMarkup(
      <ChangelogView
        state={ready}
        onRetry={noop}
        headingLevel={3}
        labels={{ firstVisit: 'Neuigkeiten' }}
        classNames={{ title: 'entry-title' }}
        renderMeta={(entry) =>
          entry.kind === undefined ? null : <span data-kind={entry.kind}>{entry.kind}</span>
        }
        renderFooter={(entry) => <a href={`/changes/${entry.id}`}>Details</a>}
      />,
    )
    expect(html).toContain('>Neuigkeiten</h3>')
    expect(html).toContain('<h4 data-changelog-part="title" class="entry-title">Context usage</h4>')
    expect(html).toContain('data-kind="fix"')
    expect(html).toContain('href="/changes/2026-10-10-preview"')
  })

  it('renders screenshots with reserved size, both schemes and text callouts', () => {
    const html = renderToStaticMarkup(
      <ChangelogView
        state={ready}
        onRetry={noop}
        screenshot={{ resolveSrc: (src) => `/changelog/${src}` }}
      />,
    )
    expect(html).toMatch(
      /media="\(prefers-color-scheme: dark\)" srcset="\/changelog\/context-dark\.png"/i,
    )
    expect(html).toContain(
      'src="/changelog/context-light.png" width="640" height="360" alt="Sidebar with the context meter" loading="lazy"',
    )
    expect(html).toContain('<ol aria-label="Callouts"')
    expect(html).toContain('<li value="1">Context meter</li>')
    const hidden = renderToStaticMarkup(
      <ChangelogView state={ready} onRetry={noop} renderScreenshot={() => null} />,
    )
    expect(hidden).not.toContain('<img')
  })

  it('resolves localized text through `text`', () => {
    const localized: ChangelogLoad<Entry<{ readonly de: string; readonly en: string }, object>> = {
      _tag: 'Ready',
      entries: [
        {
          id: '2026-10-11-de',
          date: '2026-10-11',
          title: { de: 'Neu', en: 'New' },
          summary: { de: 'Mehr', en: 'More' },
        },
      ],
    }
    const html = renderToStaticMarkup(
      <ChangelogView state={localized} onRetry={noop} text={(value) => value.de} />,
    )
    expect(html).toContain('>Neu</h3>')
    expect(html).not.toContain('New')
  })

  it('has loading, empty and failure states with recovery', () => {
    expect(
      renderToStaticMarkup(<ChangelogView state={{ _tag: 'Loading' }} onRetry={noop} />),
    ).toContain('role="status"')
    expect(
      renderToStaticMarkup(<ChangelogView state={{ _tag: 'Ready', entries: [] }} onRetry={noop} />),
    ).toContain('No changes yet')
    const failed = renderToStaticMarkup(<ChangelogView state={{ _tag: 'Failed' }} onRetry={noop} />)
    expect(failed).toContain('role="alert"')
    expect(failed).toMatch(/<button[^>]*>Retry<\/button>/)
  })
})
