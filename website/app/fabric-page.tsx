"use client";

import { useEffect } from "react";
import { BrandLogo } from "./brand";
import FabricLogo from "./fabric-logo";
import { fabricDetail } from "./features";
import { pageLink, useLanguage } from "./language";
import MotionEffects from "./motion-effects";
import { fabric, lxmfStable } from "./releases";
import { RustCapabilities, RustConsumers } from "./rust-stack";

const REPO = lxmfStable.repository;
const docs = (path: string) => `${REPO}/blob/main/docs/${path}`;
const linux = fabric.downloads.find(download => download.id === "linux-x86_64")!;
const titles = { en: "Fabric | Reticulum, LXMF and RDO in Rust, formerly LXMF-rs", it: "Fabric | Reticulum, LXMF e RDO in Rust, in precedenza LXMF-rs" };

const dependencies = `[dependencies]
lxmf = "${fabric.version}"
reticulum-rs = "${fabric.version}"`;

const rdoDependency = `[dependencies.rdo-core]
git = "${REPO}"
tag = "${fabric.tag}"
features = ["rns", "sqlite"]`;

const install = `curl -fLO ${linux.archive.url}
curl -fLO ${fabric.checksums[0].url}
sha256sum --check --ignore-missing ${fabric.checksums[0].name}
mkdir fabric && tar -xzf ${linux.archive.name} -C fabric && cd fabric
./bin/reticulumd --help`;

