//! Persistent RustOS user accounts.
//!
//! Accounts and password hashes persist in RSFS. The interactive shell starts
//! as UID 1000; privileged commands use a root-password-checked sudo path.
//! This kernel has no privilege-separated process model.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use spin::Mutex;

const DB_PATH: &str = "/etc/passwd";
static CURRENT_UID: AtomicU32 = AtomicU32::new(0);
static CURRENT_GID: AtomicU32 = AtomicU32::new(0);
static CURRENT_NAME: Mutex<Option<String>> = Mutex::new(None);

#[derive(Clone)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub salt: u64,
    pub password_hash: String,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 24 && name.bytes().all(|b| {
        b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
    }) && name.as_bytes()[0].is_ascii_alphanumeric()
}

fn digest(name: &str, password: &str, salt: u64) -> String {
    let mut input = format!("RustOS:{}:{}:{}", name, salt, password).into_bytes();
    let mut hash = crate::coreutils::password_digest(&input);
    // A small fixed work factor is affordable on the bare-metal CPU and
    // makes password guesses more expensive than a single plain SHA-256.
    for _ in 0..1024 {
        input.clear();
        input.extend_from_slice(&salt.to_le_bytes());
        input.extend_from_slice(&hash);
        hash = crate::coreutils::password_digest(&input);
    }
    let mut out = String::with_capacity(64);
    for b in hash { out.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0')); out.push(char::from_digit((b & 15) as u32, 16).unwrap_or('0')); }
    out
}

fn parse_db(bytes: &[u8]) -> Vec<Account> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.splitn(5, ':');
        let Some(name) = fields.next() else { continue; };
        let Some(uid) = fields.next().and_then(|s| s.parse::<u32>().ok()) else { continue; };
        let Some(gid) = fields.next().and_then(|s| s.parse::<u32>().ok()) else { continue; };
        let Some(salt) = fields.next().and_then(|s| s.parse::<u64>().ok()) else { continue; };
        let Some(password_hash) = fields.next() else { continue; };
        if valid_name(name) {
            out.push(Account { name: name.to_string(), uid, gid, salt, password_hash: password_hash.to_string() });
        }
    }
    out
}

fn serialize(accounts: &[Account]) -> Vec<u8> {
    let mut out = String::new();
    for a in accounts {
        out.push_str(&format!("{}:{}:{}:{}:{}\n", a.name, a.uid, a.gid, a.salt, a.password_hash));
    }
    out.into_bytes()
}

pub fn initialized() -> bool {
    matches!(crate::rsfs::read_vec_kernel(DB_PATH), Ok(bytes) if parse_db(&bytes).iter().any(|a| a.name == "root" && a.uid == 0))
}

pub fn accounts() -> Vec<Account> {
    crate::rsfs::read_vec_kernel(DB_PATH).map(|b| parse_db(&b)).unwrap_or_default()
}

pub fn account_by_name(name: &str) -> Option<Account> {
    accounts().into_iter().find(|a| a.name == name)
}

pub fn account_by_uid(uid: u32) -> Option<Account> {
    accounts().into_iter().find(|a| a.uid == uid)
}

fn write_accounts(accounts: &[Account]) -> Result<(), &'static str> {
    crate::rsfs::mkdir_all("/etc").map_err(|_| "cannot create /etc")?;
    crate::rsfs::write_file_kernel(DB_PATH, &serialize(accounts)).map_err(|_| "cannot write /etc/passwd")?;
    let _ = crate::rsfs::set_metadata(DB_PATH, Some(0o600), Some(0), Some(0));
    Ok(())
}

pub fn initialize(root_password: &str, username: &str, user_password: &str) -> Result<(), &'static str> {
    if !valid_name(username) || username == "root" { return Err("invalid initial username"); }
    if root_password.len() < 4 || user_password.len() < 4 { return Err("passwords must be at least 4 characters"); }
    if initialized() { return Err("account database already initialized"); }
    let salt = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed).wrapping_add(crate::rtc::now().map(|t| (t.year as u64) << 32 | (t.month as u64) << 24 | (t.day as u64) << 16 | (t.hour as u64) << 8 | t.minute as u64).unwrap_or(1));
    let root = Account { name: "root".to_string(), uid: 0, gid: 0, salt, password_hash: digest("root", root_password, salt) };
    let user_salt = salt.wrapping_add(1);
    let user = Account { name: username.to_string(), uid: 1000, gid: 1000, salt: user_salt, password_hash: digest(username, user_password, user_salt) };
    crate::rsfs::mkdir_all(&format!("/home/{}", username)).map_err(|_| "cannot create initial home directory")?;
    let _ = crate::rsfs::set_metadata(&format!("/home/{}", username), Some(0o700), Some(1000), Some(1000));
    let _ = crate::config::ensure_for("root", 0, 0);
    let _ = crate::config::ensure_for(username, 1000, 1000);
    write_accounts(&[root, user])
}

