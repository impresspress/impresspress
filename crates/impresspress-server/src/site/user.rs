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
    use crate::site::command::{beside, quoted, LOCK_FILE};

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
        let me = rustix::process::geteuid().as_raw();
        let command = |user| {
            as_user(
                &for_sudo(user, name_of(user)),
                &settings(names_here()),
                typed,
            )
        };
        if me != ROOT {
            let paths = not_mine(folder, infra, me);
            let Some((path, owner)) = paths.first() else {
                return Ok(None);
            };
            let owner = *owner;
            let i = for_sudo(me, name_of(me));
            if owner != ROOT {
                bail!(
                    "This site belongs to the user {}, and {i} cannot write there. Start it as \
                     that user: {}",
                    for_sudo(owner, name_of(owner)),
                    command(owner)
                );
            }
            bail!(
                "{} belongs to root, so {i} cannot use it. It is so when root started this site \
                 before. Give it to {i}: {}",
                path.display(),
                give_back(&paths, &folder.join("data"), &for_chown(me, name_of(me)))
            );
        }
        if infra.db_type != Backend::Sqlite {
            return Ok(None);
        }
        let database = Path::new(&infra.db_path);
        if let Some(owner) = owner_of(database)? {
            if owner != ROOT {
                bail!(
                    "This site belongs to the user {}, who could not open what root writes \
                     there. Start it as that user: {}",
                    for_sudo(owner, name_of(owner)),
                    command(owner)
                );
            }
            return Ok(None);
        }
        let above = database.ancestors().skip(1);
        let mut above = above.filter_map(|it| Some((it, owner_of(it).ok()??)));
        Ok(above
            .next()
            .filter(|(_, owner)| *owner != ROOT)
            .map(|(it, owner)| {
                format!(
                    "You started this as root, and the folder {} belongs to the user {user}. Is a \
                     service to run this site as {user}? Then stop it, and start it as that user: {}",
                    it.display(),
                    command(owner),
                    user = for_sudo(owner, name_of(owner)),
                )
            }))
    }

    /// What the site has made that the user `me` cannot write, because it is
    /// another user's, and whose each is.
    fn not_mine(folder: &Path, infra: &InfraConfig, me: u32) -> Vec<(PathBuf, u32)> {
        let data = folder.join("data");
        let mut paths = Vec::new();
        if infra.db_type == Backend::Sqlite {
            paths.push(PathBuf::from(&infra.db_path));
            paths.push(beside(&infra.db_path, LOCK_FILE));
            paths.push(sqlite_lock_path(&infra.db_path));
        }
        let storage = PathBuf::from(&infra.storage_root);
        if infra.storage_type == "local" && storage.starts_with(&data) {
            paths.push(storage);
        }
        if paths.iter().any(|path| path.starts_with(&data)) {
            paths.insert(0, data);
        }
        let not_mine = paths.into_iter().filter_map(|path| {
            let owner = owner_of(&path).ok()??;
            let is_refused = access(&path, Access::WRITE_OK) == Err(Errno::ACCESS);
            (owner != me && is_refused).then_some((path, owner))
        });
        not_mine.collect()
    }

    fn owner_of(path: &Path) -> anyhow::Result<Option<u32>> {
        match std::fs::metadata(path) {
            Ok(it) => Ok(Some(it.uid())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("look at {}", path.display())),
        }
    }

    /// The command that gives `paths` to `owner`: the whole of the site's `data`,
    /// and of any other place only those files, because more can be there.
    fn give_back(paths: &[(PathBuf, u32)], data: &Path, owner: &str) -> String {
        let shown = |path: &Path| quoted(false, &path.to_string_lossy());
        if paths.iter().any(|(path, _)| path.starts_with(data)) {
            // The folder that a link stands for, with what is in it.
            let data = data.canonicalize().unwrap_or_else(|_| data.into());
            return format!("sudo chown -R {owner} {}", shown(&data));
        }
        let paths: Vec<_> = paths.iter().map(|(path, _)| shown(path)).collect();
        format!("sudo chown {owner} {}", paths.join(" "))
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
    fn for_sudo(user: u32, name: Option<String>) -> String {
        name.unwrap_or_else(|| format!("#{user}"))
    }

    /// `user` as `chown` takes one: with the user's own group, if that is known.
    fn for_chown(user: u32, name: Option<String>) -> String {
        name.map_or_else(|| user.to_string(), |name| format!("{name}:"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_user_is_named_as_the_commands_take_one() {
            let site = || Some("site".to_string());
            assert_eq!(
                [for_sudo(998, site()), for_chown(998, site())],
                ["site", "site:"]
            );
            assert_eq!(
                [for_sudo(1234, None), for_chown(1234, None)],
                ["#1234", "1234"]
            );
            assert_eq!(name_of(ROOT).as_deref(), Some("root"));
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
        fn only_the_folder_of_the_site_is_given_back_whole() {
            let data = Path::new("/no such/data");
            let whole = "sudo chown -R site: '/no such/data'";
            for (paths, command) in [
                (&["/no such/data", "/no such/data/a.db"][..], whole),
                (&["/no such/data/a.db"], whole),
                (
                    &["/var/a.db", "/var/a.db.site.lock"],
                    "sudo chown site: /var/a.db /var/a.db.site.lock",
                ),
            ] {
                let paths: Vec<_> = paths.iter().map(|it| (it.into(), ROOT)).collect();
                assert_eq!(give_back(&paths, data, "site:"), command);
            }
        }
    }
}
