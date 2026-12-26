#!/usr/bin/env bash
# One-command end-to-end run: Anvil + Payroof + nlh in Docker Compose, then the simulator.
#   e2e/run.sh [simulate args...]        e.g.  e2e/run.sh --players 20 --duration-secs 120 --seed 7
# Env: E2E_KEEP=1 keep the stack up afterwards; E2E_UNTIL=bootstrap|nlh stop after that phase
#      (no simulation); PAYROOF_IMAGE (default payroof:local); NLH_IMAGE (prebuilt image, skips
#      the build); PROJECT_MODE=create2|bip32 (default create2); E2E_BIN (prebuilt harness, absolute path); SOLC (optional solc binary).
set -euo pipefail
cd "$(dirname "$0")"
E2E_DIR=$PWD
RUN=$E2E_DIR/target/run
LOGS=$E2E_DIR/target/logs
BIN=${E2E_BIN:-$E2E_DIR/target/release/nlh-e2e}
export CARGO_TARGET_DIR=$E2E_DIR/target
export PATH="$HOME/.cargo/bin:$PATH"
export PAYROOF_IMAGE=${PAYROOF_IMAGE:-payroof:local}
PROJECT=nlh-e2e
MODE=${PROJECT_MODE:-create2}
UNTIL=${E2E_UNTIL:-sim}
STATUS=1