export default function FabricPage() {
  const [language, setLanguage] = useLanguage();
  const t = (en: string, it: string) => language === "en" ? en : it;
  const home = pageLink("", language);

  useEffect(() => {
    document.title = titles[language];
  }, [language]);

  const languageButtons = (["en", "it"] as const).map(code => <button className={language === code ? "active" : ""} onClick={() => setLanguage(code)} aria-pressed={language === code} key={code}>{code.toUpperCase()}</button>);
  const sections = <>
    <a href="#rdo">RDO</a>
    <a href="#get-started">{t("Get started", "Inizia")}</a>
    <a href="#capabilities">{t("What’s inside", "Contenuto")}</a>
    <a href="#downloads">Download</a>
    <a href="#compatibility">{t("Compatibility", "Compatibilità")}</a>
    <a href={home}>R³AKT</a>
  </>;

  return (
    <main className="fabric-page">
      <MotionEffects language={language} />
      <header className="site-header">
        <a className="brand" href={home} aria-label={t("R3AKT home", "Home di R3AKT")}><BrandLogo decorative /></a>
        <nav className="desktop-nav" aria-label={t("Main navigation", "Navigazione principale")}>{sections}</nav>
        <div className="header-actions"><div className="language-switch" role="group" aria-label={t("Language", "Lingua")}>{languageButtons}</div></div>
        <details className="mobile-menu">
          <summary aria-label={t("Open menu", "Apri menu")}><span /><span /></summary>
          <nav aria-label={t("Mobile navigation", "Navigazione mobile")}><div className="mobile-language">{languageButtons}</div>{sections}</nav>
        </details>
      </header>

      <section className="hero fabric-hero" id="top">
        <div className="hero-grid" aria-hidden="true" />
        <div className="hero-copy">
          <div className="eyebrow"><span aria-hidden="true" /> {t("FORMERLY LXMF-RS", "IN PRECEDENZA LXMF-RS")}</div>
          <FabricLogo />
          <h1>{t("Reticulum networking, LXMF messaging and shared objects in Rust.", "Rete Reticulum, messaggistica LXMF e oggetti condivisi in Rust.")}</h1>
          <p className="hero-lede">{t("Fabric is an independent Rust implementation of the Reticulum network stack and LXMF, and the only one we know of with Reticulum Distributed Objects (RDO): shared objects that each have an address and one owner. Add the crates to your application, or run the daemon and connect through a typed SDK. It works on its own: you do not need REM or RCH.", "Fabric è un’implementazione Rust indipendente dello stack di rete Reticulum e di LXMF, e l’unica che conosciamo con Reticulum Distributed Objects (RDO): oggetti condivisi, ognuno con un indirizzo e un solo proprietario. Aggiungi i crate alla tua applicazione, oppure avvia il daemon e collegati con un SDK tipizzato. Funziona da solo: REM e RCH non sono necessari.")}</p>
          <div className="hero-actions">
            <a className="button button-primary" href="#get-started">{t("Get started", "Inizia")}</a>
            <a className="button button-secondary" href="#rdo">{t("Discover RDO", "Scopri RDO")}</a>
            <a className="button button-secondary" href="#downloads">{t("Download", "Scarica")} {fabric.tag}</a>
            <a className="button button-secondary" href={REPO} target="_blank" rel="noreferrer">{t("Source", "Sorgente")} ↗</a>
          </div>
          <div className="hero-proof">
            <span><i className="check" /> {t("Published", "Pubblicato")} <time dateTime={fabric.date}>{fabric.date}</time></span>
            <span><i className="check" /> Rust {fabric.minimumRust}+</span>
            <span><i className="check" /> EPL-2.0 / GPL-2.0+</span>
          </div>
        </div>
        <div className="fabric-code"><p>Cargo.toml</p><pre tabIndex={0}><code>{dependencies}</code></pre></div>
      </section>

      <section className="fabric-section section-shell" id="rdo">
        <div className="section-heading">
          <div><p className="section-kicker">01 / {t("ONLY IN FABRIC", "SOLO IN FABRIC")}</p><h2>Reticulum<br /><span>Distributed Objects.</span></h2></div>
          <p>{t("Reticulum moves packets and LXMF delivers messages. RDO lets applications share objects, such as a vehicle, a mission or a sensor, and the relationships between them, without a central server. Python Reticulum and LXMF have no such layer, and we found none in the other Reticulum implementations we checked in December 2026.", "Reticulum trasporta pacchetti e LXMF consegna messaggi. RDO permette alle applicazioni di condividere oggetti, come un veicolo, una missione o un sensore, e le relazioni tra loro, senza un server centrale. Reticulum e LXMF in Python non hanno un livello simile, e non ne abbiamo trovato uno nelle altre implementazioni di Reticulum che abbiamo controllato a dicembre 2026.")}</p>
        </div>
        <div className="rust-consumers fabric-rdo">
          <article><strong>{t("Its own identity", "Un’identità propria")}</strong><p>{t("Every object has its own Reticulum Identity and address. The address is all another node needs to look it up.", "Ogni oggetto ha una propria identità Reticulum e un proprio indirizzo. A un altro nodo basta l’indirizzo per cercarlo.")}</p></article>
          <article><strong>{t("One owner", "Un solo proprietario")}</strong><p>{t("Only the owner can commit a change, and every revision is signed. Other nodes can propose one, and the owner’s policy decides.", "Solo il proprietario può confermare una modifica, e ogni revisione è firmata. Gli altri nodi possono proporne una, e decide la policy del proprietario.")}</p></article>
          <article><strong>{t("Copies you can check", "Copie verificabili")}</strong><p>{t("Anyone can verify a record against the object’s address, even if it came from another node while the owner is offline. That proves who signed it, not that it is the latest revision.", "Chiunque può verificare un record con l’indirizzo dell’oggetto, anche se arriva da un altro nodo mentre il proprietario è offline. Questo dimostra chi lo ha firmato, non che sia l’ultima revisione.")}</p></article>
          <article><strong>{t("Relationships are objects", "Le relazioni sono oggetti")}</strong><p>{t("Each has a type, optional roles for its two ends, and an owner, who need not own either end. Ask a node which relationships name an object.", "Ognuna ha un tipo, ruoli opzionali per i due estremi e un proprietario, che può essere diverso da quello dei due estremi. Puoi chiedere a un nodo quali relazioni citano un oggetto.")}</p></article>
          <article><strong>{t("A library to build on", "Una libreria su cui costruire")}</strong><p>{t("rdo-core includes batch reads, safe retries, signed withdrawals, and storage in memory or SQLite.", "rdo-core include letture in blocco, nuovi tentativi sicuri, ritiri firmati e archiviazione in memoria o SQLite.")}</p></article>
          <article><strong>{t("Status: draft", "Stato: bozza")}</strong><p>{t("The specification is at Draft 0.4 and its wire format can still change, so update all RDO nodes together. rdo-core is not on crates.io, and reticulumd and the SDK do not expose it yet.", "La specifica è alla Draft 0.4 e il suo formato di rete può ancora cambiare, quindi aggiorna insieme tutti i nodi RDO. rdo-core non è su crates.io, e reticulumd e l’SDK non lo espongono ancora.")}</p></article>
        </div>
        <div className="fabric-code"><p>Cargo.toml</p><pre tabIndex={0}><code>{rdoDependency}</code></pre></div>
        <nav className="fabric-links" aria-label={t("RDO documentation", "Documentazione RDO")}>
          <a href="https://github.com/FreeTAKTeam/ReticulumDistributedObject" target="_blank" rel="noreferrer">{t("RDO specification", "Specifica RDO")} ↗</a>
          <a href={docs("rpp/rdo-core.md")} target="_blank" rel="noreferrer">{t("rdo-core guide", "Guida a rdo-core")} ↗</a>
          <a href={docs("runbooks/rdo-graph-network-test.md")} target="_blank" rel="noreferrer">{t("Try an object graph", "Prova un grafo di oggetti")} ↗</a>
          <a href="https://github.com/FreeTAKTeam/R3AKT/tree/main/packages/r3akt-rdo-adapter" target="_blank" rel="noreferrer">{t("R³AKT adapter, in development", "Adattatore R³AKT, in sviluppo")} ↗</a>
        </nav>
      </section>

      <section className="fabric-section section-shell" id="get-started">
        <div className="section-heading">
          <div><p className="section-kicker">02 / {t("GET STARTED", "INIZIA")}</p><h2>{t("Run a node", "Avvia un nodo")}<br /><span>{t("from the release.", "dalla release.")}</span></h2></div>
          <p>{t("No Rust toolchain needed. These commands download and check the Linux x86-64 archive; the guide covers the other platforms and building from source.", "Non serve la toolchain Rust. Questi comandi scaricano e verificano l’archivio Linux x86-64; la guida copre le altre piattaforme e la compilazione dal sorgente.")}</p>
        </div>
        <div className="fabric-code"><p>Linux x86-64</p><pre tabIndex={0}><code>{install}</code></pre></div>
        <nav className="fabric-links" aria-label={t("Getting started guides", "Guide introduttive")}>
          <a href={docs("getting-started.md")} target="_blank" rel="noreferrer">{t("Getting started guide", "Guida introduttiva")} ↗</a>
          <a href={`${REPO}/blob/main/examples/two-peer-demo/README.md`} target="_blank" rel="noreferrer">{t("Two-peer message demo", "Demo di messaggi tra due nodi")} ↗</a>
          <a href={docs("sdk/quickstart.md")} target="_blank" rel="noreferrer">{t("SDK quickstart", "Guida rapida all’SDK")} ↗</a>
          <a href="https://docs.rs/lxmf" target="_blank" rel="noreferrer">docs.rs ↗</a>
        </nav>
      </section>

      <section className="fabric-section section-shell" id="capabilities">
        <div className="section-heading">
          <div><p className="section-kicker">03 / {t("WHAT’S INSIDE", "CONTENUTO")}</p><h2>{t("One workspace.", "Un solo workspace.")}<br /><span>{t("From packets to shared objects.", "Dai pacchetti agli oggetti condivisi.")}</span></h2></div>
          <p>{t("Fabric supplies transport, message exchange, delivery and shared objects. Your application keeps its own workflows, permissions and interface.", "Fabric fornisce trasporto, scambio di messaggi, consegna e oggetti condivisi. La tua applicazione mantiene i propri flussi, permessi e interfaccia.")}</p>
        </div>
        <div className="fabric-panel"><RustCapabilities language={language} /></div>
      </section>

      <section className="fabric-section section-shell" id="downloads">
        <div className="section-heading">
          <div><p className="section-kicker">04 / DOWNLOAD</p><h2>Fabric<br /><span>{fabric.tag}</span></h2></div>
          <p>{t("Archives contain the daemon and command-line tools. Check each file against the published checksums before you run it.", "Gli archivi contengono il daemon e gli strumenti a riga di comando. Verifica ogni file con i checksum pubblicati prima di eseguirlo.")}</p>
        </div>
        <ul className="fabric-downloads">
          {fabric.downloads.map(download => <li key={download.id}>
            <strong>{download.name}</strong>
            <span>{[download.archive, ...download.packages].map(item => <a href={item.url} key={item.name}>{item.name}</a>)}</span>
          </li>)}
        </ul>
        <nav className="fabric-links" aria-label={t("Release files", "File della release")}>
          {fabric.checksums.map(item => <a href={item.url} key={item.name}>{item.name}</a>)}
          <a href={lxmfStable.notes} target="_blank" rel="noreferrer">{t("Release notes", "Note di rilascio")} ↗</a>
          <a href="https://crates.io/crates/lxmf" target="_blank" rel="noreferrer">crates.io ↗</a>
        </nav>
      </section>

      <section className="fabric-section section-shell" id="compatibility">
        <div className="section-heading">
          <div><p className="section-kicker">05 / {t("COMPATIBILITY", "COMPATIBILITÀ")}</p><h2>{t("What has been tested,", "Che cosa è stato verificato")}<br /><span>{t("and what has not.", "e che cosa no.")}</span></h2></div>
          <p>{t("Fabric implements protocols designed by Mark Qvist. The Python projects remain the reference.", "Fabric implementa protocolli ideati da Mark Qvist. I progetti Python restano il riferimento.")}</p>
        </div>
        <div className="rust-consumers fabric-compatibility">
          <article><strong>{t("Reference baseline", "Base di riferimento")}</strong><p>{t(`Published releases are checked against Python Reticulum ${fabric.baseline.reticulum} and LXMF ${fabric.baseline.lxmf}, pinned to exact revisions.`, `Le versioni pubblicate sono verificate con Reticulum ${fabric.baseline.reticulum} e LXMF ${fabric.baseline.lxmf} in Python, fissati a revisioni esatte.`)}</p><a href={docs("status/current-roadmap.md")} target="_blank" rel="noreferrer">{t("Current status", "Stato attuale")} ↗</a></article>
          <article><strong>{t("Newer versions", "Versioni più recenti")}</strong><p>{fabricDetail[language]} {t("This is not a claim of full parity with newer Reticulum or LXMF versions.", "Questo non equivale a dichiarare la piena parità con le versioni più recenti di Reticulum o LXMF.")}</p><a href={docs("network-stamps.md")} target="_blank" rel="noreferrer">{t("Network stamps guide", "Guida agli stamp di rete")} ↗</a></article>
          <article><strong>{t("Still open", "Ancora da verificare")}</strong><p>{t("Software tests do not stand in for physical radios, long-running operation or the full hardware matrix. Those results are published separately, with old ones marked as stale.", "I test software non sostituiscono le prove con radio fisiche, il funzionamento prolungato o l’intera matrice hardware. Quei risultati sono pubblicati a parte, e quelli vecchi sono segnalati come superati.")}</p><a href={docs("status/hardware-validation.md")} target="_blank" rel="noreferrer">{t("Hardware validation", "Validazione hardware")} ↗</a></article>
        </div>
      </section>

      <section className="fabric-section section-shell" id="used-by">
        <div className="section-heading">
          <div><p className="section-kicker">06 / {t("BUILT WITH FABRIC", "REALIZZATI CON FABRIC")}</p><h2>{t("In use across", "In uso in tutto")}<br /><span>R³AKT.</span></h2></div>
          <p>{t("REM, YARA and the Rust edition of RCH are built on Fabric. Each release pins its own Fabric version, so the numbers can differ.", "REM, YARA e l’edizione Rust di RCH sono realizzati con Fabric. Ogni release fissa la propria versione di Fabric, quindi i numeri possono differire.")}</p>
        </div>
        <RustConsumers language={language} />
        <nav className="fabric-links" aria-label="R³AKT">
          <a href={pageLink("#projects", language)}>{t("See the applications", "Scopri le applicazioni")}</a>
          <a href={pageLink("#performance", language)}>{t("See the benchmarks", "Guarda i benchmark")}</a>
        </nav>
      </section>

      <footer>
        <div className="footer-brand"><BrandLogo /><small>Fabric / Rust RNS + LXMF + RDO</small></div>
        <div className="footer-links"><a href={home}>R³AKT</a><a href={REPO}>{t("Source", "Sorgente")}</a><a href={docs("README.md")}>{t("Documentation", "Documentazione")}</a><a href="https://github.com/FreeTAKTeam/ReticulumDistributedObject">RDO</a><a href="https://github.com/markqvist/Reticulum">Reticulum</a><a href="https://github.com/markqvist/LXMF">LXMF</a></div>
        <p>EPL-2.0 OR GPL-2.0-or-later</p>
      </footer>
    </main>
  );
}
