use super::{ProfileDocument, ProfileSnapshot, ProfileState};
use std::{fs, path::Path};

fn paths_equal_case_insensitive(left: &Path, right: &Path) -> bool {
    let normalized = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    normalized(left) == normalized(right)
}

fn is_designated_run_profile(target: &Path, run_profile: &Path) -> bool {
    let portable = target
        .file_name()
        .map(|name| Path::new("Profiles").join(name));
    if portable
        .as_deref()
        .is_some_and(|reference| paths_equal_case_insensitive(reference, run_profile))
    {
        return true;
    }
    run_profile.is_absolute()
        && fs::canonicalize(run_profile)
            .is_ok_and(|stored| paths_equal_case_insensitive(target, &stored))
}

pub(super) fn delete_profile_with(
    requested: &Path,
    personal_root: &Path,
    run_profile: Option<&Path>,
    state: &ProfileState,
    open_replacement: impl FnOnce() -> Option<ProfileDocument>,
    recycle: impl FnOnce(&[&Path]) -> Result<(), String>,
) -> Result<Option<ProfileSnapshot>, String> {
    let metadata = fs::symlink_metadata(requested)
        .map_err(|error| format!("the requested profile cannot be inspected: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err("only regular profile files can be deleted".to_owned());
    }
    if !requested
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ini"))
    {
        return Err("only INI profile files can be deleted".to_owned());
    }

    let target = fs::canonicalize(requested)
        .map_err(|error| format!("the requested profile cannot be resolved: {error}"))?;
    let root = fs::canonicalize(personal_root)
        .map_err(|error| format!("the personal profile directory cannot be resolved: {error}"))?;
    if target.parent() != Some(root.as_path()) {
        return Err(
            "only profiles directly inside the personal profile directory can be deleted"
                .to_owned(),
        );
    }
    if run_profile.is_some_and(|reference| is_designated_run_profile(&target, reference)) {
        return Err(
            "control-center-run-profile-protected: the designated run profile cannot be deleted"
                .to_owned(),
        );
    }

    let file_name = target
        .file_name()
        .ok_or_else(|| "the personal profile has no file name".to_owned())?;
    // Use the caller's ordinary absolute root rather than the canonical target:
    // Windows canonicalization can add a `\\?\` prefix, which SHFileOperationW
    // explicitly does not accept.
    let deletion_path = personal_root.join(file_name);
    let backup = deletion_path.with_extension("ini.bak");
    let backup_is_regular =
        fs::symlink_metadata(&backup).is_ok_and(|metadata| metadata.file_type().is_file());

    state.with_slot(|slot| {
        let deleting_open_document = slot.as_ref().is_some_and(|document| {
            fs::canonicalize(document.path())
                .is_ok_and(|open| paths_equal_case_insensitive(&open, &target))
        });
        let replacement = deleting_open_document.then(open_replacement);
        let mut paths = vec![deletion_path.as_path()];
        if backup_is_regular {
            paths.push(backup.as_path());
        }
        recycle(&paths)?;
        if deleting_open_document {
            *slot = replacement.flatten();
        }
        Ok(slot.as_ref().map(ProfileDocument::snapshot))
    })
}

#[cfg(test)]
mod tests {
    use super::delete_profile_with;
    use crate::profile::{ProfileDocument, ProfileState};
    use std::{
        cell::{Cell, RefCell},
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    fn test_root(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("mactype-profile-delete-{label}-{unique}"))
    }

    fn write_profile(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"[FreeType]\r\nNormalWeight=2\r\n").unwrap();
    }

    fn state_with(path: &Path) -> ProfileState {
        let state = ProfileState::default();
        state.set(ProfileDocument::open(path).unwrap()).unwrap();
        state
    }

    fn removing_recycler(paths: &[&Path]) -> Result<(), String> {
        for path in paths {
            fs::remove_file(path).map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    #[test]
    fn deletion_recycles_profile_and_backup_without_replacing_another_open_profile() {
        let root = test_root("profile-and-backup");
        let personal = root.join("personal");
        let target = personal.join("Delete.ini");
        let backup = target.with_extension("ini.bak");
        let other = personal.join("Other.ini");
        write_profile(&target);
        write_profile(&backup);
        write_profile(&other);
        let state = state_with(&other);
        let received = RefCell::new(Vec::<PathBuf>::new());

        let snapshot = delete_profile_with(
            &target,
            &personal,
            None,
            &state,
            || panic!("replacement must not open for another profile"),
            |paths| {
                received
                    .borrow_mut()
                    .extend(paths.iter().map(|path| path.to_path_buf()));
                removing_recycler(paths)
            },
        )
        .unwrap()
        .unwrap();

        assert_eq!(received.into_inner(), vec![target.clone(), backup.clone()]);
        assert_eq!(snapshot.path, other.to_string_lossy());
        assert!(!target.exists());
        assert!(!backup.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn designated_run_profile_is_protected_by_portable_or_absolute_reference() {
        let root = test_root("run-profile");
        let personal = root.join("personal");
        let target = personal.join("Name.ini");
        write_profile(&target);
        let state = ProfileState::default();

        for reference in [PathBuf::from(r"profiles\NAME.INI"), target.clone()] {
            let recycled = Cell::new(false);
            let error = delete_profile_with(
                &target,
                &personal,
                Some(&reference),
                &state,
                || panic!("protected profile must not open a replacement"),
                |_| {
                    recycled.set(true);
                    Ok(())
                },
            )
            .err()
            .expect("deletion should fail");

            assert!(error.starts_with("control-center-run-profile-protected:"));
            assert!(!recycled.get());
            assert!(target.is_file());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deletion_refuses_nonpersonal_and_nonregular_candidates() {
        let root = test_root("refusals");
        let personal = root.join("personal");
        fs::create_dir_all(&personal).unwrap();
        let installed = root.join("installation").join("ini").join("Installed.ini");
        let text = personal.join("notes.txt");
        let directory = personal.join("x.ini");
        let nested = personal.join("nested").join("Nested.ini");
        let outside = root.join("outside.ini");
        write_profile(&installed);
        fs::write(&text, b"not a profile").unwrap();
        fs::create_dir_all(&directory).unwrap();
        write_profile(&nested);
        write_profile(&outside);
        let escaped = personal.join("..").join("outside.ini");
        let state = ProfileState::default();

        for candidate in [&installed, &text, &directory, &nested, &escaped] {
            let error = delete_profile_with(
                candidate,
                &personal,
                None,
                &state,
                || panic!("invalid candidate must not open a replacement"),
                |_| panic!("invalid candidate must not reach the recycler"),
            )
            .err()
            .expect("deletion should fail");
            assert!(!error.starts_with("control-center-"), "{error}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn deletion_refuses_a_symlink_when_windows_allows_its_creation() {
        let root = test_root("symlink");
        let personal = root.join("personal");
        let target = root.join("target.ini");
        let link = personal.join("Link.ini");
        write_profile(&target);
        fs::create_dir_all(&personal).unwrap();
        if std::os::windows::fs::symlink_file(&target, &link).is_err() {
            fs::remove_dir_all(root).unwrap();
            return;
        }

        let error = delete_profile_with(
            &link,
            &personal,
            None,
            &ProfileState::default(),
            || panic!("symlink must not open a replacement"),
            |_| panic!("symlink must not reach the recycler"),
        )
        .err()
        .expect("deletion should fail");

        assert!(error.contains("regular profile"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deleting_the_open_document_builds_then_installs_the_replacement() {
        let root = test_root("replace-open");
        let personal = root.join("personal");
        let target = personal.join("Delete.ini");
        let replacement_path = personal.join("Run.ini");
        write_profile(&target);
        write_profile(&replacement_path);
        let state = state_with(&target);
        let replacement_opened = Cell::new(false);

        let snapshot = delete_profile_with(
            &target,
            &personal,
            None,
            &state,
            || {
                replacement_opened.set(true);
                ProfileDocument::open(&replacement_path).ok()
            },
            |paths| {
                assert!(replacement_opened.get());
                removing_recycler(paths)
            },
        )
        .unwrap()
        .unwrap();

        assert_eq!(snapshot.path, replacement_path.to_string_lossy());
        assert_eq!(
            state.snapshot().unwrap().unwrap().path,
            replacement_path.to_string_lossy()
        );
        assert!(!target.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recycle_failure_preserves_the_open_documents_unsaved_edit() {
        let root = test_root("recycle-failure");
        let personal = root.join("personal");
        let target = personal.join("Delete.ini");
        let replacement_path = personal.join("Run.ini");
        write_profile(&target);
        write_profile(&replacement_path);
        let state = state_with(&target);
        state
            .edit(|document| document.update_value("normal_weight", 9.0))
            .unwrap();

        let error = delete_profile_with(
            &target,
            &personal,
            None,
            &state,
            || ProfileDocument::open(&replacement_path).ok(),
            |_| Err("recycle failed".to_owned()),
        )
        .err()
        .expect("deletion should fail");

        let snapshot = state.snapshot().unwrap().unwrap();
        assert_eq!(error, "recycle failed");
        assert_eq!(snapshot.path, target.to_string_lossy());
        assert_eq!(snapshot.values.get("normal_weight"), Some(&9.0));
        assert!(snapshot.dirty_keys.contains(&"normal_weight".to_owned()));
        assert!(target.is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deleting_the_open_document_can_leave_the_state_empty() {
        let root = test_root("empty-state");
        let personal = root.join("personal");
        let target = personal.join("Delete.ini");
        write_profile(&target);
        let state = state_with(&target);

        let result =
            delete_profile_with(&target, &personal, None, &state, || None, removing_recycler)
                .unwrap();

        assert!(result.is_none());
        assert!(state.snapshot().unwrap().is_none());
        assert!(!target.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
