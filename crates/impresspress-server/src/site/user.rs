//! Which user of the computer starts a site, and whose the site is.
//!
//! A service mostly runs as a user of its own. When root starts its site once,
//! by hand, what that start writes is root's, and the service cannot open it any
//! more. Whoever meets either hears whose it is and what to do.

use std::{ffi::OsString, path::Path};

use impresspress_native::InfraConfig;

/// Elsewhere there is no root.
#[cfg(not(unix))]
pub(super) fn check(
    _folder: &Path,
    _infra: &InfraConfig,
    _typed: &[OsString],
) -> anyhow::Result<Option<String>> {
    Ok(None)
}

#[cfg(unix)]
pub(super) use unix::check;

#[cfg(unix)]
mod unix {
    use std::{io::ErrorKind, os::unix::fs::MetadataExt, path::PathBuf, process::Command};

    use anyhow::{bail, Context};
    use impresspress_native::migration_lock::sqlite_lock_path;
    use rustix::{
        fs::{access, Access},
        io::Errno,
    };
    use wafer_sql_utils::Backend;

    use super::*;
    use crate::site::command::{a_folder_to_try, beside, command, quoted, LOCK_FILE};

    const ROOT: u32 = 0;

    /// Look whose the site in `folder` is, without changing anything. An error
    /// is for a user who cannot use it, or who would keep its own from it. The
    /// answer is what root hears that starts a new site in somebody else's
    /// folder: in a container, that is as it should be.
    pub(crate) fn check(
        folder: &Path,
        infra: &InfraConfig,
        typed: &[OsString],
    ) -> anyhow::Result<Option<String>> {
        if infra.db_type != Backend::Sqlite {
            return Ok(None);
        }
        let me = rustix::process::geteuid().as_raw();
        if me != ROOT {
            let not_mine = |path: &Path| {
                let owner = owner_of(path).ok()??;
                let is_refused = access(path, Access::WRITE_OK) == Err(Errno::ACCESS);
                (owner != me && is_refused).then_some(owner)
            };
            return match refusal(folder, infra, typed, &named(me), not_mine) {
                Some(sentence) => bail!(sentence),
                None => Ok(None),
            };
        }
        let database = Path::new(&infra.db_path);
        for path in [database, &beside(&infra.db_path, LOCK_FILE)] {
            if let Some(owner) = owner_of(path)?.filter(|owner| *owner != ROOT) {
                bail!(start_as(owner, path, typed));
            }
        }
        if database.try_exists()? {
            return Ok(None);
        }
        let above = database.ancestors().skip(1);
        let mut above = above.filter_map(|it| Some((it, owner_of(it).ok()??)));
        let somebody = above.next().filter(|(_, owner)| *owner != ROOT);
        Ok(somebody.map(|(it, owner)| {
            format!(
                "You started this as root, and the folder {} belongs to the user {user}. Is a \
                 service to run this site as {user}? Then stop it, and start it as that user: {}",
                it.display(),
                as_user(&named(owner), &settings(names_here()), typed),
                user = named(owner),
            )
        }))
    }

