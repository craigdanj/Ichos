use crate::{ed25519, text};
use ichos_core::wrapper::date_time;
use ichos_core::{PluginInfo, user_config_dir};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

const SECRET_START: &str = "ichos-secret-";
const PUBLIC_START: &str = "ichos-public-";
const DAY: u64 = 24 * 60 * 60;
/// Nobody's license is longer.
const MAX_TEXT: usize = 16 * 1024;

/// What a license says. Make one as text with [`SecretKey::license`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct License {
    /// Whom it's for.
    pub name: String,
    /// The `id`s of the plugins it's for.
    pub products: Vec<String>,
    /// Anything else, such as an order number.
    pub note: String,
    /// The last day it's good for, as `2027-12-31`. `None`: for good.
    pub expires: Option<String>,
    /// It covers versions released up to this day.
    pub updates_until: Option<String>,
}

impl License {
    pub fn new(name: impl Into<String>, product: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            products: vec![product.into()],
            ..Self::default()
        }
    }

    fn payload(&self) -> String {
        let mut t = text::line("name", &self.name);
        t += &text::line("products", &self.products.join(", "));
        for (key, value) in [
            ("note", Some(&self.note).filter(|n| !n.is_empty())),
            ("expires", self.expires.as_ref()),
            ("updates-until", self.updates_until.as_ref()),
        ] {
            if let Some(value) = value {
                t += &text::line(key, value);
            }
        }
        t
    }

    /// Reads a license as it was sent, and checks who made it. Line breaks and
    /// spaces that an e-mail put in don't matter.
    pub fn read(license: &str, key: &PublicKey) -> Result<Self, LicenseError> {
        if license.len() > MAX_TEXT {
            return Err(LicenseError::Unreadable);
        }
        // without the lines around it, quoted or not
        let inner = |l: &&str| !l.trim_start_matches(['>', ' ']).starts_with("---");
        let packed: String = license.lines().filter(inner).collect();
        let packed = packed.replace(|c: char| c.is_whitespace() || c == '>', "");
        let parts = packed.split_once('.');
        let parts = parts.and_then(|(p, s)| Some((unpack(p)?, unpack(s)?)));
        let (payload, signature) = parts.ok_or(LicenseError::Unreadable)?;
        let signature = signature.try_into().map_err(|_| LicenseError::Unreadable)?;
        if !ed25519::verify(&payload, &signature, &key.0) {
            return Err(LicenseError::Forged);
        }
        let payload = String::from_utf8(payload).map_err(|_| LicenseError::Unreadable)?;
        let get = |key| text::get(&payload, key).unwrap_or("").to_string();
        let day = |key| Some(get(key)).filter(|d| !d.is_empty());
        Ok(Self {
            name: get("name"),
            products: get("products")
                .split(',')
                .map(|p| p.trim().into())
                .collect(),
            note: get("note"),
            expires: day("expires"),
            updates_until: day("updates-until"),
        })
    }

    fn check(&self, id: &str, released: Option<&str>, today: &str) -> Result<(), LicenseError> {
        if !self.products.iter().any(|p| p == id) {
            return Err(LicenseError::OtherProduct);
        }
        // days written this way sort as they are
        if self.expires.as_deref().is_some_and(|last| last < today) {
            return Err(LicenseError::Expired);
        }
        let last = self.updates_until.as_deref();
        if last.zip(released).is_some_and(|(last, day)| last < day) {
            return Err(LicenseError::OlderVersionsOnly);
        }
        Ok(())
    }
}

/// Why a license doesn't do. To be shown to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LicenseError {
    /// It isn't a license, or part of it is missing.
    Unreadable,
    /// The maker of this plugin didn't make it, or it was changed.
    Forged,
    OtherProduct,
    Expired,
    /// It's for versions released before this one.
    OlderVersionsOnly,
    /// It's fine, but couldn't be saved for next time.
    NotSaved,
}

impl std::fmt::Display for LicenseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unreadable => {
                "This isn't a whole license. Copy all of it, from the first letter to the last."
            }
            Self::Forged => "This license isn't valid. Copy it again from where you got it.",
            Self::OtherProduct => "This license is for another product.",
            Self::Expired => "This license has expired.",
            Self::OlderVersionsOnly => "This license is for versions older than this one.",
            Self::NotSaved => "The license is fine, but couldn't be saved.",
        })
    }
}

impl std::error::Error for LicenseError {}

/// Checks licenses. It's no secret: put it in the plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicKey([u8; 32]);

