//! Deck Studio updates itself from the GitHub releases of [`REPO`].
//!
//! A release carries one installer, [`ASSET`] (the setup window from crates/setup with the NSIS installer inside),
//! and its minisign signature (`.sig`, made by the Tauri signer); the version is the release tag.
//! Installing an update: download setup + signature -> check GitHub's SHA-256 and the signature against the
//! public key built into deckd -> keep the setup of the running version as `updates/previous-setup.exe` (for
//! the rollback) -> write `updates/pending.json` -> start the setup passively (`/P`: its window shows the
//! progress, no click needed). The NSIS installer's hooks stop deckd, replace the program files and start deckd
//! again. User data is never touched.
//!
//! Two channels: stable is the newest normal release (from `main`), experimental the highest version of all releases,
//! pre-releases (`2.7.0-experimental.1`, from `experimental`) included. Back on stable, an experimental build is
//! offered the current stable release even though that is older (`is_switch`).
//!
//! If the new version keeps crashing right after the update, the supervisor runs previous-setup.exe.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail};
use base64::Engine;
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::paths::Paths;
use crate::updates::newer;
use crate::{VERSION, win};

pub const REPO: &str = "traxonLp/DeckStudio";
/// The installer in every release (`releases/latest/download/DeckStudio-Setup.exe` is the download link).
pub const ASSET: &str = "DeckStudio-Setup.exe";
const API: &str = "https://api.github.com";

/// Public key of the update signing key pair (minisign, base64 as the Tauri signer prints it).
/// Set at build time; a build without it can check for updates but refuses to install them.
pub fn public_key() -> Option<&'static str> {
    option_env!("DECKSTUDIO_UPDATE_PUBKEY").or_else(|| {
        let k = include_str!("../update-key.pub").trim();
        (!k.is_empty()).then_some(k)
    })
}

fn client() -> &'static reqwest::blocking::Client {
    static C: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(concat!("DeckStudio/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            // redirects are followed by hand, so every hop is checked for HTTPS
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("http client")
    })
}

fn open(url: &str, accept: &str, timeout: Duration) -> anyhow::Result<reqwest::blocking::Response> {
    let mut url = url::Url::parse(url)?;
    for _ in 0..6 {
        if url.scheme() != "https" {
            bail!("Nur HTTPS erlaubt: {url}");
        }
        let mut req = client().get(url.clone()).header("Accept", accept).timeout(timeout);
        if url.host_str() == Some("api.github.com") {
            req = req.header("X-GitHub-Api-Version", "2022-11-28");
        }
        let r = req.send()?;
        if r.status().is_redirection() {
            let loc = r
                .headers()
                .get("location")
                .and_then(|l| l.to_str().ok())
                .ok_or_else(|| anyhow!(i18n::tr("Weiterleitung ohne Ziel")))?;
            url = url.join(loc)?;
            continue;
        }
        let code = r.status().as_u16();
        if code == 404 {
            bail!(i18n::trf!("Kein Release in {} gefunden", REPO));
        }
        if matches!(code, 401 | 403 | 429) {
            bail!(i18n::trf!("GitHub lehnt ab (HTTP {}): Abfragelimit erreicht", code));
        }
        return Ok(r.error_for_status()?);
    }
    bail!(i18n::tr("Zu viele Weiterleitungen"))
}

fn release_info(rel: &Value) -> Value {
    let assets = rel["assets"].as_array().cloned().unwrap_or_default();
    let named = |n: &str| assets.iter().find(|a| a["name"] == n);
    let setup = named(ASSET);
    let sig = setup.and(named(&format!("{ASSET}.sig")));
    let digest = |a: &Value| a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase);
    json!({
        "version": rel["tag_name"].as_str().unwrap_or("").trim_start_matches(['v', 'V']),
        "title": rel["name"].as_str().unwrap_or(""), "notes": rel["body"].as_str().unwrap_or(""),
        "page": rel["html_url"], "published": rel["published_at"],
        "asset": setup.map(|a| json!({"url": a["url"], "name": a["name"], "size": a["size"].as_u64().unwrap_or(0), "sha256": digest(a)})),
        "sig": sig.map(|a| json!({"url": a["url"], "name": a["name"]})),
    })
}

