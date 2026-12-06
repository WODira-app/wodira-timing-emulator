#!/usr/bin/env bash
# Checks the emulator's Ubidium output against RACE RESULT's Ubidium SDK code.
#
#   tools/ubidium-sdk-interop/run.sh <ubidium-sdk-dir>
#
# The SDK is not part of this repository (no redistribution licence):
# download it from https://www.raceresult.com/en-us/support/kbexport2?id=33019
# and unzip it. Needs python3 with `grpcio` and `protobuf` (a venv is made in
# $WORK if they are missing).
set -euo pipefail
SDK=$(cd "${1:?usage: run.sh <ubidium-sdk-dir>}" && pwd)
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
WORK=${WORK:-$(mktemp -d)}
PY=${PYTHON:-python3}
if ! "$PY" -c 'import grpc, google.protobuf' 2>/dev/null; then
  python3 -m venv "$WORK/venv" && "$WORK/venv/bin/pip" -q install grpcio protobuf
  PY="$WORK/venv/bin/python"
fi
pid=
cleanup() { [ -n "$pid" ] && kill "$pid" 2>/dev/null || true; }
trap cleanup EXIT
free_port() { "$PY" -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }

cd "$ROOT"
cargo build -q -p wodira-timing-emulator
EPORT=$(free_port)
SPORT=$(free_port)
target/debug/wodira-timing-emulator --lang en run --profile road --distance-km 5 --participants 20 \
  --speed 300 --seed 7 --keep-alive \
  --output "ubidium:*=127.0.0.1:$EPORT?shout=127.0.0.1:$SPORT" >"$WORK/emulator.log" 2>&1 &
pid=$!
"$PY" -I "$HERE/sdk_client_check.py" --sdk "$SDK" --target "127.0.0.1:$EPORT" --shout-port "$SPORT"
echo "OK: emulator Ubidium output matches the Ubidium SDK"
