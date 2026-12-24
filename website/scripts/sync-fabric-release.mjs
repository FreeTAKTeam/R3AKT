// Refreshes app/fabric-release.json from Fabric's release record, after checking the
// record against the published GitHub release. Any problem leaves the file as it is
// (the last verified data and its timestamp) and exits with status 1.
import { readFile, writeFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";

const repository = "FreeTAKTeam/LXMF-rs";
export const recordUrl = `https://raw.githubusercontent.com/${repository}/main/docs/releases/release-record.toml`;
export const releaseUrl = tag => `https://api.github.com/repos/${repository}/releases/tags/${tag}`;
export const snapshotFile = new URL("../app/fabric-release.json", import.meta.url);

// The macOS archives come from a separate workflow and may be attached later than the rest.
const platforms = [
  { id: "linux-x86_64", name: "Linux x86-64", archive: "linux-x86_64.tar.gz", packages: ["amd64.deb", "amd64.rpm"], required: true },
  { id: "linux-aarch64", name: "Linux ARM64", archive: "linux-aarch64.tar.gz", packages: ["arm64.deb", "arm64.rpm"], required: true },
  { id: "linux-armv7", name: "Linux ARMv7", archive: "linux-armv7.tar.gz", packages: ["armhf.deb", "armhf.rpm"], required: true },
  { id: "windows-x86_64", name: "Windows x86-64", archive: "windows-x86_64.zip", packages: ["x64.msi"], required: true },
  { id: "macos-aarch64", name: "macOS Apple silicon", archive: "macos-aarch64.tar.gz", packages: [] },
  { id: "macos-x86_64", name: "macOS Intel", archive: "macos-x86_64.tar.gz", packages: [] },
];

// The subset of TOML the record uses: tables, strings, integers, booleans and string arrays.
export function parseRecord(text) {
  const root = {};
  let table = root;
  const strip = line => line.match(/^(?:[^"#]|"(?:[^"\\]|\\.)*")*/)[0].trim();
  const lines = text.split(/\r?\n/).map(strip);
  for (let i = 0; i < lines.length; i++) {
    let line = lines[i];
    if (!line) continue;
    const header = line.match(/^\[([\w.-]+)\]$/);
    if (header) {
      table = header[1].split(".").reduce((node, key) => (node[key] ??= {}), root);
      continue;
    }
    const start = i + 1;
    while (/=\s*\[/.test(line) && !line.endsWith("]") && i + 1 < lines.length) line += ` ${lines[++i]}`;
    const pair = line.match(/^([\w-]+)\s*=\s*(.+)$/);
    if (!pair) throw new Error(`Release record line ${start} is not understood`);
    try {
      table[pair[1]] = JSON.parse(pair[2].replace(/,\s*\]$/, "]"));
    } catch {
      throw new Error(`Release record line ${start} has an unsupported value`);
    }
  }
  return root;
}

const order = version => version.split(".").map(Number);
const older = (a, b) => {
  const [left, right] = [order(a), order(b)];
  const index = left.findIndex((part, i) => part !== right[i]);
  return index >= 0 && left[index] < right[index];
};

function expect(condition, message) {
  if (!condition) throw new Error(message);
}

function checkRelease(release, version, prerelease) {
  expect(release?.tag_name === `v${version}`, `GitHub returned ${release?.tag_name} for v${version}`);
  expect(!release.draft && release.published_at, `v${version} is not published`);
  expect(release.prerelease === prerelease, `v${version} is ${release.prerelease ? "" : "not "}marked as a prerelease on GitHub`);
}

export function buildSnapshot({ record, release, prerelease, previous, now }) {
  expect(record.schema_version === 1, `Unknown release record schema ${record.schema_version}`);
  const { published, conformance } = record;
  expect(/^\d+\.\d+\.\d+$/.test(published?.version), `"${published?.version}" is not a stable version`);
  const { version } = published;
  expect(!previous || !older(version, previous.version), `The record lists ${version}, older than the verified ${previous?.version}`);
  checkRelease(release, version, false);
  expect(/^\d{4}-\d{2}-\d{2}$/.test(published.date), "The record has no release date");
  expect(/^[\w-]+$/.test(published.asset_prefix), "The record has no asset prefix");
  expect(/^\d+\.\d+(\.\d+)?$/.test(published.minimum_rust), "The record has no minimum Rust version");
  expect(["complete", "partial", "none"].includes(published.crates_io), "The record has no crates.io state");
  const reference = (row, name) => {
    expect(row?.reticulum_version && row?.lxmf_version, `The record has no ${name} reference versions`);
    return { reticulum: row.reticulum_version, lxmf: row.lxmf_version };
  };

  const assets = new Map(release.assets.filter(asset => asset.state === "uploaded").map(asset => [asset.name, asset.browser_download_url]));
  const base = `https://github.com/${repository}/releases/download/v${version}/`;
  const link = name => {
    if (!assets.has(name)) return null;
    expect(assets.get(name) === base + name, `${name} is not served from v${version}`);
    return { name, url: base + name };
  };
  const file = suffix => link(`${published.asset_prefix}_${version}_${suffix}`);
  const checksums = ["SHA256SUMS.txt", "SHA256SUMS-macos.txt"].map(link).filter(Boolean);
  expect(checksums[0]?.name === "SHA256SUMS.txt", `v${version} has no SHA256SUMS.txt`);
  const downloads = platforms.flatMap(({ id, name, archive, packages, required }) => {
    const main = file(archive);
    expect(main || !required, `v${version} has no ${name} archive`);
    return main ? [{ id, name, archive: main, packages: packages.map(file).filter(Boolean) }] : [];
  });

  if (record.prerelease) {
    expect(/^\d+\.\d+\.\d+-[\w.]+$/.test(record.prerelease.version), `"${record.prerelease.version}" is not a prerelease version`);
    checkRelease(prerelease, record.prerelease.version, true);
  }
  return {
    version,
    tag: `v${version}`,
    date: published.date,
    minimumRust: published.minimum_rust,
    cratesIo: published.crates_io,
    baseline: reference(conformance?.release_baseline, "release baseline"),
    main: reference(conformance?.main, "main"),
    prerelease: record.prerelease ? { version: record.prerelease.version, tag: `v${record.prerelease.version}` } : null,
    checksums,
    downloads,
    verifiedAt: now,
  };
}

export async function refresh({ fetch = globalThis.fetch, previous, now = new Date().toISOString(), token } = {}) {
  const get = async (url, headers = {}) => {
    const response = await fetch(url, { headers, signal: AbortSignal.timeout(30_000) });
    expect(response.ok, `${url} answered ${response.status}`);
    return response;
  };
  const github = { accept: "application/vnd.github+json", ...(token && { authorization: `Bearer ${token}` }) };
  const release = async version => (await get(releaseUrl(`v${version}`), github)).json();
  const record = parseRecord(await (await get(recordUrl)).text());
  expect(record.published?.version, "The record has no published version");
  return buildSnapshot({
    record,
    release: await release(record.published.version),
    prerelease: record.prerelease ? await release(record.prerelease.version) : null,
    previous,
    now,
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const previous = JSON.parse(await readFile(snapshotFile, "utf8").catch(() => "null"));
  try {
    const snapshot = await refresh({ previous, token: process.env.GITHUB_TOKEN });
    await writeFile(snapshotFile, JSON.stringify(snapshot, null, 2) + "\n");
    console.log(`Verified Fabric ${snapshot.tag} (${snapshot.date}): ${snapshot.downloads.length} platforms.`);
  } catch (error) {
    console.error(`Fabric release data not refreshed: ${error.message}`);
    console.error(previous ? `Keeping ${previous.tag}, verified ${previous.verifiedAt}.` : "There is no earlier verified data.");
    process.exitCode = 1;
  }
}
