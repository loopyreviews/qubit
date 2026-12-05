# syntax=docker/dockerfile:1.7
#
# docs.usequbit.app. Holocron's build is a Node server of its own with its dependencies copied into
# dist/node_modules, so the image holds only dist and Node. Build from this directory:
#
#   docker build -t qubit-docs docs-site
#   docker run --rm --read-only -p 3000:3000 qubit-docs
#
# Distroless, nonroot, read-only root filesystem friendly: it writes nothing to disk. It listens on
# $PORT (3000) and has no /healthz; probe /llms.txt, which every Holocron site serves.

FROM node:24-bookworm-slim AS build
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci --no-fund --no-audit
COPY . .
RUN npm run build

FROM gcr.io/distroless/nodejs24-debian12:nonroot
LABEL org.opencontainers.image.title="qubit-docs" \
      org.opencontainers.image.description="docs.usequbit.app: Qubit's documentation" \
      org.opencontainers.image.source="https://github.com/loopyreviews/qubit" \
      org.opencontainers.image.url="https://docs.usequbit.app" \
      org.opencontainers.image.licenses="MIT"
WORKDIR /app
COPY --from=build /app/dist ./dist
ENV PORT=3000 NODE_ENV=production
EXPOSE 3000
USER 65532:65532
CMD ["dist/rsc/index.js"]
