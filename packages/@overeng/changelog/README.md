# @overeng/changelog

Structured, user-facing product changelogs that ship with every build.

- **Entries are typed source files.** `.changelog/YYYY-MM-DD-slug.ts` exports `entry`. The
  filename is the identity: the id and date come from it, never from the body. Entries are decoded
  strictly (unknown keys fail).
- **Products extend the contract.** `makeChangelogContract({ product, text, fields })` chooses the
  text codec (plain strings, or `{ de, en }` for localized products) and adds product fields
  (game tags, contributors, areas).
- **The manifest belongs to a build.** `changelog.v1.json` is stamped with the build's
  `machineVersion`, read from the canonical `build-identity.json` that
  `@overeng/utils/node/vite-build-identity` emits in the same build. A waiting update therefore
  carries exactly its own changelog.
- **Coverage is enforced.** When product source paths change, the change must add an entry, or a
  commit must say `changelog: none — <reason>`.
- **Screenshots are generated, annotated and checked for freshness.** A scene (a Playwright setup
  callback) drives the app. The renderer then draws numbered rings, hand-drawn arrows, freehand
  marks and captions, and captures every configured viewport in light and dark. A content hash of
  the entry, the scene and the declared build inputs shows when images are stale.

## Entry

```ts
// .changelog/2026-11-22-wizard-trump-in-bid.ts
import type { GamesEntrySource } from '../src/platform/changelog/contract.ts'

export const entry = {
  title: { de: 'Trumpf beim Bieten', en: 'Trump while bidding' },
  summary: { de: 'Die Trumpfkarte steht jetzt direkt über deinen Geboten.', en: '…' },
  games: ['wizard'],
  screenshot: {
    alt: { de: 'Gebotsleiste mit Trumpfkarte', en: 'Bid panel with trump card' },
    crop: { target: '[data-testid="wizard-bid-panel"]', padding: 16 },
    annotations: [
      {
        kind: 'ring',
        n: 1,
        target: '[data-testid="wizard-bid-trump"]',
        caption: { de: 'Trumpf', en: 'Trump' },
      },
      { kind: 'arrow', target: '[data-testid="wizard-bid-trump"]', from: { dx: -90, dy: 60 } },
    ],
    inputs: ['src/games/wizard/**'],
  },
} satisfies GamesEntrySource
```

Entry modules contain only data and type-only imports, so the build loads them without a
bundler. Each screenshot entry has a sibling `<id>.scene.ts`:

```ts
export const scene: ChangelogScene<Browser> = async ({ browser, viewport, scheme }) => {
  const page = await newDevice(browser, viewport, 'de', 'scene')
  // … drive the app into the state worth showing
  return page
}
```

Rendered images and their records live in `.changelog/screenshots/` and are committed.

## Annotations

| kind      | draws                                                                                                                                       |
| --------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `ring`    | Numbered hand-drawn ring. Its caption is published in the manifest as `callouts`, so the UI renders it as localized text below the picture. |
| `arrow`   | Hand-drawn arrow ending at the target, starting from an offset to the target's centre.                                                      |
| `mark`    | Freehand `underline`, `highlight` or `scribble` on the target.                                                                              |
| `caption` | A short haloed label burnt into the image beside the target.                                                                                |

Drawing is seeded by entry id and viewport, so re-renders are byte-stable for the same page.

## Wiring

```ts
// changelog.config.ts (product)
export const changelogConfig = {
  contract, // makeChangelogContract(...)
  root: import.meta.dirname,
  sourcePaths: ['src/**'],
  screenshots: { viewports, schemes: ['light', 'dark'], themes, inputs: ['tests/helpers.ts'], renderText: (t) => t.de },
} satisfies ChangelogConfig<LocalizedText, GamesFields>

// vite.config.ts
plugins: [createBuildIdentityPlugin(...), changelogVitePlugin({ config: changelogConfig })]
```

- `@overeng/changelog/vite`: `changelogVitePlugin` emits the manifest and content-hashed
  `changelog/*.png` in builds and serves both from source in dev.
- `@overeng/changelog/node`: `checkChangelog({ config, base })` runs entry validation, the
  coverage check against `git merge-base base HEAD`, and screenshot freshness; wire it into the
  product's lint gate. `renderScreenshots({ config, browser })` (re)renders images from a
  Playwright run.
- `@overeng/changelog`: the isomorphic contract, compiler, coverage rules and annotation drawing.

Screenshots are meant to load lazily. Keep `changelog/` images out of service-worker precaches;
the manifest itself is small and belongs in the precache.

## Publication boundaries and cross-language builds

This package is for **product changelogs**, not release notes for infrastructure or agents.
Core content is title, summary and an optional screenshot; audience, kind, links and contributors
belong in the product's `fields` schema. Fractal and Vista adoption and native Swift/Rust readers
are separate migrations.
Optional product fields must use `Schema.optionalKey`, not `Schema.optional` or `UndefinedOr`.
Contract construction walks the encoded shape, including nested objects, arrays, unions and
transformations, and rejects `undefined`: published schemas and decoders must agree on `null`.

