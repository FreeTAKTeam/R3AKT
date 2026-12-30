"""Shared stdlib-only HTTP client and wait helpers for the R3AKT RDO twin scripts."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
import time
from typing import Any, Callable, TypeVar
import urllib.error
import urllib.request

TYPE_ORGANIZATION = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#Organization"
TYPE_ASSET = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#Asset"
TYPE_MISSION = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#Mission"
TYPE_OWNED_BY = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#OwnedBy"
TYPE_ASSIGNED_ASSET = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#AssignedAsset"

TANKER_NAME = "Water Tanker #1"
DRONE_NAME = "Thermal Drone"
MISSION_NAME = "Fire in the Woods"
BOAT_NAME = "Rescue Boat"

T = TypeVar("T")


def utc_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"


def log_step(twin: str, message: str) -> None:
    print(f"{utc_now()} [{twin}] {message}", flush=True)


class TwinApiError(RuntimeError):
    """Raised when a local twin HTTP endpoint returns an unexpected error."""

    def __init__(self, status_code: int, message: str, payload: Any = None) -> None:
        super().__init__(f"HTTP {status_code}: {message}")
        self.status_code = status_code
        self.payload = payload


class RdoClient:
    """Minimal HTTP/1.1 client talking solely to one twin's local API."""

    def __init__(self, base_url: str, twin_name: str, request_timeout: float = 20.0) -> None:
        self.base_url = base_url.rstrip("/")
        self.twin_name = twin_name
        self.request_timeout = request_timeout

    def _request(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
    ) -> tuple[int, Any]:
        url = f"{self.base_url}{path}"
        data: bytes | None = None
        headers: dict[str, str] = {"Accept": "application/json"}
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=self.request_timeout) as resp:
                raw = resp.read().decode("utf-8")
                parsed = json.loads(raw) if raw else None
                return int(resp.status), parsed
        except urllib.error.HTTPError as err:
            raw = err.read().decode("utf-8", errors="replace")
            try:
                parsed = json.loads(raw) if raw else None
            except json.JSONDecodeError:
                parsed = {"raw": raw}
            return int(err.code), parsed

    def _expect(
        self,
        method: str,
        path: str,
        expected_statuses: tuple[int, ...],
        body: dict[str, Any] | None = None,
    ) -> Any:
        status, payload = self._request(method, path, body)
        if status not in expected_statuses:
            detail = payload.get("error") if isinstance(payload, dict) else str(payload)
            raise TwinApiError(
                status,
                f"[{self.twin_name}] {method} {path} failed: {detail or payload}",
                payload=payload,
            )
        return payload

    def healthz(self) -> tuple[int, Any]:
        return self._request("GET", "/healthz")

    def identity(self) -> dict[str, Any]:
        return self._expect("GET", "/v1/rdo/identity", (200,))

    def snapshot(self) -> dict[str, Any]:
        return self._expect("GET", "/v1/rdo/snapshot", (200,))

    def create_object(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._expect("POST", "/v1/rdo/objects", (201,), payload)

    def update_object(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._expect("POST", "/v1/rdo/objects/update", (200,), payload)

    def try_update_object(self, payload: dict[str, Any]) -> tuple[int, Any]:
        return self._request("POST", "/v1/rdo/objects/update", payload)

    def withdraw_object(self, iri: str) -> dict[str, Any]:
        return self._expect("POST", "/v1/rdo/objects/withdraw", (200,), {"iri": iri})

    def create_relationship(self, type_iri: str, source: str, destination: str) -> dict[str, Any]:
        return self._expect(
            "POST",
            "/v1/rdo/relationships",
            (201,),
            {"type_iri": type_iri, "source": source, "destination": destination},
        )


def wait_until(
    predicate: Callable[[], T | None],
    *,
    timeout: float,
    twin: str,
    object_name: str,
    step: str,
    poll_interval: float = 0.25,
) -> T:
    """Poll `predicate` until it returns a non-None value or `timeout` elapses."""
    deadline = time.monotonic() + timeout
    last_err: Exception | None = None
    while True:
        try:
            result = predicate()
        except (urllib.error.URLError, TimeoutError, OSError, TwinApiError) as err:
            last_err = err
            result = None
        if result is not None:
            return result
        if time.monotonic() >= deadline:
            suffix = f" (last error: {last_err})" if last_err is not None else ""
            raise TimeoutError(
                f"[{twin}] timed out after {timeout:.1f}s waiting for "
                f"object '{object_name}' during step '{step}'{suffix}"
            )
        time.sleep(poll_interval)


def wait_for_healthz(client: RdoClient, timeout: float) -> None:
    def check() -> bool | None:
        status, _ = client.healthz()
        return True if status == 200 else None

    wait_until(
        check,
        timeout=timeout,
        twin=client.twin_name,
        object_name="local-api",
        step="wait_for_healthz",
    )


def all_objects(snapshot: dict[str, Any]) -> list[dict[str, Any]]:
    objs = list(snapshot.get("local_twin", {}).get("objects", []))
    for foreign in snapshot.get("foreign_twins", []):
        objs.extend(foreign.get("objects", []))
    return objs


def find_object_by_label(
    snapshot: dict[str, Any],
    label: str,
    type_iri: str | None = None,
) -> dict[str, Any] | None:
    for obj in all_objects(snapshot):
        if obj.get("label") != label:
            continue
        if type_iri is not None and obj.get("type_iri") != type_iri:
            continue
        return obj
    return None


def find_object_by_iri(snapshot: dict[str, Any], iri: str) -> dict[str, Any] | None:
    for obj in all_objects(snapshot):
        if obj.get("iri") == iri:
            return obj
    return None


def find_relationship(
    snapshot: dict[str, Any],
    type_iri: str,
    source_iri: str,
    destination_iri: str,
    *,
    include_withdrawn: bool = False,
) -> dict[str, Any] | None:
    for rel in snapshot.get("relationships", []):
        if not include_withdrawn and rel.get("withdrawn"):
            continue
        if (
            rel.get("type_iri") == type_iri
            and rel.get("source") == source_iri
            and rel.get("destination") == destination_iri
        ):
            return rel
    return None


def initial_graph_from_snapshot(snapshot: dict[str, Any]) -> dict[str, dict[str, Any]] | None:
    """Return the initial graph entities/links when all are present and active."""
    tanker = find_object_by_label(snapshot, TANKER_NAME, TYPE_ASSET)
    drone = find_object_by_label(snapshot, DRONE_NAME, TYPE_ASSET)
    mission = find_object_by_label(snapshot, MISSION_NAME, TYPE_MISSION)
    if tanker is None or drone is None or mission is None:
        return None
    if tanker.get("withdrawn") or drone.get("withdrawn") or mission.get("withdrawn"):
        return None
    if tanker.get("properties", {}).get("asset_status") != "AVAILABLE":
        return None
    if drone.get("properties", {}).get("asset_status") != "AVAILABLE":
        return None
    if mission.get("properties", {}).get("mission_status") != "ACTIVE":
        return None
    tanker_rel = find_relationship(
        snapshot, TYPE_ASSIGNED_ASSET, tanker["iri"], mission["iri"]
    )
    drone_rel = find_relationship(
        snapshot, TYPE_ASSIGNED_ASSET, drone["iri"], mission["iri"]
    )
    if tanker_rel is None or drone_rel is None:
        return None
    return {
        "tanker": tanker,
        "drone": drone,
        "mission": mission,
        "tanker_assignment": tanker_rel,
        "drone_assignment": drone_rel,
    }


def final_state_ready(snapshot: dict[str, Any]) -> bool:
    tanker = find_object_by_label(snapshot, TANKER_NAME, TYPE_ASSET)
    boat = find_object_by_label(snapshot, BOAT_NAME, TYPE_ASSET)
    drone = find_object_by_label(snapshot, DRONE_NAME, TYPE_ASSET)
    mission = find_object_by_label(snapshot, MISSION_NAME, TYPE_MISSION)
    if tanker is None or boat is None or drone is None or mission is None:
        return False
    if not tanker.get("withdrawn") or not boat.get("withdrawn"):
        return False
    if drone.get("withdrawn") or drone.get("properties", {}).get("asset_status") != "AVAILABLE":
        return False
    if mission.get("withdrawn") or mission.get("properties", {}).get("mission_status") != "ACTIVE":
        return False
    drone_rel = find_relationship(
        snapshot, TYPE_ASSIGNED_ASSET, drone["iri"], mission["iri"]
    )
    return drone_rel is not None


def add_common_args(parser: argparse.ArgumentParser, default_api: str) -> None:
    parser.add_argument(
        "--api",
        default=default_api,
        help=f"Local twin API base URL (default: {default_api})",
    )
    parser.add_argument(
        "--interval",
        type=float,
        default=15.0,
        help="Seconds between scenario actions (default: 15)",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=60.0,
        help="Maximum seconds to wait for each state transition (default: 60)",
    )
    parser.add_argument(
        "--request-timeout",
        type=float,
        default=20.0,
        help="HTTP request timeout in seconds (default: 20)",
    )
