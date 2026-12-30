use super::*;

#[test]
fn private_review_cleans_read_only_copies_and_never_chmods_the_original() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let config = temp_dir("immutable-copy");
    let source = config.join("source");
    let nested = source.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("icon"), "original").unwrap();
    for path in [&nested, &source] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o500)).unwrap();
    }
    let tx =
        PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Update).unwrap();
    let review = tx.staging_dir().join("candidate");
    tx.copy_to_staging(&source, &review).unwrap();
    symlink(&source, tx.staging_dir().join("foreign")).unwrap();
    tx.abort().unwrap();
    assert!(!review.exists());
    assert_eq!(fs::read_to_string(nested.join("icon")).unwrap(), "original");
    for path in [&source, &nested] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o500
        );
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::remove_dir_all(&config).unwrap();
}

fn replace(tx: &mut PackageTransaction, target: &Path) -> Result<(), ModuleManifestError> {
    let candidate = tx.staging_dir().join("candidate");
    fs::create_dir_all(&candidate).unwrap();
    fs::write(candidate.join("version"), "new").unwrap();
    tx.replace_with(target, &candidate)
}

#[test]
fn abort_removes_only_empty_parents_below_the_existing_boundary() {
    for with_editor in [false, true] {
        let config = temp_dir("abort-parents");
        let existing = config.join("modules");
        fs::create_dir(&existing).unwrap();
        let target = existing.join("scope/component/tree");
        let editor = existing.join("scope/retained");
        let mut tx =
            PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        replace(&mut tx, &target).unwrap();
        assert_eq!(tx.journal.targets.len(), 1);
        assert_eq!(tx.journal.targets[0].missing_parents, 2);
        if with_editor {
            fs::write(&editor, "concurrent edit").unwrap();
        }
        tx.abort().unwrap();
        assert!(!existing.join("scope/component").exists());
        assert!(existing.is_dir());
        if with_editor {
            assert_eq!(fs::read_to_string(&editor).unwrap(), "concurrent edit");
        } else {
            assert!(!existing.join("scope").exists());
        }
        fs::remove_dir_all(&config).unwrap();
    }
}

#[test]
fn interrupted_first_install_discards_new_ancestors_and_preserves_siblings() {
    let config = temp_dir("recover-parents");
    let target = config.join("modules/scope/component");
    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Shell, PackageOperation::Install).unwrap();
    replace(&mut tx, &target).unwrap();
    tx.finished = true;
    drop(tx);
    let sibling = config.join("settings.json");
    fs::write(&sibling, "unrelated").unwrap();
    PackageTransaction::recover(&config).unwrap();
    PackageTransaction::recover(&config).unwrap();
    assert!(!config.join("modules").exists());
    assert_eq!(fs::read_to_string(sibling).unwrap(), "unrelated");
    assert!(!config.join(JOURNAL_FILE).exists());
    fs::remove_dir_all(&config).unwrap();
}

#[test]
fn failed_replacement_restores_one_tree_without_reverting_an_editor_save() {
    let config = temp_dir("failure-leaf");
    let target = config.join("modules/scope/component");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("version"), "old").unwrap();
    let sibling = config.join("modules/scope/sibling");
    fs::write(&sibling, "old sibling").unwrap();
    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Update).unwrap();
    {
        let _failure = inject_failure_at("replace.after_rename");
        assert!(replace(&mut tx, &target).is_err());
    }
    fs::write(&sibling, "new sibling").unwrap();
    tx.abort().unwrap();
    assert_eq!(fs::read_to_string(&sibling).unwrap(), "new sibling");
    assert_eq!(fs::read_to_string(target.join("version")).unwrap(), "old");
    fs::remove_dir_all(&config).unwrap();
}

