# syntax=docker/dockerfile:1.7
#
# usequbit.app: the marketing site and the dashboard (dist/, built by build.mjs) served by
# server.mjs, which also proxies the dashboard's /api calls to the Qubit server. Build from website/:
#
#   docker build -t qubit-web website
#
# No runtime dependencies: plain Node on distroless, nonroot, read-only root filesystem friendly.

FROM node:24-bookworm-slim AS build
WORKDIR /src
COPY app/package.json app/package-lock.json app/
RUN --mount=type=cache,target=/root/.npm npm ci --prefix app --no-audit --no-fund
COPY . .
RUN node build.mjs

FROM gcr.io/distroless/nodejs24-debian12:nonroot
LABEL org.opencontainers.image.title="qubit-web" \
      org.opencontainers.image.description="usequbit.app: Qubit's website and web dashboard" \
      org.opencontainers.image.source="https://github.com/loopyreviews/qubit" \
      org.opencontainers.image.url="https://usequbit.app" \
      org.opencontainers.image.licenses="MIT"
WORKDIR /srv
COPY --from=build /src/package.json /src/server.mjs ./
COPY --from=build /src/src ./src
COPY --from=build /src/dist ./dist
ENV PORT=8080 NODE_ENV=production
EXPOSE 8080
USER 65532:65532
CMD ["server.mjs"]
