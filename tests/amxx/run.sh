#!/bin/sh
# Runs tests/amxx/grip_test.sma on a stock Half-Life dedicated server with
# Metamod, AMX Mod X and a freshly built gRIP, inside a Steam Runtime container.
#
# Usage: tests/amxx/run.sh path/to/grip_amxx_i386.so
#
# Settings (environment variables):
#   HLDS_DIR      Stock HLDS install with the "valve" game     (~/hlds)
#   METAMOD_SO    Metamod(-P) metamod.so
#   AMXX_SO       AMX Mod X amxmodx_mm_i386.so
#   AMXX_INCLUDE  AMX Mod X plugins/include directory
#   AMXX_GAMEDATA AMX Mod X gamedata directory
#   AMXXPC        amxxpc compiler (amxxpc32.so next to it)
#   IMAGE         Container image that runs the server: 32-bit glibc and python3
#                 (the Steam Runtime 3 "sniper" SDK)
#   COMPILE_IMAGE Container image that runs amxxpc                (IMAGE)
#   NET=1         Also test real DNS + HTTPS (example.com); needs network access
#   RESOLV_CONF   File to mount as /etc/resolv.conf (with NET=1)
#   PLUGIN        Plugin source to run instead of grip_test.sma
#   STAGE         Work directory (default: a new temporary directory)
#
# Prints the server console and exits non-zero unless every check passed.
set -eu

GRIP_SO=$(realpath "${1:?usage: $0 path/to/grip_amxx_i386.so}")
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
HLDS_DIR=$(realpath "${HLDS_DIR:-$HOME/hlds}")
METAMOD_SO=$(realpath "${METAMOD_SO:?set METAMOD_SO (see the top of this script)}")
AMXX_SO=$(realpath "${AMXX_SO:?set AMXX_SO (see the top of this script)}")
AMXX_INCLUDE=$(realpath "${AMXX_INCLUDE:?set AMXX_INCLUDE (see the top of this script)}")
AMXX_GAMEDATA=$(realpath "${AMXX_GAMEDATA:?set AMXX_GAMEDATA (see the top of this script)}")
AMXXPC=$(realpath "${AMXXPC:?set AMXXPC (see the top of this script)}")
IMAGE=${IMAGE:-registry.gitlab.steamos.cloud/steamrt/sniper/sdk:3.0.20260805.254768}
COMPILE_IMAGE=${COMPILE_IMAGE:-$IMAGE}
NET=${NET:-0}
PLUGIN=$(realpath "${PLUGIN:-$HERE/grip_test.sma}")
STAGE=${STAGE:-$(mktemp -d)}
mkdir -p "$STAGE"
STAGE=$(realpath "$STAGE")

# Server tree: links to the stock install, real directories where we write.
rm -rf "$STAGE/server"
mkdir -p "$STAGE/server/valve"
for f in "$HLDS_DIR"/*; do
  case "$(basename "$f")" in
    valve|steam_appid.txt) ;;
    *) ln -s "$f" "$STAGE/server/" ;;
  esac
done
# Without it, Steam does not start offline.
echo 70 > "$STAGE/server/steam_appid.txt"
for f in "$HLDS_DIR"/valve/*; do
  case "$(basename "$f")" in
    liblist.gam|addons|logs) ;;
    *) ln -s "$f" "$STAGE/server/valve/" ;;
  esac
done
sed 's|^gamedll_linux .*|gamedll_linux "addons/metamod/dlls/metamod.so"|' \
  "$HLDS_DIR/valve/liblist.gam" > "$STAGE/server/valve/liblist.gam"

A="$STAGE/server/valve/addons"
mkdir -p "$A/metamod/dlls" "$A/amxmodx/dlls" "$A/amxmodx/configs" "$A/amxmodx/modules" \
  "$A/amxmodx/plugins" "$A/amxmodx/data" "$A/amxmodx/logs"
cp "$METAMOD_SO" "$A/metamod/dlls/metamod.so"
echo 'linux addons/amxmodx/dlls/amxmodx_mm_i386.so' > "$A/metamod/plugins.ini"
cp "$AMXX_SO" "$A/amxmodx/dlls/"
cp -r "$AMXX_GAMEDATA" "$A/amxmodx/data/gamedata"
cp "$GRIP_SO" "$A/amxmodx/modules/grip_amxx_i386.so"
cp "$ROOT/addons/amxmodx/configs/grip.ini" "$A/amxmodx/configs/"
cat > "$A/amxmodx/configs/core.ini" <<'EOF'
amxx_logs       addons/amxmodx/logs
amxx_configsdir addons/amxmodx/configs
amxx_datadir    addons/amxmodx/data
amxx_modules    addons/amxmodx/configs/modules.ini
amxx_plugins    addons/amxmodx/configs/plugins.ini
amxx_pluginsdir addons/amxmodx/plugins
amxx_modulesdir addons/amxmodx/modules
amxx_vault      addons/amxmodx/data/vault.ini
amxx_logging 1
EOF
echo 'grip' > "$A/amxmodx/configs/modules.ini"
echo 'grip_test.amxx debug' > "$A/amxmodx/configs/plugins.ini"

mounts="-v $HLDS_DIR:$HLDS_DIR:ro -v $STAGE:$STAGE -v $HERE:$HERE:ro -v $ROOT/addons:$ROOT/addons:ro"
mounts="$mounts -v $(dirname "$PLUGIN"):$(dirname "$PLUGIN"):ro -v $AMXX_INCLUDE:$AMXX_INCLUDE:ro -v $(dirname "$AMXXPC"):$(dirname "$AMXXPC"):ro"

# Compile the plugin.
docker run --rm --network none -u "$(id -u):$(id -g)" -w "$(dirname "$AMXXPC")" \
  -e LD_LIBRARY_PATH="$(dirname "$AMXXPC")" $mounts "$COMPILE_IMAGE" \
  "$AMXXPC" "$PLUGIN" "-i$AMXX_INCLUDE" "-i$ROOT/addons/amxmodx/scripting/include" \
  "-o$A/amxmodx/plugins/grip_test.amxx" > "$STAGE/compile.log" 2>&1 || {
  cat "$STAGE/compile.log"; exit 1; }

network="--network none"
if [ "$NET" = 1 ]; then
  network=""
  [ -n "${RESOLV_CONF:-}" ] && mounts="$mounts -v $(realpath "$RESOLV_CONF"):/etc/resolv.conf:ro"
fi

# Run the server (the plugin quits it when done).
docker run --rm -i $network --memory=2g -u "$(id -u):$(id -g)" -e HOME=/tmp $mounts "$IMAGE" sh -c "
  python3 '$HERE/mock_server.py' 18080 &
  cd '$STAGE/server' && LD_LIBRARY_PATH=. timeout 120 ./hlds_linux -game valve -nomaster -port 27215 \
    +sv_lan 1 +maxplayers 2 +localinfo grip_test_net $NET +map crossfire
" < /dev/null > "$STAGE/console.log" 2>&1 || true

grep -E 'GRIP_TEST|gRIP|grip|AMXX|Error|error|L [0-9]' "$STAGE/console.log" || true
for log in "$A"/amxmodx/logs/*.log; do
  [ -f "$log" ] && { echo "--- $log"; cat "$log"; }
done
grep -q 'GRIP_TEST_RESULT pass=[0-9]* fail=0$' "$STAGE/console.log" || {
  echo "FAILED (full console: $STAGE/console.log)"; exit 1; }
echo "PASSED"
