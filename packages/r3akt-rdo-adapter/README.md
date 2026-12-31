# `r3akt-rdo-adapter` — Three-Twins & Three-Machine Runbook

`r3akt-rdo-adapter` connects independent R3AKT twins over a closed Fabric (`reticulumd`) backbone using RDO binding v2. Each twin is its own OS process (`r3akt-rdo-sidecar`) with its own `data_dir` (`keys.db`, `rdo.db`, `changelog.jsonl`), its own loopback-only HTTP API, and its own trusted peer list.

```text
 script            script               script + Studio
   │                 │                       │      local API (127.0.0.1 only)
   ▼                 ▼                       ▼
Forestry      Search & Rescue        Incident Command
  twin             twin                    twin
   │                 │                       │      Reticulum over TCP (+ optional IFAC)
   └─────────────────┼───────────────────────┘
                     ▼
            reticulumd (backbone)
```

> **Note:** In RDO, delete means a permanent withdrawal. Always start each new scenario run with fresh, empty data directories.

---

## 1. Prerequisites

- Rust toolchain `1.99.1` (`cargo +1.99.1`)
- Built `r3akt-rdo-sidecar`:
  ```bash
  cargo +1.99.1 build -p r3akt-rdo-adapter --bin r3akt-rdo-sidecar
  ```
- Built `reticulumd` from `LXMF-rs` (for example `/path/to/LXMF-rs/target/debug/reticulumd` or `target/release/reticulumd`, or on `PATH` / via `RETICULUMD_BIN`)
- Python 3 (standard library only; no extra pip packages required)

---

## 2. One-Command Single-Machine Demo

`scripts/run_three_twins.py` creates fresh data directories, exchanges twin public keys via `--show-public-key`, starts `reticulumd` and the three `r3akt-rdo-sidecar` processes, runs the three scenario scripts in parallel, prints a revision trace summary from `changelog.jsonl`, and tears everything down cleanly.

```bash
RETICULUMD_BIN=/path/to/LXMF-rs/target/debug/reticulumd \
  python3 packages/r3akt-rdo-adapter/scripts/run_three_twins.py \
  --interval 15
```

Common options:

- `--interval 2` — speed up the scenario (seconds between actions; default `15` for watching in Studio)
- `--refresh-interval-secs 0` — disable periodic polling to watch announce-driven sync only (default `30`)
- `--work-dir /path/to/fresh-dir` — keep logs, configs, and `changelog.jsonl` in a known empty directory
- `--keep-alive` — leave `reticulumd` and the three twins running after the scripts complete (until `Ctrl-C`)
- `--network-name rdo-phase1 --passphrase-env RDO_NETWORK_PASSPHRASE` — enable IFAC passphrase protection on the backbone and all three twins (passphrase is read from the environment variable, never passed on the CLI or written into twin JSON files)

With IFAC enabled:

```bash
export RDO_NETWORK_PASSPHRASE="replace-with-strong-shared-secret"
RETICULUMD_BIN=/path/to/LXMF-rs/target/debug/reticulumd \
  python3 packages/r3akt-rdo-adapter/scripts/run_three_twins.py \
  --network-name rdo-phase1 \
  --passphrase-env RDO_NETWORK_PASSPHRASE \
  --interval 5
```

Default loopback APIs:

| Twin | Local API |
| --- | --- |
| Incident Command | `http://127.0.0.1:18490` |
| Forestry Department | `http://127.0.0.1:18491` |
| Search & Rescue | `http://127.0.0.1:18492` |

---

## 3. Connect Dafrion Studio

While the Incident Command twin is running on `127.0.0.1:18490`:

```bash
dafrion-studio --rdo-snapshot http://127.0.0.1:18490
```

Studio polls `/v1/rdo/snapshot` (with `ETag` / `If-None-Match` caching) and displays Incident Command's view of the replicated graph.

---

## 4. 100,000-Object Studio Setup

Generate the deterministic 100k-object plan, seed three independent twin directories (and matching `org1.json`, `org2.json`, `org3.json` configs wired to `127.0.0.1:4242`), then start `reticulumd` and the three sidecars:

