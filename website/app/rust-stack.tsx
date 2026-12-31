import type { Language } from "./features";
import { fabric, lxmfStable, rchPython, rchRust, remRelease, yaraRelease } from "./releases";
import FabricLogo from "./fabric-logo";
import { pageLink } from "./language";

const RNS_REPO = lxmfStable.repository;

const translate = (language: Language) => (en: string, it: string) => language === "en" ? en : it;

export function RustCapabilities({ language }: { language: Language }) {
  const t = translate(language);
  return (
    <div className="rust-capabilities">
      <article><span>01 / NETWORK</span><h4>{t("Reticulum networking in Rust", "Rete Reticulum in Rust")}</h4><p>{t("Identity and destination handling, transport, interfaces, links, channels and resources. The reticulum-rs crates expose the RNS implementation directly to applications.", "Identità e destinazioni, trasporto, interfacce, link, canali e risorse. I crate reticulum-rs espongono l’implementazione RNS direttamente alle applicazioni.")}</p></article>
      <article><span>02 / MESSAGE</span><h4>{t("LXMF messaging and delivery", "Messaggistica e consegna LXMF")}</h4><p>{t("Wire formats, direct and propagated messaging, delivery states and opt-in durable custody. The same workspace provides the messaging layer above RNS.", "Formati dei messaggi, invio diretto e propagato, stati di consegna e custodia persistente opzionale. Lo stesso workspace fornisce la messaggistica sopra RNS.")}</p></article>
      <article><span>03 / SHARE</span><h4>Reticulum Distributed Objects</h4><p>{t("Shared objects and relationships, each with its own identity, address and owner. RDO is unique to Fabric. The specification is a draft, and the rdo-core library is in the source, not on crates.io.", "Oggetti e relazioni condivisi, ognuno con identità, indirizzo e proprietario propri. RDO esiste solo in Fabric. La specifica è una bozza, e la libreria rdo-core è nel sorgente, non su crates.io.")}</p></article>
      <article><span>04 / BUILD</span><h4>{t("Libraries, SDK and daemons", "Librerie, SDK e daemon")}</h4><p>{t("22 public packages, including the new durable event broker, plus a typed SDK, reticulumd and command-line tools. Choose native libraries or a daemon API for your application.", "22 pacchetti pubblici, incluso il nuovo broker per eventi persistenti, oltre a SDK tipizzato, reticulumd e strumenti a riga di comando. Scegli librerie native o un’API daemon per la tua applicazione.")}</p></article>
    </div>
  );
}

export function RustConsumers({ language }: { language: Language }) {
  const t = translate(language);
  return (
    <div className="rust-consumers" aria-label={t("Applications using the Rust stack", "Applicazioni che usano lo stack Rust")}>
      <article><strong>REM</strong><p>{t(`Embeds the Rust Reticulum/LXMF runtime in the Android field client. REM ${remRelease.tag} is built on Fabric ${remRelease.fabric}.`, `Integra il runtime Rust Reticulum/LXMF nel client Android da campo. REM ${remRelease.tag} usa Fabric ${remRelease.fabric}.`)}</p></article>
      <article><strong>RCH 3.0 / Rust</strong><p>{t(`RCH ${rchRust.version} connects coordination services to reticulumd through the typed SDK and ZeroMQ, both from Fabric ${rchRust.fabric}. The earlier RCH ${rchPython.tag} uses the Python runtime by default.`, `RCH ${rchRust.version} collega i servizi a reticulumd tramite SDK tipizzato e ZeroMQ, entrambi di Fabric ${rchRust.fabric}. La precedente RCH ${rchPython.tag} usa Python come runtime predefinito.`)}</p></article>
      <article><strong>YARA</strong><p>{t(`Exercises the Rust daemon through a MeshChat-compatible HTTP/WebSocket interface. ${yaraRelease.tag} bundles Fabric ${yaraRelease.fabric} with YARA’s patches.`, `Utilizza il daemon Rust tramite un’interfaccia HTTP/WebSocket compatibile con MeshChat. ${yaraRelease.tag} include Fabric ${yaraRelease.fabric} con le patch di YARA.`)}</p></article>
    </div>
  );
}