/// Makes licenses. Whoever has it can make them: keep it off the internet and
/// out of the plugin's repository, and keep a copy, as another key would need a
/// new version of the plugin and new licenses for everyone.
#[derive(Clone)]
pub struct SecretKey([u8; 32]);

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey(..)")
    }
}

fn read_key(text: &str, start: &str) -> Option<[u8; 32]> {
    unpack(text.trim().strip_prefix(start)?)?.try_into().ok()
}

impl PublicKey {
    /// From its text, which starts with `ichos-public-`.
    pub fn read(text: &str) -> Option<Self> {
        read_key(text, PUBLIC_START).map(Self)
    }
}

impl std::fmt::Display for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{PUBLIC_START}{}", pack(&self.0))
    }
}

impl SecretKey {
    /// From 32 random bytes, which must come from the system's source of
    /// secrets. `cargo ichos license new-keys` does this.
    pub fn from_random(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// From its text, which starts with `ichos-secret-`.
    pub fn read(text: &str) -> Option<Self> {
        read_key(text, SECRET_START).map(Self)
    }

    /// As text, to be kept safe.
    pub fn text(&self) -> String {
        format!("{SECRET_START}{}", pack(&self.0))
    }

    pub fn public(&self) -> PublicKey {
        PublicKey(ed25519::public_key(&self.0))
    }

    /// The license as text, to be sent to its owner.
    pub fn license(&self, license: &License) -> String {
        let payload = license.payload();
        let signature = ed25519::sign(payload.as_bytes(), &self.0);
        let packed = format!("{}.{}", pack(payload.as_bytes()), pack(&signature));
        let mut t = String::from("--- license ---\n");
        for line in packed.as_bytes().chunks(64) {
            t.extend(line.iter().map(|b| char::from(*b)));
            t.push('\n');
        }
        t + "--- end ---\n"
    }
}

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64 as in web addresses, without padding.
fn pack(data: &[u8]) -> String {
    let mut t = String::new();
    for three in data.chunks(3) {
        let n = three.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for i in 0..=three.len() {
            t.push(LETTERS[(n >> (18 - 6 * i)) as usize & 63].into());
        }
    }
    t
}

fn unpack(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for four in text.as_bytes().chunks(4) {
        let mut n = 0u32;
        for c in four {
            n = n << 6 | LETTERS.iter().position(|l| l == c)? as u32;
        }
        let bytes = four.len() * 6 / 8;
        n <<= 6 * (4 - four.len());
        // one letter alone is no byte, and nothing may be left over
        if bytes == 0 || n.trailing_zeros() < 8 * (3 - bytes as u32) {
            return None;
        }
        out.extend(&n.to_be_bytes()[1..=bytes]);
    }
    Some(out)
}

/// What a plugin's licenses are checked by.
#[derive(Debug, Clone, Copy)]
pub struct LicenseTerms {
    /// What `cargo ichos license new-keys` printed: `ichos-public-…`.
    pub public_key: &'static str,
    /// The day this version came out, as `2026-12-26`, for licenses that cover a
    /// year of updates, say. `None`: all versions are covered.
    pub released: Option<&'static str>,
    /// Days for which it works without a license. The first day is kept in a
    /// file, which someone who wants to can delete.
    pub trial_days: u32,
}

/// Whether the user has a license.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LicenseStatus {
    Licensed(License),
    /// None yet, and this many days to go, today included.
    Trial {
        days_left: u32,
    },
    /// None, and there's no trial or it's over.
    Unlicensed,
    /// The one they have doesn't do any more.
    Invalid(LicenseError),
}

/// Checks a plugin's license, without asking anyone: a license is signed with
/// your secret key, and the plugin has the public key that goes with it.
///
/// ```no_run
/// # use ichos_core::PluginInfo;
/// # const INFO: PluginInfo = PluginInfo::effect();
/// use ichos_release::{LicenseStatus, LicenseTerms, Licensing};
///
/// const TERMS: LicenseTerms = LicenseTerms {
///     public_key: "ichos-public-…",
///     released: None,
///     trial_days: 14,
/// };
/// // in the plugin's `default()`, kept in an `Arc` that the editor shares
/// let licensing = Licensing::new(&INFO, &TERMS);
///
/// // in the editor
/// match licensing.status() {
///     LicenseStatus::Licensed(l) => println!("Licensed to {}", l.name),
///     LicenseStatus::Trial { days_left } => println!("{days_left} days left to try"),
///     _ => println!("Paste your license here"), // and give it to licensing.enter()
/// }
///
/// // in process(), which is up to you: silence now and then, say
/// if !licensing.is_active() { /* … */ }
/// ```
///
/// This keeps honest people honest. Someone determined can take the check out
/// of any plugin, so don't make those who paid suffer for it: a license is
/// checked once, when the plugin opens, and never stops the sound halfway.
#[derive(Debug)]
pub struct Licensing {
    id: &'static str,
    key: PublicKey,
    released: Option<&'static str>,
    trial_days: u32,
    folder: Option<PathBuf>,
    status: Mutex<LicenseStatus>,
    active: AtomicBool,
}

