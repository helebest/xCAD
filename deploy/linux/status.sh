#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
BIN_PATH="${APP_DIR}/xcad-server"
ENV_FILE="${APP_DIR}/.env"
PID_FILE="${APP_DIR}/xcad-server.pid"

load_env_file() {
  local file="$1"
  [ -f "${file}" ] || return 0
  local line key val
  while IFS= read -r line || [ -n "${line}" ]; do
    line="${line%$'\r'}"
    line="${line#"${line%%[![:space:]]*}"}"
    [ -z "${line}" ] && continue
    case "${line}" in
      \#*) continue ;;
      *=*) ;;
      *) continue ;;
    esac
    key="${line%%=*}"
    val="${line#*=}"
    key="${key%"${key##*[![:space:]]}"}"
    if [[ ! "${key}" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]]; then
      continue
    fi
    val="${val#"${val%%[![:space:]]*}"}"
    if [[ "${val}" == \"*\" && "${#val}" -ge 2 ]]; then
      val="${val:1:${#val}-2}"
    elif [[ "${val}" == \'*\' && "${#val}" -ge 2 ]]; then
      val="${val:1:${#val}-2}"
    else
      if [[ "${val}" =~ ^(.*[^[:space:]])[[:space:]]+#.*$ ]]; then
        val="${BASH_REMATCH[1]}"
      elif [[ "${val}" =~ ^[[:space:]]*#.*$ ]]; then
        val=""
      fi
      val="${val%"${val##*[![:space:]]}"}"
    fi
    if [ -z "${!key+x}" ]; then
      export "${key}=${val}"
    fi
  done < "${file}"
}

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

load_env_file "${ENV_FILE}"

if [ -f "${PID_FILE}" ]; then
  PID="$(cat "${PID_FILE}" 2>/dev/null || true)"
  if [ -n "${PID}" ] && is_xcad_pid "${PID}"; then
    echo "[xcad] Process: running (PID ${PID})"
  else
    echo "[xcad] Process: stopped (stale PID file)"
  fi
else
  echo "[xcad] Process: no PID file (may be managed by systemd)"
fi

if [ -x "${BIN_PATH}" ]; then
  echo "[xcad] Version: $("${BIN_PATH}" --version 2>/dev/null || echo 'unknown')"
  if "${BIN_PATH}" --healthcheck >/dev/null 2>&1; then
    echo "[xcad] Health:  OK (${XCAD_ADDR:-0.0.0.0:8090}/healthz)"
    exit 0
  else
    echo "[xcad] Health:  UNHEALTHY"
    exit 1
  fi
else
  echo "[xcad] Binary not found: ${BIN_PATH}" >&2
  exit 1
fi