say() { printf '==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
dc() { docker compose --env-file "$RUN/stack.env" -f "$E2E_DIR/compose.yaml" "$@"; }
host_port() { dc port "$1" "$2" | tail -1 | sed 's/.*://'; }

cleanup() {
  if [ "$STATUS" -ne 0 ] && [ -f "$RUN/stack.env" ]; then
    mkdir -p "$LOGS"
    for s in anvil payroof nlh webhook-placeholder; do dc logs --no-color --no-log-prefix "$s" > "$LOGS/$s.log" 2>&1 || true; done
    dc ps -a > "$LOGS/ps.txt" 2>&1 || true
    printf 'FAILED: container logs in %s\n' "$LOGS" >&2
  fi
  if [ "${E2E_KEEP:-0}" = 1 ] && [ "$STATUS" -eq 0 ]; then
    say "stack left running (E2E_KEEP=1); stop with: docker compose -p $PROJECT down -v"
  elif [ -f "$RUN/stack.env" ]; then
    dc down -v --remove-orphans > /dev/null 2>&1 || true
  fi
}
trap 'cleanup' EXIT
trap 'STATUS=1; exit 130' INT TERM

# --- prerequisites -----------------------------------------------------------------------
for c in docker cargo openssl sed; do command -v "$c" > /dev/null || die "missing prerequisite: $c"; done
docker compose version > /dev/null 2>&1 || die "docker compose plugin missing"
docker info > /dev/null 2>&1 || die "docker daemon not reachable"
docker image inspect "$PAYROOF_IMAGE" > /dev/null 2>&1 \
  || die "image $PAYROOF_IMAGE not found: build it with 'docker build -t payroof:local <payroof checkout>' or set PAYROOF_IMAGE"
docker image inspect ghcr.io/foundry-rs/foundry:latest > /dev/null 2>&1 \
  || docker pull -q ghcr.io/foundry-rs/foundry:latest > /dev/null

mkdir -p "$RUN" "$LOGS"
rm -f "$LOGS"/*.log "$LOGS/ps.txt" "$RUN"/bootstrap.env "$E2E_DIR/target/report.json"

# --- harness binary + secrets ------------------------------------------------------------
if [ -n "${E2E_BIN:-}" ]; then
  [[ "$BIN" = /* && -f "$BIN" && -x "$BIN" ]] || die "E2E_BIN must be an absolute path to an executable"
  say "using prebuilt harness"
else
  say "building harness"
  cargo build --locked --release --manifest-path "$E2E_DIR/Cargo.toml" > "$LOGS/cargo-build.log" 2>&1 \
    || { tail -30 "$LOGS/cargo-build.log" >&2; die "harness build failed"; }
fi
HOT_KEY=$("$BIN" anvil-key --index 49 | sed -n 's/^ANVIL_49_KEY=//p')
ADMIN_TOKEN=$(openssl rand -hex 24)
{
  echo "PAYROOF_ALTCHA_KEY=$(openssl rand -hex 32)"
  echo "PAYROOF_CURSOR_KEY=$(openssl rand -hex 32)"
  echo "PAYROOF_MASTER_KEY=$(openssl rand -hex 32)"
  echo "NLH_PAYOUT_PRIVATE_KEY=$HOT_KEY"
  echo "NLH_ADMIN_TOKEN=$ADMIN_TOKEN"
  echo "PAYROOF_IMAGE=$PAYROOF_IMAGE"
} > "$RUN/stack.env"
chmod 600 "$RUN/stack.env"

say "resetting any previous stack"
dc down -v --remove-orphans > /dev/null 2>&1 || true
if [ -n "${NLH_IMAGE:-}" ]; then
  docker image inspect "$NLH_IMAGE" > /dev/null 2>&1 || die "image $NLH_IMAGE not found"
elif [ "$UNTIL" = sim ] || [ "$UNTIL" = nlh ]; then
  say "building nlh image"
  dc build nlh > "$LOGS/docker-build-nlh.log" 2>&1 || { tail -30 "$LOGS/docker-build-nlh.log" >&2; die "nlh image build failed"; }
fi

# --- phase 1: anvil + token --------------------------------------------------------------
say "phase 1: anvil + TestToken + deposit factory"
dc up -d --wait anvil > "$LOGS/up-anvil.log" 2>&1 || die "anvil failed to start"
ANVIL_URL=http://127.0.0.1:$(host_port anvil 8545)
TOKEN=$("$BIN" deploy-token --anvil-url "$ANVIL_URL" --contracts "$E2E_DIR/contracts")
case $TOKEN in 0x????????????????????????????????????????) ;; *) die "bad token address: $TOKEN" ;; esac
FACTORY=$("$BIN" deploy-factory --anvil-url "$ANVIL_URL" --contracts "$E2E_DIR/contracts")
case $FACTORY in 0x????????????????????????????????????????) ;; *) die "bad factory address: $FACTORY" ;; esac
echo "   anvil $ANVIL_URL  token $TOKEN  factory $FACTORY"

# --- phase 2: payroof --------------------------------------------------------------------
say "phase 2: payroof"
sed -e "s/@TOKEN@/$TOKEN/g" -e "s/@FACTORY@/$FACTORY/g" "$E2E_DIR/payroof.e2e.toml" > "$RUN/payroof.toml"
dc up -d --wait payroof > "$LOGS/up-payroof.log" 2>&1 || die "payroof failed to start"
PAYROOF_URL=http://127.0.0.1:$(host_port payroof 8080)
dc up -d webhook-placeholder > "$LOGS/up-placeholder.log" 2>&1 || die "webhook placeholder failed to start"
"$BIN" bootstrap-payroof --payroof-url "$PAYROOF_URL" --project "$PROJECT" --mode "$MODE" --out "$RUN/bootstrap.env" \
  || die "payroof bootstrap failed"
grep '^NLH_PAYROOF_' "$RUN/bootstrap.env" | grep -v '^NLH_PAYROOF_PROJECT=' >> "$RUN/stack.env"
if [ "$UNTIL" = bootstrap ]; then STATUS=0; say "stopped after bootstrap (E2E_UNTIL)"; exit 0; fi

# --- phase 3: nlh ------------------------------------------------------------------------
say "phase 3: nlh"
sed -e "s/@TOKEN@/$TOKEN/g" -e "s/@PROJECT@/$PROJECT/g" "$E2E_DIR/nlh.e2e.toml" > "$RUN/nlh.toml"
dc rm -sf webhook-placeholder > /dev/null 2>&1 || true
dc up -d --wait nlh > "$LOGS/up-nlh.log" 2>&1 || { tail -20 "$LOGS/up-nlh.log" >&2; die "nlh failed to start"; }
NLH_URL=http://127.0.0.1:$(host_port nlh 8080)
echo "   payroof $PAYROOF_URL  nlh $NLH_URL"
if [ "$UNTIL" = nlh ]; then STATUS=0; say "stopped after nlh (E2E_UNTIL)"; exit 0; fi

# --- phase 4: simulate -------------------------------------------------------------------
say "phase 4: simulate"
# Hook for `simulate --restart-at-secs N`: graceful restart (SIGTERM) of nlh, wait until healthy,
# print the (possibly re-assigned) published URL.
cat > "$RUN/restart-nlh.sh" <<EOS
#!/usr/bin/env bash
set -euo pipefail
c() { docker compose --env-file "$RUN/stack.env" -f "$E2E_DIR/compose.yaml" "\$@"; }
c restart nlh >&2
c up -d --wait nlh >&2
echo "http://127.0.0.1:\$(c port nlh 8080 | tail -1 | sed 's/.*://')"
EOS
chmod +x "$RUN/restart-nlh.sh"
export NLH_RESTART_CMD="bash $RUN/restart-nlh.sh"
set +e
"$BIN" simulate --anvil-url "$ANVIL_URL" --payroof-url "$PAYROOF_URL" --nlh-url "$NLH_URL" \
  --admin-token "$ADMIN_TOKEN" --token-address "$TOKEN" --report "$E2E_DIR/target/report.json" "$@" \
  2> "$LOGS/simulate.log"
RC=$?
set -e
tail -25 "$LOGS/simulate.log"

# The server log must be free of panics and ERROR lines (expected conditions are logged as WARN).
dc logs --no-color --no-log-prefix nlh > "$LOGS/nlh.log" 2>&1 || true
BAD=$(grep -cE '(^|[^A-Za-z])ERROR([^A-Za-z]|$)|panicked' "$LOGS/nlh.log" || true)
if [ "$BAD" -gt 0 ]; then
  printf 'nlh log has %s ERROR/panic line(s); first ones:\n' "$BAD" >&2
  grep -E '(^|[^A-Za-z])ERROR([^A-Za-z]|$)|panicked' "$LOGS/nlh.log" | head -10 >&2
  RC=1
else
  say "nlh log: no ERROR or panic lines ($(wc -l < "$LOGS/nlh.log") lines)"
fi
[ "$RC" -eq 0 ] && STATUS=0
exit "$RC"
