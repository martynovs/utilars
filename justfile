# cargo-crap file excludes. Globs are relative to the workspace root (`--path` defaults to `.`):
# excludes generated code, tests, examples/benches, dev-only `xtask/**`, and thin CLI entrypoints.
crap_excludes := "--exclude '**/examples/**' --exclude '**/benches/**' --exclude '**/tests/**' --exclude '**/generated.rs' --exclude 'crates/utila-mock/src/generated/**' --exclude 'xtask/**' --exclude 'crates/utilars/src/main.rs' --exclude 'crates/utilars/src/cli_format.rs' --exclude 'crates/utila-mock/src/main.rs'"

# CRAP threshold read straight from `.cargo-crap.toml` (the same source cargo-crap uses), so the
# gate predicate can't drift from the report. Falls back to cargo-crap's built-in default (30).
crap_threshold := shell("v=$(grep -E '^threshold[[:space:]]*=' .cargo-crap.toml 2>/dev/null | sed -E 's/[^0-9]+//g'); echo ${v:-30}")

# Clippy the whole workspace with the pedantic lints (generated.rs self-allows; see AGENTS.md).
clippy:
  @cargo clippy --workspace --all-targets

# Run every job of .github/workflows/ci.yml locally, with the same flags (RUSTFLAGS=-D warnings
# turns every warning into an error). Run this before pushing; keep it in step with ci.yml.
# Needs the MSRV toolchain: `rustup toolchain install 1.91.0 --profile minimal`.
ci:
  #!/usr/bin/env bash
  set -euo pipefail
  mkdir -p tmp
  export RUSTFLAGS="-D warnings"
  echo "== rustfmt";        cargo fmt --all --check
  echo "== clippy";         cargo clippy --workspace --all-targets
  echo "== test";           cargo test --workspace
  echo "== msrv (1.91)";    RUSTFLAGS="" rustup run 1.91.0 cargo check -p utilars --locked
  echo "== codegen drift"
  # Regenerate hermetically and compare with what is on disk now (CI compares with the commit).
  cp crates/utilars/src/generated.rs tmp/generated.before.rs
  cp openapi/utila.v2.meta.json tmp/meta.before.json
  RUSTFLAGS="" cargo xtask gen
  cmp crates/utilars/src/generated.rs tmp/generated.before.rs
  cmp openapi/utila.v2.meta.json tmp/meta.before.json
  echo "== crap + coverage"; just gate
  echo "== all CI jobs passed"

# Run the demo CLI (binary `utilars`). Reads creds from env; pass args after the recipe, e.g. `just cli vaults`.
cli *args:
  @cargo run --quiet -p utilars --bin utilars -- {{ args }}

# Regenerate the utila-mock control-plane Rust server & client from testapi/*.tsp.
gen-testapi:
  @cd testapi && npm run build
  @rustfmt --edition 2021 crates/utila-mock/src/generated/types.rs crates/utila-mock/src/generated/axum.rs crates/utila-mock/src/generated/client.rs

# Generate a cargo-crap CRAP report (cyclomatic complexity x test coverage).
crap:
  #!/usr/bin/env bash
  set -euo pipefail
  mkdir -p tmp
  # Homebrew's rustc ships no llvm-tools component; if a standalone
  # llvm-profdata is on PATH, point cargo-llvm-cov at it.
  if command -v llvm-profdata >/dev/null 2>&1; then
    export LLVM_COV="$(command -v llvm-cov)"
    export LLVM_PROFDATA="$(command -v llvm-profdata)"
  fi
  cargo llvm-cov --workspace --lcov --output-path tmp/lcov.info
  cargo crap --lcov tmp/lcov.info {{ crap_excludes }}

