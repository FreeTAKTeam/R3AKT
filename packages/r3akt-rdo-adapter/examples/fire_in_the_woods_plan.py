#!/usr/bin/env python3
"""Plans the synthetic "Fire in the Woods" data that `fire_in_the_woods_studio` seeds.

    ./fire_in_the_woods_plan.py [--objects 100000] > plan.json
    ./fire_in_the_woods_plan.py --check          # checks the plan and exits

40 % of the objects belong to each remote Twin (Forestry Dept, Mountain SAR), 20 % to the local
one (Incident Command). The plan has the shape of /v1/rdo/snapshot. Its IRIs are placeholders:
the seeder gives every object its own key, and with it its real RDO ID.
"""
import argparse
import json
import random
import sys
from collections import Counter

NS = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#"
ROLES = {
    "OwnedBy": ("owned_entity", "owner_organization"),
    "AssignedAsset": ("asset", "mission_or_assignment"),
}
PLACES = ["Cedar Ridge", "Elk Creek", "Granite Pass", "Pine Hollow", "Bear Lake", "Eagle Point",
          "Miller Canyon", "Otter Falls", "Red Bluff", "Silver Fork", "Timber Gap", "Wolf Meadow"]
# asset name, asset_type, unit, quantity range
FORESTRY = [("Water Tanker", "water_tanker", "liters", (3000, 12000)),
            ("Pump Kit", "pump", "units", (1, 4)), ("Fire Hose Set", "hose", "meters", (50, 400)),
            ("Chainsaw", "equipment", "units", (1, 6)), ("Bulldozer", "vehicle", "unit", (1, 1)),
            ("Crew Truck", "vehicle", "unit", (1, 1))]
SAR = [("Thermal Drone", "drone", "unit", (1, 2)), ("Rescue Helicopter", "helicopter", "unit", (1, 1)),
       ("Medical Kit", "medical", "units", (1, 20)), ("Rope Rescue Kit", "equipment", "units", (1, 8)),
       ("Handheld Radio", "radio", "units", (2, 30)), ("All-Terrain Vehicle", "vehicle", "unit", (1, 1))]
STATUS = ["AVAILABLE"] * 6 + ["IN_USE"] * 3 + ["MAINTENANCE"]
COMMAND = [("Command Vehicle", "vehicle", "unit", (1, 1)), ("Satellite Terminal", "radio", "units", (1, 3)),
           ("Generator", "equipment", "units", (1, 4)), ("Field Shelter", "equipment", "units", (1, 10)),
           ("Weather Station", "sensor", "unit", (1, 1)), ("Water Bladder", "water_tank", "liters", (1000, 20000))]


TASKS = ["Hold Line", "Evacuate", "Mop Up", "Search", "Protect", "Recon"]


