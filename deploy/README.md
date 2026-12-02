# Boomergames Production Deployment Runbook

Boomergames runs as a **single Rust binary (`boomer-server`)** holding live lobbies, tables, and running games in memory while persisting accounts, ratings, match history, activity telemetry, site settings, and `/improve` feedback in **PostgreSQL**.

## Option 1: Linux VM behind Nginx + systemd (Reference Live Setup)

Used by `games.bleiglanz.info` (GCP `e2-micro` VM `bleiglanzinfo`, zone `us-west1-b`):
1. Run `./deploy.sh` (or `make deploy`) to compile WASM + Vite (`make build`) and release `boomer-server`, upload a tarball via `gcloud compute scp`, atomically swap `/opt/boomergames/{boomer-server,dist}`, restart `boomergames.service`, and verify `GET /status`.
2. Store environment secrets in root-only `/etc/boomergames/env` (`chmod 600`) referenced by `EnvironmentFile=` in `boomergames.service` (`/etc` remains read-only under systemd hardening; live admin edits to Maintenance Mode and the AI Friend prompt are stored in PostgreSQL `site_settings`).
3. Reverse-proxy `/` and WebSocket `/ws` (`Upgrade` / `Connection`) via Nginx + Certbot HTTPS.

## Option 2: Distroless Docker Container

Build and run the multi-stage non-root container (`~30 MB`) defined in `Dockerfile` (also wired in `.github/workflows/deploy-gcp.yml`):
```bash
docker build -t boomergames .
docker run --rm -p 8080:8080 \
  -e BOOMER_PUBLIC_ORIGIN=https://games.example.com \
  -e BOOMER_SESSION_SECRET="$(openssl rand -hex 32)" \
  -e DATABASE_URL="postgres://user:pass@host:5432/boomergames" \
  boomergames
```

## Environment Variables

| Variable | Description |
|---|---|
| `BOOMER_BIND` | Bind address (`127.0.0.1:8085` behind Nginx, `0.0.0.0:8080` in Docker) |
| `BOOMER_STATIC_DIR` | Compiled Vite SPA directory (`web/dist` or `/opt/boomergames/dist`) |
| `BOOMER_PUBLIC_ORIGIN` | Public HTTPS origin used inside magic-link URLs |
| `BOOMER_SESSION_SECRET` | **Required in production.** 32+ byte random HMAC-SHA256 signing secret |
| `DATABASE_URL` | PostgreSQL URI (omit for in-memory local development) |
| `SMTP_HOST`, `SMTP_PORT=587`, `SMTP_USER`, `SMTP_PASS`, `SMTP_FROM` | Optional STARTTLS SMTP relay (e.g., Brevo) for magic-link emails |
| `GOOGLE_CLIENT_ID` | Optional Google Identity Services Web Client ID (also gates `/antonadmin`) |
| `ANTHROPIC_API_KEY`, `ANTHROPIC_MODEL`, `ANTHROPIC_MAX_TOKENS`, `ANTHROPIC_MAX_CALLS`, `ANTHROPIC_SYSTEM_PROMPT_FILE` | Optional Claude AI Friend & `/improve` participation |
| `CLOUDFLARE_TURN_KEY_ID`, `CLOUDFLARE_TURN_API_TOKEN`, `CLOUDFLARE_TURN_RELAY_ONLY` | Optional Cloudflare Calls TURN relay for 1-on-1 Table Voice Chat |
| `BOOMER_LOG_FORMAT=json` | Structured JSON logs for production log collectors |

## Operations & Lifecycle

1. **Automatic Migrations:** Embedded `migrations/0001_initial.sql` through `0004_improve_chat.sql` run automatically via `sqlx::migrate!` on server boot.
2. **Graceful Drain:** `SIGTERM` broadcasts a maintenance warning, refuses new games, and waits up to 15 minutes for active matches to finish before closing sockets cleanly.
3. **Health Monitoring:** Point uptime probes at `GET /status` (`200 OK` when DB is reachable, `503 Service Unavailable` when degraded).
