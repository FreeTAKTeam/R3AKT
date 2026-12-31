import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { normalizeBase } from "../scripts/pages-base.mjs";

const root = path.resolve("dist");
const html = readFileSync(path.join(root, "index.html"), "utf8");
const fabricPage = readFileSync(path.join(root, "fabric/index.html"), "utf8");
const notFound = readFileSync(path.join(root, "404.html"), "utf8");
const base = normalizeBase(process.env.PAGES_BASE_PATH);
const fabric = JSON.parse(readFileSync("app/fabric-release.json", "utf8"));

test("export includes meaningful content before JavaScript runs", () => {
  for (const text of ["LXMF-rs", "Rust RNS", "Our RNS implementation.", fabric.tag, "Essential mode", "Put the stack", "Reticulum packet pack", "goTenna", "ATN BinoX", "REM Watch Status plugin", "Drone control over Reticulum", "YARA/releases/tag/v2.0.2", "Amazfit T-Rex 2 &amp; T-Rex 3 Pro", "reticulum_mobile_emergency_management/releases/tag/1.11.1", "releases/download/1.11.1/phone-camera.apk", "Reticulum-Community-Hub/releases/tag/v3.0.0\"", "Vehicle HUD", "Team live video", "Reticulum Distributed Objects", "In development", "R3AKT SIGIL", "R3AKT UAS", "sigil/releases/tag/v0.2.0", "r3akt-uas/releases/tag/v0.2.2", "srQTixyQQUE", "pfzheybPAuM", "31 DEC 2026"]) assert.ok(html.includes(text), `Missing ${text}`);
  assert.ok(!html.includes('name="codex-preview"'));
  assert.ok(existsSync(path.join(root, ".nojekyll")));
});

