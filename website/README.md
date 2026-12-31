# R3AKT — Sovereign Situational Awareness

English/Italian public information site for the R3AKT ecosystem: LXMF-rs / Rust RNS, REM, RCH, YARA, wearables, sensors and planned integrations. Built with React and Vite. The build prerenders the home page and the [Fabric page](https://freetakteam.github.io/R3AKT/fabric/), and the deployed site needs only a static web host.

## Run locally

Use Node.js 22.13 or newer and npm.

```sh
npm ci
npm run dev
```

For a production preview:

```sh
npm run build
npm run typecheck
npm test
npm start
```

Open the local URL printed by the command. The production preview defaults to port 4173. `dist/` is the deployable website, including the home page, `404.html`, bundled JavaScript and CSS, fonts, images, benchmark data and `.nojekyll`.

## Deploy with GitHub Pages

1. In **FreeTAKTeam/R3AKT → Settings → Pages → Build and deployment**, select **GitHub Actions** as the source.
2. Push changes to `website/` on `main`, or run **Actions → Deploy GitHub Pages → Run workflow** on `main`.
3. The [workflow](../.github/workflows/pages.yml) builds and validates the site from `website/` and deploys only `website/dist/`. The deploy job reports the published URL.

`actions/configure-pages` supplies `base_path` as `PAGES_BASE_PATH`. Vite normalizes it to `/R3AKT/` for `https://freetakteam.github.io/R3AKT/`, or `/` for a root site. Bundled assets and files in `public/` use that same base. Sections such as `#roadmap` and `#performance` are anchors on the home page. Unknown paths use the custom `404.html`, which links back to the deployed home.

### Build a repository-path export manually

Bash:

```sh
PAGES_BASE_PATH=/R3AKT npm run build
PAGES_BASE_PATH=/R3AKT npm test
PAGES_BASE_PATH=/R3AKT npm start
```

PowerShell:

```powershell
$env:PAGES_BASE_PATH = '/R3AKT'
npm run build
npm test
npm start
```

Run these commands from `website/` and open `http://127.0.0.1:4173/R3AKT/`. Leave `PAGES_BASE_PATH` unset for a root deployment. A path change requires a new build.

## Maintain capabilities and roadmap

REM uses the [approved horizontal logo](https://github.com/FreeTAKTeam/reticulum_mobile_emergency_management/tree/42cdc3276e669fb662ebe713fd00e4d2b835eeaf/assets/branding) from its repository, optimized for the product card, roadmap and architecture diagram.

The networking stack is presented as Fabric, formerly LXMF-rs. Its symbol and wordmark come from [the official Fabric assets](https://github.com/FreeTAKTeam/LXMF-rs/blob/44a16645c51b1ee0477f5d2621e5acc02b39660c/docs/fabric.md#brand-assets) and are served as optimized transparent PNGs. Keep technical package names, repository links, release tags and historical benchmark provenance aligned with their sources.

Edit `app/releases.ts` for REM, RCH, YARA, UAS, SIGIL and plugin versions, and `app/features.ts` for English/Italian descriptions, statuses and evidence links. In `app/releases.ts`, `fabric` on a product is the Fabric version that build ships with; change it only with that product's tag. `app/feature-roadmap.tsx` renders the filters and cards. Update the review date there whenever feature evidence is refreshed. Content is a reviewed snapshot.

### Fabric release data

`app/fabric-release.json` is generated from [Fabric's release record](https://github.com/FreeTAKTeam/LXMF-rs/blob/main/docs/releases/release-record.toml). Do not edit it by hand:

```sh
npm run sync:fabric
```

The script checks the record against the GitHub release (tag, publication state, prerelease flag, Linux and Windows archives, checksums) and records when it did so in `verifiedAt`. The published version, the reference baseline, the versions `main` is tested against and any prerelease are separate fields. On invalid, older or unavailable input it changes nothing and exits with an error.

The Pages workflow runs it before every build and once a day, so the site picks up a new Fabric release without an edit. If the check fails, the job fails and the deployed site stays as it is. `fabricNotes` in `app/features.ts` describes one version; a newer release shows a general text until it is updated.

| Status | Meaning |
| --- | --- |
| Published | A published product release is linked. Read its acceptance limits. |
| Preview | Downloadable testing build or proof of concept; not a stable-product claim. |
| In development | Implementation or source work exists; release/device acceptance may remain. |
| Soon | Announced upcoming integration; release details are pending. |
| Planned | Research or roadmap work, without a shipped integration. |

Release and roadmap review: 31 December 2026.

- [Fabric v0.23.0](https://github.com/FreeTAKTeam/LXMF-rs/releases/tag/v0.23.0) is the published release. Its reference baseline is Reticulum 1.5.2 and LXMF 0.9.6. It accepts file requests from a clock that is up to 60 seconds ahead, and since 0.22.0 a message refused on a dropped connection goes out on the next Link. It does not claim full parity with Reticulum 1.6.2 or LXMF 1.3.2.
- [REM 1.11.1](https://github.com/FreeTAKTeam/reticulum_mobile_emergency_management/releases/tag/1.11.1) uses Fabric 0.23.0. Its [release manifest](https://github.com/FreeTAKTeam/reticulum_mobile_emergency_management/releases/download/1.11.1/release-manifest.json) records Phone Camera 1.0.0, Watch Status 1.2.0, ATN Rangefinder 0.4.5, BLE Heart Rate 1.0.1 and goTenna Mesh 0.2.0-beta.2. The goTenna beta remains under Preview. Phone Camera, new in 1.11.0, sends the phone’s camera to a hub’s video server. [Vehicle HUD](https://github.com/FreeTAKTeam/reticulum_mobile_emergency_management/blob/1.11.1/docs/plugins/vehicle-hud.md) is built into REM since 1.10.0, so it has no APK of its own.
- [RCH 3.0.0](https://github.com/FreeTAKTeam/Reticulum-Community-Hub/releases/tag/v3.0.0) uses Fabric 0.23.0. It is the first full release of the Rust edition, so it and its live video moved from Preview to Published. [R3AKT UAS streamed to RCH](https://github.com/FreeTAKTeam/r3akt-uas/blob/4459fd3/docs/evidence/m5-video-first-stream.md) for the first time on 27 December, on the ground and in flight.
- [RCH Python 2.9.6](https://github.com/FreeTAKTeam/Reticulum-Community-Hub/releases/tag/2.9.6) is the published Python edition, now the maintenance line. The optional Rust mission-sync bridge is disabled by default.
- [YARA v2.0.2](https://github.com/FreeTAKTeam/YARA/releases/tag/v2.0.2) bundles Fabric 0.23.0 with YARA's patches, which fixes messages that got stuck on a dropped connection. The app itself is the same as 2.0.1. Its builds are unsigned and tested mostly on Linux x64.
- [R3AKT UAS 0.2.2](https://github.com/FreeTAKTeam/r3akt-uas/releases/tag/v0.2.2) uses Fabric 0.23.0 and is still an alpha for testers. Its notes say that this version has not flown; the documented flights used earlier builds.
- [R3AKT SIGIL 0.2.0](https://github.com/FreeTAKTeam/sigil/releases/tag/v0.2.0) uses Fabric 0.23.0 and is a pre-release, marked as an alpha on its card. Its notes say that it was not tested with a real radio or a live hub.
- [REM Tactical 1.4.0 and REM Sync 0.2.0](https://github.com/FreeTAKTeam/rem-tactical-trex2/releases/tag/v1.4.0) support the T-Rex 2 and the 48 mm T-Rex 3 Pro. The release holds Zepp distribution packages, and Zepp Store availability is unconfirmed. The Watch Status APK is a separate, published Android component.
- [RDO Draft 0.4](https://github.com/FreeTAKTeam/ReticulumDistributedObject) is a specification under development. Its Rust implementation is in Fabric's source and not on crates.io.
- [R3AKTClient](https://github.com/FreeTAKTeam/R3AKTClient) is the shared Rust crate source for REM and RCH. Drone command and control remains in development; provisional sensor geometry does not establish drone control.

## Source structure

```text
.github/workflows/pages.yml   GitHub Pages build and deployment
app/page.tsx                  Home page
fabric/index.html             Fabric page: title, description, canonical URL and social preview
app/fabric-page.tsx           Fabric page content
app/language.ts               Language switch, carried between pages with ?lang=it
app/rust-stack.tsx             Prominent Rust RNS foundation, capabilities and links
app/releases.ts               Release tags, plugin versions and download links
app/fabric-release.json       Verified Fabric release data; generated
app/features.ts               Capability content, statuses and source links
app/feature-roadmap.tsx        Filterable capability/roadmap section
app/globals.css               Responsive visual system
app/layout.tsx                Metadata and fonts
public/                       Logos, favicon, social preview and sitemap
scripts/sync-fabric-release.mjs  Checks and refreshes the Fabric release data
scripts/build-static.mjs      Vite build, prerendered pages and .nojekyll
vite.config.ts                GitHub Pages base path and static HTML entries
tests/fabric-release.test.mjs  Release record checks
tests/static-export.test.mjs   Export content, asset paths and anchor checks
dist/                         Generated website; not tracked
```

GitHub Pages serves this build as static files. Font licenses are included in `dist/licenses/`.

The Italian home includes six [REM tutorials from Resta Connesso](https://www.youtube.com/playlist?list=PLait08aJQUoA). Each card has an Italian summary, a YouTube player loaded on demand and a direct link. The two original demonstration links open YouTube externally. Vite bundles the locally installed Fontsource fonts. Project licenses differ; consult each linked repository for software licensing. Existing branding assets are retained from the supplied site.

## Benchmark reports and motion

The Performance section charts 18 matched workloads from the [corrected LXMF-rs study](https://github.com/FreeTAKTeam/LXMF-rs/blob/v0.16.1/docs/performance.md). Choose P50, P95, P99 or throughput to see the speed ratio and both measured values for every workload. The November source dataset is pinned and hash-checked; `scripts/prepare-benchmarks.mjs` regenerates the compact chart data on each build. `public/benchmarks/provenance.json` records the source and digest.

app/motion-effects.tsx adds scroll reveals, reading progress and a pause control. CSS animates the radar sweep, packet flow, signal bars, beacons, instrument cards and chart transitions. The network display is an illustration, not live telemetry. Reduced-motion preferences are respected; page content remains visible without animation or JavaScript.