    /// The sentence for `me`, who cannot write what is another user's.
    /// `not_mine` names the owner of such a path.
    fn refusal(
        folder: &Path,
        infra: &InfraConfig,
        typed: &[OsString],
        me: &str,
        not_mine: impl Fn(&Path) -> Option<u32>,
    ) -> Option<String> {
        let database = PathBuf::from(&infra.db_path);
        // Every site makes it before its database, and nothing else does.
        let lock = beside(&infra.db_path, LOCK_FILE);
        let is_site = lock.exists();
        let folder_of_it = database.parent()?.to_path_buf();
        let mut paths = vec![database, lock, folder_of_it];
        paths.push(sqlite_lock_path(&infra.db_path));
        // A program that was killed leaves them.
        paths.extend(["-wal", "-shm"].map(|end| format!("{}{end}", infra.db_path).into()));
        if infra.storage_type == "local" {
            paths.push(PathBuf::from(&infra.storage_root));
        }
        let mut theirs = paths
            .iter()
            .filter_map(|path| Some((path, not_mine(path)?)))
            .collect::<Vec<_>>();
        // What is root's may be a mistake, and another user's is not.
        theirs.sort_by_key(|(_, owner)| *owner == ROOT);
        let (path, owner) = *theirs.first()?;
        if owner != ROOT && paths[..2].contains(path) {
            return Some(start_as(owner, path, typed));
        }
        let other = match path.starts_with(folder.join("data")) {
            true => format!(
                "folder: {}",
                command(typed, "--folder", Some(&a_folder_to_try()))
            ),
            false => "place in your settings.".to_string(),
        };
        let path = path.display();
        Some(match is_site && owner == ROOT {
            true => format!(
                "Files of this site belong to root, such as {path}, and {me} cannot write them. \
                 Give all files of the site to {me}, or choose another {other}"
            ),
            false => format!(
                "{path} belongs to the user {}, and {me} cannot write there. Choose another {other}",
                named(owner)
            ),
        })
    }

    /// The sentence for somebody else than `owner`, whose site or whose whole
    /// program has the file `path`.
    fn start_as(owner: u32, path: &Path, typed: &[OsString]) -> String {
        let owner = named(owner);
        format!(
            "{} belongs to the user {owner}. Start the site as that user: {}",
            path.display(),
            as_user(&owner, &settings(names_here()), typed)
        )
    }

    fn owner_of(path: &Path) -> anyhow::Result<Option<u32>> {
        match std::fs::metadata(path) {
            Ok(it) => Ok(Some(it.uid())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("look at {}", path.display())),
        }
    }

    fn names_here() -> impl Iterator<Item = OsString> {
        std::env::vars_os().map(|(name, _)| name)
    }

