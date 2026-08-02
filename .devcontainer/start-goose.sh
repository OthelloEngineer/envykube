#!/bin/bash
set -euo pipefail

# Start the goose ACP server (if not already running), from the workspace dir.
# The ACP endpoint is what goose Desktop connects to; the per-agent secret is
# mounted read-only from the host's agent-goose config dir.
if ! pgrep -f "goose serve" > /dev/null 2>&1; then
  secret="$(cat /home/agent/.config/goose/acp-secret 2>/dev/null || echo 'dev-only-insecure')"
  (cd /workspace && GOOSE_SERVER__SECRET_KEY="$secret" \
    nohup goose serve --host 0.0.0.0 --port 4096 > /tmp/goose-serve.log 2>&1 &)
  sleep 2
  echo "goose ACP server started on port 4096"
else
  echo "goose ACP server already running"
fi