def snapshot(total=100_000):
    rng = random.Random(20261230)  # the same plan every time
    remote = total * 2 // 5
    rels = []

    def iri(kind):
        return f"urn:rdo:{kind}:{rng.getrandbits(128):032x}"

    def twin(label):
        return {"twin_id": iri("twin"), "label": label, "online": True, "objects": []}

    def add(t, kind, name, **properties):
        o = {"iri": iri("object"), "type_iri": NS + kind, "label": name,
             "properties": {"name": name, **properties}, "withdrawn": False}
        t["objects"].append(o)
        return o["iri"]

    def link(t, kind, source, destination):
        a, b = ROLES[kind]
        rels.append({"iri": iri("object"), "type_iri": NS + kind, "source": source,
                     "destination": destination, "source_role": a, "destination_role": b,
                     "owner_twin": t["twin_id"], "withdrawn": False})

    def add_asset(t, name, asset_type, unit, amount, station, status, **more):
        a = add(t, "Asset", name, asset_type=asset_type, asset_status=status,
                quantity=str(amount), unit=unit, **more)
        link(t, "OwnedBy", a, station)
        return a

    def fill(t, size, stations, kit):
        """Assets of the Twin's stations, up to `size` objects."""
        assets = []
        for i in range(size - len(t["objects"])):
            name, asset_type, unit, (low, high) = rng.choice(kit)
            assets.append(add_asset(t, f"{name} #{i + 2}", asset_type, unit, rng.randint(low, high),
                                    stations[i % len(stations)], rng.choice(STATUS)))
        return assets

    def agency(label, about, unit, kit, named):
        t = twin(label)
        head = add(t, "Organization", label, description=about)
        named = add_asset(t, *named, head, "AVAILABLE")
        stations = []
        for i in range(max(1, remote // 200)):
            s = add(t, "Organization", f"{PLACES[i % 12]} {unit} {i + 1}",
                    description=f"{label} {unit.lower()} at {PLACES[i % 12]}")
            link(t, "OwnedBy", s, head)
            stations.append(s)
        return t, named, fill(t, remote, stations, kit)

    # The objects that the demo server looks up by name are the first of each Twin.
    forestry, tanker, f_assets = agency("Forestry Dept", "Wildfire suppression unit", "Fire Station", FORESTRY,
                                        ("Water Tanker #1", "water_tanker", "liters", 5000))
    sar, _, s_assets = agency("Mountain SAR", "Aerial thermal recon & rescue", "Rescue Base", SAR,
                              ("Thermal Drone", "drone", "unit", 1))

    size = total - 2 * remote
    local = twin("Incident Command")
    command = add(local, "Organization", "Incident Command", description="Unified wildfire command")
    missions, posts = [], []
    for i in range(max(1, size // 40)):
        name = "Fire in the Woods" if i == 0 else f"{rng.choice(TASKS)} {PLACES[i % 12]} {i + 1}"
        m = add(local, "Mission", name, mission_status="MISSION_ACTIVE",
                description="Sector north wildfire response" if i == 0 else f"Sector {PLACES[i % 12]}")
        link(local, "OwnedBy", m, command)
        missions.append(m)
    for i in range(max(1, size // 200)):
        p = add(local, "Organization", f"{PLACES[i % 12]} Command Post {i + 1}",
                description=f"Incident Command post at {PLACES[i % 12]}")
        link(local, "OwnedBy", p, command)
        posts.append(p)
    own = fill(local, size, posts, COMMAND)
    # Incident Command assigns its own assets and those of the agencies. The Thermal Drone stays
    # free, for a person to assign.
    link(local, "AssignedAsset", tanker, missions[0])
    others = f_assets + s_assets
    for i, a in enumerate(rng.sample(own, len(own) // 3) + rng.sample(others, len(others) // 10)):
        link(local, "AssignedAsset", a, missions[i % len(missions)])
    del local["online"]
    return {"local_twin": local, "foreign_twins": [forestry, sar], "relationships": rels}


def summary(s):
    twins = [s["local_twin"], *s["foreign_twins"]]
    owner = {o["iri"]: t["twin_id"] for t in twins for o in t["objects"]}
    cross = sum(owner[r["source"]] != owner[r["destination"]] for r in s["relationships"])
    sizes = ", ".join(f"{t['label']} {len(t['objects']):,}" for t in twins)
    return f"{len(owner):,} objects ({sizes}), {len(s['relationships']):,} relationships ({cross:,} across Twins)"


def check():
    s = snapshot()
    assert s == snapshot(), "the same size gives the same data"
    twins = [s["local_twin"], *s["foreign_twins"]]
    assert [len(t["objects"]) for t in twins] == [20_000, 40_000, 40_000]
    iris = [o["iri"] for t in twins for o in t["objects"]]
    links = [r["iri"] for r in s["relationships"]]
    assert len(set(iris + links)) == len(iris) + len(links), "every IRI is unique"
    known = set(iris)
    assert all(r["source"] in known and r["destination"] in known for r in s["relationships"])
    print(summary(s))
    print(Counter(o["type_iri"].removeprefix(NS) for t in twins for o in t["objects"]).most_common())
    print(Counter(r["type_iri"].removeprefix(NS) for r in s["relationships"]).most_common())


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--objects", type=int, default=100_000)
    p.add_argument("--check", action="store_true")
    args = p.parse_args()
    if args.check:
        return check()
    if args.objects < 100:
        p.error("--objects must be at least 100")
    plan = snapshot(args.objects)
    print(summary(plan), file=sys.stderr)
    json.dump(plan, sys.stdout, separators=(",", ":"))


if __name__ == "__main__":
    main()
