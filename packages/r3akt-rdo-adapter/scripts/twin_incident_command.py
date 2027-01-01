#!/usr/bin/env python3
"""Independent twin script for Incident Command.

Owns mission Fire in the Woods and assigns Water Tanker #1 and Thermal Drone.
After observing the initial graph:
  - t = 0: attempts to mark Water Tanker #1 LOST and verifies HTTP 403 NOT_AUTHORIZED.
  - waits until Water Tanker #1 and Rescue Boat are withdrawn, Thermal Drone stays
    AVAILABLE and assigned, and Fire in the Woods stays ACTIVE.
"""

from __future__ import annotations

import argparse
import sys

from rdo_client import (
    DRONE_NAME,
    MISSION_NAME,
    TANKER_NAME,
    TYPE_ASSET,
    TYPE_ASSIGNED_ASSET,
    TYPE_MISSION,
    TYPE_ORGANIZATION,
    RdoClient,
    add_common_args,
    final_state_ready,
    find_object_by_iri,
    find_object_by_label,
    initial_graph_from_snapshot,
    log_step,
    wait_for_healthz,
    wait_until,
)

TWIN_NAME = "Incident Command"


def main() -> int:
    parser = argparse.ArgumentParser(description="Incident Command RDO twin script")
    add_common_args(parser, "http://127.0.0.1:18490")
    args = parser.parse_args()

    client = RdoClient(args.api, TWIN_NAME, request_timeout=args.request_timeout)
    wait_for_healthz(client, args.timeout)
    ident = client.identity()
    log_step(TWIN_NAME, f"connected to {args.api} twin_id={ident['twin_id']}")

    org = client.create_object(
        {
            "type_iri": TYPE_ORGANIZATION,
            "name": "Incident Command",
            "description": "Unified incident command post",
        }
    )
    log_step(TWIN_NAME, f"created Organization '{org['label']}' iri={org['iri']}")

    mission = client.create_object(
        {
            "type_iri": TYPE_MISSION,
            "name": MISSION_NAME,
            "description": "Wildfire response in the north woods",
            "mission_status": "ACTIVE",
            "owner_org_iri": org["iri"],
        }
    )
    mission_iri = mission["iri"]
    log_step(TWIN_NAME, f"created Mission '{MISSION_NAME}' iri={mission_iri} status=ACTIVE")

    evac_mission = client.create_object(
        {
            "type_iri": TYPE_MISSION,
            "name": "Evacuate Cedar Ridge",
            "description": "Civilian evacuation along Cedar Ridge corridor",
            "mission_status": "ACTIVE",
            "owner_org_iri": org["iri"],
        }
    )
    log_step(
        TWIN_NAME,
        f"created Mission '{evac_mission['label']}' iri={evac_mission['iri']} status=ACTIVE",
    )

    command_assets: list[dict[str, str]] = []
    for spec in (
        {
            "name": "Command Vehicle #1",
            "description": "Mobile incident command post vehicle",
            "asset_type": "vehicle",
            "asset_status": "IN_USE",
            "quantity": "1",
            "unit": "unit",
        },
        {
            "name": "Satellite Terminal #1",
            "description": "Off-grid satellite communications uplink",
            "asset_type": "radio",
            "asset_status": "AVAILABLE",
            "quantity": "2",
            "unit": "units",
        },
        {
            "name": "Field Generator #1",
            "description": "Portable ICP power generator",
            "asset_type": "equipment",
            "asset_status": "AVAILABLE",
            "quantity": "2",
            "unit": "units",
        },
        {
            "name": "Mobile Weather Station",
            "description": "Wind and humidity telemetry unit",
            "asset_type": "sensor",
            "asset_status": "AVAILABLE",
            "quantity": "1",
            "unit": "unit",
        },
    ):
        asset = client.create_object(
            {
                "type_iri": TYPE_ASSET,
                "owner_org_iri": org["iri"],
                **spec,
            }
        )
        command_assets.append(asset)
        log_step(
            TWIN_NAME,
            f"created Asset '{spec['name']}' iri={asset['iri']} status={spec['asset_status']}",
        )

    for asset in command_assets[:2]:
        rel = client.create_relationship(TYPE_ASSIGNED_ASSET, asset["iri"], mission_iri)
        log_step(
            TWIN_NAME,
            f"assigned '{asset['label']}' -> '{MISSION_NAME}' rel_iri={rel['iri']}",
        )

    tanker = wait_until(
        lambda: find_object_by_label(client.snapshot(), TANKER_NAME, TYPE_ASSET),
        timeout=args.timeout,
        twin=TWIN_NAME,
        object_name=TANKER_NAME,
        step="discover_water_tanker",
    )
    drone = wait_until(
        lambda: find_object_by_label(client.snapshot(), DRONE_NAME, TYPE_ASSET),
        timeout=args.timeout,
        twin=TWIN_NAME,
        object_name=DRONE_NAME,
        step="discover_thermal_drone",
    )
    tanker_iri = tanker["iri"]
    drone_iri = drone["iri"]
    log_step(TWIN_NAME, f"discovered '{TANKER_NAME}' ({tanker_iri}) and '{DRONE_NAME}' ({drone_iri})")

    rel_tanker = client.create_relationship(TYPE_ASSIGNED_ASSET, tanker_iri, mission_iri)
    log_step(TWIN_NAME, f"assigned '{TANKER_NAME}' -> '{MISSION_NAME}' rel_iri={rel_tanker['iri']}")
    rel_drone = client.create_relationship(TYPE_ASSIGNED_ASSET, drone_iri, mission_iri)
    log_step(TWIN_NAME, f"assigned '{DRONE_NAME}' -> '{MISSION_NAME}' rel_iri={rel_drone['iri']}")

    wait_until(
        lambda: initial_graph_from_snapshot(client.snapshot()),
        timeout=args.timeout,
        twin=TWIN_NAME,
        object_name="initial-graph",
        step="wait_for_initial_graph",
    )
    log_step(TWIN_NAME, "initial graph visible in local snapshot")

    # Attempt unauthorized foreign edit immediately (before Forestry's MAINTENANCE update).
    status_code, payload = client.try_update_object(
        {
            "iri": tanker_iri,
            "properties": {"asset_status": "LOST"},
        }
    )
    remote_status = payload.get("status") if isinstance(payload, dict) else None
    if status_code != 403 or remote_status != "NOT_AUTHORIZED":
        raise RuntimeError(
            f"[{TWIN_NAME}] unauthorized edit of '{TANKER_NAME}' ({tanker_iri}) "
            f"expected HTTP 403 NOT_AUTHORIZED, got HTTP {status_code} payload={payload}"
        )
    log_step(
        TWIN_NAME,
        f"unauthorized LOST edit of '{TANKER_NAME}' rejected as expected: HTTP {status_code} {remote_status}",
    )

    tanker_after_reject = find_object_by_iri(client.snapshot(), tanker_iri)
    if tanker_after_reject is None or tanker_after_reject.get("properties", {}).get("asset_status") != "AVAILABLE":
        raise RuntimeError(
            f"[{TWIN_NAME}] '{TANKER_NAME}' changed after rejected LOST edit: {tanker_after_reject}"
        )

    # Wait for the rest of the scenario to play out via RDO announces.
    wait_until(
        lambda: True if final_state_ready(client.snapshot()) else None,
        timeout=max(args.timeout, 8.0 * args.interval + 30.0),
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