/// Is release `a` newer than `b`? By semver: `2.7.0-experimental.2` < `2.7.0-experimental.10` < `2.7.0`.
fn newer_release(a: &str, b: &str) -> bool {
    match (semver::Version::parse(a), semver::Version::parse(b)) {
        (Ok(a), Ok(b)) => a.cmp_precedence(&b).is_gt(),
        _ => newer(a, b),
    }
}

/// `2.7.0-experimental.1`: a version of the experimental channel.
pub fn is_experimental(version: &str) -> bool {
    semver::Version::parse(version).is_ok_and(|v| !v.pre.is_empty())
}

/// Does going from `current` to the stable release `to` leave the experimental channel for an older version?
fn is_switch(current: &str, to: &str) -> bool {
    is_experimental(current) && !to.is_empty() && !is_experimental(to) && !newer_release(to, current)
}

/// The highest version in a list of releases, stable or not, that can be installed (setup and signature are there).
fn highest(releases: &Value) -> Option<Value> {
    let mut best: Option<Value> = None;
    for r in releases.as_array()?.iter().filter(|r| r["draft"] != true) {
        let r = release_info(r);
        let v = r["version"].as_str().unwrap_or("");
        if r["asset"].is_object()
            && r["sig"].is_object()
            && semver::Version::parse(v).is_ok()
            && best.as_ref().is_none_or(|b| newer_release(v, b["version"].as_str().unwrap_or("")))
        {
            best = Some(r);
        }
    }
    best
}

/// The release the experimental channel gets.
fn latest_experimental() -> anyhow::Result<Value> {
    let r = open(
        &format!("{API}/repos/{REPO}/releases?per_page=100"),
        "application/vnd.github+json",
        Duration::from_secs(30),
    )?;
    highest(&r.json()?).ok_or_else(|| anyhow!(i18n::trf!("Kein Release in {} gefunden", REPO)))
}

/// The newest published release (no drafts, no pre-releases).
pub fn latest() -> anyhow::Result<Value> {
    let r =
        open(&format!("{API}/repos/{REPO}/releases/latest"), "application/vnd.github+json", Duration::from_secs(30))?;
    Ok(release_info(&r.json()?))
}

pub fn release_for(version: &str) -> anyhow::Result<Value> {
    let r = open(
        &format!("{API}/repos/{REPO}/releases/tags/v{version}"),
        "application/vnd.github+json",
        Duration::from_secs(30),
    )?;
    Ok(release_info(&r.json()?))
}

/// Stream a release asset (API asset URL) to disk; returns its sha256.
fn download(url: &str, dest: &Path, mut progress: impl FnMut(u64, u64)) -> anyhow::Result<String> {
    let mut r = open(url, "application/octet-stream", Duration::from_secs(3600))?;
    let total = r.content_length().unwrap_or(0);
    let tmp = dest.with_extension("part");
    let mut f = std::fs::File::create(&tmp)?;
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut done = 0;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        sha.update(&buf[..n]);
        done += n as u64;
        progress(done, total);
    }
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, dest)?;
    Ok(crate::images::hex(&sha.finalize()))
}

/// Check a file against a Tauri/minisign `.sig` (base64 of the minisign signature file).
pub fn verify(file: &Path, sig_b64: &str, pubkey_b64: &str) -> anyhow::Result<()> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let decode_text = |s: &str| -> anyhow::Result<String> {
        let s = s.trim();
        match b64.decode(s) {
            Ok(b) => Ok(String::from_utf8(b)?),
            Err(_) => Ok(s.to_string()),
        }
    };
    let pk_text = decode_text(pubkey_b64)?;
    let pk = match pk_text.lines().find(|l| !l.starts_with("untrusted comment")) {
        Some(line) => minisign_verify::PublicKey::from_base64(line.trim()),
        None => minisign_verify::PublicKey::from_base64(pubkey_b64.trim()),
    }
    .map_err(|e| anyhow!(i18n::trf!("Update-Schlüssel ungültig: {}", e)))?;
    let sig = minisign_verify::Signature::decode(&decode_text(sig_b64)?)
        .map_err(|e| anyhow!(i18n::trf!("Signatur unlesbar: {}", e)))?;
    let data = std::fs::read(file)?;
    pk.verify(&data, &sig, true).map_err(|_| anyhow!(i18n::tr("Signatur passt nicht - Download verworfen")))
}