    /// The settings of the site among the `names` of the environment. Their
    /// values can be secrets, and nobody reads those here.
    fn settings(names: impl Iterator<Item = OsString>) -> Vec<String> {
        let is_ours = |name: &String| {
            (name.starts_with("IMPRESSPRESS_") || name.starts_with("WAFER_RUN_"))
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        let names = names.filter_map(|name| name.into_string().ok());
        let mut settings: Vec<_> = names.filter(is_ours).collect();
        settings.sort();
        settings
    }

    /// The command as it was `typed`, for `user` to run. `sudo` empties the
    /// environment, and without its settings another site would start.
    fn as_user(user: &str, settings: &[String], typed: &[OsString]) -> String {
        let mut words = vec!["sudo".to_string()];
        if !settings.is_empty() {
            words.push(format!("--preserve-env={}", settings.join(",")));
        }
        words.extend(["-u".to_string(), user.to_string()]);
        words.extend(typed.iter().map(|word| word.to_string_lossy().into_owned()));
        let words = words.iter().map(|word| quoted(false, word));
        words.collect::<Vec<_>>().join(" ")
    }

    /// The name of `user`. `id` knows it wherever the system keeps its users,
    /// which is not `/etc/passwd` on a Mac.
    fn name_of(user: u32) -> Option<String> {
        let id = Command::new("id").arg("-un").arg(user.to_string()).output();
        let said = id.ok().filter(|id| id.status.success())?.stdout;
        let name = String::from_utf8(said).ok()?.trim().to_string();
        (!name.is_empty()).then_some(name)
    }

    /// The name of `user`, or its number as `sudo` takes one.
    fn named(user: u32) -> String {
        name_of(user).unwrap_or_else(|| format!("#{user}"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_user_is_named_as_sudo_takes_one() {
            assert_eq!(named(ROOT), "root");
            // Nobody has this number.
            let nobody = u32::MAX - 7;
            assert_eq!(named(nobody), format!("#{nobody}"));
        }

        #[test]
        fn the_command_for_another_user_brings_the_settings_along() {
            let typed = ["./impresspress", "site", "--folder", "my site"].map(OsString::from);
            let names = [
                "PATH",
                "IMPRESSPRESS__SITE__CODE_FINGERPRINT",
                "IMPRESSPRESS_DB_PATH",
                "WAFER_RUN_SHARED__APP_NAME",
                "IMPRESSPRESS_$(id)",
            ];
            let settings = settings(names.map(OsString::from).into_iter());
            assert_eq!(
                as_user("site", &settings, &typed),
                "sudo --preserve-env=IMPRESSPRESS_DB_PATH,IMPRESSPRESS__SITE__CODE_FINGERPRINT,\
                 WAFER_RUN_SHARED__APP_NAME -u site ./impresspress site --folder 'my site'"
            );
            assert_eq!(
                as_user("#1234", &[], &typed[..2]),
                "sudo -u '#1234' ./impresspress site"
            );
        }

        /// What ann hears about a folder with these files in `data/`, of which
        /// `theirs` belong to these users. `DATA` is short for the folder.
        fn hears(files: &[&str], theirs: &[(&str, u32)]) -> String {
            let place = tempfile::tempdir().expect("a folder");
            let data = place.path().join("data");
            std::fs::create_dir(&data).expect("a folder");
            for file in files {
                std::fs::write(data.join(file), "").expect("a file");
            }
            let mut infra = InfraConfig::from_env(place.path()).expect("settings");
            infra.db_path = data.join("a.db").to_string_lossy().into_owned();
            infra.storage_root = data.join("storage").to_string_lossy().into_owned();
            let not_mine = |path: &Path| {
                let mut theirs = theirs.iter();
                theirs.find_map(|(it, owner)| (data.join(it) == path).then_some(*owner))
            };
            let typed = ["impresspress", "site"].map(OsString::from);
            refusal(place.path(), &infra, &typed, "ann", not_mine)
                .unwrap_or_default()
                .replace(&*data.to_string_lossy(), "DATA")
        }

        const SITE: &[&str] = &["a.db", "a.db.site.lock", "storage"];
        /// Nobody has this number, so it has no name.
        const SERVICE: u32 = u32::MAX - 7;

        #[test]
        fn files_of_root_are_given_to_who_starts_the_site() {
            for path in ["a.db", "a.db.site.lock", "a.db-wal", "a.db-shm", "storage"] {
                let said = hears(SITE, &[(path, ROOT)]);
                let sentence = format!(
                    "Files of this site belong to root, such as DATA/{path}, and ann cannot write \
                     them. Give all files of the site to ann, or choose another folder: \
                     impresspress site --folder "
                );
                assert!(said.starts_with(&sentence), "{said}");
            }
            assert_eq!(hears(SITE, &[("postgres", ROOT)]), "");
        }

        #[test]
        fn a_site_of_another_user_is_not_given_away() {
            let all = [("", SERVICE), ("a.db", SERVICE), ("a.db-wal", ROOT)];
            let said = hears(SITE, &all);
            let start = format!(
                "DATA/a.db belongs to the user #{SERVICE}. Start the site as that user: sudo "
            );
            assert!(said.starts_with(&start), "{said}");
            // Root has started it before, and the folder says whose it is.
            let said = hears(SITE, &[("a.db", ROOT), ("", SERVICE)]);
            assert!(!said.contains("Give"), "{said}");
        }

        #[test]
        fn what_is_no_site_is_not_called_one() {
            // The whole program has the same database, and no such lock file.
            for (files, path, shown) in [
                (&["a.db", "storage"][..], "a.db", "DATA/a.db"),
                (&["postgres"], "", "DATA"),
            ] {
                let said = hears(files, &[(path, ROOT)]);
                let sentence = format!(
                    "{shown} belongs to the user root, and ann cannot write there. Choose \
                     another folder: impresspress site --folder "
                );
                assert!(said.starts_with(&sentence), "{said}");
            }
        }
    }
}