```bash
# 1. Generate and check the plan
python3 packages/r3akt-rdo-adapter/examples/fire_in_the_woods_plan.py --check
python3 packages/r3akt-rdo-adapter/examples/fire_in_the_woods_plan.py \
  --objects 100000 > /tmp/fire_plan.json

# 2. Seed org3 (Incident Command, 20k), org1 (Forestry, 40k), org2 (SAR, 40k)
cargo +1.99.1 run --release -p r3akt-rdo-adapter --example fire_in_the_woods_seed -- \
  --dir /tmp/fire-100k \
  --plan /tmp/fire_plan.json

# 3. Start reticulumd backbone (in terminal 1)
/path/to/reticulumd \
  --config packages/r3akt-rdo-adapter/config/backbone.toml \
  --db /tmp/fire-100k/reticulum.db \
  --identity /tmp/fire-100k/identity \
  --rpc-unix /tmp/fire-100k/rpc.sock \
  --strict-interface-startup

# 4. Start the three standalone twin sidecars (in terminals 2–4)
./target/debug/r3akt-rdo-sidecar --config /tmp/fire-100k/org1.json
./target/debug/r3akt-rdo-sidecar --config /tmp/fire-100k/org2.json
./target/debug/r3akt-rdo-sidecar --config /tmp/fire-100k/org3.json

# 5. Open Studio against Incident Command
dafrion-studio --rdo-snapshot http://127.0.0.1:18490
```

`fire_in_the_woods_seed` gives Incident Command (`org3`) the initial replicas for `org1` and `org2` so Studio renders all 100,000 objects immediately.

---

## 5. Inspect `changelog.jsonl` Across All Three Twins

Each twin appends every lifecycle event to `<data_dir>/changelog.jsonl`:

- `change_made` — local object/relationship created, updated, or withdrawn
- `announce_heard` — foreign `rdo.object` announce received
- `revision_verified` — foreign revision fetched and cryptographically verified
- `request_rejected` — unauthorized `PROPOSE` / `WITHDRAW` rejected by the owner's `ClosedFabricPolicy`

Because clocks on separate machines can differ slightly, **correlate entries across twins by `object` and `new_revision` (hex)** rather than wall-clock timestamps.

Quick inspection command (replace `<work-dir>` with the directory printed by `run_three_twins.py`):

```bash
python3 - <<'EOF'
import json
from pathlib import Path

work = Path("<work-dir>")
for slug in ("forestry", "sar", "incident-command"):
    path = work / slug / "changelog.jsonl"
    print(f"=== {slug} ({path}) ===")
    for line in path.read_text().splitlines():
        e = json.loads(line)
        print(
            f"  {e['time']}  {e['event']:<17} obj=..{e['object'][-16:]} "
            f"old={(e.get('old_revision') or '-')[:12]} "
            f"new={(e.get('new_revision') or '-')[:12]} "
            f"{e.get('detail') or ''}"
        )
EOF
```

---

## 6. Three-Machine LAN Deployment

Moving from one machine to three changes configuration only — the exact same `reticulumd`, `r3akt-rdo-sidecar`, and Python scripts run on each host.

### 6.1 Synchronize Clocks (Required)

RDO change requests expire after about **2 minutes**. Ensure NTP/`chrony` is active on all machines before starting:

```bash
timedatectl status
# or:
chronyc tracking
```

Verify that all machines agree within a few seconds (well inside the 2-minute window).

### 6.2 Backbone Host (`reticulumd` with Shared Passphrase)

On the backbone host (example LAN IP `192.168.1.10`):

1. Copy `packages/r3akt-rdo-adapter/config/backbone.toml` to a private config file (e.g. `/etc/rdo/backbone.toml`), set the LAN address, and enable IFAC:

   ```toml
   [reticulum]
   enable_transport = true
   share_instance = false

   [[interfaces]]
   type = "tcp_server"
   enabled = true
   name = "rdo-backbone"
   host = "192.168.1.10"
   port = 4242
   recursive_prs = true
   network_name = "rdo-phase1"
   passphrase = "replace-with-strong-shared-secret"
   # ifac_size = 128 # optional, in bits; TCP defaults to 128 bits (16 bytes)
   ```

   `reticulumd` also accepts `pass_phrase` (alias for `passphrase`) and `networkname` (alias for `network_name`).

2. Restrict file permissions so other local users cannot read the passphrase:

   ```bash
   chmod 600 /etc/rdo/backbone.toml
   ```