pub struct SelfUpdater {
    paths: Paths,
    release: Mutex<Option<Value>>,
    job: Arc<Mutex<Value>>,
    /// the experimental channel is on
    experimental: AtomicBool,
}

impl SelfUpdater {
    pub fn new(paths: Paths) -> SelfUpdater {
        SelfUpdater {
            paths,
            release: Mutex::new(None),
            job: Arc::new(Mutex::new(Value::Null)),
            experimental: AtomicBool::new(is_experimental(VERSION)),
        }
    }

    fn dir(&self) -> PathBuf {
        self.paths.updates.clone()
    }

    /// Choose the channel. What was found on the other one does not count any more.
    pub fn set_experimental(&self, on: bool) {
        let mut release = self.release.lock();
        if self.experimental.swap(on, Ordering::SeqCst) != on {
            *release = None;
        }
    }

    pub fn check(&self) -> anyhow::Result<()> {
        let on = self.experimental.load(Ordering::SeqCst);
        let found = if on { latest_experimental()? } else { latest()? };
        let mut release = self.release.lock();
        // switched while asking GitHub: the check for the other channel brings its own result
        if self.experimental.load(Ordering::SeqCst) == on {
            *release = Some(found);
        }
        Ok(())
    }

    fn found(&self) -> String {
        self.release.lock().as_ref().and_then(|r| r["version"].as_str()).unwrap_or("").to_string()
    }

    pub fn available(&self) -> bool {
        newer_release(&self.found(), VERSION)
    }

    /// The stable channel is chosen, but an experimental build runs: the stable release to go back to is older.
    fn switchable(&self) -> bool {
        !self.experimental.load(Ordering::SeqCst) && is_switch(VERSION, &self.found())
    }

    /// Version whose installer is kept for the rollback.
    pub fn backup_version(&self) -> Option<String> {
        let v: Value = serde_json::from_slice(&std::fs::read(self.dir().join("previous.json")).ok()?).ok()?;
        let v = v["version"].as_str()?.to_string();
        (self.dir().join("previous-setup.exe").is_file() && v != VERSION).then_some(v)
    }

    pub fn get(&self) -> Value {
        json!({"current": VERSION, "repo": REPO, "release": *self.release.lock(), "available": self.available(),
               "switch": self.switchable(), "experimental": self.experimental.load(Ordering::SeqCst),
               "job": *self.job.lock(), "backup": self.backup_version(), "signed": public_key().is_some()})
    }

    fn busy(&self) -> bool {
        matches!(self.job.lock()["state"].as_str(), Some("loading" | "installing" | "restarting"))
    }

    /// Download + verify the installer of a release into `dest` (with `dest.sig`).
    fn fetch_verified(&self, rel: &Value, dest: &Path, job: Option<&Arc<Mutex<Value>>>) -> anyhow::Result<()> {
        let key = public_key().ok_or_else(|| {
            anyhow!(i18n::tr("Dieser Build hat keinen Update-Schlüssel - bitte von Hand installieren"))
        })?;
        let a = rel["asset"]
            .as_object()
            .ok_or_else(|| anyhow!(i18n::trf!("Release {} hat keinen Installer", rel["version"])))?;
        let sig = rel["sig"]["url"]
            .as_str()
            .ok_or_else(|| anyhow!(i18n::trf!("Release {} hat keine Signatur", rel["version"])))?;
        let sha = download(a["url"].as_str().unwrap_or(""), dest, |d, t| {
            if let Some(j) = job {
                let mut j = j.lock();
                j["done"] = json!(d);
                if t > 0 {
                    j["total"] = json!(t);
                }
            }
        })?;
        if let Some(want) = a["sha256"].as_str()
            && sha != want
        {
            let _ = std::fs::remove_file(dest);
            bail!(i18n::tr("Prüfsumme stimmt nicht - Download verworfen"));
        }
        let sig_path = PathBuf::from(format!("{}.sig", dest.display()));
        download(sig, &sig_path, |_, _| {})?;
        if let Err(e) = verify(dest, &std::fs::read_to_string(&sig_path)?, key) {
            let _ = std::fs::remove_file(dest);
            return Err(e);
        }
        Ok(())
    }