# CI gate: workspace coverage + CRAP against the committed baseline.
crap-ci:
  #!/usr/bin/env bash
  set -euo pipefail
  mkdir -p tmp
  if command -v llvm-profdata >/dev/null 2>&1; then
    export LLVM_COV="$(command -v llvm-cov)"
    export LLVM_PROFDATA="$(command -v llvm-profdata)"
  fi
  # Reuse an already-collected tmp/lcov.info when REUSE_LCOV is set (see `gate`); else
  # run the instrumented suite ourselves.
  if [ -z "${REUSE_LCOV:-}" ]; then
    cargo llvm-cov --workspace --lcov --output-path tmp/lcov.info
  fi
  cargo crap --lcov tmp/lcov.info {{ crap_excludes }} \
    --baseline .cargo-crap.json --format json --output tmp/crap-delta.json
  # Predicate: any "regressed" entry, OR any "new" entry whose CRAP
  # exceeds the threshold.
  BAD=$(jq --argjson t {{ crap_threshold }} \
    '[.entries[] | select(.status == "regressed" or (.status == "new" and .crap > $t))] | length' \
    tmp/crap-delta.json)
  if [ "$BAD" -gt 0 ]; then
    echo "CRAP gate FAILED: $BAD offending entries (regressed or new-over-threshold)"
    jq --argjson t {{ crap_threshold }} \
      '.entries | map(select(.status == "regressed" or (.status == "new" and .crap > $t))) | sort_by(-.crap) | .[] | {status, function, file, line, crap, cyclomatic, coverage}' \
      tmp/crap-delta.json
    exit 1
  fi
  echo "CRAP gate PASSED: no regressions, no new over-threshold functions"

# Both coverage gates off ONE instrumented run: the CRAP baseline gate (`crap-ci`) and the
# per-function coverage histogram + 90% floor (`coverage`). Running those two recipes back to
# back re-runs the slow llvm-cov suite twice; this collects coverage once (`--no-report`) and
# both gates reuse it via REUSE_LCOV.
gate:
  #!/usr/bin/env bash
  set -euo pipefail
  mkdir -p tmp
  if command -v llvm-profdata >/dev/null 2>&1; then
    export LLVM_COV="$(command -v llvm-cov)"
    export LLVM_PROFDATA="$(command -v llvm-profdata)"
  fi
  # Collect coverage once; the `report` calls in the gates below reuse this profile data.
  cargo llvm-cov --workspace --no-report
  cargo llvm-cov report --lcov --output-path tmp/lcov.info
  REUSE_LCOV=1 just crap-ci
  REUSE_LCOV=1 just coverage

# Regenerate the committed CRAP baseline (`.cargo-crap.json`).
crap-baseline:
  #!/usr/bin/env bash
  set -euo pipefail
  mkdir -p tmp
  if command -v llvm-profdata >/dev/null 2>&1; then
    export LLVM_COV="$(command -v llvm-cov)"
    export LLVM_PROFDATA="$(command -v llvm-profdata)"
  fi
  cargo llvm-cov --workspace --lcov --output-path tmp/lcov.info
  cargo crap --lcov tmp/lcov.info {{ crap_excludes }} \
    --format json --output tmp/crap-full.json
  WS_ROOT="$(pwd)"
  jq --argjson t {{ crap_threshold }} --arg ws "$WS_ROOT/" \
    '.entries |= (map(select(.crap > $t)) | map(.file |= sub("^" + $ws; "")))' \
    tmp/crap-full.json > .cargo-crap.json
  KEPT=$(jq '.entries | length' .cargo-crap.json)
  echo "Wrote .cargo-crap.json with $KEPT over-threshold entries"

