#!/usr/bin/env python3
"""Independent twin script for Forestry Department.

Owns Water Tanker #1. After observing the initial graph:
  - t = 1 * interval: sets Water Tanker #1 to MAINTENANCE (after IC's LOST attempt)
  - t = 4 * interval: withdraws Water Tanker #1 (after others observe MAINTENANCE)
"""

from __future__ import annotations

import argparse
import sys
import time

from rdo_client import (
    TANKER_NAME,
    TYPE_ASSET,
    TYPE_ORGANIZATION,
    RdoClient,
    add_common_args,
    final_state_ready,
    initial_graph_from_snapshot,
    log_step,
    wait_for_healthz,
    wait_until,
)

TWIN_NAME = "Forestry Department"


def main() -> int:
    parser = argparse.ArgumentParser(description="Forestry Department RDO twin script")
    add_common_args(parser, "http://127.0.0.1:18491")
    args = parser.parse_args()

    client = RdoClient(args.api, TWIN_NAME, request_timeout=args.request_timeout)
    wait_for_healthz(client, args.timeout)
    ident = client.identity()
    log_step(TWIN_NAME, f"connected to {args.api} twin_id={ident['twin_id']}")

    org = client.create_object(
        {
            "type_iri": TYPE_ORGANIZATION,
            "name": "Forestry Department",
            "description": "Forestry agency managing fire water tankers",
        }
    )
    log_step(TWIN_NAME, f"created Organization '{org['label']}' iri={org['iri']}")

    tanker = client.create_object(
        {
            "type_iri": TYPE_ASSET,
            "name": TANKER_NAME,
            "description": "5000L fire water tanker",
            "asset_type": "water_tanker",
            "asset_status": "AVAILABLE",
            "quantity": "5000",
            "unit": "liters",
            "owner_org_iri": org["iri"],
        }
    )
    tanker_iri = tanker["iri"]
    log_step(TWIN_NAME, f"created Asset '{TANKER_NAME}' iri={tanker_iri} status=AVAILABLE")

    for spec in (
        {
            "name": "Brush Engine #1",
            "description": "Type 3 wildland brush engine",
            "asset_type": "vehicle",
            "asset_status": "AVAILABLE",
            "quantity": "1",
            "unit": "unit",
        },
        {
            "name": "Pump Kit Alpha",
            "description": "Portable high-pressure fire pump kit",
            "asset_type": "pump",
            "asset_status": "AVAILABLE",
            "quantity": "2",
            "unit": "units",
        },
        {
            "name": "Bulldozer D6",
            "description": "Tracked fireline containment dozer",
            "asset_type": "vehicle",
            "asset_status": "IN_USE",
            "quantity": "1",
            "unit": "unit",
        },
        {
            "name": "Fire Hose Set #4",
            "description": "Forestry suppression hose cache",
            "asset_type": "hose",
            "asset_status": "AVAILABLE",
            "quantity": "300",
            "unit": "meters",
        },
        {
            "name": "Chainsaw Crew Kit",
            "description": "Timber-clearing sawyer equipment pack",
            "asset_type": "equipment",
            "asset_status": "AVAILABLE",
            "quantity": "4",
            "unit": "units",
        },
    ):
        asset = client.create_object(
            {
                "type_iri": TYPE_ASSET,
                "owner_org_iri": org["iri"],
                **spec,
            }
        )
        log_step(
            TWIN_NAME,
            f"created Asset '{spec['name']}' iri={asset['iri']} status={spec['asset_status']}",
        )

    wait_until(
        lambda: initial_graph_from_snapshot(client.snapshot()),
        timeout=args.timeout,
        twin=TWIN_NAME,
        object_name="initial-graph",
        step="wait_for_initial_graph",
    )
    log_step(TWIN_NAME, "initial graph visible in local snapshot")

    # Wait 1 interval so Incident Command's unauthorized LOST attempt runs first.
    time.sleep(args.interval)
    updated = client.update_object(
        {
            "iri": tanker_iri,
            "properties": {"asset_status": "MAINTENANCE"},
        }
    )
    log_step(
        TWIN_NAME,
        f"updated '{TANKER_NAME}' iri={tanker_iri} status=MAINTENANCE version={updated.get('version')}",
    )

    # Wait 3 intervals so other twins observe MAINTENANCE before permanent withdrawal.
    time.sleep(3.0 * args.interval)
    client.withdraw_object(tanker_iri)
    log_step(TWIN_NAME, f"withdrew '{TANKER_NAME}' iri={tanker_iri}")

    wait_until(
        lambda: True if final_state_ready(client.snapshot()) else None,
        timeout=args.timeout,
        twin=TWIN_NAME,
        object_name="final-state",
        step="wait_for_final_state",
    )
    log_step(TWIN_NAME, "final state confirmed (tanker & boat withdrawn, drone AVAILABLE, mission ACTIVE)")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:  # noqa: BLE001
        log_step(TWIN_NAME, f"ERROR: {exc}")
        sys.exit(1)