    pub fn install(&self) -> anyhow::Result<Value> {
        // one lock, released at the end of the statement: available() locks `release` again (not reentrant)
        let rel = self.release.lock().clone();
        let rel = rel
            .filter(|_| self.available() || self.switchable())
            .ok_or_else(|| anyhow!(i18n::tr("Kein Update verfügbar")))?;
        if self.busy() {
            return Ok(self.job.lock().clone());
        }
        let to = rel["version"].as_str().unwrap_or("").to_string();
        *self.job.lock() = json!({"state": "loading", "done": 0, "total": rel["asset"]["size"], "to": to});
        let job = self.job.clone();
        let me = SelfUpdater { job: job.clone(), ..SelfUpdater::new(self.paths.clone()) };
        crate::studio::spawn("selfupdate", move || {
            let r = (|| -> anyhow::Result<()> {
                let dir = me.dir();
                std::fs::create_dir_all(&dir)?;
                let setup = dir.join(format!("DeckStudio-Setup-{to}.exe"));
                me.fetch_verified(&rel, &setup, Some(&job))?;
                job.lock()["state"] = json!("installing");
                // keep the installer of the running version for the rollback (best effort)
                let current = dir.join("current-setup.exe");
                let prev = dir.join("previous-setup.exe");
                let have_current =
                    serde_json::from_slice::<Value>(&std::fs::read(dir.join("current.json")).unwrap_or_default())
                        .is_ok_and(|v| v["version"] == VERSION)
                        && current.is_file();
                if have_current {
                    std::fs::rename(&current, &prev)?;
                    let _ = std::fs::rename(dir.join("current-setup.exe.sig"), dir.join("previous-setup.exe.sig"));
                    std::fs::write(dir.join("previous.json"), json!({"version": VERSION}).to_string())?;
                } else if let Ok(r) = release_for(VERSION)
                    && me.fetch_verified(&r, &prev, None).is_ok()
                {
                    std::fs::write(dir.join("previous.json"), json!({"version": VERSION}).to_string())?;
                }
                std::fs::copy(&setup, &current)?;
                std::fs::copy(format!("{}.sig", setup.display()), dir.join("current-setup.exe.sig"))?;
                std::fs::write(dir.join("current.json"), json!({"version": to}).to_string())?;
                std::fs::write(
                    dir.join("pending.json"),
                    json!({"from": VERSION, "to": to, "t": crate::studio::now()}).to_string(),
                )?;
                tracing::info!("Deck Studio {to} geladen und geprüft, starte Installer …");
                job.lock()["state"] = json!("restarting");
                run_installer(&setup)?;
                Ok(())
            })();
            if let Err(e) = r {
                tracing::error!("Deck-Studio-Update fehlgeschlagen: {e}");
                let mut j = job.lock();
                j["failed"] = j["state"].take(); // the step that went wrong, for the update screen
                j["state"] = json!("error");
                j["error"] = json!(e.to_string());
            }
        });
        Ok(self.job.lock().clone())
    }