impl Licensing {
    /// Reads the license entered before, if there is one. Not for the audio
    /// thread.
    ///
    /// # Panics
    /// If `terms.public_key` isn't one.
    pub fn new(info: &PluginInfo, terms: &LicenseTerms) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_secs());
        Self::at(info.id, terms, user_config_dir(info), now)
    }

    fn at(id: &'static str, terms: &LicenseTerms, folder: Option<PathBuf>, now: u64) -> Self {
        let key = PublicKey::read(terms.public_key);
        let this = Self {
            id,
            key: key.expect("LicenseTerms::public_key isn't a public key"),
            released: terms.released,
            trial_days: terms.trial_days,
            folder,
            status: Mutex::new(LicenseStatus::Unlicensed),
            active: AtomicBool::new(false),
        };
        this.load(now);
        this
    }

    fn load(&self, now: u64) {
        let read = |name| std::fs::read_to_string(self.file(name)?).ok();
        self.set(match read("license.txt") {
            Some(text) => match self.check(&text, now) {
                Ok(license) => LicenseStatus::Licensed(license),
                Err(e) => LicenseStatus::Invalid(e),
            },
            None => self.trial(now),
        });
    }

    fn file(&self, name: &str) -> Option<PathBuf> {
        Some(self.folder.as_ref()?.join(name))
    }

    fn check(&self, text: &str, now: u64) -> Result<License, LicenseError> {
        let license = License::read(text, &self.key)?;
        license.check(self.id, self.released, &date_time(now).0)?;
        Ok(license)
    }

    fn trial(&self, now: u64) -> LicenseStatus {
        if self.trial_days == 0 {
            return LicenseStatus::Unlicensed;
        }
        let file = self.file("trial.txt");
        let saved = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        let started = saved.and_then(|t| text::get(&t, "started")?.parse::<u64>().ok());
        let started = started.unwrap_or_else(|| {
            if let Some(Err(e)) =
                file.map(|f| text::save(&f, &text::line("started", &now.to_string())))
            {
                log::warn!("couldn't save when the trial started: {e}");
            }
            now
        });
        let days = now.saturating_sub(started) / DAY;
        match u64::from(self.trial_days).saturating_sub(days) {
            0 => LicenseStatus::Unlicensed,
            left => LicenseStatus::Trial {
                days_left: left as u32,
            },
        }
    }

    fn lock(&self) -> MutexGuard<'_, LicenseStatus> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, status: LicenseStatus) {
        use LicenseStatus::{Licensed, Trial};
        let active = matches!(status, Licensed(_) | Trial { .. });
        self.active.store(active, Ordering::Relaxed);
        *self.lock() = status;
    }

    pub fn status(&self) -> LicenseStatus {
        self.lock().clone()
    }

    /// Whether there's a license or some trial left. Real-time safe.
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    /// Takes a license the user pasted, and keeps it for next time. If it isn't
    /// one for this plugin, says why and leaves things as they were. Other
    /// instances that are open see it when they're opened again, or
    /// [`reload`](Self::reload).
    pub fn enter(&self, license: &str) -> Result<License, LicenseError> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let read = self.check(license, now.map_or(0, |d| d.as_secs()))?;
        self.set(LicenseStatus::Licensed(read.clone()));
        let file = self.file("license.txt").ok_or(LicenseError::NotSaved)?;
        text::save(&file, license).map_err(|_| LicenseError::NotSaved)?;
        Ok(read)
    }

    /// Reads what's saved again: another instance may have been given a
    /// license.
    pub fn reload(&self) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        self.load(now.map_or(0, |d| d.as_secs()));
    }

    /// Forgets the license, as when someone sells their computer.
    pub fn remove(&self) {
        if let Some(file) = self.file("license.txt") {
            let _ = std::fs::remove_file(file);
        }
        self.reload();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> SecretKey {
        SecretKey::from_random([42; 32])
    }

    #[test]
    fn keys_and_bytes_read_back() {
        let secret = keys();
        assert_eq!(SecretKey::read(&secret.text()).unwrap().0, secret.0);
        let public = secret.public();
        assert_eq!(PublicKey::read(&format!(" {public}\n")), Some(public));
        assert_eq!(PublicKey::read(&secret.text()), None, "not that one");
        assert!(!format!("{secret:?}").contains(&secret.text()));
        for n in 0..50 {
            let bytes: Vec<u8> = (0..n)
                .map(|i: u8| i.wrapping_mul(37).wrapping_add(200))
                .collect();
            assert_eq!(unpack(&pack(&bytes)), Some(bytes));
        }
        assert_eq!(pack(b"\xfb\xff~"), "-_9-");
        for bad in ["A", "AAAAA", "AB", "A=", "\u{e9}"] {
            assert_eq!(unpack(bad), None, "{bad}");
        }
    }

    #[test]
    fn licenses_survive_the_mail_but_not_changes() {
        let mut license = License::new("Zoë\nproducts = all", "us.loud");
        license.products.push("us.louder".into());
        license.note = "order 77".into();
        license.expires = Some("2027-01-31".into());
        let text = keys().license(&license);
        let key = keys().public();
        license.name = "Zoë products = all".into(); // one line, one value
        assert_eq!(License::read(&text, &key), Ok(license.clone()));
        let mailed = text.replace('\n', "\r\n> ");
        assert_eq!(License::read(&mailed, &key), Ok(license.clone()));

        assert_eq!(License::read("hello", &key), Err(LicenseError::Unreadable));
        let half = &text[..text.len() / 2];
        assert_eq!(License::read(half, &key), Err(LicenseError::Unreadable));
        // someone else's key, and a word changed
        let other = SecretKey::from_random([1; 32]).public();
        assert_eq!(License::read(&text, &other), Err(LicenseError::Forged));
        license.expires = None;
        let packed = text
            .lines()
            .filter(|l| !l.starts_with("---"))
            .collect::<String>();
        let signature = packed.split_once('.').unwrap().1;
        let forged = format!("{}.{signature}", pack(license.payload().as_bytes()));
        assert_eq!(License::read(&forged, &key), Err(LicenseError::Forged));
    }

    #[test]
    fn licenses_cover_what_they_say() {
        use LicenseError::*;
        let mut l = License::new("Jo", "us.loud");
        let today = "2026-12-26";
        assert_eq!(l.check("us.loud", Some("2030-01-01"), today), Ok(()));
        assert_eq!(l.check("us.lou", None, today), Err(OtherProduct));
        l.expires = Some("2026-12-26".into());
        assert_eq!(l.check("us.loud", None, today), Ok(()));
        assert_eq!(l.check("us.loud", None, "2026-12-27"), Err(Expired));
        l.expires = None;
        l.updates_until = Some("2026-06-30".into());
        assert_eq!(l.check("us.loud", Some("2026-06-30"), today), Ok(()));
        let newer = l.check("us.loud", Some("2026-07-01"), today);
        assert_eq!(newer, Err(OlderVersionsOnly));
    }

    #[test]
    fn a_plugin_goes_from_trial_to_licensed() {
        let dir = std::env::temp_dir().join(format!("ichos-license-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let terms = LicenseTerms {
            public_key: Box::leak(keys().public().to_string().into_boxed_str()),
            released: None,
            trial_days: 3,
        };
        let open = |now| Licensing::at("us.loud", &terms, Some(dir.join("x")), now);
        let day = |n: u64| 1_000_000_000 + n * DAY;
        let trial = |n| LicenseStatus::Trial { days_left: n };
        assert_eq!(open(day(0)).status(), trial(3));
        assert_eq!(open(day(2) + 5).status(), trial(1));
        assert!(open(day(2)).is_active());
        let plugin = open(day(3));
        assert_eq!(plugin.status(), LicenseStatus::Unlicensed);
        assert!(!plugin.is_active());

        let wrong = keys().license(&License::new("Jo", "us.quiet"));
        assert_eq!(plugin.enter(&wrong), Err(LicenseError::OtherProduct));
        assert!(!plugin.is_active());
        let license = License::new("Jo", "us.loud");
        plugin.enter(&keys().license(&license)).unwrap();
        assert!(plugin.is_active());
        assert_eq!(open(day(9)).status(), LicenseStatus::Licensed(license));
        plugin.remove();
        assert!(!open(day(9)).is_active());

        let mut short = License::new("Jo", "us.loud");
        short.expires = Some("2001-09-12".into());
        std::fs::write(dir.join("x/license.txt"), keys().license(&short)).unwrap();
        assert!(open(day(3)).is_active());
        let over = LicenseStatus::Invalid(LicenseError::Expired);
        assert_eq!(open(day(4)).status(), over);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