test("every page and the CSS reference only existing files under the configured base", () => {
  const resolveAsset = url => {
    assert.ok(url.startsWith(base), `Missing base path: ${url}`);
    const relative = decodeURIComponent(url.slice(base.length).split(/[?#]/)[0]);
    const file = path.resolve(root, relative === "" || relative.endsWith("/") ? `${relative}index.html` : relative);
    assert.ok(file.startsWith(root + path.sep), `Asset escapes the export: ${url}`);
    assert.ok(existsSync(file), `Missing file: ${url}`);
    return file;
  };
  const urls = [...(html + fabricPage + notFound).matchAll(/(?:src|href)="(\/(?!\/)[^"#]*)"/g)].map(match => match[1]);
  assert.ok(urls.length > 5);
  const files = urls.map(resolveAsset);
  const stylesheets = files.filter(file => file.endsWith(".css"));
  assert.ok(stylesheets.length);
  let fonts = 0;
  for (const sheet of stylesheets) {
    for (const [, url] of readFileSync(sheet, "utf8").matchAll(/url\(["']?(\/(?!\/)[^)"']+)["']?\)/g)) {
      resolveAsset(url);
      if (/\.woff2?$/.test(url)) fonts++;
    }
  }
  assert.ok(fonts, "The built CSS must reference bundled fonts");
  assert.ok(notFound.includes(`href="${base}"`), "404 must link back to the deployed home");
});

test("every Fabric download points at the verified release", () => {
  const links = [...(html + fabricPage).matchAll(/href="(https:\/\/github\.com\/FreeTAKTeam\/LXMF-rs\/releases\/[^"]+)"/g)].map(match => match[1]);
  assert.ok(links.length >= 4 + fabric.downloads.length, `Only ${links.length} Fabric release links`);
  for (const link of links) assert.match(link, new RegExp(`/releases/(tag|download)/${fabric.tag.replaceAll(".", "\\.")}(/|$)`));
});

test("page anchors have corresponding targets", () => {
  for (const [name, page] of Object.entries({ html, fabricPage })) {
    const ids = new Set([...page.matchAll(/\bid="([^"]+)"/g)].map(match => match[1]));
    for (const match of page.matchAll(/href="#([^"]+)"/g)) assert.ok(ids.has(match[1]), `${name}: missing #${match[1]}`);
  }
  // Older links to the home page's Fabric sections keep working.
  for (const id of ["rust-stack", "performance"]) assert.ok(html.includes(`id="${id}"`), `Missing #${id}`);
});

test("the Fabric page has its own metadata, content and links to and from R3AKT", () => {
  const url = "https://freetakteam.github.io/R3AKT/fabric/";
  const pick = (page, pattern) => page.match(pattern)?.[1];
  for (const pattern of [/<title>([^<]+)</, /<meta name="description" content="([^"]+)"/]) {
    assert.ok(pick(fabricPage, pattern), `Missing ${pattern}`);
    assert.notEqual(pick(fabricPage, pattern), pick(html, pattern));
  }
  assert.ok(fabricPage.includes(`<link rel="canonical" href="${url}"`));
  assert.ok(fabricPage.includes(`<meta property="og:url" content="${url}"`));
  const image = pick(fabricPage, /<meta property="og:image" content="https:\/\/freetakteam\.github\.io\/R3AKT\/([^"]+)"/);
  assert.ok(existsSync(path.join(root, image)), `Missing social image ${image}`);
  assert.ok(readFileSync(path.join(root, "sitemap.xml"), "utf8").includes(`<loc>${url}</loc>`));
  for (const text of ["FORMERLY LXMF-RS", "Reticulum networking, LXMF messaging and shared objects in Rust.", "Distributed Objects.", "Status: draft", `tag = &quot;${fabric.tag}&quot;`, "Get started", fabric.tag, `lxmf = &quot;${fabric.version}&quot;`]) assert.ok(fabricPage.includes(text), `Missing ${text}`);
  assert.ok(html.includes(`href="${base}fabric/"`), "The home page must link to the Fabric page");
  assert.ok(fabricPage.includes(`href="${base}"`), "The Fabric page must link back to R3AKT");
});

test("the export charts the corrected measurements and serves only the current benchmark files", () => {
  const current = JSON.parse(readFileSync(path.join(root, "benchmarks/lxmf-fair-2026-11-01.json"), "utf8"));
  const chart = JSON.parse(readFileSync("app/benchmark-data.json", "utf8"));
  const source = current.comparisons;
  assert.equal(chart.rows.length, source.length);
  chart.rows.forEach((row, index) => {
    assert.equal(row.label, source[index].label);
    for (const side of ["rust", "python"]) {
      for (const metric of ["p50", "p95", "p99"]) assert.equal(row[side][metric], source[index][side][`${metric}_ns`]);
      assert.equal(row[side].throughput, source[index][side].throughput_ops_per_sec);
    }
  });
  assert.equal([...html.matchAll(/class="benchmark-row"/g)].length, source.length);
  const files = readdirSync(path.join(root, "benchmarks"), { recursive: true, withFileTypes: true }).filter(entry => entry.isFile());
  assert.deepEqual(files.map(entry => entry.name).sort(), [
    "LXMF-rs-LICENSE.txt", "lxmf-fair-2026-11-01.json", "provenance.json",
  ].sort());
});

test("the latest video leads the homepage and is accessible from the hero", () => {
  assert.ok(html.includes('href="#drone-video"'));
  assert.ok(html.includes("https://i.ytimg.com/vi/pfzheybPAuM/maxresdefault.jpg"));
  assert.ok(html.includes("https://www.youtube.com/watch?v=pfzheybPAuM"));
  assert.ok(html.indexOf('id="drone-video"') > 0 && html.indexOf('id="drone-video"') < html.indexOf('id="hud-video"'));
});

test("Vehicle HUD video is featured on the homepage and accessible from the hero", () => {
  assert.ok(html.includes('id="hud-video"'));
  assert.ok(html.includes('href="#hud-video"'));
  assert.ok(html.includes("https://i.ytimg.com/vi/SE9Rwp8t3Dc/maxresdefault.jpg"));
  assert.ok(html.includes("https://www.youtube.com/watch?v=SE9Rwp8t3Dc"));
  assert.match(html, /href="[^"]+\/docs\/userManual\.md#vehicle-hud"/);
});

test("SIGIL video is featured on the homepage and accessible from the hero", () => {
  assert.ok(html.includes('id="sigil-video"'));
  assert.ok(html.includes('href="#sigil-video"'));
  assert.ok(html.includes("SIGIL: mesh messaging with a Baofeng radio"));
  assert.ok(html.includes("https://i.ytimg.com/vi/srQTixyQQUE/mqdefault.jpg"));
  assert.ok(html.includes("https://www.youtube.com/watch?v=srQTixyQQUE"));
});