#[test]
fn invalid_parent_count_or_missing_backup_fails_before_deleting_a_live_target() {
    let config = temp_dir("restore-invalid");
    let path = config.join("module.json");
    fs::write(&path, "live").unwrap();
    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Update).unwrap();
    tx.protect(&path).unwrap();
    let mut bad = tx.journal.clone();
    bad.targets[0].backup = None;
    bad.targets[0].missing_parents = 1;
    assert!(restore_journal(&config, &bad, &tx.workspace).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "live");
    bad.targets[0].missing_parents = 0;
    bad.targets[0].backup = Some("backup/missing".into());
    assert!(restore_journal(&config, &bad, &tx.workspace).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "live");
    tx.abort().unwrap();
    fs::remove_dir_all(&config).unwrap();
}

#[test]
fn older_journal_leaves_unrecorded_ancestors_alone() {
    let config = temp_dir("journal-compat");
    let target = config.join("modules/scope/component");
    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Shell, PackageOperation::Install).unwrap();
    replace(&mut tx, &target).unwrap();
    let journal = config.join(JOURNAL_FILE);
    let mut old = serde_json::to_value(&tx.journal).unwrap();
    old["targets"][0]
        .as_object_mut()
        .unwrap()
        .remove("missingParents");
    old["schemaVersion"] = 1.into();
    fs::write(&journal, old.to_string()).unwrap();
    tx.finished = true;
    drop(tx);
    PackageTransaction::recover(&config).unwrap();
    assert!(target.parent().unwrap().is_dir());
    assert!(!target.exists());
    fs::remove_dir_all(&config).unwrap();
}

#[test]
fn recovery_never_treats_a_package_directory_as_its_workspace() {
    let config = temp_dir("wrong-workspace");
    let profiles = config.join("profiles");
    fs::create_dir(&profiles).unwrap();
    let user = profiles.join("user.json");
    fs::write(&user, "retained").unwrap();
    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Install).unwrap();
    let journal = config.join(JOURNAL_FILE);
    let valid = fs::read(&journal).unwrap();
    tx.finished = true;
    drop(tx);
    let mut broken: serde_json::Value = serde_json::from_slice(&valid).unwrap();
    broken["workspace"] = "profiles".into();
    broken["phase"] = "committed".into();
    fs::write(&journal, broken.to_string()).unwrap();
    let error = PackageTransaction::recover(&config)
        .unwrap_err()
        .to_string();
    assert!(error.contains("workspace name"), "{error}");
    assert_eq!(fs::read_to_string(user).unwrap(), "retained");
    fs::write(&journal, valid).unwrap();
    PackageTransaction::recover(&config).unwrap();
    fs::remove_dir_all(&config).unwrap();
}

#[test]
fn unavailable_backup_blocks_the_entire_restore() {
    let config = temp_dir("incomplete-backup");
    let a = config.join("first");
    let b = config.join("second");
    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Update).unwrap();
    for file in [&a, &b] {
        fs::write(file, "before").unwrap();
        tx.protect(file).unwrap();
        fs::write(file, "after").unwrap();
    }
    let backup = tx.workspace.join("backup/0");
    let lost = tx.workspace.join("unavailable");
    fs::rename(&backup, &lost).unwrap();
    assert!(restore_journal(&config, &tx.journal, &tx.workspace).is_err());
    assert_eq!(fs::read_to_string(&a).unwrap(), "after");
    assert_eq!(fs::read_to_string(&b).unwrap(), "after");
    fs::rename(lost, backup).unwrap();
    tx.abort().unwrap();
    assert_eq!(fs::read_to_string(&a).unwrap(), "before");
    assert_eq!(fs::read_to_string(&b).unwrap(), "before");
    fs::remove_dir_all(&config).unwrap();
}

#[test]
fn protection_keeps_lock_files_and_ambiguous_names_out_of_recovery() {
    let config = temp_dir("protected-state");
    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Shell, PackageOperation::Install).unwrap();
    for name in [
        JOURNAL_FILE,
        LOCK_FILE,
        ".mesh-control-plane.lock",
        ".mesh-store/objects",
        r"module\entry",
    ] {
        assert!(tx.protect(&config.join(name)).is_err(), "{name}");
    }
    assert!(tx.journal.targets.is_empty());
    tx.abort().unwrap();
    fs::remove_dir_all(&config).unwrap();
}

