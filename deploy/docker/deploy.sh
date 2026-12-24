#!/usr/bin/env bash
set -euo pipefail

BUNDLE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${BUNDLE_DIR}"

if ! command -v docker >/dev/null 2>&1; then
  echo "ERROR: docker CLI is not installed on this host." >&2
  exit 1
fi

# 1. Load offline image archive(s)
shopt -s nullglob
IMAGE_ARCHIVES=(images/*.tar.gz images/*.tar)
shopt -u nullglob

if [ "${#IMAGE_ARCHIVES[@]}" -eq 0 ]; then
  echo "ERROR: No Docker image archive found under ${BUNDLE_DIR}/images/" >&2
  exit 1
fi

for archive in "${IMAGE_ARCHIVES[@]}"; do
  echo "[xcad-docker] Loading offline image ${archive}..."
  if [[ "${archive}" == *.tar.gz ]]; then
    gzip -dc "${archive}" | docker load
  else
    docker load -i "${archive}"
  fi
done

# 2. Initialize .env if missing
if [ ! -f "${BUNDLE_DIR}/.env" ]; then
  cp "${BUNDLE_DIR}/.env.example" "${BUNDLE_DIR}/.env"
  chmod 600 "${BUNDLE_DIR}/.env" || true
  echo "[xcad-docker] Initialized ${BUNDLE_DIR}/.env from .env.example."
fi

# 3. Start container via Docker Compose
echo "[xcad-docker] Starting xCAD container via docker compose..."
docker compose up -d

# 4. Wait for container healthcheck status=healthy
HEALTHY=0
for _ in $(seq 1 40); do
  STATUS="$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}starting{{end}}' xcad-server 2>/dev/null || echo 'starting')"
  if [ "${STATUS}" = "healthy" ]; then
    HEALTHY=1
    break
  fi
  if [ "${STATUS}" = "unhealthy" ]; then
    echo "ERROR: Container xcad-server reported unhealthy. Recent logs:" >&2
    docker compose logs --tail 50 >&2
    exit 1
  fi
  sleep 1
done

if [ "${HEALTHY}" -ne 1 ]; then
  echo "ERROR: Container xcad-server did not become healthy within 40s." >&2
  docker compose logs --tail 50 >&2
  exit 1
fi

PORT="$(grep -E '^XCAD_PORT=' .env 2>/dev/null | tail -n1 | cut -d= -f2- || echo '8090')"
PORT="${PORT:-8090}"
echo "[xcad-docker] Deployment succeeded! xCAD is healthy on port ${PORT}."
echo "[xcad-docker] Local URL: http://127.0.0.1:${PORT}"
