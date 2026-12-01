use std::fs;
use std::path::{Component, Path, PathBuf};

use super::{StorageError, StorageService};

impl StorageService {
    /// Makes a complete, consistent copy of the managed data root at a new
    /// absolute path. The original directory is intentionally retained as a
    /// recovery backup until the user has restarted and verified the copy.
    ///
    /// The destination must be a new or empty directory. Copying first to a
    /// sibling staging directory and then renaming prevents a partial
    /// destination from ever being selected as the next startup root.
    pub fn copy_to_new_data_root(&self, target: impl AsRef<Path>) -> Result<PathBuf, StorageError> {
        let destination = CopyDestination::prepare(&self.data_root, target.as_ref())?;
        let result = (|| {
            let connection = self.lock_connection()?;
            connection.execute_batch("PRAGMA wal_checkpoint(FULL);")?;
            copy_directory_tree(&self.data_root, &destination.staging)?;
            drop(connection);
            destination.activate()
        })();

        if result.is_err() && destination.staging.exists() {
            let _ = fs::remove_dir_all(&destination.staging);
        }
        result
    }
}

struct CopyDestination {
    target: PathBuf,
    staging: PathBuf,
    target_was_empty: bool,
}

impl CopyDestination {
    fn prepare(source_root: &Path, requested_target: &Path) -> Result<Self, StorageError> {
        let resolved_target = resolve_migration_target(requested_target)?;
        let target = resolved_target.as_path();
        if target.starts_with(source_root) {
            return Err(StorageError::MigrationTargetInsideSource(
                requested_target.to_path_buf(),
            ));
        }
        let target_name = target
            .file_name()
            .ok_or_else(|| StorageError::InvalidMigrationTarget(target.to_path_buf()))?;
        let target_was_empty = if target.exists() {
            let mut entries = fs::read_dir(target).map_err(|source| StorageError::Io {
                operation: "inspect selected data directory",
                path: target.to_path_buf(),
                source,
            })?;
            if entries
                .next()
                .transpose()
                .map_err(|source| StorageError::Io {
                    operation: "inspect selected data directory entry",
                    path: target.to_path_buf(),
                    source,
                })?
                .is_some()
            {
                return Err(StorageError::MigrationTargetExists(
                    requested_target.to_path_buf(),
                ));
            }
            true
        } else {
            false
        };
        let parent = target
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .ok_or_else(|| StorageError::InvalidMigrationTarget(target.to_path_buf()))?;
        fs::create_dir_all(parent).map_err(|source| StorageError::Io {
            operation: "create data migration parent directory",
            path: parent.to_path_buf(),
            source,
        })?;
        let parent = fs::canonicalize(parent).map_err(|source| StorageError::Io {
            operation: "resolve data migration parent directory",
            path: parent.to_path_buf(),
            source,
        })?;
        // Recheck the actual parent after creation before placing staging there.
        if parent.starts_with(source_root) {
            return Err(StorageError::MigrationTargetInsideSource(
                requested_target.to_path_buf(),
            ));
        }
        let staging = unique_migration_staging_path(&parent, &target_name.to_string_lossy());
        Ok(Self {
            target: resolved_target,
            staging,
            target_was_empty,
        })
    }

    fn activate(&self) -> Result<PathBuf, StorageError> {
        if self.target_was_empty {
            fs::remove_dir(&self.target).map_err(|source| StorageError::Io {
                operation: "replace empty selected data directory",
                path: self.target.clone(),
                source,
            })?;
        }
        fs::rename(&self.staging, &self.target).map_err(|source| StorageError::Io {
            operation: "activate copied data directory",
            path: self.target.clone(),
            source,
        })?;
        fs::canonicalize(&self.target).map_err(|source| StorageError::Io {
            operation: "resolve copied data directory",
            path: self.target.clone(),
            source,
        })
    }
}

/// Resolve existing junctions/symlinks and Windows verbatim prefixes before any
/// directory creation. Only normal missing components may extend the resolved
/// ancestor; parent traversal is rejected rather than given ambiguous semantics
/// across an existing link or a not-yet-existing directory.
fn resolve_migration_target(target: &Path) -> Result<PathBuf, StorageError> {
    if !target.is_absolute()
        || target.file_name().is_none()
        || target
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(StorageError::InvalidMigrationTarget(target.to_path_buf()));
    }
    let mut ancestor = target;
    let mut missing = Vec::new();
    loop {
        match fs::canonicalize(ancestor) {
            Ok(mut resolved) => {
                for name in missing.iter().rev() {
                    resolved.push(name);
                }
                return Ok(resolved);
            }
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                // A dangling link is not a missing directory we may create.
                if fs::symlink_metadata(ancestor).is_ok() {
                    return Err(StorageError::Io {
                        operation: "resolve data migration target",
                        path: ancestor.to_path_buf(),
                        source,
                    });
                }
                let name = ancestor
                    .file_name()
                    .ok_or_else(|| StorageError::InvalidMigrationTarget(target.to_path_buf()))?;
                missing.push(name.to_os_string());
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| StorageError::InvalidMigrationTarget(target.to_path_buf()))?;
            }
            Err(source) => {
                return Err(StorageError::Io {
                    operation: "resolve data migration target",
                    path: ancestor.to_path_buf(),
                    source,
                });
            }
        }
    }
}

fn unique_migration_staging_path(parent: &Path, target_name: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    parent.join(format!(
        ".{target_name}.opendesktools-migrating-{}-{nonce}",
        std::process::id()
    ))
}

fn copy_directory_tree(source: &Path, destination: &Path) -> Result<(), StorageError> {
    fs::create_dir(destination).map_err(|source_error| StorageError::Io {
        operation: "create data migration staging directory",
        path: destination.to_path_buf(),
        source: source_error,
    })?;
    for entry in fs::read_dir(source).map_err(|source_error| StorageError::Io {
        operation: "read current data directory for migration",
        path: source.to_path_buf(),
        source: source_error,
    })? {
        let entry = entry.map_err(|source_error| StorageError::Io {
            operation: "read current data directory entry for migration",
            path: source.to_path_buf(),
            source: source_error,
        })?;
        let entry_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let file_type = entry.file_type().map_err(|source_error| StorageError::Io {
            operation: "inspect current data directory entry for migration",
            path: entry_path.clone(),
            source: source_error,
        })?;
        if file_type.is_symlink() {
            return Err(StorageError::MigrationSourceSymlink(entry_path));
        }
        if file_type.is_dir() {
            copy_directory_tree(&entry_path, &destination_path)?;
        } else if file_type.is_file() {
            fs::copy(&entry_path, &destination_path).map_err(|source_error| StorageError::Io {
                operation: "copy data file during migration",
                path: entry_path,
                source: source_error,
            })?;
        }
    }
    Ok(())
}
