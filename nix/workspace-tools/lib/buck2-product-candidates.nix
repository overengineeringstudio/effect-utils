# Wrap the tracked Buck JavaScript products into the public flake packages.
#
# One candidate per public flake attribute. Every candidate states the exact
# capability, external-module and environment contract its wrapper realizes, so
# a product whose bytes start asking for something else fails the import
# instead of the program: the expectations here and the descriptor in
# `nix/buck2-products/manifest.json` must agree.
{
  pkgs,
  products,
  nativeProducts,
  typeProofCompilerBin,
  oxfmtPkg ? pkgs.oxfmt,
  gitRev ? "unknown",
  commitTs ? 0,
  dirty ? false,
}:

let
  importProduct = import ./javascript-product-import.nix { inherit pkgs; };
  publicationOwner = import ../../buck2-publication-owner.nix { inherit pkgs; };
  publicationOwnerLibrary = "${publicationOwner}/lib/${publicationOwner.libraryName}";
  opentuiCoreNative = import ../../opentui-core-native.nix { inherit pkgs; };
  opentuiCoreExternalModules = [
    "@opentui/core-darwin-arm64"
    "@opentui/core-darwin-x64"
    "@opentui/core-linux-arm64"
    "@opentui/core-linux-arm64-musl"
    "@opentui/core-linux-x64"
    "@opentui/core-linux-x64-musl"
    "@opentui/core-win32-arm64"
    "@opentui/core-win32-x64"
  ];
  # The stamp every CLI's `resolveCliVersion()` parses for human-readable
  # version output. Buck produces platform-invariant bytes, so the host-facing
  # build identity is supplied by this wrapper rather than baked into them.
  buildStamp = builtins.toJSON {
    type = "nix";
    version = "0.1.0";
    rev = gitRev;
    inherit commitTs dirty;
  };
  mk =
    name: options:
    importProduct (
      {
        inherit (products.${name})
          artifact
          descriptor
          descriptorContent
          expectedDescriptorSha256
          expectedModuleSha256
          sourceImport
          ;
        expectedProductName = name;
      }
      // options
    );

  ai-gateway-edge = mk "ai-gateway-edge" {
    binaryName = "ai-gateway-edge";
    expectedProductKind = "cli";
    generateCompletions = false;
    smokeTestArgs = [ "--help" ];
  };

  genieProviders = (import ./javascript-capability-providers.nix { lib = pkgs.lib; }) {
    required = (builtins.fromJSON products.genie.descriptorContent).externalCapabilities;
    providers = {
      actionlint = {
        capability = "actionlint";
        environment.GENIE_ACTIONLINT_BIN = "${pkgs.actionlint}/bin/actionlint";
      };
      effect-tsgo = {
        capability = "effect-tsgo";
        environment.GENIE_EXPORT_TYPE_PROOF_COMPILER = typeProofCompilerBin;
      };
      gh = {
        capability = "gh";
        pathPackages = [ pkgs.gh ];
      };
      opentui-core-native = {
        capability = "opentui-core-native";
        nativeNodePackages = opentuiCoreNative.packages;
        externalModules = opentuiCoreExternalModules;
      };
      oxfmt = {
        capability = "oxfmt";
        pathPackages = [ oxfmtPkg ];
      };
      typescript-api-server = {
        capability = "typescript-api-server";
        environment.GENIE_TYPESCRIPT_API_SERVER = "${nativeProducts.typescript-api-server}/bin/typescript-api-server";
      };
    };
  };

  # `oxfmt` is on PATH because genie calls the executable formatter interface.
  # `actionlint`, the export type-proof compiler and the matching TypeScript API
  # server are absolute binaries, so generated-file checks never depend on PATH.
  genie = pkgs.lib.makeOverridable (options: mk "genie" options) {
    binaryName = "genie";
    environment = genieProviders.environment // {
      CLI_BUILD_STAMP = buildStamp;
      BUCK2_EDITOR_PUBLICATION_OWNER_LIBRARY = publicationOwnerLibrary;
      # Bun caches plugin-linked imports without the invoking workspace's lock.
      BUN_RUNTIME_TRANSPILER_CACHE_PATH = "0";
    };
    expectedExternalCapabilities = genieProviders.capabilities;
    expectedExternalModules = genieProviders.externalModules;
    expectedProductKind = "cli";
    nativeNodePackages = genieProviders.nativeNodePackages;
    pathPackages = genieProviders.pathPackages;
    smokeTestArgs = [ "--dry-run" ];
  };
  genie-bootstrap-closure-check = mk "genie-bootstrap-closure-check" {
    environment.GENIE_TYPESCRIPT_API_SERVER = "${nativeProducts.typescript-api-server}/bin/typescript-api-server";
    binaryName = "genie-bootstrap-closure-check";
    expectedProductKind = "cli";
    expectedExternalCapabilities = [ "typescript-api-server" ];
    smokeTestArgs = [ "--help" ];
  };
  ci-tools = mk "ci-tools" {
    binaryName = "ci-tools";
    environment.CLI_BUILD_STAMP = buildStamp;
    expectedProductKind = "cli";
    smokeTestArgs = [ "--help" ];
  };
  gh-ci-utils = mk "gh-ci-utils" {
    binaryName = "gh-ci-utils";
    environment.CLI_BUILD_STAMP = buildStamp;
    expectedExternalCapabilities = [
      "gh"
      "git"
      "node"
    ];
    expectedProductKind = "cli";
    pathPackages = [
      pkgs.gh
      pkgs.git
      pkgs.nodejs
    ];
    smokeTestArgs = [ "--version" ];
  };
  megarepoProviders = (import ./javascript-capability-providers.nix { lib = pkgs.lib; }) {
    required =
      if products.megarepo.sourceImport != null then
        [
          "coreutils"
          "getconf"
          "git"
          "nix"
          "worktree-lease"
          "worktree-teardown"
        ]
      else
        (builtins.fromJSON products.megarepo.descriptorContent).externalCapabilities;
    providers = {
      coreutils = {
        capability = "coreutils";
        pathPackages = [ pkgs.coreutils ];
      };
      getconf = {
        capability = "getconf";
        environment.MR_GETCONF_BIN =
          if pkgs.stdenv.hostPlatform.isDarwin then "/usr/bin/getconf" else "${pkgs.glibc.bin}/bin/getconf";
      };
      git = {
        capability = "git";
        pathPackages = [ pkgs.git ];
      };
      nix = {
        capability = "nix";
        pathPackages = [ pkgs.nix ];
      };
      worktree-lease = {
        capability = "worktree-lease";
        environment.WORKTREE_LEASE_BIN = "${nativeProducts.worktree-lease}/bin/worktree-lease";
      };
      worktree-teardown = {
        capability = "worktree-teardown";
        environment.WORKTREE_TEARDOWN_BIN = "${
          import ../../worktree-teardown.nix {
            inherit pkgs;
            buck2 = import ../../buck2.nix { inherit pkgs; };
          }
        }/bin/worktree-teardown";
      };
    };
  };
  megarepoExecutable = mk "megarepo" {
    binaryName = "mr";
    # Avoid Bun's runtime ancestor enumeration of the shared /nix/store directory.
    compile = true;
    environment = megarepoProviders.environment // {
      CLI_BUILD_STAMP = buildStamp;
      BUCK2_EDITOR_PUBLICATION_OWNER_LIBRARY = publicationOwnerLibrary;
    };
    expectedExternalCapabilities = megarepoProviders.capabilities;
    expectedProductKind = "cli";
    pathPackages = megarepoProviders.pathPackages;
    smokeTestArgs = [ "--help" ];
  };
  megarepo = megarepoExecutable.overrideAttrs (previous: {
    buildCommand = previous.buildCommand + ''
      install -m 0444 ${../../../. + "/packages/@overeng/megarepo/src/store/store-pool-quarantine.py"} "$out/libexec/mr-pool-quarantine.py"
      install -m 0444 ${../../../. + "/packages/@overeng/megarepo/src/store/store-pool-plain-materialize.py"} "$out/libexec/mr-pool-plain-materialize.py"
      install -m 0444 ${builtins.path { path = ../../../. + "/packages/@overeng/megarepo/src/cli/commands/store/mr-pool-plain@.service"; name = "mr-pool-plain-unit.service"; }} "$out/libexec/mr-pool-plain@.service"
    '';
  });
  tui-stories = mk "tui-stories" {
    binaryName = "tui-stories";
    environment.CLI_BUILD_STAMP = buildStamp;
    expectedProductKind = "cli";
    smokeTestArgs = [ "--help" ];
  };
  # `notion` is one binary composed from two products: the main CLI and the
  # datasource-sync runtime that owns the `notion db <verb>` surface.
  notionMain = mk "notion-cli" {
    binaryName = "notion-main";
    environment.CLI_BUILD_STAMP = buildStamp;
    expectedProductKind = "cli";
    generateCompletions = false;
  };
  notionDb = mk "notion-db-runtime" {
    binaryName = "notion-db-runtime";
    environment.CLI_BUILD_STAMP = buildStamp;
    expectedExternalCapabilities = [ "opentui-core-native" ];
    # The exact bare imports this product's bytes leave for the host:
    # `@opentui/core` dispatches to one of its platform packages at run time,
    # and the whole family is listed because the bytes are the same on every
    # host. Sourced from the tracked descriptor, so a change in what the
    # product asks for fails the import instead of the program.
    expectedExternalModules = opentuiCoreExternalModules;
    expectedProductKind = "cli";
    generateCompletions = false;
    nativeNodePackages = opentuiCoreNative.packages;
  };
  notion-cli =
    pkgs.runCommand "notion-cli-buck2-candidate"
      {
        nativeBuildInputs = [ pkgs.makeWrapper ];
        meta.mainProgram = "notion";
      }
      ''
        mkdir -p "$out/bin"
        makeWrapper ${notionMain}/bin/notion-main "$out/bin/notion" \
          --run 'if [ "$#" -gt 1 ] && [ "$1" = db ]; then case "$2" in init|pull|push|sync|export|status|conflicts|forget|restore|doctor) shift; exec ${notionDb}/bin/notion-db-runtime "$@";; esac; fi'
        "$out/bin/notion" md --help >/dev/null
        db_output="$($out/bin/notion db sync --help 2>&1 || true)"
        # Avoid an early-closing grep pipe: long help output can SIGPIPE printf under pipefail.
        # https://github.com/overengineeringstudio/effect-utils/issues/2690
        case "$db_output" in *'Reconcile an established workspace'*) ;; *) exit 1 ;; esac
        mkdir -p "$out/share/fish/vendor_completions.d" "$out/share/bash-completion/completions" "$out/share/zsh/site-functions"
        for shell in fish bash zsh; do
          case "$shell" in
            fish) target="$out/share/fish/vendor_completions.d/notion.fish" ;;
            bash) target="$out/share/bash-completion/completions/notion" ;;
            zsh) target="$out/share/zsh/site-functions/_notion" ;;
          esac
          "$out/bin/notion" --completions "$shell" > "$target" 2>/dev/null || rm -f "$target"
        done
      '';
  notion-md = mk "notion-md" {
    binaryName = "notion-md";
    environment.CLI_BUILD_STAMP = buildStamp;
    expectedProductKind = "cli";
    smokeTestArgs = [ "--help" ];
  };
  # The CLI shells out to `npm`, so the wrapper guarantees node/npm on PATH
  # rather than inheriting whatever the calling repo happens to expose.
  npm-release = mk "npm-release" {
    binaryName = "npm-release";
    environment.CLI_BUILD_STAMP = buildStamp;
    expectedExternalCapabilities = [ "npm" ];
    expectedProductKind = "cli";
    pathPackages = [ pkgs.nodejs ];
    smokeTestArgs = [ "--help" ];
  };
  # These are module products, not CLIs: consumers import the files. The
  # composed package publishes stable paths for both oxlint plugin entries and
  # keeps their independently attested product boundaries visible in passthru.
  oxcConfigModule = mk "oxc-config" {
    expectedProductKind = "module";
    generateCompletions = false;
  };
  oxcConfigStylexUpstreamModule = mk "oxc-config-stylex-upstream-plugin" {
    expectedProductKind = "module";
    generateCompletions = false;
  };
  oxcConfigModulePath = (builtins.fromJSON products.oxc-config.descriptorContent).modulePath;
  oxcConfigStylexUpstreamModulePath =
    (builtins.fromJSON products.oxc-config-stylex-upstream-plugin.descriptorContent).modulePath;
  oxc-config =
    pkgs.runCommand "oxc-config-buck2-candidate"
      {
        passthru = {
          pluginPath = "${oxcConfigModule}/libexec/${oxcConfigModulePath}";
          stylexUpstreamPluginPath = "${oxcConfigStylexUpstreamModule}/libexec/${oxcConfigStylexUpstreamModulePath}";
        };
      }
      ''
        mkdir -p "$out/lib"
        ln -s ${oxcConfigModule}/libexec/${oxcConfigModulePath} "$out/lib/oxc-config.js"
        ln -s ${oxcConfigStylexUpstreamModule}/libexec/${oxcConfigStylexUpstreamModulePath} "$out/lib/stylex-upstream-plugin.js"
        ${pkgs.nodejs_24 or pkgs.nodejs}/bin/node -e 'Promise.all(process.argv.slice(1).map((path) => import(path)))' \
          "$out/lib/oxc-config.js" "$out/lib/stylex-upstream-plugin.js"
      '';
  # A candidate exists only when every product it composes is published, so an
  # unpublished product surfaces as a missing attribute instead of a candidate
  # wired to absent bytes.
  requiredProducts = {
    ai-gateway-edge = [ "ai-gateway-edge" ];
    ci-tools = [ "ci-tools" ];
    genie = [ "genie" ];
    genie-bootstrap-closure-check = [ "genie-bootstrap-closure-check" ];
    gh-ci-utils = [ "gh-ci-utils" ];
    megarepo = [ "megarepo" ];
    notion-cli = [
      "notion-cli"
      "notion-db-runtime"
    ];
    notion-md = [ "notion-md" ];
    npm-release = [ "npm-release" ];
    oxc-config = [
      "oxc-config"
      "oxc-config-stylex-upstream-plugin"
    ];
    tui-stories = [ "tui-stories" ];
  };
  candidates = {
    inherit
      ai-gateway-edge
      ci-tools
      genie
      genie-bootstrap-closure-check
      gh-ci-utils
      megarepo
      notion-cli
      notion-md
      npm-release
      oxc-config
      tui-stories
      ;
  };
in
pkgs.lib.filterAttrs (
  name: _: pkgs.lib.all (product: products ? ${product}) requiredProducts.${name}
) candidates
