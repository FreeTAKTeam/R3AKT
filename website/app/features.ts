import { fabric, hudGuide, lxmfStable, rchPython, rchRust, remAsset, remPluginVersions, remRelease, sigilAlpha, uasAlpha, watchRelease, yaraRelease } from "./releases";

export type Language = "en" | "it";
type Copy = Record<Language, string>;
export type Status = "published" | "preview" | "development" | "soon" | "planned";
const rem = remRelease.repository;

// Written for one Fabric version. A newer verified release shows the general text until this is updated.
const fabricNotes: { version: string; detail: Copy } = {
  version: "0.23.0",
  detail: { en: "With Fabric 0.23.0, a phone whose clock is up to 60 seconds ahead of the hub’s can download files. Since 0.22.0, a message refused because the connection had just dropped goes out on the next Link, and a propagation node asks for no proof of work unless you set stamp_cost. If you run 0.20.0 or older, update: those versions have a security problem on closed Links. The published Linux x86-64 archive passed all 12 daemon scenarios against Python Reticulum 1.6.2 and LXMF 1.3.2.", it: "Con Fabric 0.23.0, un telefono con l’orologio avanti fino a 60 secondi rispetto all’hub può scaricare i file. Dalla 0.22.0, un messaggio rifiutato perché la connessione era appena caduta parte con il Link successivo, e un nodo di propagazione non richiede proof of work se non imposti stamp_cost. Se usi la 0.20.0 o una versione precedente, aggiorna: hanno un problema di sicurezza sui Link chiusi. L’archivio Linux x86-64 pubblicato ha superato tutti i 12 scenari del daemon con Reticulum 1.6.2 e LXMF 1.3.2 in Python." },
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
    summary: { en: "Team coordination, now with live video from your phone’s camera.", it: "Coordinamento del team, ora con video in diretta dalla fotocamera del telefono." },
    detail: { en: `REM 1.11 adds the Phone Camera plugin, which sends your phone’s camera live to RCH’s video wall, and fixes the list of hubs, which could stay empty. ${remRelease.tag} makes Library downloads work when two clocks differ by up to 60 seconds and adds six MECP codes for police, firefighters and ambulance. If you use 1.10 or older, update: data sent on a closed Link could be read by others. The changes in ${remRelease.tag} were tested automatically, not on a phone. It is built on Fabric ${remRelease.fabric}.`, it: `REM 1.11 aggiunge il plugin Phone Camera, che trasmette in diretta la fotocamera del telefono alla parete video di RCH, e corregge l’elenco degli hub, che poteva restare vuoto. Con la ${remRelease.tag} i download dalla Libreria funzionano anche se due orologi differiscono fino a 60 secondi, e ci sono sei nuovi codici MECP per polizia, vigili del fuoco e ambulanza. Se usi la 1.10 o una versione precedente, aggiorna: i dati inviati su un Link chiuso potevano essere letti da altri. Le novità della ${remRelease.tag} sono state provate con test automatici, non su un telefono. Usa Fabric ${remRelease.fabric}.` },
    url: remRelease.notes, link: { en: "Release & Android downloads", it: "Release e download Android" },
  },
  {
    id: "vehicle-hud", name: "Vehicle HUD", type: "ANDROID / REM PLUGIN", status: "published", version: "REM 1.10",
    summary: { en: "Markers, events and chat on your windshield.", it: "Marker, eventi e chat sul parabrezza." },
    detail: { en: "Lay the phone on the dashboard and read your heading, up to five markers ahead, your speed, the latest event and the last message, directly or mirrored in the glass. It is built into REM Complete and Light, with no extra APK: activate it in Settings → Plugins, in Full mode. The demo was tried in a vehicle on a Pixel 7; the daylight mode has not been checked in sunlight. It is a display aid, not a certified driving instrument.", it: "Appoggia il telefono sul cruscotto e leggi direzione, fino a cinque marker davanti a te, velocità, ultimo evento e ultimo messaggio, direttamente o riflessi sul vetro. È integrato in REM Complete e Light, senza APK aggiuntivi: attivalo in Impostazioni → Plugin, in modalità Completa. La demo è stata provata in un veicolo con un Pixel 7; la modalità diurna non è ancora stata verificata al sole. È un aiuto visivo, non uno strumento di guida certificato." },
    url: hudGuide, link: { en: "Set up Vehicle HUD", it: "Configura Vehicle HUD" },
  },
  {
    id: "phone-camera", name: "Phone Camera plugin", type: "ANDROID / REM PLUGIN", status: "published", version: remPluginVersions.phoneCamera,
    summary: { en: "Send live video from your phone.", it: "Trasmetti video in diretta dal telefono." },
    detail: { en: "Send the front or back camera to RCH’s video wall in one of three qualities. You need REM 1.11 or newer, an RCH hub with a video server, and a network that reaches that server. There is no sound, you hold the phone sideways, and the video stops when you leave the screen or lock the phone. It was tested on one Pixel 7 over Wi-Fi, not over mobile data. REM Complete includes the plugin; for REM Light, install the separate APK.", it: "Trasmetti la fotocamera anteriore o posteriore alla parete video di RCH, in una di tre qualità. Servono REM 1.11 o successivo, un hub RCH con un server video e una rete che raggiunga quel server. Non c’è audio, il telefono va tenuto in orizzontale e il video si ferma quando lasci la schermata o blocchi il telefono. È stato provato su un Pixel 7 via Wi-Fi, non su rete mobile. REM Complete include il plugin; per REM Light installa l’APK separato." },
    url: remAsset("phone-camera.apk"), link: { en: "Download Phone Camera APK", it: "Scarica l’APK Phone Camera" },
  },
  {
    id: "live-video", name: { en: "Team live video", it: "Video in diretta del team" }, type: "RCH / LIVE VIDEO", status: "published", version: `RCH ${rchRust.version}`,
    summary: { en: "See what your team is streaming, together.", it: "Guarda insieme ciò che il team trasmette." },
    detail: { en: `With a MediaMTX server, RCH ${rchRust.version} tells a team when a stream starts and shows all live videos on one wall in the browser. Anyone in the team can send video from the R3AKT UAS drone app or from a phone with REM’s Phone Camera plugin, and the operator can stop it. The picture needs an IP network and never travels over LXMF or a radio link. The first flight that streamed to RCH was on 27 December, to a test build.`, it: `Con un server MediaMTX, RCH ${rchRust.version} avvisa il team quando inizia una trasmissione e mostra tutti i video in diretta su un’unica parete nel browser. Chiunque nel team può trasmettere dall’app per droni R3AKT UAS o da un telefono con il plugin Phone Camera di REM, e l’operatore può interrompere il video. L’immagine richiede una rete IP e non passa mai su LXMF o su un collegamento radio. Il primo volo trasmesso a RCH è stato il 27 dicembre, verso una build di test.` },
    url: `${rchRust.repository}/blob/${rchRust.tag}/docs/video-server.md`, link: { en: "Set up the video server", it: "Configura il server video" },
  },
  {
    id: "rch-python", name: "RCH — Python edition", type: "PYTHON / COMMUNITY HUB", status: "published", version: rchPython.tag,
    summary: { en: "The earlier Python hub, still maintained.", it: "L’hub Python precedente, ancora mantenuto." },
    detail: { en: "Published Python-based RCH package with group and topic communications, mission data, telemetry, files, chat, maps and TAK integration. Release 2.9.6 keeps the Python runtime as the default; its optional Rust mission-sync bridge is disabled by default. Desktop packages are available for Windows, macOS and Linux.", it: "Pacchetto RCH basato su Python già pubblicato, con comunicazioni per gruppi e topic, dati di missione, telemetria, file, chat, mappe e integrazione TAK. La release 2.9.6 mantiene Python come runtime predefinito; il bridge Rust opzionale per la sincronizzazione missioni è disabilitato inizialmente. Sono disponibili pacchetti desktop per Windows, macOS e Linux." },
    url: rchPython.notes, link: { en: "Python release & downloads", it: "Release Python e download" },
  },
  {
    id: "rch-rust", name: "RCH 3.0 — Rust edition", type: "RUST / COMMUNITY HUB", status: "published", version: rchRust.version,
    summary: { en: "The first full release of the Rust hub.", it: "La prima versione definitiva dell’hub in Rust." },
    detail: { en: `Run the server on Windows x64, macOS Intel or Apple silicon, Linux AMD64 or 64-bit Raspberry Pi. Desktop installers cover Windows x64 and Linux x64. RCH ${rchRust.version} adds a day mode, lets anyone in a team send live video, and keeps the position of picture markers away from TAK. Files also download to phones whose clock is up to 60 seconds ahead. Back up before upgrading: coming from RC4 or older, the first start converts the database. Its SDK and daemon use Fabric ${rchRust.fabric}.`, it: `Il server è disponibile per Windows x64, macOS Intel o Apple silicon, Linux AMD64 e Raspberry Pi a 64 bit. I pacchetti desktop supportano Windows x64 e Linux x64. RCH ${rchRust.version} aggiunge una modalità giorno, permette a chiunque nel team di trasmettere video in diretta e non invia più a TAK la posizione dei marker con immagine. I file si scaricano anche sui telefoni con l’orologio avanti fino a 60 secondi. Fai un backup prima di aggiornare: dalla RC4 o da versioni precedenti, il primo avvio converte il database. SDK e daemon usano Fabric ${rchRust.fabric}.` },
    url: rchRust.notes, link: { en: "Server and desktop downloads", it: "Download per server e desktop" },
  },
  {
    id: "yara", name: "YARA", type: "DESKTOP / RETICULUM MESSAGING", status: "published", version: yaraRelease.tag,
    summary: { en: "Install YARA 2 and keep the identity you already use.", it: "Installa YARA 2 e mantieni l’identità che usi già." },
    detail: { en: `With ${yaraRelease.tag}, a message no longer gets stuck when the recipient’s connection drops: it goes out on the next link. YARA 2 has installers for Windows x64, macOS, Debian, Ubuntu and 64-bit Raspberry Pi OS, and single-file portable versions for Windows and Linux. Its first start looks for a YARA backup, MeshChat, Sideband, Nomad Network and lxmd, and offers to continue with your identity. You can also back up all your data and import contacts from REM. Builds are unsigned and were tested mostly on Linux x64. They bundle Fabric ${yaraRelease.fabric} with YARA’s patches.`, it: `Con la ${yaraRelease.tag} un messaggio non resta più bloccato quando cade la connessione del destinatario: parte con il collegamento successivo. YARA 2 ha programmi di installazione per Windows x64, macOS, Debian, Ubuntu e Raspberry Pi OS a 64 bit, e versioni portatili in un solo file per Windows e Linux. Al primo avvio cerca un backup di YARA, MeshChat, Sideband, Nomad Network e lxmd, e propone di continuare con la tua identità. Puoi anche fare un backup di tutti i dati e importare contatti da REM. Le build non sono firmate e sono state provate soprattutto su Linux x64. Includono Fabric ${yaraRelease.fabric} con le patch di YARA.` },
    url: yaraRelease.notes, link: { en: "Download YARA 2", it: "Scarica YARA 2" },
  },
  {
    id: "r3akt-uas", name: "R3AKT UAS", type: "ANDROID / DJI", status: "published", version: uasAlpha.version,
    summary: { en: "Fly a DJI drone and share what it finds.", it: "Pilota un drone DJI e condividi ciò che trova." },
    detail: { en: `The Android app flies the drone and shares its position, markers and live video with your team through RCH. It can ask the hub for its video address, follows changes that others make to your markers, and has a user guide. ${uasAlpha.tag} moves to Fabric ${uasAlpha.fabric}, the version RCH ${rchRust.version} uses. It is still an alpha for testers with many unproven features, and this version has not flown: the documented flights used earlier builds with a Mavic Air 2 and a Pixel 7.`, it: `L’app Android pilota il drone e ne condivide posizione, marker e video in diretta con il team tramite RCH. Può chiedere all’hub l’indirizzo per il video, segue le modifiche degli altri ai tuoi marker e ha una guida per l’utente. La ${uasAlpha.tag} passa a Fabric ${uasAlpha.fabric}, la versione usata da RCH ${rchRust.version}. È ancora un’alpha per tester, con molte funzioni non verificate, e questa versione non ha volato: i voli documentati hanno usato build precedenti con un Mavic Air 2 e un Pixel 7.` },
    url: uasAlpha.notes, link: { en: "Read the alpha release notes", it: "Leggi le note di rilascio dell’alpha" },
  },
  {
    id: "sigil", name: "R3AKT SIGIL", type: "RADIO / SDR GATEWAY", status: "published", version: sigilAlpha.version,
    summary: { en: "Bring analog radio voice into the mesh.", it: "Porta la voce delle radio analogiche nella mesh." },
    detail: { en: `SIGIL turns speech from analog radios into text on your computer and sends it to RCH. ${sigilAlpha.tag} understands more radio speech, warns when a radio is too close to the antenna and adds the first Linux x64 bundle next to Windows x64. The setup of 0.1.0 can no longer install the speech model, so use this version. It is a pre-release for testing, built on Fabric ${sigilAlpha.fabric}, and this version has not been tried with a real radio or a live hub yet.`, it: `SIGIL trasforma in testo sul tuo computer la voce delle radio analogiche e la invia a RCH. La ${sigilAlpha.tag} capisce meglio il parlato via radio, avvisa quando una radio è troppo vicina all’antenna e aggiunge il primo pacchetto per Linux x64 accanto a Windows x64. La configurazione guidata della 0.1.0 non può più installare il modello vocale, quindi usa questa versione. È una pre-release per i test, basata su Fabric ${sigilAlpha.fabric}, e questa versione non è ancora stata provata con una radio vera o un hub attivo.` },
    url: sigilAlpha.notes, link: { en: "SIGIL release & downloads", it: "Release e download di SIGIL" },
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
    detail: { en: "REM Complete includes optional Phone Camera, BLE Heart Rate, Watch Status, ATN Rangefinder and goTenna Mesh beta installers. Activate them from Settings → Plugins, or install each one from its separate APK. Vehicle HUD is built in and only needs activating. Approve the publisher and grant only the capabilities you want to enable.", it: "REM Complete include gli installer opzionali Phone Camera, BLE Heart Rate, Watch Status, ATN Rangefinder e goTenna Mesh beta. Attivali da Impostazioni → Plugin, oppure installa i singoli APK separati. Vehicle HUD è già integrato e va solo attivato. Approva l’editore e concedi solo i permessi per le funzioni che vuoi attivare." },
    url: `${rem}/blob/${remRelease.tag}/docs/plugins/android-plugin-system.md`, link: { en: "Plugin system & SDK", it: "Sistema plugin e SDK" },
  },
  {
    id: "heart-rate", name: "BLE Heart Rate plugin", type: "ANDROID / SENSOR", status: "published", version: remPluginVersions.heartRate,
    summary: { en: "Read heart rate from a Bluetooth sensor.", it: "Leggi la frequenza cardiaca da un sensore Bluetooth." },
    detail: { en: "The optional REM plugin connects to a BLE heart-rate sensor. Version 1.0.1 improves recovery when Bluetooth connection setup fails and releases monitoring resources when the Android service stops.", it: "Il plugin opzionale per REM si collega a un sensore di frequenza cardiaca BLE. La versione 1.0.1 migliora il recupero quando la connessione Bluetooth non riesce e libera le risorse di monitoraggio all’arresto del servizio Android." },
    url: remAsset("ble-heart-rate.apk"), link: { en: "Download BLE Heart Rate APK", it: "Scarica l’APK BLE Heart Rate" },
  },
];
