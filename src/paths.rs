use crate::model::{Account, Mode};
use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub fn home() -> Result<PathBuf> {
    Ok(PathBuf::from(
        env::var_os("HOME").context("No home directory")?,
    ))
}

pub fn root() -> Result<PathBuf> {
    let path = match env::var_os("SUPERMAIL_HOME") {
        Some(s) if !s.is_empty() => PathBuf::from(s),
        _ => home()?.join("Library/Application Support/Supermail"),
    };
    private_dir(&path)?;
    Ok(path)
}

pub fn private_dir(p: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)?;
    ensure!(
        p.is_dir() && !p.is_symlink(),
        "Choose a private Supermail directory"
    );
    ensure!(
        p.metadata()?.permissions().mode() & 0o077 == 0,
        "Supermail's data folder must be private (mode 700)"
    );
    Ok(())
}

pub fn new_file(p: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    Ok(OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(p)?)
}

pub fn lock(root: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("app.lock"))?;
    FileExt::try_lock_exclusive(&f)
        .context("Supermail is already open. Close its other window first.")?;
    Ok(f)
}

pub fn db_path(root: &Path, account: &Account) -> PathBuf {
    if account.mode == Mode::Demo {
        root.join("demo.sqlite")
    } else {
        root.join(format!(
            "{:x}.sqlite",
            Sha256::digest(account.email.to_lowercase().as_bytes())
        ))
    }
}

pub fn read_account(root: &Path) -> Result<Option<Account>> {
    let p = root.join("account.json");
    if !p.exists() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&fs::read(p)?)?))
}

pub fn select_account(root: &Path, account: &Account) -> Result<()> {
    ensure!(
        account.mode != Mode::Demo,
        "The demo uses an isolated database"
    );
    let path = root.join(format!("{}.tmp", crate::model::random_id()));
    let mut f = new_file(&path)?;
    f.write_all(&serde_json::to_vec(account)?)?;
    f.sync_all()?;
    fs::rename(path, root.join("account.json"))?;
    Ok(())
}