    pub fn rollback(&self) -> anyhow::Result<Value> {
        let v = self.backup_version().ok_or_else(|| anyhow!(i18n::tr("Keine Vorversion gesichert")))?;
        let setup = self.dir().join("previous-setup.exe");
        let key = public_key().ok_or_else(|| anyhow!(i18n::tr("Dieser Build hat keinen Update-Schlüssel")))?;
        verify(&setup, &std::fs::read_to_string(self.dir().join("previous-setup.exe.sig"))?, key)?;
        *self.job.lock() = json!({"state": "restarting", "to": v});
        tracing::info!("Zurück zu Deck Studio {v} …");
        run_installer(&setup)?;
        Ok(self.job.lock().clone())
    }
}

/// Start a setup passively (`/P`: window with progress, no click), detached from us (the hooks end this process).
pub fn run_installer(setup: &Path) -> anyhow::Result<()> {
    let flags = win::DETACHED_PROCESS | win::CREATE_NEW_PROCESS_GROUP | win::CREATE_BREAKAWAY_FROM_JOB;
    if Command::new(setup).arg("/P").creation_flags(flags).spawn().is_err() {
        Command::new(setup).arg("/P").creation_flags(win::DETACHED_PROCESS | win::CREATE_NEW_PROCESS_GROUP).spawn()?;
    }
    Ok(())
}

/// Called once deckd runs: a pending update made it, so the supervisor must not roll it back.
pub fn started(paths: &Paths) -> Option<String> {
    let p = paths.updates.join("pending.json");
    let v: Value = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
    if v["to"] != VERSION {
        return None; // the installer has not run (yet)
    }
    let _ = std::fs::remove_file(&p);
    Some(i18n::trf!("Deck Studio aktualisiert: {} → {}", v["from"].as_str().unwrap_or("?"), VERSION))
}

/// For the supervisor: is an update waiting to prove itself?
pub fn pending(paths: &Paths) -> bool {
    paths.updates.join("pending.json").is_file()
}

