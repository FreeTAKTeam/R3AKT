import { fabric, lxmfStable, rchPython, rchRust, remAsset, remPluginVersions, remRelease, uasAlpha, yaraRelease } from "./releases";

export type Language = "en" | "it";
type Copy = Record<Language, string>;
export type Status = "published" | "preview" | "development" | "soon" | "planned";
const rem = remRelease.repository;

// Written for one Fabric version. A newer verified release shows the general text until this is updated.
const fabricNotes: { version: string; detail: Copy } = {
  version: "0.20.0",
  detail: { en: "Fabric 0.20.0 stamps its announces, path requests and Link requests, so Reticulum 1.6.2 nodes that enforce stamps accept them. The published Linux x86-64 archive passed all 12 daemon scenarios against Python Reticulum 1.6.2 and LXMF 1.3.2.", it: "Fabric 0.20.0 aggiunge gli stamp ad annunci, richieste di percorso e richieste di Link, così i nodi Reticulum 1.6.2 che li richiedono li accettano. L’archivio Linux x86-64 pubblicato ha superato tutti i 12 scenari del daemon con Reticulum 1.6.2 e LXMF 1.3.2 in Python." },
};
export const fabricDetail: Copy = fabricNotes.version === fabric.version ? fabricNotes.detail : { en: "The release notes list what changed in this version.", it: "Le note di rilascio elencano le novità di questa versione." };

export const statusLabels: Record<Status, Copy> = {
  published: { en: "Published", it: "Pubblicato" },
  preview: { en: "Preview", it: "Anteprima" },
  development: { en: "In development", it: "In sviluppo" },
  soon: { en: "Soon", it: "A breve" },
  planned: { en: "Planned", it: "Pianificato" },
};