# Per-file + per-function coverage histogram; exits non-zero if any function is below 90%.
coverage:
  #!/usr/bin/env bash
  set -euo pipefail
  # NOTE: cargo-crap's `coverage` column is a PERCENTAGE (0-100), not a fraction — the threshold
  # predicate is `.coverage < 90`, NOT `< 0.90` (which tests 0.9% and passes everything).
  mkdir -p tmp
  if command -v llvm-profdata >/dev/null 2>&1; then
    export LLVM_COV="$(command -v llvm-cov)"
    export LLVM_PROFDATA="$(command -v llvm-profdata)"
  fi
  # Reuse an already-collected tmp/lcov.info + profile when REUSE_LCOV is set (see `gate`);
  # else run the instrumented suite ourselves. The `report` below reuses the profile either way.
  if [ -z "${REUSE_LCOV:-}" ]; then
    cargo llvm-cov --workspace --lcov --output-path tmp/lcov.info >/dev/null
  fi
  cargo crap --lcov tmp/lcov.info {{ crap_excludes }} --format json --output tmp/crap-now.json >/dev/null
  echo "PER-FILE LINE COVERAGE (source, excl. generated, CLI bins, xtask, tests)"
  echo "─────────────────────────────────────────────────────────────────────"
  cargo llvm-cov report --summary-only --ignore-filename-regex 'generated\.rs|utila-mock/src/generated/|xtask/|tests/|utilars/src/main\.rs|utilars/src/cli_format\.rs|utila-mock/src/main\.rs' \
  | awk '$1 ~ /\.rs$/ { cov=$10; gsub(/%/,"",cov); b=int(cov/2.5); s=""; for(i=0;i<b;i++)s=s"█"; printf "  %-25s %6.2f  %s\n",$1,cov,s }'
  echo ""
  echo "PER-FUNCTION COVERAGE DISTRIBUTION (threshold = 90%)"
  echo "─────────────────────────────────────────────────────────────────"
  # Bar = bucket's share of all functions, scaled to a 50-wide axis: round(50 * count/total).
  jq -r '
     def lpad($w): tostring as $s | ($w - ($s|length)) as $p | (if $p>0 then " "*$p else "" end) + $s;
     [.entries[].coverage] as $c | ($c|length) as $tot | [
       ["  <60%",([$c[]|select(.<60)]|length)],
       ["60-69%",([$c[]|select(.>=60 and .<70)]|length)],
       ["70-79%",([$c[]|select(.>=70 and .<80)]|length)],
       ["80-89%",([$c[]|select(.>=80 and .<90)]|length)],
       ["90-99%",([$c[]|select(.>=90 and .<100)]|length)],
       ["  100%",([$c[]|select(.>=100)]|length)]
     ][] | .[1] as $n | (if $tot>0 then (50*$n/$tot|round) else 0 end) as $bars
     | "  \(.[0]) \($n|lpad(4))  \(if $bars>0 then "▓"*$bars else "" end)"
   ' tmp/crap-now.json
  echo ""
  UNDER=$(jq -r '[.entries[]|select(.coverage != null and .coverage<90)]|length' tmp/crap-now.json)
  if [ "$UNDER" -gt 0 ]; then
    echo "THRESHOLD VIOLATIONS (<90% line coverage):"
    jq -r '.entries[]|select(.coverage != null and .coverage<90)|"  \(.coverage)%  \(.function)  [\(.file|sub(".*/";""))]"' tmp/crap-now.json | sort -n
    exit 1
  fi
  echo "Threshold OK: every function ≥90% line coverage"

# List hand-written .rs files (crates, xtask) over 30k — a "consider splitting" smell.
large-files:
  #!/usr/bin/env bash
  set -euo pipefail
  # generated.rs and crates/utila-mock/src/generated/* are machine-generated and intentionally large.
  found=$(find crates xtask/src -type f -name '*.rs' ! -name 'generated.rs' ! -path 'crates/utila-mock/src/generated/*' -size +30k)
  if [ -z "$found" ]; then
    echo "(no hand-written source file over 30k)"
  else
    # `wc -lc` → lines + bytes; sort by size (bytes), print both.
    echo "$found" | xargs wc -lc | grep -v ' total$' | sort -rnk2 \
      | awk '{printf "  %6s lines  %7.1f KB  %s\n",$1,$2/1024,$3}'
    exit 1
  fi

# Clean ./tmp directory.
clean:
  @rm -rf tmp build
  @mkdir -p tmp build
