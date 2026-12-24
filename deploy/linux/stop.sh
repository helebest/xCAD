#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
PID_FILE="${APP_DIR}/xcad-server.pid"

if [ ! -f "${PID_FILE}" ]; then
  echo "[xcad] Not running (no PID file at ${PID_FILE})."
  exit 0
fi

is_xcad_pid() {
  local pid="$1"
  [[ "${pid}" =~ ^[0-9]+$ ]] || return 1
  kill -0 "${pid}" 2>/dev/null || return 1
  local exe_path="" exe_base="" comm=""
  if [ -L "/proc/${pid}/exe" ]; then
    exe_path="$(readlink "/proc/${pid}/exe" 2>/dev/null || true)"
    exe_path="${exe_path% (deleted)}"
    exe_base="$(basename "${exe_path}" 2>/dev/null || true)"
    if [ "${exe_base}" = "xcad-server" ]; then
      return 0
    fi
  fi
  if [ -r "/proc/${pid}/comm" ]; then
    comm="$(cat "/proc/${pid}/comm" 2>/dev/null || true)"
    if [ "${comm}" = "xcad-server" ]; then
      return 0
    fi
  elif command -v ps >/dev/null 2>&1; then
    comm="$(ps -p "${pid}" -o comm= 2>/dev/null | tr -d '[:space:]' || true)"
    if [ -n "${comm}" ] && [ "$(basename "${comm}")" = "xcad-server" ]; then
      return 0
    fi
  fi
  return 1
}

PID="$(cat "${PID_FILE}" 2>/dev/null || true)"
if [ -z "${PID}" ] || ! kill -0 "${PID}" 2>/dev/null; then
  rm -f "${PID_FILE}"
  echo "[xcad] Stale PID file removed; server is not running."
  exit 0
fi

if ! is_xcad_pid "${PID}"; then
  rm -f "${PID_FILE}"
  echo "[xcad] PID ${PID} is no longer xcad-server; refusing to signal unrelated process and removed stale PID file." >&2
  exit 0
fi

echo "[xcad] Sending SIGTERM to xcad-server (PID ${PID})..."
kill -TERM "${PID}" 2>/dev/null || true

for _ in $(seq 1 30); do
  if ! is_xcad_pid "${PID}"; then
    rm -f "${PID_FILE}"
    echo "[xcad] Stopped cleanly."
    exit 0
  fi
  sleep 0.5
done

if is_xcad_pid "${PID}"; then
  echo "[xcad] Graceful stop timed out; sending SIGKILL to xcad-server (PID ${PID})..."
  kill -KILL "${PID}" 2>/dev/null || true
fi
rm -f "${PID_FILE}"
echo "[xcad] Stopped."