export const features: { id: string; name: string | Copy; type: string; status: Status; version?: string; summary: Copy; detail: Copy; url?: string; link?: Copy }[] = [
  {
    id: "rns", name: "Fabric / Rust RNS", type: "FOUNDATION / NETWORK STACK", status: "published", version: lxmfStable.tag,
    summary: { en: "Our Reticulum and LXMF implementation in Rust.", it: "La nostra implementazione Reticulum e LXMF in Rust." },
    detail: fabricDetail,
    url: lxmfStable.notes, link: { en: "Fabric release & downloads", it: "Release e download di Fabric" },
  },
  {
    id: "rns-rc", name: {"en": "Fabric development", "it": "Sviluppo di Fabric"}, type: "FOUNDATION / NETWORK STACK", status: "development",
    summary: { en: `What comes after ${fabric.version}.`, it: `Il lavoro dopo la ${fabric.version}.` },
    detail: { en: `Changes merged after ${fabric.version} stay unreleased until the next version. The main branch is also tested against Reticulum ${fabric.main.reticulum} and LXMF ${fabric.main.lxmf} for network stamps and tunnels, which is not a claim of full parity.`, it: `Le modifiche successive alla ${fabric.version} restano non rilasciate fino alla prossima versione. Il ramo main è verificato anche con Reticulum ${fabric.main.reticulum} e LXMF ${fabric.main.lxmf} per stamp di rete e tunnel, senza dichiarare la piena parità.` },
    url: lxmfStable.repository + "/commits", link: {"en": "Recent commits", "it": "Ultime modifiche"},
  },
  {
    id: "rem", name: "REM", type: "ANDROID / FIELD COORDINATION", status: "published", version: remRelease.tag,
    summary: { en: "Turn plugins on from Settings.", it: "Attiva i plugin dalle Impostazioni." },
    detail: { en: `REM Complete lists bundled and installed plugins together under Settings → Plugins, where you can activate, deactivate or uninstall each one. Peers can share Mission Library packages directly. Activation was tested on a Pixel 7 before release; the goTenna and heart-rate plugins have not been activated on a device yet. REM ${remRelease.tag} is built on Fabric ${remRelease.fabric}.`, it: `REM Complete elenca insieme i plugin inclusi e installati in Impostazioni → Plugin, dove puoi attivarli, disattivarli o disinstallarli. I peer possono condividere direttamente i pacchetti della Mission Library. L’attivazione è stata provata su un Pixel 7 prima del rilascio; quella dei plugin goTenna e frequenza cardiaca non è ancora stata provata su un dispositivo. REM ${remRelease.tag} usa Fabric ${remRelease.fabric}.` },
    url: remRelease.notes, link: { en: "Release & Android downloads", it: "Release e download Android" },
  },
  {
    id: "rch-python", name: "RCH — Python edition", type: "PYTHON / COMMUNITY HUB", status: "published", version: rchPython.tag,
    summary: { en: "The released Python-based community hub.", it: "L’hub di comunità Python già rilasciato." },
    detail: { en: "Published Python-based RCH package with group and topic communications, mission data, telemetry, files, chat, maps and TAK integration. Release 2.9.6 keeps the Python runtime as the default; its optional Rust mission-sync bridge is disabled by default. Desktop packages are available for Windows, macOS and Linux.", it: "Pacchetto RCH basato su Python già pubblicato, con comunicazioni per gruppi e topic, dati di missione, telemetria, file, chat, mappe e integrazione TAK. La release 2.9.6 mantiene Python come runtime predefinito; il bridge Rust opzionale per la sincronizzazione missioni è disabilitato inizialmente. Sono disponibili pacchetti desktop per Windows, macOS e Linux." },
    url: rchPython.notes, link: { en: "Python release & downloads", it: "Release Python e download" },
  },
  {
    id: "rch-rust", name: "RCH 3.0 — Rust edition", type: "RUST / COMMUNITY HUB", status: "preview", version: rchRust.tag.slice(1),
    summary: { en: "Release candidate 4 for servers and desktops.", it: "Quarta release candidate per server e desktop." },
    detail: {"en": "Run the server on Windows x64, macOS Intel or Apple silicon, Linux AMD64 or 64-bit Raspberry Pi. Desktop installers cover Windows x64 and Linux x64. The desktop app leaves the TAK service off at startup. RC4 groups nearby events on the map, and markers unchanged for a day leave the web map but stay stored. Its SDK and daemon use Fabric 0.20.0.", "it": "Il server è disponibile per Windows x64, macOS Intel o Apple silicon, Linux AMD64 e Raspberry Pi a 64 bit. I pacchetti desktop supportano Windows x64 e Linux x64. All’avvio, l’app desktop lascia disattivato il servizio TAK. RC4 raggruppa gli eventi vicini sulla mappa; i marker invariati da un giorno spariscono dalla mappa web ma restano archiviati. SDK e daemon usano Fabric 0.20.0."},
    url: rchRust.notes, link: { en: "Server and desktop downloads", it: "Download per server e desktop" },
  },
  {
    id: "yara", name: "YARA", type: "DESKTOP / RETICULUM MESSAGING", status: "preview", version: yaraRelease.tag,
    summary: { en: "YARA 2 follows hub topics like channels.", it: "YARA 2 segue i topic dell’hub come canali." },
    detail: { en: `The native Rust desktop client is in beta. Subscribe to the topics of a Reticulum Community Hub and chat in them from Messages, next to your text and voice conversations. The unsigned builds cover Windows x64, macOS, Linux x64 and 64-bit Raspberry Pi OS, and bundle Fabric ${yaraRelease.fabric} with YARA’s patches.`, it: `Il client desktop nativo in Rust è in beta. Iscriviti ai topic di un Reticulum Community Hub e partecipa da Messages, accanto alle conversazioni di testo e vocali. Le build non firmate sono per Windows x64, macOS, Linux x64 e Raspberry Pi OS a 64 bit, e includono Fabric ${yaraRelease.fabric} con le patch di YARA.` },
    url: yaraRelease.notes, link: { en: "Download the desktop beta", it: "Scarica la beta desktop" },
  },
  {
    id: "r3akt-uas", name: "R3AKT UAS", type: "ANDROID / DJI", status: "published", version: uasAlpha.version,
    summary: { en: "R3AKT UAS is available as a public alpha release.", it: "R3AKT UAS è disponibile come versione alpha pubblica." },
    detail: { en: "Version 0.1.0-alpha.1 has been published. This is an early release for testing, and further validation is ongoing.", it: "La versione 0.1.0-alpha.1 è stata pubblicata. Si tratta di una versione iniziale per i test; la validazione prosegue." },
    url: uasAlpha.notes, link: { en: "Read the alpha release notes", it: "Leggi le note di rilascio dell’alpha" },
  },
  {
    id: "sigil", name: "R3AKT SIGIL", type: "RADIO / SDR GATEWAY", status: "published", version: "0.1.0 (alpha)",
    summary: { en: "SIGIL's first public alpha is now available.", it: "La prima alpha pubblica di SIGIL è ora disponibile." },
    detail: { en: "The open-source project connects analog radio voice messaging with the R3AKT ecosystem. Watch the new demonstration of mesh messaging with an affordable Baofeng radio.", it: "Il progetto open source collega i messaggi vocali delle radio analogiche all’ecosistema R3AKT. Guarda la nuova dimostrazione di messaggistica mesh con una radio Baofeng economica." },
    url: "https://www.youtube.com/watch?v=srQTixyQQUE", link: { en: "Watch the SIGIL demonstration", it: "Guarda la dimostrazione di SIGIL" },
  },
  {
    id: "trex", name: "Amazfit T-Rex 2", type: "WEARABLE / REM TACTICAL", status: "preview",
    summary: { en: "Keep essential status on your wrist.", it: "Lo stato essenziale, al polso." },
    detail: { en: "REM Tactical 1.3.29 and REM Sync 0.1.32 have documented Zepp build and setup steps. Tap REM on the watch to opt into live status through the companion and Android plugin. Compass, altitude, pressure, heart rate and battery work locally where supported. The source build is available; Zepp Store availability is unconfirmed.", it: "REM Tactical 1.3.29 e REM Sync 0.1.32 hanno istruzioni di compilazione e configurazione per Zepp. Tocca REM sul quadrante per attivare lo stato live tramite companion e plugin Android. Bussola, altitudine, pressione, frequenza cardiaca e batteria funzionano in locale dove supportati. Il sorgente è disponibile; la disponibilità nello Zepp Store non è confermata." },
    url: "https://github.com/FreeTAKTeam/rem-tactical-trex2", link: { en: "Watch face & companion source", it: "Sorgente quadrante e companion" },
  },
  {
    id: "watch-plugin", name: "REM Watch Status plugin", type: "ANDROID / WEARABLE BRIDGE", status: "published", version: remPluginVersions.watch,
    summary: { en: "Bring REM status to the watch face.", it: "Porta lo stato REM sul quadrante." },
    detail: { en: "The signed Android plugin ships with REM Complete and as a separate APK. It exposes connection, operator, team and event status locally to REM Sync, which relays it to the T-Rex 2 watch face. The Zepp companion and watch face are installed separately. Version 1.2.0 adds pairing with a matching six-digit number; the watch side does not support it yet, so pair manually for now.", it: "Il plugin Android firmato è incluso in REM Complete e disponibile come APK separato. Espone in locale lo stato di connessione, operatore, team ed eventi a REM Sync, che lo inoltra al quadrante T-Rex 2. Companion e quadrante Zepp si installano a parte. La versione 1.2.0 aggiunge l’associazione con un numero di sei cifre da confrontare; l’orologio non la supporta ancora, quindi per ora associa manualmente." },
    url: remAsset("watch-status.apk"), link: { en: "Download Watch Status APK", it: "Scarica l’APK Watch Status" },
  },
  {
    id: "gotenna", name: "goTenna Mesh beta", type: "RADIO / REM PLUGIN", status: "preview", version: remPluginVersions.gotenna,
    summary: { en: "Another connection for the field.", it: "Un altro collegamento per il campo." },
    detail: { en: "The optional Android beta pairs with goTenna Mesh over Bluetooth LE to exchange addressed chat, MECP event codes and positions. Forwarding to public Mesh is off by default. Radio headers are plaintext, sender claims are unverified, and physical range and delivery still need qualification.", it: "La beta Android opzionale si collega a goTenna Mesh via Bluetooth LE per scambiare chat indirizzate, codici evento MECP e posizioni. L’inoltro alla mesh pubblica è disattivato per impostazione predefinita. Le intestazioni radio sono in chiaro, il mittente dichiarato non è verificato e portata e consegna richiedono ancora prove sul campo." },
    url: remAsset("gotenna-mesh-beta.apk"), link: { en: "Download the beta APK", it: "Scarica l’APK beta" },
  },
  {
    id: "atn", name: "ATN BinoX & rangefinders", type: "OBSERVATION / REM PLUGIN", status: "published", version: remPluginVersions.atn,
    summary: { en: "From an observation to a shared point.", it: "Dall’osservazione a un punto condiviso." },
    detail: { en: "Connect ATN BinoX 4K over Bluetooth to turn measurements into REM markers and show permitted points on the BinoX display. Other models and firmware need separate validation.", it: "Collega ATN BinoX 4K via Bluetooth per trasformare misurazioni in marker REM e mostrare sul display BinoX i punti autorizzati. Altri modelli e firmware richiedono verifiche separate." },
    url: remAsset("atn-rangefinder.apk"), link: { en: "Download ATN Rangefinder APK", it: "Scarica l’APK ATN Rangefinder" },
  },
  {
    id: "night-vision-streaming", name: { en: "Night vision streaming", it: "Streaming da visore notturno" }, type: "NIGHT VISION / LIVE VIDEO", status: "development",
    summary: { en: "Live video and audio from an NV30 night-vision device.", it: "Video e audio in diretta da un visore notturno NV30." },
    detail: { en: "A local Wi-Fi test kept the NV30’s RTSP stream connected for 10 minutes, with some missing and corrupt frames. Relaying the feed to remote viewers via MediaMTX is planned.", it: "In una prova su Wi-Fi locale, il flusso RTSP dell’NV30 è rimasto attivo per 10 minuti, con alcuni fotogrammi mancanti o corrotti. È previsto l’inoltro a spettatori remoti tramite MediaMTX." },
    url: "https://github.com/FreeTAKTeam/atn-rangefinder/blob/3ce2aa60e70ffa6a3d6ed2ce4d63d98e988c02a1/docs/nv30-wifi-interface.md#long-run-test-2026-11-16", link: { en: "NV30 streaming test notes", it: "Note sul test di streaming NV30" },
  },
  {
    id: "binox-video-streaming", name: { en: "ATN BinoX video streaming", it: "Streaming video da ATN BinoX" }, type: "OPTICS / REM PLUGIN", status: "development",
    summary: { en: "Bring the BinoX 4K’s live view into REM over Wi-Fi.", it: "Porta la vista in diretta del BinoX 4K in REM via Wi-Fi." },
    detail: { en: "Local RTSP playback from the BinoX 4K was verified on a laptop. The ATN plugin roadmap starts with live video and an on-screen overlay in REM, followed by a MediaMTX relay for remote viewers.", it: "La riproduzione RTSP locale dal BinoX 4K è stata verificata su un portatile. La roadmap del plugin ATN prevede prima il video in diretta con informazioni sovrapposte in REM, poi l’inoltro a spettatori remoti tramite MediaMTX." },
    url: "https://github.com/FreeTAKTeam/atn-rangefinder/blob/3ce2aa60e70ffa6a3d6ed2ce4d63d98e988c02a1/docs/goals/binox-live-view/spec.md", link: { en: "BinoX live-view specification", it: "Specifica della vista in diretta BinoX" },
  },
  {
    id: "drones", name: "Drone control over Reticulum", type: "DRONES / RETICULUM CONTROL", status: "development",
    summary: { en: "Extend the mesh to drone operations.", it: "Estendi la mesh alle operazioni con droni." },
    detail: { en: "Drone command and status exchange over Reticulum is under development for the R³AKT ecosystem. Supported vehicles, available controls, link requirements and field-validation results will be documented as the integration progresses.", it: "Lo scambio di comandi e stato dei droni su Reticulum è in sviluppo per l’ecosistema R³AKT. Veicoli supportati, controlli disponibili, requisiti di collegamento e risultati delle prove sul campo saranno documentati con l’avanzare dell’integrazione." },
  },
  {
    id: "plugins", name: "REM plugin system", type: "ANDROID / EXTENSIONS", status: "published",
    summary: { en: "Add a capability with explicit trust.", it: "Aggiungi capacità con fiducia esplicita." },
    detail: { en: "REM Complete includes optional BLE Heart Rate, Watch Status, ATN Rangefinder and goTenna Mesh beta installers. Activate them from Settings → Plugins, or install each one from its separate APK. Approve the publisher and grant only the capabilities you want to enable.", it: "REM Complete include gli installer opzionali BLE Heart Rate, Watch Status, ATN Rangefinder e goTenna Mesh beta. Attivali da Impostazioni → Plugin, oppure installa i singoli APK separati. Approva l’editore e concedi solo i permessi per le funzioni che vuoi attivare." },
    url: `${rem}/blob/${remRelease.tag}/docs/plugins/android-plugin-system.md`, link: { en: "Plugin system & SDK", it: "Sistema plugin e SDK" },
  },
  {
    id: "heart-rate", name: "BLE Heart Rate plugin", type: "ANDROID / SENSOR", status: "published", version: remPluginVersions.heartRate,
    summary: { en: "Read heart rate from a Bluetooth sensor.", it: "Leggi la frequenza cardiaca da un sensore Bluetooth." },
    detail: { en: "The optional REM plugin connects to a BLE heart-rate sensor. Version 1.0.1 improves recovery when Bluetooth connection setup fails and releases monitoring resources when the Android service stops.", it: "Il plugin opzionale per REM si collega a un sensore di frequenza cardiaca BLE. La versione 1.0.1 migliora il recupero quando la connessione Bluetooth non riesce e libera le risorse di monitoraggio all’arresto del servizio Android." },
    url: remAsset("ble-heart-rate.apk"), link: { en: "Download BLE Heart Rate APK", it: "Scarica l’APK BLE Heart Rate" },
  },
];
