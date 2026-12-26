#!/usr/bin/env bash
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  echo "ERROR: Please run install-systemd.sh as root (e.g. sudo ./scripts/install-systemd.sh)." >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
TEMPLATE_UNIT="${APP_DIR}/config/xcad.service"
TARGET_UNIT="/etc/systemd/system/xcad.service"

if [ ! -f "${TEMPLATE_UNIT}" ]; then
  echo "ERROR: Missing systemd unit template: ${TEMPLATE_UNIT}" >&2
  exit 1
fi

if ! id -u xcad >/dev/null 2>&1; then
  NOLOGIN_SHELL="/bin/false"
  if [ -x /usr/sbin/nologin ]; then
    NOLOGIN_SHELL="/usr/sbin/nologin"
  elif [ -x /sbin/nologin ]; then
    NOLOGIN_SHELL="/sbin/nologin"
  fi
  useradd --system --no-create-home --shell "${NOLOGIN_SHELL}" xcad
  echo "[xcad] Created system user 'xcad' (shell=${NOLOGIN_SHELL})."
fi

# Initialize .env before switching ownership if not present yet
if [ ! -f "${APP_DIR}/.env" ] && [ -f "${APP_DIR}/config/.env.example" ]; then
  cp "${APP_DIR}/config/.env.example" "${APP_DIR}/.env"
  chmod 600 "${APP_DIR}/.env"
fi

mkdir -p "${APP_DIR}/data" "${APP_DIR}/logs"
chown -R xcad:xcad "${APP_DIR}/data" "${APP_DIR}/logs"
if [ -f "${APP_DIR}/.env" ]; then
  chown xcad:xcad "${APP_DIR}/.env"
fi
chmod 0755 "${APP_DIR}/xcad-server" "${APP_DIR}/scripts/"*.sh

sed "s|/opt/xcad|${APP_DIR}|g" "${TEMPLATE_UNIT}" > "${TARGET_UNIT}"
chmod 0644 "${TARGET_UNIT}"

# Repair SELinux file contexts on Enforcing Linux distros (e.g. Kylin V10 / openEuler / RHEL)
if command -v restorecon >/dev/null 2>&1; then
  restorecon -Rv "${APP_DIR}" "${TARGET_UNIT}" 2>/dev/null || true
fi

systemctl daemon-reload
systemctl enable --now xcad.service
systemctl status xcad.service --no-pager || true
echo "[xcad] systemd service installed at ${TARGET_UNIT} (APP_DIR=${APP_DIR})."
