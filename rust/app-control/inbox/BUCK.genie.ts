import { cargoBuck2PackageProjection } from '../../buck2-tools/core/cargo-buck2-package-projection.ts'

export default cargoBuck2PackageProjection({
  sourceUrl: import.meta.url,
  buildProduct: true,
  compileTimeResources: [
    { path: 'rust/app-control/inbox/fixtures/seed.json' },
    { path: 'rust/app-control/inbox/fixtures/details.json' },
    { path: 'rust/app-control/inbox/fixtures/remote.json' },
    { path: 'rust/app-control/inbox/fixtures/sync-seed.json' },
  ],
})
