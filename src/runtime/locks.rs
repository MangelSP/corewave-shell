//! One async mutex per workspace directory.
//!
//! Agentic CLI tools edit files in place. Two of them in the same directory
//! would trample each other, so they take this lock first. Different
//! directories do not block each other.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::sync::OwnedMutexGuard;

#[derive(Debug, Default)]
pub struct WorkspaceLocks {
    locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
}

impl WorkspaceLocks {
    /// Waits until nobody else holds the lock for `workspace` (or for the
    /// current directory when `None`, which is where a subprocess would run).
    pub async fn lock(&self, workspace: Option<&Path>) -> OwnedMutexGuard<()> {
        let key = normalize(workspace);
        let mutex = {
            let mut locks = self.locks.lock().expect("workspace locks poisoned");
            Arc::clone(locks.entry(key).or_default())
        };
        mutex.lock_owned().await
    }
}

/// Canonical path when it exists, so `./app` and `/abs/app` share one lock.
fn normalize(workspace: Option<&Path>) -> PathBuf {
    let path = workspace
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    path.canonicalize().unwrap_or(path)
}
