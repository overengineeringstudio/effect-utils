# Inactive library and VM regression runner only: no socket, unit or service export.
{ pkgs }:
let
  sources = [ "worktree-holder-evidence-digest.rs" ] ++ map (suffix: "worktree-holder-proc${suffix}.rs") [
    ""
    "-linux"
    "-objects"
    "-process"
    "-scopes"
    "-tests"
  ];
in
pkgs.runCommand "worktree-holder-proc"
  {
    nativeBuildInputs = [
      pkgs.rustc
      pkgs.stdenv.cc
    ];
    meta = {
      description = "Read-only Linux proc generation, task and resource census primitives";
      platforms = [
        "x86_64-linux"
        "aarch64-linux"
      ];
    };
  }
  ''
    ${pkgs.lib.concatMapStringsSep "\n" (
      name: "cp ${./. + "/${name}"} ${pkgs.lib.escapeShellArg name}"
    ) sources}
    mkdir -p "$out/lib" "$out/libexec" "$out/share/worktree-holder-proc"
    $CC -std=c11 -O2 -Wall -Wextra -Werror -pthread \
      ${./worktree-holder-proc-memory-fixture.c} \
      -o "$out/libexec/worktree-holder-proc-memory-fixture"
    HOLDER_MEMORY_FIXTURE="$out/libexec/worktree-holder-proc-memory-fixture" \
      rustc --edition=2024 -D warnings --test worktree-holder-proc.rs -o proc-tests
    ./proc-tests
    rustc --edition=2024 -D warnings --crate-name worktree_holder_proc --crate-type rlib worktree-holder-proc.rs -o "$out/lib/libworktree_holder_proc.rlib"
    cp worktree-holder-proc*.rs worktree-holder-evidence-digest.rs "$out/share/worktree-holder-proc/"
    cp ${./worktree-holder-proc-memory-fixture.c} "$out/share/worktree-holder-proc/"
    cp proc-tests "$out/libexec/worktree-holder-proc-tests"
  ''
