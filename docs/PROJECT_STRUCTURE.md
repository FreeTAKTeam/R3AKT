# Project Structure

This repo is organized as a monorepo with a hybrid backend: a core modular monolith plus deployable auxiliary services.

```
apps/                         # User-facing clients
  server/                     # Core runtime host (modular monolith + northbound HTTP entrypoint)
  web/                        # Browser UI (SPA)
  desktop/                    # Electron wrapper for the web client
  mobile-android/             # Android client app
services/                     # Auxiliary and optionally extracted backend services
  core-api/                   # Optional extracted APIs (default is in-process in apps/server)
  telemetry-adapter/          # Reticulum Telemetry Hub ingestion
  lxmf-gateway/               # LXMF send/receive service
  plugin-runtime/             # Plugin lifecycle + runtime
  integrations/               # External systems
    home-assistant/           # Home Assistant integration service
packages/                     # Shared libraries
  r3akt-core/                 # Domain models, services, facades
  r3akt-protocol/             # Shared protocol models (AsyncAPI LXMF + OpenAPI HTTP mapping)
  r3akt-schemas/              # JSON schemas for commands and domain objects
  mecp/                       # Rust crate: MECP emergency message decoder and encoder
  r3akt-video/                # Rust crate: live video announcement, stream state and MediaMTX control
configs/                      # Example configs and templates
  reticulum/                  # RNS interface configs
  r3akt/                      # Server and service configs
  logging/                    # Logging/metrics configs
docs/                         # Specs and design docs
  architecture/               # Architecture notes and diagrams
    asyncapi/                 # Reticulum/LXMF contracts (authoritative for mesh interactions)
  requirements/               # Requirements and planning
  adr/                        # Architecture decision records
infra/                        # Deployment artifacts
  docker/                     # Container images and compose files
  systemd/                    # Systemd units for services
  k8s/                        # Kubernetes manifests
scripts/                      # Dev and ops scripts
tests/                        # Cross-service tests
```

Notes:
- Use `apps/` for user-facing clients and entrypoints.
- Keep core bounded contexts inside `apps/server` by default; extract only when operationally justified.
- Use `services/` for independently deployable auxiliary processes and optional extracted services.
- Put reusable code in `packages/` to keep service boundaries clean.
- Rust packages belong to the Cargo workspace at the root of the repo. Apps in other repos use them as Git dependencies pinned to a commit.
