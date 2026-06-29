# faststart-bot

Telegram bot that remuxes incoming `.mp4` files with `-movflags +faststart` — it
moves the `moov` atom to the front of the file so players can start streaming
before the whole thing has downloaded. Stream copy only (`-c copy`), so there's
no re-encode and no quality loss.

## Usage

Send the bot an `.mp4` either as a **file/document** or as a **video**. It
downloads it, runs:

```
ffmpeg -hide_banner -loglevel error -y -i in.mp4 -c copy -movflags +faststart out.mp4
```

and sends the result back as a document named `<original>.faststart.mp4`.

Commands: `/start`, `/help`.

## Limits

Runs against the **public** Telegram Bot API, which caps bot **downloads at
20 MiB** and **uploads at 50 MiB**. Files larger than that fail with an opaque
Bot API error. For multi-GiB support, front it with a local Bot API server (see
the `teloxide-telegram-bots` skill, "Local Bot API Server") — not wired up here
because the use case is small clips.

## Configuration

| Env var | Required | Notes |
|---|---|---|
| `TELOXIDE_TOKEN` | yes | BotFather token. |
| `RUST_LOG` | no | Defaults to `info,teloxide=info`. |

## Build & run locally

```bash
TELOXIDE_TOKEN=<token> cargo run
```

Requires `ffmpeg` on `PATH`.

## Deploy

Image is built and pushed to `ghcr.io/nachtalb/faststart-bot:latest` by GitHub
Actions on push to `main`. Kubernetes manifests live in the `infra` repo at
`k8s/pods/faststart-bot/` (single replica, long-polling, no PVC, no ingress).
