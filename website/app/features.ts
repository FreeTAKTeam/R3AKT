import { fabric, hudGuide, lxmfStable, rchPython, rchRust, remAsset, remPluginVersions, remRelease, uasAlpha, watchRelease, yaraRelease } from "./releases";

export type Language = "en" | "it";
type Copy = Record<Language, string>;
export type Status = "published" | "preview" | "development" | "soon" | "planned";
const rem = remRelease.repository;

// Written for one Fabric version. A newer verified release shows the general text until this is updated.
const fabricNotes: { version: string; detail: Copy } = {
  version: "0.21.0",
  detail: { en: "Fabric 0.21.0 fixes a security problem: a closed Link could still send or accept data under an all-zero key. Versions up to 0.20.0 are affected, so update. Relays also find destinations faster, and a peer that stops reading no longer holds up the whole node. The published Linux x86-64 archive passed all 12 daemon scenarios against Python Reticulum 1.6.2 and LXMF 1.3.2.", it: "Fabric 0.21.0 corregge un problema di sicurezza: un Link chiuso poteva ancora inviare o accettare dati con una chiave di soli zeri. Le versioni fino alla 0.20.0 sono interessate, quindi aggiorna. Inoltre i relay trovano le destinazioni più in fretta e un peer che smette di leggere non blocca più l’intero nodo. L’archivio Linux x86-64 pubblicato ha superato tutti i 12 scenari del daemon con Reticulum 1.6.2 e LXMF 1.3.2 in Python." },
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
    id: "rdo", name: "Reticulum Distributed Objects", type: "FOUNDATION / SHARED KNOWLEDGE", status: "development", version: "Draft 0.4",
    summary: { en: "Shared information with a clear owner.", it: "Informazioni condivise con un proprietario chiaro." },
    detail: { en: "RDO is our open specification for sharing objects and their relationships across a Reticulum network. In Draft 0.4 each object has its own identity and one owner, who signs every change, so anyone can check a record even when it comes from a copy. The Rust implementation, rdo-core, is in Fabric’s source and is not on crates.io.", it: "RDO è la nostra specifica aperta per condividere oggetti e relazioni su una rete Reticulum. Nella Draft 0.4 ogni oggetto ha una propria identità e un solo proprietario, che firma ogni modifica: chiunque può verificare un record anche quando arriva da una copia. L’implementazione Rust, rdo-core, è nel sorgente di Fabric e non è su crates.io." },
    url: "https://github.com/FreeTAKTeam/ReticulumDistributedObject", link: { en: "Read the specification", it: "Leggi la specifica" },
  },
  {
    id: "rem", name: "REM", type: "ANDROID / FIELD COORDINATION", status: "published", version: remRelease.tag,
    summary: { en: "Team coordination, now with a windshield display.", it: "Coordinamento del team, ora con un display sul parabrezza." },
    detail: { en: `REM 1.10 adds Vehicle HUD, covers all 120 codes of MECP v1.5.0 and does less work in the background. ${remRelease.tag} fixes a bug that could lose an event while saving it, so update from older versions. Several of these changes still need testing on phones. REM ${remRelease.tag} is built on Fabric ${remRelease.fabric}.`, it: `REM 1.10 aggiunge Vehicle HUD, copre tutti i 120 codici di MECP v1.5.0 e lavora meno in background. La ${remRelease.tag} corregge un errore che poteva far perdere un evento durante il salvataggio, quindi aggiorna dalle versioni precedenti. Diverse di queste novità vanno ancora provate sui telefoni. REM ${remRelease.tag} usa Fabric ${remRelease.fabric}.` },
    url: remRelease.notes, link: { en: "Release & Android downloads", it: "Release e download Android" },
  },
  {
    id: "vehicle-hud", name: "Vehicle HUD", type: "ANDROID / REM PLUGIN", status: "published", version: "REM 1.10",
    summary: { en: "Markers, events and chat on your windshield.", it: "Marker, eventi e chat sul parabrezza." },
    detail: { en: "Lay the phone on the dashboard and read your heading, up to five markers ahead, your speed, the latest event and the last message, directly or mirrored in the glass. It is built into REM Complete and Light, with no extra APK: activate it in Settings → Plugins, in Full mode. The demo was tried in a vehicle on a Pixel 7; the daylight mode has not been checked in sunlight. It is a display aid, not a certified driving instrument.", it: "Appoggia il telefono sul cruscotto e leggi direzione, fino a cinque marker davanti a te, velocità, ultimo evento e ultimo messaggio, direttamente o riflessi sul vetro. È integrato in REM Complete e Light, senza APK aggiuntivi: attivalo in Impostazioni → Plugin, in modalità Completa. La demo è stata provata in un veicolo con un Pixel 7; la modalità diurna non è ancora stata verificata al sole. È un aiuto visivo, non uno strumento di guida certificato." },
    url: hudGuide, link: { en: "Set up Vehicle HUD", it: "Configura Vehicle HUD" },
  },
  {
    id: "live-video", name: { en: "Team live video", it: "Video in diretta del team" }, type: "RCH / LIVE VIDEO", status: "preview", version: `RCH ${rchRust.label}`,
    summary: { en: "See what your team is streaming, together.", it: "Guarda insieme ciò che il team trasmette." },
    detail: { en: `With a MediaMTX server, RCH ${rchRust.label} tells a team when a stream starts and shows all live videos on one wall in the browser. The picture needs an IP network and never travels over LXMF or a radio link. On 27 December R3AKT UAS streamed to RCH for the first time: from the ground to RC5, then in flight to a newer test build for over 10 minutes. Video in REM is still in development.`, it: `Con un server MediaMTX, RCH ${rchRust.label} avvisa il team quando inizia una trasmissione e mostra tutti i video in diretta su un’unica parete nel browser. L’immagine richiede una rete IP e non passa mai su LXMF o su un collegamento radio. Il 27 dicembre R3AKT UAS ha trasmesso a RCH per la prima volta: da terra alla RC5, poi in volo a una build di test più recente per oltre 10 minuti. Il video in REM è ancora in sviluppo.` },
    url: `${rchRust.repository}/blob/${rchRust.tag}/docs/video-server.md`, link: { en: "Set up the video server", it: "Configura il server video" },
  },
  {
    id: "rch-python", name: "RCH — Python edition", type: "PYTHON / COMMUNITY HUB", status: "published", version: rchPython.tag,
    summary: { en: "The released Python-based community hub.", it: "L’hub di comunità Python già rilasciato." },
    detail: { en: "Published Python-based RCH package with group and topic communications, mission data, telemetry, files, chat, maps and TAK integration. Release 2.9.6 keeps the Python runtime as the default; its optional Rust mission-sync bridge is disabled by default. Desktop packages are available for Windows, macOS and Linux.", it: "Pacchetto RCH basato su Python già pubblicato, con comunicazioni per gruppi e topic, dati di missione, telemetria, file, chat, mappe e integrazione TAK. La release 2.9.6 mantiene Python come runtime predefinito; il bridge Rust opzionale per la sincronizzazione missioni è disabilitato inizialmente. Sono disponibili pacchetti desktop per Windows, macOS e Linux." },
    url: rchPython.notes, link: { en: "Python release & downloads", it: "Release Python e download" },
  },
  {
    id: "rch-rust", name: "RCH 3.0 — Rust edition", type: "RUST / COMMUNITY HUB", status: "preview", version: rchRust.tag.slice(1),
    summary: { en: "Release candidate 5 for servers and desktops.", it: "Quinta release candidate per server e desktop." },
    detail: { en: `Run the server on Windows x64, macOS Intel or Apple silicon, Linux AMD64 or 64-bit Raspberry Pi. Desktop installers cover Windows x64 and Linux x64. ${rchRust.label} keeps taking in messages as its database grows, where RC4 could stop answering at about 430 MiB. It also searches large directories faster, adds live video and sends picture markers only to their team. Back up before upgrading: the database is converted at the first start. Its SDK and daemon use Fabric ${rchRust.fabric}.`, it: `Il server è disponibile per Windows x64, macOS Intel o Apple silicon, Linux AMD64 e Raspberry Pi a 64 bit. I pacchetti desktop supportano Windows x64 e Linux x64. ${rchRust.label} continua a ricevere messaggi mentre il database cresce, mentre RC4 poteva smettere di rispondere intorno ai 430 MiB. Cerca più in fretta nelle directory grandi, aggiunge il video in diretta e invia i marker con immagine solo al loro team. Fai un backup prima di aggiornare: il database viene convertito al primo avvio. SDK e daemon usano Fabric ${rchRust.fabric}.` },
    url: rchRust.notes, link: { en: "Server and desktop downloads", it: "Download per server e desktop" },
  },
  {
    id: "yara", name: "YARA", type: "DESKTOP / RETICULUM MESSAGING", status: "published", version: yaraRelease.tag,
    summary: { en: "Install YARA 2 and keep the identity you already use.", it: "Installa YARA 2 e mantieni l’identità che usi già." },
    detail: { en: `${yaraRelease.tag} adds installers for Windows x64, macOS, Debian, Ubuntu and 64-bit Raspberry Pi OS, and single-file portable versions for Windows and Linux. Its first start looks for a YARA backup, MeshChat, Sideband, Nomad Network and lxmd, and offers to continue with your identity. You can also back up all your data and import contacts from REM. Builds are unsigned and were tested mostly on Linux x64. They bundle Fabric ${yaraRelease.fabric} with YARA’s patches.`, it: `La ${yaraRelease.tag} aggiunge programmi di installazione per Windows x64, macOS, Debian, Ubuntu e Raspberry Pi OS a 64 bit, e versioni portatili in un solo file per Windows e Linux. Al primo avvio cerca un backup di YARA, MeshChat, Sideband, Nomad Network e lxmd, e propone di continuare con la tua identità. Puoi anche fare un backup di tutti i dati e importare contatti da REM. Le build non sono firmate e sono state provate soprattutto su Linux x64. Includono Fabric ${yaraRelease.fabric} con le patch di YARA.` },
    url: yaraRelease.notes, link: { en: "Download YARA 2", it: "Scarica YARA 2" },
  },
  {
    id: "r3akt-uas", name: "R3AKT UAS", type: "ANDROID / DJI", status: "published", version: uasAlpha.version,
    summary: { en: "Fly a DJI drone and share what it finds.", it: "Pilota un drone DJI e condividi ciò che trova." },
    detail: { en: "The Android app flies the drone and shares its position and markers with your team through RCH. Version 0.1.0-alpha.1 is an early release for testing, and most features are still unproven. The documented flights used a Mavic Air 2 with a Pixel 7. On 27 December the app also streamed live video to RCH in flight.", it: "L’app Android pilota il drone e ne condivide posizione e marker con il team tramite RCH. La versione 0.1.0-alpha.1 è una versione iniziale per i test e gran parte delle funzioni non è ancora verificata. I voli documentati hanno usato un Mavic Air 2 con un Pixel 7. Il 27 dicembre l’app ha anche trasmesso video in diretta a RCH durante il volo." },
    url: uasAlpha.notes, link: { en: "Read the alpha release notes", it: "Leggi le note di rilascio dell’alpha" },
  },
  {
    id: "sigil", name: "R3AKT SIGIL", type: "RADIO / SDR GATEWAY", status: "published", version: "0.1.0 (alpha)",
    summary: { en: "SIGIL's first public alpha is now available.", it: "La prima alpha pubblica di SIGIL è ora disponibile." },
    detail: { en: "The open-source project connects analog radio voice messaging with the R3AKT ecosystem. Watch the demonstration of mesh messaging with an affordable Baofeng radio.", it: "Il progetto open source collega i messaggi vocali delle radio analogiche all’ecosistema R3AKT. Guarda la dimostrazione di messaggistica mesh con una radio Baofeng economica." },
    url: "https://www.youtube.com/watch?v=srQTixyQQUE", link: { en: "Watch the SIGIL demonstration", it: "Guarda la dimostrazione di SIGIL" },
  },
  {
    id: "trex", name: "Amazfit T-Rex 2 & T-Rex 3 Pro", type: "WEARABLE / REM TACTICAL", status: "published", version: watchRelease.tag,
    summary: { en: "Keep essential status on your wrist.", it: "Lo stato essenziale, al polso." },
    detail: { en: `REM Tactical ${watchRelease.tactical} shows the time, compass heading and REM status. Tap the compass to open REM Sync ${watchRelease.sync}, which shows nearby markers with distance and direction. The first GitHub release adds the 48 mm T-Rex 3 Pro next to the T-Rex 2. Live data needs REM’s Watch Status plugin on the phone. The files are Zepp distribution packages; Zepp Store availability is unconfirmed.`, it: `REM Tactical ${watchRelease.tactical} mostra ora, direzione della bussola e stato REM. Tocca la bussola per aprire REM Sync ${watchRelease.sync}, che mostra i marker vicini con distanza e direzione. La prima release su GitHub aggiunge il T-Rex 3 Pro da 48 mm accanto al T-Rex 2. I dati in diretta richiedono il plugin Watch Status di REM sul telefono. I file sono pacchetti di distribuzione Zepp; la disponibilità nello Zepp Store non è confermata.` },
    url: watchRelease.notes, link: { en: "Watch apps release", it: "Release delle app per orologio" },
  },
  {
    id: "watch-plugin", name: "REM Watch Status plugin", type: "ANDROID / WEARABLE BRIDGE", status: "published", version: remPluginVersions.watch,
    summary: { en: "Bring REM status to the watch face.", it: "Porta lo stato REM sul quadrante." },
    detail: { en: "The signed Android plugin ships with REM Complete and as a separate APK. It exposes connection, operator, team and event status locally to REM Sync, which relays it to the watch. The Zepp apps are installed separately. Pair by comparing the six-digit number on both screens; this needs REM Sync 0.1.33 or newer.", it: "Il plugin Android firmato è incluso in REM Complete e disponibile come APK separato. Espone in locale lo stato di connessione, operatore, team ed eventi a REM Sync, che lo inoltra all’orologio. Le app Zepp si installano a parte. Per l’associazione confronta il numero di sei cifre sui due schermi; serve REM Sync 0.1.33 o successivo." },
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
    detail: { en: "REM Complete includes optional BLE Heart Rate, Watch Status, ATN Rangefinder and goTenna Mesh beta installers. Activate them from Settings → Plugins, or install each one from its separate APK. Vehicle HUD is built in and only needs activating. Approve the publisher and grant only the capabilities you want to enable.", it: "REM Complete include gli installer opzionali BLE Heart Rate, Watch Status, ATN Rangefinder e goTenna Mesh beta. Attivali da Impostazioni → Plugin, oppure installa i singoli APK separati. Vehicle HUD è già integrato e va solo attivato. Approva l’editore e concedi solo i permessi per le funzioni che vuoi attivare." },
    url: `${rem}/blob/${remRelease.tag}/docs/plugins/android-plugin-system.md`, link: { en: "Plugin system & SDK", it: "Sistema plugin e SDK" },
  },
  {
    id: "heart-rate", name: "BLE Heart Rate plugin", type: "ANDROID / SENSOR", status: "published", version: remPluginVersions.heartRate,
    summary: { en: "Read heart rate from a Bluetooth sensor.", it: "Leggi la frequenza cardiaca da un sensore Bluetooth." },
    detail: { en: "The optional REM plugin connects to a BLE heart-rate sensor. Version 1.0.1 improves recovery when Bluetooth connection setup fails and releases monitoring resources when the Android service stops.", it: "Il plugin opzionale per REM si collega a un sensore di frequenza cardiaca BLE. La versione 1.0.1 migliora il recupero quando la connessione Bluetooth non riesce e libera le risorse di monitoraggio all’arresto del servizio Android." },
    url: remAsset("ble-heart-rate.apk"), link: { en: "Download BLE Heart Rate APK", it: "Scarica l’APK BLE Heart Rate" },
  },
];
