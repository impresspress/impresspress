//! Which user of the computer starts a site, and whose the site is.
//!
//! A service mostly runs as a user of its own. When root starts its site once,
//! by hand, what that start writes is root's, and the service cannot open it any
//! more. Whoever meets either hears the command that puts it right.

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
    use crate::site::command::{
        a_folder_to_try, beside, command as command_with, quoted, LINK_FILE, LOCK_FILE,
    };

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
        let database = Path::new(&infra.db_path);
        let me = rustix::process::geteuid().as_raw();
        let command = |user| as_user(&for_sudo(user), &settings(names_here()), typed);
        if me != ROOT {
            let not_mine = |path: &Path| {
                let owner = owner_of(path).ok()??;
                let is_refused = access(path, Access::WRITE_OK) == Err(Errno::ACCESS);
                (owner != me && is_refused).then_some(owner)
            };
            let i = for_sudo(me);
            match way_out(&made_by_the_site(folder, infra), not_mine) {
                None => return Ok(None),
                Some(WayOut::StartAs(owner)) => bail!(
                    "This site belongs to the user {}, and {i} cannot write there. Start it as \
                     that user: {}",
                    for_sudo(owner),
                    command(owner)
                ),
                Some(WayOut::Take(paths)) => bail!(
                    "This site has files of root, so {i} cannot use it. It is so when root \
                     started it before. Give them to {i}: {}",
                    give(&paths, &for_chown(me))
                ),
                Some(WayOut::Elsewhere(path, owner)) => bail!(
                    "{} belongs to the user {}, and {i} cannot write there. Choose another {}",
                    path.display(),
                    for_sudo(owner),
                    match path.starts_with(folder.join("data")) {
                        true => format!(
                            "folder: {}",
                            command_with(typed, "--folder", Some(&a_folder_to_try()))
                        ),
                        false => "place for it in your settings.".to_string(),
                    }
                ),
            }
        }
        if let Some(owner) = owner_of(database)? {
            if owner != ROOT {
                bail!(
                    "This site belongs to the user {}, who could not open what root writes \
                     there. Start it as that user: {}",
                    for_sudo(owner),
                    command(owner)
                );
            }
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
                command(owner),
                user = for_sudo(owner),
            )
        }))
    }

    /// What a site makes, whether it is there or not: the database and the file
    /// that is locked first.
    fn made_by_the_site(folder: &Path, infra: &InfraConfig) -> Vec<PathBuf> {
        let database = &infra.db_path;
        let mut made = vec![
            PathBuf::from(database),
            beside(database, LOCK_FILE),
            beside(database, LINK_FILE),
            sqlite_lock_path(database),
            PathBuf::from(format!("{database}-wal")),
            PathBuf::from(format!("{database}-shm")),
        ];
        // One that the settings name can be a folder with more in it.
        let storage = folder.join("data").join("storage");
        if infra.storage_type == "local" && Path::new(&infra.storage_root) == storage {
            made.push(storage);
        }
        made
    }

    /// What somebody can do who cannot use the site.
    #[derive(Debug, PartialEq)]
    enum WayOut {
        /// It is this user's.
        StartAs(u32),
        /// Root made these, or all that is in them.
        Take(Vec<PathBuf>),
        /// This is another user's, and not the site's alone.
        Elsewhere(PathBuf, u32),
    }

    /// The way out for whoever starts the site that has `made` these, or none
    /// when nothing is in the way. `not_mine` names the owner of what is another
    /// user's and cannot be written.
    fn way_out(made: &[PathBuf], not_mine: impl Fn(&Path) -> Option<u32>) -> Option<WayOut> {
        let folder = made[0].parent()?;
        let theirs = |path: &Path| not_mine(path).map(|owner| (path.to_path_buf(), owner));
        let in_the_way: Vec<_> = std::iter::once(folder)
            .chain(made.iter().map(PathBuf::as_path))
            .filter_map(theirs)
            .collect();
        let (path, owner) = in_the_way.first()?.clone();
        let (database, lock) = (&made[0], &made[1]);
        if !database.exists() && !lock.exists() {
            return Some(WayOut::Elsewhere(path, owner));
        }
        let of_site = not_mine(database).or_else(|| not_mine(lock));
        if let Some(owner) = of_site.filter(|owner| *owner != ROOT) {
            return Some(WayOut::StartAs(owner));
        }
        if let Some((path, owner)) = in_the_way.iter().find(|(_, owner)| *owner != ROOT) {
            return Some(WayOut::Elsewhere(path.clone(), *owner));
        }
        let holds_no_more = std::fs::read_dir(folder)
            .is_ok_and(|mut all| all.all(|it| it.is_ok_and(|it| made.contains(&it.path()))));
        let mut paths: Vec<_> = in_the_way.into_iter().map(|(path, _)| path).collect();
        if holds_no_more {
            // The database can be elsewhere than the storage.
            paths.retain(|path| !path.starts_with(folder));
            paths.insert(0, folder.to_path_buf());
            return Some(WayOut::Take(paths));
        }
        // Without its folder, the files alone are no use: SQLite writes beside them.
        Some(match path == folder {
            true => WayOut::Elsewhere(path, owner),
            false => WayOut::Take(paths),
        })
    }

    fn owner_of(path: &Path) -> anyhow::Result<Option<u32>> {
        match std::fs::metadata(path) {
            Ok(it) => Ok(Some(it.uid())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("look at {}", path.display())),
        }
    }

    /// The command that gives `paths` to `owner`, with what is in them.
    fn give(paths: &[PathBuf], owner: &str) -> String {
        // `chown -R` stops at a link.
        let real = |path: &PathBuf| path.canonicalize().unwrap_or_else(|_| path.clone());
        let mut words = vec!["sudo chown -R".to_string(), quoted(false, owner)];
        words.extend(
            paths
                .iter()
                .map(|path| quoted(false, &real(path).to_string_lossy())),
        );
        words.join(" ")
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

    /// `user` as `sudo` takes one.
    fn for_sudo(user: u32) -> String {
        name_of(user).unwrap_or_else(|| format!("#{user}"))
    }

    /// `user` as `chown` takes one: with the user's own group, if that is known.
    fn for_chown(user: u32) -> String {
        name_of(user).map_or_else(|| user.to_string(), |name| format!("{name}:"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_user_is_named_as_the_commands_take_one() {
            assert_eq!([for_sudo(ROOT), for_chown(ROOT)], ["root", "root:"]);
            // Nobody has this number.
            let nobody = u32::MAX - 7;
            assert_eq!(for_sudo(nobody), format!("#{nobody}"));
            assert_eq!(for_chown(nobody), nobody.to_string());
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

        #[test]
        fn the_command_that_gives_quotes_both() {
            let paths = ["/no such/a.db", "/no/b"].map(PathBuf::from);
            assert_eq!(
                give(&paths, "DOMAIN\\ann:"),
                "sudo chown -R 'DOMAIN\\ann:' '/no such/a.db' /no/b"
            );
        }

        /// The way out when `there` is in a folder, and the paths of `theirs`
        /// are of these users. The folder itself is the empty path.
        fn way(there: &[&str], theirs: &[(&str, u32)]) -> Option<WayOut> {
            let place = tempfile::tempdir().expect("a folder");
            let folder = place.path().join("site");
            std::fs::create_dir(&folder).expect("a folder");
            let at = |path: &str| match path {
                "" => folder.clone(),
                "elsewhere" => place.path().join(path),
                _ => folder.join(path),
            };
            for path in there {
                std::fs::write(at(path), "").expect("a file");
            }
            let made = ["a.db", "a.db.site.lock", "a.db-wal", "storage", "elsewhere"].map(at);
            let not_mine = |path: &Path| {
                let mut theirs = theirs.iter();
                theirs.find_map(|(it, owner)| (at(it) == path).then_some(*owner))
            };
            let from_place = |path: PathBuf| {
                let short = path.strip_prefix(&folder);
                let short = short.or_else(|_| path.strip_prefix(place.path()));
                short.expect("in the place").to_path_buf()
            };
            way_out(&made, not_mine).map(|way| match way {
                WayOut::StartAs(owner) => WayOut::StartAs(owner),
                WayOut::Take(paths) => WayOut::Take(paths.into_iter().map(from_place).collect()),
                WayOut::Elsewhere(path, owner) => WayOut::Elsewhere(from_place(path), owner),
            })
        }

        #[test]
        fn a_storage_folder_of_the_settings_is_not_the_sites_alone() {
            let folder = Path::new("/srv/site");
            let mut infra = InfraConfig::from_env(folder).expect("settings");
            let own = folder.join("data/storage");
            for (storage, is_made) in [(own, true), ("/srv".into(), false)] {
                infra.storage_root = storage.to_string_lossy().into_owned();
                let made = made_by_the_site(folder, &infra);
                assert_eq!(made.contains(&storage), is_made);
            }
        }

        #[test]
        fn a_folder_without_a_site_is_nobodys_site() {
            for owner in [ROOT, 999] {
                let elsewhere = Some(WayOut::Elsewhere("".into(), owner));
                assert_eq!(way(&["postgres"], &[("", owner)]), elsewhere);
                assert_eq!(way(&[], &[("", owner)]), elsewhere);
            }
            assert_eq!(way(&[], &[]), None);
        }

        #[test]
        fn a_site_of_another_user_is_started_by_that_one() {
            let theirs = [("", 999), ("a.db", 999)];
            assert_eq!(way(&["a.db"], &theirs), Some(WayOut::StartAs(999)));
        }

        #[test]
        fn root_gives_back_what_is_of_the_site_alone() {
            let take = |paths: &[&str]| {
                let paths = paths.iter().map(PathBuf::from).collect();
                Some(WayOut::Take(paths))
            };
            let site = ["a.db", "a.db.site.lock", "storage"];
            let of_root = [("", ROOT), ("a.db", ROOT), ("storage", ROOT)];
            assert_eq!(way(&site, &of_root), take(&[""]));
            let apart = [("", ROOT), ("a.db", ROOT), ("elsewhere", ROOT)];
            assert_eq!(way(&site, &apart), take(&["", "elsewhere"]));
            // Something else is there, and the folder is no problem.
            let and_more = ["a.db", "a.db.site.lock", "storage", "postgres"];
            assert_eq!(way(&and_more, &of_root[1..]), take(&["a.db", "storage"]));
            // The folder is one, and not the site's to give.
            let elsewhere = |owner| Some(WayOut::Elsewhere("".into(), owner));
            assert_eq!(way(&and_more, &of_root), elsewhere(ROOT));
            let of_two = [("", 999), ("a.db", ROOT)];
            assert_eq!(way(&site, &of_two), elsewhere(999));
        }
    }
}
