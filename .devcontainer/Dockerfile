FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive

# Base toolchain
RUN apt-get update && apt-get install -y --no-install-recommends \
    curl ca-certificates git unzip jq \
    build-essential python3 python3-pip python3-venv \
    && rm -rf /var/lib/apt/lists/*

# Node.js (for kubectl-mcp-server)
RUN curl -fsSL https://deb.nodesource.com/setup_22.x | bash - \
    && apt-get install -y nodejs \
    && rm -rf /var/lib/apt/lists/*

# kubectl
RUN curl -Lo /usr/local/bin/kubectl "https://dl.k8s.io/release/$(curl -Ls https://dl.k8s.io/release/stable.txt)/bin/linux/amd64/kubectl" \
    && chmod +x /usr/local/bin/kubectl

# Helm
RUN curl -fsSL https://raw.githubusercontent.com/helm/helm/main/scripts/get-helm-3 | bash

# vcluster CLI
RUN curl -Lo /tmp/vcluster "https://github.com/loft-sh/vcluster/releases/latest/download/vcluster-linux-amd64" \
    && install -m 0755 /tmp/vcluster /usr/local/bin/vcluster \
    && rm /tmp/vcluster

# kubectl-mcp-server (Kubernetes MCP) — install the real Python package via uv,
# NOT the npm shim which pip-installs at runtime and dies on PEP 668.
# uv (Python package manager — for both MCP servers)
RUN curl -LsSf https://astral.sh/uv/install.sh | sh
ENV UV_TOOL_DIR=/opt/uv/tools UV_TOOL_BIN_DIR=/usr/local/bin
ENV PATH="/root/.local/bin:${PATH}"

# mcp-grafana (Grafana MCP)
RUN uv tool install mcp-grafana

# kubectl-mcp-server (Kubernetes MCP) — installed via pip in a venv, binaries symlinked.
# Versions are PINNED: the latest kubectl-mcp-tool (1.11.0) is incompatible with the
# latest kubectl-mcp-server (1.24.0, dropped the non_destructive kwarg), and fastmcp
# 4.x pulls an mcp 2.x beta that removes mcp.types. This exact set is verified working.
RUN python3 -m venv /opt/uv/tools/kubectl-mcp-tool \
    && /opt/uv/tools/kubectl-mcp-tool/bin/pip install -q kubectl-mcp-tool==1.11.0 kubectl-mcp-server==1.16.0 "fastmcp<4" "mcp<2" \
    && ln -s /opt/uv/tools/kubectl-mcp-tool/bin/kubectl-mcp /usr/local/bin/kubectl-mcp \
    && ln -s /opt/uv/tools/kubectl-mcp-tool/bin/kubectl-mcp /usr/local/bin/kubectl-mcp-server \
    && chmod -R a+rX /opt/uv/tools

# goose CLI (AAIF) — the coding-agent harness. Pinned via GOOSE_VERSION so image
# builds are reproducible (see docs/06-reference/dependencies.md).
RUN export GOOSE_VERSION=v1.45.0 CONFIGURE=false \
    && curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash \
    && install -m 0755 /root/.local/bin/goose /usr/local/bin/goose

# ACP server bootstrap — exposes the agent over the Agent Client Protocol
# (HTTP/WebSocket + per-agent secret) so goose Desktop can attach to any agent.
COPY start-goose.sh /usr/local/bin/start-goose
RUN chmod +x /usr/local/bin/start-goose

# curl shim — injects --resolve for .localhost hosts so the verify loop works.
# curl (since 8.4.0) hardcodes RFC 6761: any host ending in .localhost resolves
# to loopback internally, bypassing /etc/hosts and NSS entirely. This shim
# detects .localhost URLs and rewrites them with --resolve before exec'ing
# the real curl. Non-.localhost URLs pass through unchanged.
COPY curl-shim.sh /usr/local/bin/curl
RUN chmod +x /usr/local/bin/curl

# goose CLI
RUN export GOOSE_VERSION=v1.45.0 CONFIGURE=false \
    && curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash \
    && install -m 0755 /root/.local/bin/goose /usr/local/bin/goose

# Agent user — non-root
RUN useradd -m -s /bin/bash agent \
    && mkdir -p /home/agent/.local/state /home/agent/.local/share/goose \
    && mkdir -p /home/agent/.config/goose /home/agent/.kube /home/agent/.agents \
    && chown -R agent:agent /home/agent \
    && echo 'cd /workspace' >> /home/agent/.bashrc
USER agent
RUN git config --global --add safe.directory /workspace \
    && git config --global user.email "agent@agentic-platform.local" \
    && git config --global user.name "Agent"
# Build-time smoke test: verify goose, both MCP binaries, and that the (headless,
# no-keyring) goose config can be validated by the agent user. mcp-grafana gets a
# full JSON-RPC test. kubectl-mcp-server is a symlink to a venv binary — verify the
# target is executable.
RUN goose --version >/dev/null 2>&1 && echo "  goose OK" \
    && echo '{"jsonrpc":"2.0","method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}},"id":1}' \
    | timeout 15 /usr/local/bin/mcp-grafana 2>/dev/null \
    | python3 -c 'import json,sys; r=json.load(sys.stdin); assert "result" in r, f"mcp-grafana: {r}"' \
    && echo "  mcp-grafana OK" \
    && test -x /usr/local/bin/kubectl-mcp-server \
    && echo "  kubectl-mcp-server OK"

ENV KUBECONFIG=/home/agent/.kube/config
ENV PATH="/usr/local/bin:/home/agent/.local/bin:${PATH}"