3. Restrict TCP port `4242` via firewall to the three twin hosts only.
4. Start `reticulumd`:

   ```bash
   reticulumd \
     --config /etc/rdo/backbone.toml \
     --db /var/lib/rdo-backbone/reticulum.db \
     --identity /var/lib/rdo-backbone/identity \
     --rpc-unix /var/lib/rdo-backbone/rpc.sock \
     --strict-interface-startup
   ```

### 6.3 Generate & Exchange Twin Public Keys

On each twin host, create its initial config file (with an empty `"peers": []` array first):

```json
{
  "name": "Forestry Department",
  "data_dir": "./data/forestry",
  "listen": "127.0.0.1:18491",
  "backbone": "192.168.1.10:4242",
  "network_name": "rdo-phase1",
  "network_passphrase_env": "RDO_NETWORK_PASSPHRASE",
  "refresh_interval_secs": 30,
  "fetch_on_announce": true,
  "peers": []
}
```

> Prefer `"network_passphrase_env"` (default env var `RDO_NETWORK_PASSPHRASE`, or override with `--network-passphrase-env <VAR>`) instead of storing `"network_passphrase"` in JSON files. `--show-public-key` succeeds even before the passphrase env var is exported.

Print each twin's 128-hex-character public key (creates `<data_dir>/keys.db` on first run):

```bash
r3akt-rdo-sidecar --config forestry.json --show-public-key
```

Collect all three public keys and add the **other two** peers to each twin's `"peers"` array:

```json
"peers": [
  { "name": "Search & Rescue", "public_key": "<128-hex-sar-key>" },
  { "name": "Incident Command", "public_key": "<128-hex-ic-key>" }
]
```

> The sidecar intentionally refuses non-loopback `"listen"` addresses. Keep `"listen"` bound to `127.0.0.1` / `::1` / `localhost` on every host.

### 6.4 Start the Three Twins

On each twin host, export the matching passphrase and start the sidecar:

```bash
export RDO_NETWORK_PASSPHRASE="replace-with-strong-shared-secret"
r3akt-rdo-sidecar --config forestry.json
```

Confirm the startup line prints `ifac=enabled` (the passphrase itself is never logged):

```text
r3akt-rdo-sidecar started: label="Forestry Department" ... backbone=192.168.1.10:4242 ifac=enabled ...
```

### 6.5 Run the Three Scenario Scripts

Start one script on each machine, pointing `--api` at that machine's local loopback sidecar:

- **Forestry machine:**
  ```bash
  python3 packages/r3akt-rdo-adapter/scripts/twin_forestry.py \
    --api http://127.0.0.1:18491 --interval 15
  ```
- **Search & Rescue machine:**
  ```bash
  python3 packages/r3akt-rdo-adapter/scripts/twin_sar.py \
    --api http://127.0.0.1:18492 --interval 15
  ```
- **Incident Command machine:**
  ```bash
  python3 packages/r3akt-rdo-adapter/scripts/twin_incident_command.py \
    --api http://127.0.0.1:18490 --interval 15
  ```

Optionally open Studio on the Incident Command machine:

```bash
dafrion-studio --rdo-snapshot http://127.0.0.1:18490
```

---

## 7. Verification Commands

Unit & sidecar tests (no `reticulumd` needed):

```bash
python3 -m py_compile packages/r3akt-rdo-adapter/scripts/*.py
cargo +1.99.1 fmt --all -- --check
cargo +1.99.1 clippy -p r3akt-rdo-adapter --all-targets -- -D warnings
cargo +1.99.1 test -p r3akt-rdo-adapter
```

Real-`reticulumd` integration proofs:

```bash
RETICULUMD_BIN=/path/to/LXMF-rs/target/debug/reticulumd \
  cargo +1.99.1 test -p r3akt-rdo-adapter --test backbone_network_proof -- --ignored --nocapture

RETICULUMD_BIN=/path/to/LXMF-rs/target/debug/reticulumd \
  cargo +1.99.1 test -p r3akt-rdo-adapter --test backbone_passphrase -- --ignored --nocapture

RETICULUMD_BIN=/path/to/LXMF-rs/target/debug/reticulumd \
  cargo +1.99.1 test -p r3akt-rdo-adapter --test three_twins_e2e -- --ignored --nocapture
```
