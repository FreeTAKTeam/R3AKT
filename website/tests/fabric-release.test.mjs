import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { buildSnapshot, parseRecord, recordUrl, refresh, releaseUrl, snapshotFile } from "../scripts/sync-fabric-release.mjs";

const now = "2026-12-24T12:00:00.000Z";
const recordText = (version, extra = "") => `
schema_version = 1 # the only known schema
[published]
version = "${version}"
date = "2026-12-23"
asset_prefix = "fabric"
minimum_rust = "1.89"
summary = "A # inside a string is not a comment."
crates_io = "complete"
crates_io_missing = [
]
${extra}
[conformance.release_baseline]
reticulum_version = "1.5.2"
lxmf_version = "0.9.6"
[conformance.main]
reticulum_version = "1.6.2"
lxmf_version = "1.3.2"
`;
const suffixes = ["linux-x86_64.tar.gz", "amd64.deb", "amd64.rpm", "linux-aarch64.tar.gz", "arm64.deb", "arm64.rpm", "linux-armv7.tar.gz", "armhf.deb", "armhf.rpm", "windows-x86_64.zip", "x64.msi", "macos-aarch64.tar.gz", "macos-x86_64.tar.gz"];
const published = (version, changes = {}) => ({
  tag_name: `v${version}`, draft: false, prerelease: false, published_at: "2026-12-23T15:07:23Z",
  assets: ["SHA256SUMS.txt", "SHA256SUMS-macos.txt", ...suffixes.map(suffix => `fabric_${version}_${suffix}`)].map(name => ({
    name, state: "uploaded", browser_download_url: `https://github.com/FreeTAKTeam/LXMF-rs/releases/download/v${version}/${name}`,
  })),
  ...changes,
});
const without = (version, pattern) => {
  const release = published(version);
  return { ...release, assets: release.assets.filter(asset => !pattern.test(asset.name)) };
};
const snapshot = (version, { release = published(version), extra, ...rest } = {}) =>
  buildSnapshot({ record: parseRecord(recordText(version, extra)), release, previous: null, now, ...rest });

test("a newer record moves every Fabric link to the new tag (the v0.18.0 to v0.19.0 mismatch)", () => {
  const next = snapshot("0.19.0", { previous: snapshot("0.18.0") });
  assert.equal(next.tag, "v0.19.0");
  const links = JSON.stringify(next).match(/https:[^"]+/g);
  assert.ok(links.length > 10);
  for (const link of links) assert.ok(link.includes("/download/v0.19.0/"), link);
  assert.ok(!JSON.stringify(next).includes("0.18.0"));
});

test("published version, reference baseline, development target and prerelease stay separate", () => {
  const extra = '[prerelease]\nversion = "0.21.0-rc.1"\ndate = "2027-01-10"';
  const data = snapshot("0.20.0", { extra, prerelease: published("0.21.0-rc.1", { prerelease: true }) });
  assert.equal(data.version, "0.20.0");
  assert.deepEqual(data.baseline, { reticulum: "1.5.2", lxmf: "0.9.6" });
  assert.deepEqual(data.main, { reticulum: "1.6.2", lxmf: "1.3.2" });
  assert.deepEqual(data.prerelease, { version: "0.21.0-rc.1", tag: "v0.21.0-rc.1" });
  assert.throws(() => snapshot("0.20.0", { extra, prerelease: published("0.21.0-rc.1") }), /not marked as a prerelease/);
});

test("stale, unpublished, prerelease and mismatched releases are refused", () => {
  assert.throws(() => snapshot("0.19.0", { previous: snapshot("0.20.0") }), /older than the verified 0\.20\.0/);
  assert.throws(() => snapshot("0.9.0", { previous: snapshot("0.10.0") }), /older/);
  assert.throws(() => snapshot("0.20.0", { release: published("0.20.0", { draft: true }) }), /not published/);
  assert.throws(() => snapshot("0.20.0", { release: published("0.20.0", { prerelease: true }) }), /marked as a prerelease/);
  assert.throws(() => snapshot("0.20.0", { release: published("0.19.0") }), /GitHub returned v0\.19\.0/);
  assert.throws(() => snapshot("0.21.0-rc.1"), /not a stable version/);
});

test("a partial release is refused, except for macOS archives, which can arrive later", () => {
  assert.throws(() => snapshot("0.20.0", { release: without("0.20.0", /linux-aarch64/) }), /no Linux ARM64 archive/);
  assert.throws(() => snapshot("0.20.0", { release: without("0.20.0", /SHA256SUMS\.txt/) }), /no SHA256SUMS/);
  const early = snapshot("0.20.0", { release: without("0.20.0", /macos/) });
  assert.deepEqual(early.downloads.map(item => item.id), ["linux-x86_64", "linux-aarch64", "linux-armv7", "windows-x86_64"]);
  assert.deepEqual(early.checksums.map(item => item.name), ["SHA256SUMS.txt"]);
  const uploading = published("0.20.0");
  uploading.assets.find(asset => asset.name.endsWith("windows-x86_64.zip")).state = "starter";
  assert.throws(() => snapshot("0.20.0", { release: uploading }), /no Windows x86-64 archive/);
});

test("unreadable or unavailable input is an error, never partial data", async () => {
  assert.throws(() => parseRecord("version = { nope }"), /line 1/);
  assert.throws(() => parseRecord("just text"), /line 1/);
  const answers = { [recordUrl]: () => new Response(recordText("0.20.0")), [releaseUrl("v0.20.0")]: () => Response.json(published("0.20.0")) };
  const fetch = async url => answers[url]?.() ?? new Response("", { status: 404 });
  assert.equal((await refresh({ fetch, now })).verifiedAt, now);
  answers[releaseUrl("v0.20.0")] = undefined;
  await assert.rejects(refresh({ fetch, now }), /answered 404/);
  answers[recordUrl] = () => new Response("", { status: 503 });
  await assert.rejects(refresh({ fetch, now }), /answered 503/);
  await assert.rejects(refresh({ fetch: async () => { throw new Error("offline"); }, now }), /offline/);
});

test("the committed snapshot has the generated shape", () => {
  const data = JSON.parse(readFileSync(snapshotFile, "utf8"));
  assert.deepEqual(Object.keys(data), Object.keys(snapshot("0.20.0")));
  assert.equal(data.tag, `v${data.version}`);
  assert.ok(!Number.isNaN(Date.parse(data.verifiedAt)));
});
