#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
BIN_PATH="${APP_DIR}/xcad-server"
ENV_FILE="${APP_DIR}/.env"
ENV_EXAMPLE="${APP_DIR}/config/.env.example"
PID_FILE="${APP_DIR}/xcad-server.pid"
LOG_DIR="${APP_DIR}/logs"
LOG_FILE="${LOG_DIR}/xcad-server.log"

FOREGROUND=0
GEN_SECRET=0

for arg in "$@"; do
  case "${arg}" in
    --foreground) FOREGROUND=1 ;;
    --generate-bearer-secret) GEN_SECRET=1 ;;
    -h|--help)
      echo "Usage: $0 [--foreground] [--generate-bearer-secret]"
      exit 0
      ;;
    *)
      echo "Unknown option: ${arg}" >&2
      exit 1
      ;;
  esac
done

detect_lan_ips() {
  if command -v hostname >/dev/null 2>&1 && hostname -I >/dev/null 2>&1; then
    hostname -I | tr ' ' '\n' | grep -E '^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$' | grep -v '^127\.' || true
  elif command -v ip >/dev/null 2>&1; then
    ip -4 -o addr show scope global 2>/dev/null | awk '{split($4,a,"/"); print a[1]}' | grep -v '^127\.' || true
  fi
}

upsert_env_key() {
  local file="$1"
  local key="$2"
  local val="$3"
  local tmp="${file}.tmp.$$"
  local orig_mode="600"
  if [ -f "${file}" ]; then
    orig_mode="$(stat -c '%a' "${file}" 2>/dev/null || stat -f '%OLp' "${file}" 2>/dev/null || echo '600')"
  fi
  if ! (
    umask 077
    UPSERT_VAL="${val}" awk -v k="${key}" '
      BEGIN { found = 0; v = ENVIRON["UPSERT_VAL"] }
      $0 ~ ("^#?[[:space:]]*" k "=") {
        if (!found) {
          print k "=" v
          found = 1
        }
        next
      }
      { print }
      END {
        if (!found) print k "=" v
      }
    ' "${file}" > "${tmp}"
  ); then
    rm -f "${tmp}"
    return 1
  fi
  chmod "${orig_mode}" "${tmp}" 2>/dev/null || chmod 600 "${tmp}" || true
  if ! mv "${tmp}" "${file}"; then
    rm -f "${tmp}"
    return 1
  fi
}

init_env_if_missing() {
  if [ ! -f "${ENV_FILE}" ]; then
    if [ ! -f "${ENV_EXAMPLE}" ]; then
      echo "ERROR: Missing ${ENV_EXAMPLE}" >&2
      exit 1
    fi
    cp "${ENV_EXAMPLE}" "${ENV_FILE}"
    chmod 600 "${ENV_FILE}" || true

    local port="8090"
    local hosts="localhost,localhost:${port},127.0.0.1,127.0.0.1:${port},host.docker.internal,host.docker.internal:${port}"
    local host_name
    host_name="$(hostname 2>/dev/null || true)"
    if [ -n "${host_name}" ]; then
      hosts="${hosts},${host_name},${host_name}:${port}"
    fi
    while IFS= read -r ip; do
      [ -z "${ip}" ] && continue
      hosts="${hosts},${ip},${ip}:${port}"
    done < <(detect_lan_ips)

    upsert_env_key "${ENV_FILE}" "XCAD_ALLOWED_HOSTS" "${hosts}"
    echo "[xcad] Initialized ${ENV_FILE} from config/.env.example (XCAD_ALLOWED_HOSTS=${hosts})"
  fi
}

generate_hex_secret() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 32
  else
    od -An -N32 -tx1 /dev/urandom | tr -d ' \n'
  fi
}

init_env_if_missing

if [ "${GEN_SECRET}" -eq 1 ]; then
  SECRET="$(generate_hex_secret)"
  chmod 600 "${ENV_FILE}"
  upsert_env_key "${ENV_FILE}" "XCAD_AUTH_MODE" "bearer"
  upsert_env_key "${ENV_FILE}" "XCAD_ALLOW_INSECURE_OPEN" "0"
  upsert_env_key "${ENV_FILE}" "XCAD_AUTH_SECRET" "${SECRET}"
  chmod 600 "${ENV_FILE}"
  echo "[xcad] Configured bearer mode in ${ENV_FILE} with a new 256-bit XCAD_AUTH_SECRET."
  echo "[xcad] Restart xCAD with: ${SCRIPT_DIR}/start.sh"
  exit 0
fi

if [ ! -x "${BIN_PATH}" ]; then
  echo "ERROR: Server binary not found or not executable: ${BIN_PATH}" >&2
  exit 1
fi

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

export XCAD_ADDR="${XCAD_ADDR:-0.0.0.0:8090}"
export XCAD_DATA_DIR="${XCAD_DATA_DIR:-${APP_DIR}/data}"
export XCAD_STATIC_DIR="${XCAD_STATIC_DIR:-${APP_DIR}/web-dist}"
export XCAD_ASSETS_DIR="${XCAD_ASSETS_DIR:-${APP_DIR}/assets}"

mkdir -p "${XCAD_DATA_DIR}" "${LOG_DIR}"

if [ "${FOREGROUND}" -eq 1 ]; then
  exec "${BIN_PATH}"
fi

if [ -f "${PID_FILE}" ]; then
  OLD_PID="$(cat "${PID_FILE}" 2>/dev/null || true)"
  if [ -n "${OLD_PID}" ] && is_xcad_pid "${OLD_PID}"; then
    echo "[xcad] Already running (PID ${OLD_PID})."
    exit 0
  fi
  rm -f "${PID_FILE}"
fi

nohup "${BIN_PATH}" >> "${LOG_FILE}" 2>&1 &
NEW_PID=$!
echo "${NEW_PID}" > "${PID_FILE}"

READY=0
for _ in $(seq 1 40); do
  if ! kill -0 "${NEW_PID}" 2>/dev/null; then
    echo "ERROR: xcad-server exited prematurely. Check ${LOG_FILE}" >&2
    rm -f "${PID_FILE}"
    exit 1
  fi
  if "${BIN_PATH}" --healthcheck >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.5
done

if [ "${READY}" -ne 1 ]; then
  echo "ERROR: xcad-server did not pass --healthcheck within 20s. Check ${LOG_FILE}" >&2
  exit 1
fi

PORT="${XCAD_ADDR##*:}"
echo "[xcad] Started successfully (PID ${NEW_PID}, $("${BIN_PATH}" --version 2>/dev/null || echo 'xcad-server'))."
echo "[xcad] Local URL:  http://127.0.0.1:${PORT}"
while IFS= read -r ip; do
  [ -z "${ip}" ] && continue
  echo "[xcad] LAN URL:    http://${ip}:${PORT}"
done < <(detect_lan_ips)
echo "[xcad] Logs:       ${LOG_FILE}"