/// Start an interactive session as the first configured non-root account.
pub fn activate_default() {
    if let Some(account) = account_by_uid(1000) {
        set_current(&account);
        let home = format!("/home/{}", account.name);
        if crate::rsfs::cd(&home).is_err() {
            let _ = crate::rsfs::cd("/");
        }
    } else if let Some(root) = account_by_uid(0) {
        set_current(&root);
        let _ = crate::rsfs::cd("/");
    }
}

pub fn add(name: &str, uid: Option<u32>, gid: Option<u32>, create_home: bool) -> Result<Account, &'static str> {
    if current_uid() != 0 { return Err("only root may add users"); }
    if !valid_name(name) { return Err("invalid user name"); }
    let mut list = accounts();
    if list.iter().any(|a| a.name == name) { return Err("user already exists"); }
    let next = list.iter().map(|a| a.uid).filter(|&n| n >= 1000).max().unwrap_or(999).saturating_add(1);
    let id = uid.unwrap_or(next);
    if list.iter().any(|a| a.uid == id) { return Err("uid already exists"); }
    let group = gid.unwrap_or(id);
    let salt = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed).wrapping_add(id as u64).wrapping_add(1);
    let account = Account { name: name.to_string(), uid: id, gid: group, salt, password_hash: String::from("!") };
    list.push(account.clone());
    write_accounts(&list)?;
    if create_home {
        let home = format!("/home/{}", name);
        crate::rsfs::mkdir_all(&home).map_err(|_| "account created, but home directory creation failed")?;
        let _ = crate::rsfs::set_metadata(&home, Some(0o700), Some(id), Some(group));
    }
    let _ = crate::config::ensure_for(name, id, group);
    Ok(account)
}

pub fn authenticate(name: &str, password: &str) -> bool {
    let Some(account) = account_by_name(name) else { return false; };
    if account.password_hash == "!" || account.password_hash.len() != 64 {
        return false;
    }
    let candidate = digest(name, password, account.salt);
    account.password_hash.as_bytes().iter().zip(candidate.as_bytes()).fold(
        0u8,
        |diff, (a, b)| diff | (a ^ b),
    ) == 0
}

pub fn set_password(name: &str, password: &str) -> Result<(), &'static str> {
    if password.len() < 4 { return Err("password must be at least 4 characters"); }
    let mut list = accounts();
    let Some(account) = list.iter_mut().find(|a| a.name == name) else {
        return Err("no such user");
    };
    if current_uid() != 0 && current_uid() != account.uid {
        return Err("only root may change another user's password");
    }
    account.salt = crate::interrupts::TICKS.load(Ordering::Relaxed)
        .wrapping_add((account.uid as u64).rotate_left(23))
        .wrapping_add(crate::rtc::now().map(|t| (t.year as u64) << 32 | (t.month as u64) << 24 | (t.day as u64) << 16 | (t.hour as u64) << 8 | t.minute as u64).unwrap_or(1));
    account.password_hash = digest(name, password, account.salt);
    write_accounts(&list)
}

pub fn set_current(account: &Account) {
    CURRENT_GID.store(account.gid, Ordering::Release);
    CURRENT_UID.store(account.uid, Ordering::Release);
    *CURRENT_NAME.lock() = Some(account.name.clone());
}

pub fn current_uid() -> u32 { CURRENT_UID.load(Ordering::Acquire) }
pub fn current_gid() -> u32 { CURRENT_GID.load(Ordering::Acquire) }
pub fn current_name() -> String {
    if let Some(name) = CURRENT_NAME.lock().clone() {
        return name;
    }
    account_by_uid(current_uid())
        .map(|a| a.name)
        .unwrap_or_else(|| "root".to_string())
}

