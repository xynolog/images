# The container scripts/test-python.sh runs the repository's Python checks in:
# the oldest Python the root project supports (pyproject.toml's
# requires-python), which scripts/python-checks-image.sh reads and hands here,
# and uv. This is the one place uv's version is written, and the line
# Dependabot bumps. pyright is a Node program, and its Python wrapper runs the
# node it finds on PATH.
ARG PYTHON_FLOOR

FROM ghcr.io/astral-sh/uv:0.14.0 AS uv

FROM python:${PYTHON_FLOOR}-bookworm
COPY --from=uv /uv /usr/local/bin/uv
RUN apt-get update -qq && \
    apt-get install -y -qq --no-install-recommends nodejs && \
    rm -rf /var/lib/apt/lists/*
