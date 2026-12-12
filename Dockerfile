# syntax=docker/dockerfile:1.7
#
# ConvertKiller as a self-contained web server. Conversions still run in the browser of
# whoever opens the page; the container only serves the app.
#
#   docker build -t convertkiller .
#   docker run --rm -p 3000:3000 convertkiller
#
# The engine is compiled from source in the first stage, so the image always matches the
# Rust code. Use `--build-arg ENGINE=prebuilt` to reuse the WebAssembly modules committed
# in apps/convert-killer/src/wasm/pkg instead (much faster, no Rust toolchain).

ARG ENGINE=source
ARG NODE_VERSION=22

# ---- 1. Engine: Rust -> WebAssembly ---------------------------------------------------
FROM rust:1-slim-trixie AS engine-source
RUN apt-get update \
 && apt-get install -y --no-install-recommends nodejs \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# wasm-bindgen-cli must match the wasm-bindgen version pinned in Cargo.lock.
COPY Cargo.lock ./
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    version="$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"/\1/p')" \
 && cargo install wasm-bindgen-cli --version "$version" --locked
COPY rust-toolchain.toml Cargo.toml ./
COPY .cargo .cargo
COPY crates crates
COPY wasm wasm
COPY third_party third_party
COPY apps/convert-killer/scripts apps/convert-killer/scripts
COPY apps/convert-killer/src/config/formats.json apps/convert-killer/src/config/formats.json
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    rustup show active-toolchain \
 && node apps/convert-killer/scripts/build-wasm.mjs

FROM scratch AS engine-prebuilt
COPY apps/convert-killer/src/wasm/pkg /src/apps/convert-killer/src/wasm/pkg

FROM engine-${ENGINE} AS engine

# ---- 2. Web app ----------------------------------------------------------------------
FROM node:${NODE_VERSION}-alpine AS web
WORKDIR /app
ENV NEXT_TELEMETRY_DISABLED=1
COPY apps/convert-killer/package.json apps/convert-killer/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund
COPY apps/convert-killer/ ./
COPY --from=engine /src/apps/convert-killer/src/wasm/pkg ./src/wasm/pkg
RUN NEXT_STANDALONE=1 npm run build

# ---- 3. Runtime ----------------------------------------------------------------------
FROM node:${NODE_VERSION}-alpine AS runtime
WORKDIR /app
ENV NODE_ENV=production \
    NEXT_TELEMETRY_DISABLED=1 \
    HOSTNAME=0.0.0.0 \
    PORT=3000
COPY --from=web --chown=node:node /app/.next/standalone ./
COPY --from=web --chown=node:node /app/.next/static ./.next/static
COPY --from=web --chown=node:node /app/public ./public
USER node
EXPOSE 3000
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
  CMD node -e "fetch('http://127.0.0.1:'+process.env.PORT+'/').then(r=>process.exit(r.ok?0:1),()=>process.exit(1))"
CMD ["node", "server.js"]