Products can name publication projections in their configuration:

```ts
projections: {
  public: {
    include: (entry) => entry.audience === 'public',
    forbid: (entry) => entry.private === true,
  },
}
```

`include` selects entries only when it returns `true`; `forbid` is an independent guard on
selected entries and permits publication only when it returns `false`. A forbidden selected entry
**fails compilation**, rather than silently disappearing. Predicates receive strictly decoded
authored entries and should be pure. Excluded entries publish neither text nor screenshot assets.
The low-level compiler with no projection emits the complete manifest.
The pure `compileChangelog({ contract, registrations, machineVersion, projection? })`
accepts a projection object. Node `buildChangelog` and `changelogVitePlugin` accept either a
projection object or explicit `'all'`. If `config.projections` has keys, these shared build paths
reject an omitted selection before loading any entry, including in Vite development mode.

The `changelog` bin uses Effect v4 CLI and the existing Node loader. A trusted executable config
module exports `changelogConfig` (also accepts `config` or default); its product root is absolute.
Use Bun or a Node version supporting TypeScript modules for source configurations and entries,
or point the CLI at compiled JavaScript. Cargo/Buck, Xcode and Vite builds can invoke:

```sh
changelog build --config ./changelog.config.ts --version "$MACHINE_VERSION" --out ./dist --projection public
changelog schema --config ./changelog.config.ts --out ./dist/changelog.v1.schema.json
changelog check --config ./changelog.config.ts --base origin/main
```

`build` writes `changelog.v1.json` and its selected content-hashed screenshot assets.
Use a clean output directory for each build: the CLI does not delete assets from earlier builds.
If configuration declares projections, `build` requires an explicit `--projection`.
Use `--projection all` intentionally to publish the complete manifest; `all` is reserved.
Expected CLI failures print concise diagnostics and exit nonzero.
`schema` publishes the product-specialized JSON Schema (draft 2020-12); the same object is
available as `manifestJsonSchema(contract)`. Native consumers read the versioned manifest and
validate against this schema without loading TypeScript or Effect.
`check` validates entries and screenshot freshness and checks Git changes since the merge-base
with the supplied base, including local changes. Only an **added** entry satisfies coverage:
editing, renaming or deleting an old entry does not. Otherwise a commit must include
`changelog: none — reason`; product source globs determine when coverage is required.

## Seen state and React presentation

`@overeng/changelog/seen` has no framework dependency. It tracks acknowledged entry ids by
**product + stable channel**, never build version. Membership survives skipped builds and
rollbacks; first visits are distinct from returning readers.

```ts
import { makeSeenStore } from '@overeng/changelog/seen'

const seen = makeSeenStore({ product: 'my-product', channel: 'stable', storage: localStorage })
seen.acknowledge(manifest.entries.map((entry) => entry.id))
```

`groupEntries({ entries, baseline })` separates first-visit content or fresh/recent entries.
The pure helpers also use named arguments: `unseenEntries({ entries, seen })`,
`hasUnseen({ entryIds, seen })`, `acknowledgeEntryIds({ entryIds, seen })`, and
`mergeSeen({ left, right })`.
The store merges previously stored acknowledgements before writing, notifies same-tab listeners
and listens for cross-tab storage events. Web Storage is not an atomic multi-tab transaction.
Blocked/corrupt storage falls back to unread state, and failed writes retain session memory.
When adopting existing persistence, pass `legacy: () => decodedCursor` to `makeSeenStore`.
The host extracts and validates its old cursor (including any persistence envelope); the store
merges it without knowing product storage keys or formats. Acknowledgements write the merged
cursor to the new key; the host decides when its legacy reader can be removed.

`@overeng/changelog/react` requires the optional peers `react`, `react-dom` and
`react-aria-components`; importing core or seen does not load React.

```tsx
import { ChangelogView, useChangelogBaseline, useChangelogUnseen } from '@overeng/changelog/react'

const baseline = useChangelogBaseline(seen)
const unread = useChangelogUnseen({ store: seen, entryIds: manifest.entries.map((entry) => entry.id) })
// Inside a host-owned dialog or page:
<ChangelogView state={{ _tag: 'Ready', entries: manifest.entries }} baseline={baseline} onRetry={reloadManifest} />
```

The host owns loading, dialog lifecycle and when to acknowledge. `useChangelogSeen` subscribes
to the cursor; `useChangelogBaseline` freezes the mount-time baseline so an acknowledgement
doesn't regroup the open list. `ChangelogView` requires `onRetry` (the host's manifest reload action) and accepts loading/failure/ready states,
localized `text`, overridable `labels`, `formatDate`, `renderMeta`, `renderFooter` and
`renderScreenshot` slots. Deployment mapping, kind labels and private badges stay in products.
The default screenshot view is lazy, reserves intrinsic dimensions and renders callouts as text.
Use `classNames` or `[data-changelog-part]` for styling; apply `max-inline-size: 100%; block-size:
auto` to the image part. There are no product tokens or default theme.