/// Package managers publish trees as 0555 directories and 0444 files. Once
/// such a copy is installed it is the user's, so it can be replaced, removed
/// and restored.
#[test]
fn a_module_from_a_read_only_source_can_be_installed_updated_and_removed() {
    use std::os::unix::fs::PermissionsExt;

    let config = temp_dir("read-only-source");
    let source = config.join("source");
    let nested = source.join("src");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("main.mesh"), "published").unwrap();
    fs::set_permissions(nested.join("main.mesh"), fs::Permissions::from_mode(0o444)).unwrap();
    for path in [&nested, &source] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o555)).unwrap();
    }
    let target = config.join("modules/me/clock");
    let begin =
        |operation| PackageTransaction::begin(&config, PackageOwner::Cli, operation).unwrap();

    let mut tx = begin(PackageOperation::Install);
    let candidate = tx.staging_dir().join("candidate");
    tx.copy_to_staging(&source, &candidate).unwrap();
    tx.replace_with(&target, &candidate).unwrap();
    tx.commit().unwrap();
    // An editor saves by replacing the file.
    fs::remove_file(target.join("src/main.mesh")).unwrap();
    fs::write(target.join("src/main.mesh"), "edited").unwrap();

    let mut tx = begin(PackageOperation::Update);
    replace(&mut tx, &target).unwrap();
    tx.abort().unwrap();
    assert_eq!(
        fs::read_to_string(target.join("src/main.mesh")).unwrap(),
        "edited"
    );

    for path in [&source, &nested] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o555,
            "the source keeps its permissions"
        );
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::remove_dir_all(&config).unwrap();
}

/// An installed tree that already holds a read-only directory must not stop
/// the package state: a removal that fails half way can never be restored.
#[test]
fn a_read_only_directory_in_an_installed_module_does_not_block_packages() {
    use std::os::unix::fs::PermissionsExt;

    let config = temp_dir("read-only-installed");
    let target = config.join("modules/me/clock");
    let nested = target.join("assets");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("icon"), "old").unwrap();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o555)).unwrap();

    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Update).unwrap();
    replace(&mut tx, &target).unwrap();
    tx.finished = true;
    drop(tx);
    PackageTransaction::recover(&config).unwrap();
    assert_eq!(fs::read_to_string(nested.join("icon")).unwrap(), "old");
    assert_eq!(
        fs::metadata(&nested).unwrap().permissions().mode() & 0o777,
        0o555
    );

    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Uninstall).unwrap();
    tx.remove(&target).unwrap();
    tx.commit().unwrap();
    assert!(!target.exists());
    fs::remove_dir_all(&config).unwrap();
}

/// Once the journal says committed the new state is final, so a caller must
/// not hear of a failure and undo its half.
#[test]
fn a_failed_cleanup_after_the_commit_is_not_a_failed_commit() {
    let config = temp_dir("commit-cleanup");
    let graph = config.join("module.json");
    fs::write(&graph, "before").unwrap();
    let mut tx =
        PackageTransaction::begin(&config, PackageOwner::Shell, PackageOperation::Update).unwrap();
    tx.protect(&graph).unwrap();
    fs::write(&graph, "after").unwrap();
    {
        let _failure = inject_failure_at("cleanup.before");
        tx.commit().unwrap();
    }
    assert!(config.join(JOURNAL_FILE).exists());

    PackageTransaction::recover(&config).unwrap();
    assert_eq!(fs::read_to_string(&graph).unwrap(), "after");
    let left = fs::read_dir(&config)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(WORKSPACE_PREFIX) || name == JOURNAL_FILE)
        .collect::<Vec<_>>();
    assert!(left.is_empty(), "{left:?}");
    fs::remove_dir_all(&config).unwrap();
}
