# Qubit docs

The public docs at `docs.usequbit.app`: the Mac app, teams, the web dashboard, security,
self-hosting and Qubit Cloud.

Built with [Holocron](https://github.com/remorses/holocron) (`@holocron.so/vite`, pinned), a Vite
plugin that renders MDX pages with Mintlify-compatible components. Same setup as Loopy's docs.

```bash
cd docs-site
npm ci
npm run dev                      # http://localhost:5173
npm run build                    # dist/, a standalone server
PORT=3000 npm start              # node dist/rsc/index.js
```

| Path | Holds |
| --- | --- |
| `docs.json` | Name, colours, logo, navbar, footer and the sidebar's navigation |
| `pages/**/*.mdx` | One page each; its path is its URL |
| `public/images/` | Screenshots as webp, each in a `-light` and a `-dark` variant |
| `style.css` | Qubit's colours and the classes below, on top of Holocron's theme |
| `scripts/capture.sh` | Regenerates every screenshot from the real app and dashboard |
| `scripts/standalone-deps.mjs` | Copies what the standalone build's dependency trace misses |

## Writing

- Short, concrete, sentence case. Name what's on screen in **bold**, exactly as the UI says it.
- Document only what the code does. Check the app, the server and the dashboard before you write.
- Quote frontmatter values that contain `: `. Escape `{` and `}` in text (`⌘\}`).
- The build fails on broken MDX and on images that don't exist.

## Screenshots

Every image ships twice. Put both in the page; the theme shows one:

```mdx
<img className="shot window light-only" src="/images/app/ssh-hosts-light.webp" alt="..." />
<img className="shot window dark-only" src="/images/app/ssh-hosts-dark.webp" alt="..." />
```

| Class | For |
| --- | --- |
| `shot` | A flat, rounded screenshot with a hairline |
| `shot window` | A whole app window (keeps the window's own corner radius) |
| `hero` | A render on a colour tile, at the top of a page |
| `light-only`, `dark-only` | Which theme shows it |

`scripts/capture.sh` rebuilds them all: the app's snapshot mode (`QUBIT_SNAPSHOT`) for app screens,
`website/app`'s mock API and `scripts/screenshots.mjs` for the dashboard, then `scripts/render.py`
for the webp files and the hero tiles. `ONLY=app|dashboard|render` runs one step. It needs macOS,
Rust, Node 24, Google Chrome and Python 3 with Pillow.

Screens without a capture yet (the first-run setup wizard, email sign-in links and the admin Server
page) are grey placeholder cards, `dashboard/setup-*`, `signin-email-link`, `signin-magic` and
`admin-*`. Once `website/app/scripts/screenshots.mjs` captures a scene as
`<name>-desktop-<light|dark>.png`, `capture.sh` uses it instead. Or drop real `<name>-light.webp` and
`<name>-dark.webp` files over the placeholders.

## Deploying

`docs-site/Dockerfile` builds a distroless, nonroot image that listens on port 3000 and writes
nothing to disk. There's no `/healthz`; probe `/llms.txt`.

```bash
docker build -t qubit-docs docs-site
docker run --rm --read-only -p 3000:3000 qubit-docs
```

`.github/workflows/docs-image.yml` builds it on pull requests that touch `docs-site/`, smoke-tests
every page in the sitemap, and on `main` pushes `ghcr.io/loopyreviews/qubit-docs:<sha>` and
`:latest`.