/// For the supervisor: the new version crashes - put the previous one back.
pub fn emergency_rollback(paths: &Paths) -> anyhow::Result<String> {
    let p = paths.updates.join("pending.json");
    let _ = std::fs::remove_file(&p); // one attempt only, never a loop
    let s = SelfUpdater::new(paths.clone());
    let v = s.backup_version().ok_or_else(|| anyhow!("keine Vorversion gesichert"))?;
    s.rollback()?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// tests/fixtures/signed.txt.sig was made by `cargo tauri signer sign` with a throwaway key (signed.pub).
    #[test]
    fn verifies_tauri_signatures() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures");
        let file = dir.join("signed.txt");
        let sig = std::fs::read_to_string(dir.join("signed.txt.sig")).unwrap();
        let pk = std::fs::read_to_string(dir.join("signed.pub")).unwrap();
        verify(&file, &sig, &pk).unwrap();
        // another key (the real one) must not accept it
        assert!(verify(&file, &sig, include_str!("../update-key.pub")).is_err());
        // changed content must not pass
        let tmp = std::env::temp_dir().join(format!("deckd-sigtest-{}", std::process::id()));
        std::fs::write(&tmp, b"Deck Studio Signaturtest!\n").unwrap();
        assert!(verify(&tmp, &sig, &pk).is_err());
        let _ = std::fs::remove_file(tmp);
    }

    /// install() used to hold the `release` lock while asking available(), which locks it again: the HTTP thread
    /// hung for good and the update never started (2.4.0 – 2.5.5). A release that is not newer must simply fail.
    #[test]
    fn install_does_not_deadlock() {
        let base = std::env::temp_dir().join(format!("deckd-installtest-{}", std::process::id()));
        let up = SelfUpdater::new(Paths::at(base.clone()));
        *up.release.lock() = Some(json!({"version": VERSION, "asset": {"size": 1}}));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(up.install().is_err()).unwrap());
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(true),
            "install() hangs or accepted an old release"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn finds_the_setup_and_its_signature() {
        let rel = json!({"tag_name": "v2.3.0", "assets": [
            {"name": "DeckStudio-Setup.exe.sig", "url": "u/sig"},
            {"name": "DeckStudio-Setup.exe", "url": "u/exe", "size": 9, "digest": "sha256:ABC"},
            {"name": "DeckStudio_2.3.0_x64-setup.exe", "url": "u/nsis"},
        ]});
        let r = release_info(&rel);
        assert_eq!(r["version"], "2.3.0");
        assert_eq!(r["asset"]["url"], "u/exe");
        assert_eq!(r["asset"]["sha256"], "abc");
        assert_eq!(r["sig"]["url"], "u/sig");
        // an unsigned setup is found, but without a signature it is never installed (fetch_verified)
        let r = release_info(&json!({"tag_name": "v2.3.0", "assets": [{"name": "DeckStudio-Setup.exe", "url": "u"}]}));
        assert!(r["asset"].is_object() && r["sig"].is_null());
        // a release of the old layout has no installer for us
        let r = release_info(&json!({"tag_name": "v2.2.0", "assets": [
            {"name": "DeckStudio_2.2.0_x64-setup.exe", "url": "u"}, {"name": "DeckStudio_2.2.0_x64-setup.exe.sig", "url": "s"}]}));
        assert!(r["asset"].is_null() && r["sig"].is_null());
    }

    #[test]
    fn experimental_versions_come_before_the_stable_one() {
        let order = [
            "2.5.6",
            "2.6.0",
            "2.7.0-experimental.1",
            "2.7.0-experimental.2",
            "2.7.0-experimental.10",
            "2.7.0",
            "2.10.0",
        ];
        for (i, a) in order.iter().enumerate() {
            for (j, b) in order.iter().enumerate() {
                assert_eq!(newer_release(a, b), i > j, "{a} newer than {b}?");
            }
        }
        assert!(!newer_release("", "2.6.0"), "nothing found");
        assert!(is_experimental("2.7.0-experimental.1") && !is_experimental("2.7.0") && !is_experimental(""));
        // back to stable: offered while the stable release is older; a newer one is a normal update
        assert!(is_switch("2.7.0-experimental.1", "2.6.0"));
        assert!(!is_switch("2.7.0-experimental.1", "2.7.0"));
        assert!(!is_switch("2.6.0", "2.5.6"), "stable never goes back");
        assert!(!is_switch("2.7.0-experimental.1", ""));
    }

    #[test]
    fn experimental_channel_takes_the_highest_version() {
        let rel = |tag: &str, draft: bool, files: &[&str]| {
            let assets: Vec<_> = files.iter().map(|n| json!({"name": n, "url": n})).collect();
            json!({"tag_name": tag, "draft": draft, "assets": assets})
        };
        let sig = format!("{ASSET}.sig");
        let full = [ASSET, sig.as_str()];
        let pick = |l: &[Value]| highest(&json!(l)).map(|r| r["version"].as_str().unwrap().to_string());
        // GitHub sorts by date: a stable fix can come after a higher experimental version
        let mut l = vec![
            rel("v2.6.1", false, &full),
            rel("v2.7.0-experimental.10", false, &full),
            rel("v2.7.0-experimental.9", false, &full),
        ];
        assert_eq!(pick(&l).as_deref(), Some("2.7.0-experimental.10"));
        // not for us: a draft, one without signature, a tag that is no version
        l.extend([rel("v3.0.0", true, &full), rel("v2.9.0", false, &[ASSET]), rel("nightly-9", false, &full)]);
        assert_eq!(pick(&l).as_deref(), Some("2.7.0-experimental.10"));
        l.push(rel("v2.7.0", false, &full));
        assert_eq!(pick(&l).as_deref(), Some("2.7.0"), "the finished version ends the experimental ones");
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn switching_the_channel_drops_the_found_release() {
        let up = SelfUpdater::new(Paths::at(std::env::temp_dir().join("deckd-channeltest")));
        up.set_experimental(true);
        *up.release.lock() = Some(json!({"version": "99.0.0-experimental.1"}));
        up.set_experimental(true);
        assert!(up.available(), "same channel: kept");
        up.set_experimental(false);
        assert!(!up.available());
        assert_eq!(up.get()["release"], Value::Null);
    }

    #[test]
    fn has_update_key() {
        assert!(public_key().is_some());
    }
}
