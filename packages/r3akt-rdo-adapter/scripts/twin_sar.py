#!/usr/bin/env python3
"""Independent twin script for Search & Rescue.

Owns Thermal Drone and Rescue Boat. After observing the initial graph:
  - t = 2 * interval: creates Rescue Boat (AVAILABLE)
  - t = 3 * interval: links Rescue Boat to Fire in the Woods (owned by SAR)
  - t = 4 * interval: updates Rescue Boat to IN_USE
  - t = 5 * interval: withdraws Rescue Boat
"""

from __future__ import annotations

import argparse
import sys
import time

from rdo_client import (
    BOAT_NAME,
    DRONE_NAME,
    MISSION_NAME,
    TYPE_ASSET,
    TYPE_ASSIGNED_ASSET,
    TYPE_ORGANIZATION,
    RdoClient,
    add_common_args,
    final_state_ready,
    initial_graph_from_snapshot,
    log_step,
    wait_for_healthz,
    wait_until,
)

TWIN_NAME = "Search & Rescue"


def main() -> int:
    parser = argparse.ArgumentParser(description="Search & Rescue RDO twin script")
    add_common_args(parser, "http://127.0.0.1:18492")
    args = parser.parse_args()

    client = RdoClient(args.api, TWIN_NAME, request_timeout=args.request_timeout)
    wait_for_healthz(client, args.timeout)
    ident = client.identity()
    log_step(TWIN_NAME, f"connected to {args.api} twin_id={ident['twin_id']}")

    org = client.create_object(
        {
            "type_iri": TYPE_ORGANIZATION,
            "name": "Search & Rescue",
            "description": "Search and rescue team operating drones and boats",
        }
    )
    log_step(TWIN_NAME, f"created Organization '{org['label']}' iri={org['iri']}")

    drone = client.create_object(
        {
            "type_iri": TYPE_ASSET,
            "name": DRONE_NAME,
            "description": "Thermal imaging quadcopter",
            "asset_type": "drone",
            "asset_status": "AVAILABLE",
            "quantity": "1",
            "unit": "unit",
            "owner_org_iri": org["iri"],
        }
    )
    log_step(TWIN_NAME, f"created Asset '{DRONE_NAME}' iri={drone['iri']} status=AVAILABLE")

    for spec in (
        {
            "name": "Rescue Helicopter #1",
            "description": "Hoist-equipped aerial extraction helicopter",
            "asset_type": "helicopter",
            "asset_status": "AVAILABLE",
            "quantity": "1",
            "unit": "unit",
        },
        {
            "name": "4x4 Ambulance",
            "description": "All-terrain medical response vehicle",
            "asset_type": "vehicle",
            "asset_status": "AVAILABLE",
            "quantity": "1",
            "unit": "unit",
        },
        {
            "name": "Medical Kit Bravo",
            "description": "Field trauma and burn-care pack",
            "asset_type": "medical",
            "asset_status": "AVAILABLE",
            "quantity": "10",
            "unit": "units",
        },
        {
            "name": "Rope Rescue Kit",
            "description": "High-angle canyon extraction gear",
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

    graph = wait_until(
        lambda: initial_graph_from_snapshot(client.snapshot()),
        timeout=args.timeout,
        twin=TWIN_NAME,
        object_name="initial-graph",
        step="wait_for_initial_graph",
    )
    mission_iri = graph["mission"]["iri"]
    log_step(TWIN_NAME, f"initial graph visible in local snapshot (mission={mission_iri})")

    time.sleep(2.0 * args.interval)
    boat = client.create_object(
        {
            "type_iri": TYPE_ASSET,
            "name": BOAT_NAME,
            "description": "Inflatable river rescue boat",
            "asset_type": "boat",
            "asset_status": "AVAILABLE",
            "quantity": "1",
            "unit": "unit",
            "owner_org_iri": org["iri"],
        }
    )
    boat_iri = boat["iri"]
    log_step(TWIN_NAME, f"created Asset '{BOAT_NAME}' iri={boat_iri} status=AVAILABLE")

    time.sleep(args.interval)
    rel = client.create_relationship(TYPE_ASSIGNED_ASSET, boat_iri, mission_iri)
    log_step(
        TWIN_NAME,
        f"linked '{BOAT_NAME}' -> '{MISSION_NAME}' rel_iri={rel['iri']}",
    )

    time.sleep(args.interval)
    updated = client.update_object(
        {
            "iri": boat_iri,
            "properties": {"asset_status": "IN_USE"},
        }
    )
    log_step(
        TWIN_NAME,
        f"updated '{BOAT_NAME}' iri={boat_iri} status=IN_USE version={updated.get('version')}",
    )

    time.sleep(args.interval)
    client.withdraw_object(boat_iri)
    log_step(TWIN_NAME, f"withdrew '{BOAT_NAME}' iri={boat_iri}")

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