export default function RustStack({ language }: { language: Language }) {
  const t = translate(language);
  return (
    <section className="rust-stack section-shell" id="rust-stack">
      <div className="section-heading">
        <div><p className="section-kicker">THE FOUNDATION / FREETAKTEAM</p><h2>{t("Our RNS implementation.", "La nostra implementazione RNS.")}<br /><span>{t("Reticulum, in Rust.", "Reticulum, in Rust.")}</span></h2></div>
        <p>{t("Fabric is FreeTAKTeam’s reusable communication infrastructure, formerly known as LXMF-rs. Its current Rust implementation of Reticulum (RNS) and LXMF connects R3AKT applications and can also be used independently.", "Fabric è l’infrastruttura di comunicazione riutilizzabile di FreeTAKTeam, in precedenza LXMF-rs. L’attuale implementazione Rust di Reticulum (RNS) e LXMF collega le applicazioni R3AKT e può essere usata anche in modo indipendente.")}</p>
      </div>
      <div className="rust-foundation">
        <div className="rust-identity"><span className="feature-status published">{t("Published", "Pubblicato")} · {lxmfStable.tag}</span><p>RNS + LXMF + SDK</p><h3><FabricLogo /></h3><p>{t("Communication infrastructure in Rust. Reusable libraries, a typed SDK, daemons and developer tools for Reticulum and LXMF.", "Infrastruttura di comunicazione in Rust. Librerie riutilizzabili, SDK tipizzato, daemon e strumenti per Reticulum e LXMF.")}</p><div className="rust-links"><a className="button button-primary" href={pageLink("fabric/", language)}>{t("Discover Fabric", "Scopri Fabric")}</a><a href={lxmfStable.notes} target="_blank" rel="noreferrer">Release {lxmfStable.tag} ↗</a><a href="#performance">{t("Explore the benchmarks", "Esplora i benchmark")} ↓</a><a href={RNS_REPO} target="_blank" rel="noreferrer">{t("Explore the source", "Esplora il sorgente")} ↗</a></div></div>
        <RustCapabilities language={language} />
      </div>
      <RustConsumers language={language} />
      <div className="rust-evidence"><p>{t(`Compatibility is backed by versioned tests and field evidence. The reference baseline for published releases is Reticulum ${fabric.baseline.reticulum} and LXMF ${fabric.baseline.lxmf}. Development is also tested against Reticulum ${fabric.main.reticulum} and LXMF ${fabric.main.lxmf} for network stamps and tunnels; that does not establish full parity with those versions. Hardware and embedded support vary by target.`, `La compatibilità è supportata da test versionati ed evidenze sul campo. La base di riferimento delle versioni pubblicate è Reticulum ${fabric.baseline.reticulum} e LXMF ${fabric.baseline.lxmf}. Lo sviluppo è verificato anche con Reticulum ${fabric.main.reticulum} e LXMF ${fabric.main.lxmf} per stamp di rete e tunnel; questo non dimostra la piena parità con quelle versioni. Il supporto hardware ed embedded varia per target.`)}</p><nav aria-label={t("Rust stack documentation", "Documentazione stack Rust")}><a href={`${RNS_REPO}/blob/main/docs/sdk/README.md`} target="_blank" rel="noreferrer">SDK ↗</a><a href={`${RNS_REPO}/blob/main/docs/README.md`} target="_blank" rel="noreferrer">{t("Documentation", "Documentazione")} ↗</a><a href={`${RNS_REPO}/blob/main/docs/status/real-world-interoperability.md`} target="_blank" rel="noreferrer">{t("Interoperability evidence", "Evidenze di interoperabilità")} ↗</a><a href={`${RNS_REPO}/blob/main/docs/status/current-roadmap.md`} target="_blank" rel="noreferrer">Roadmap ↗</a></nav></div>
    </section>
  );
}
