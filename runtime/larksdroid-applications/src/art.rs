//! Icons for Larks to shape itself: the apps' uncut ones in `apps`, and each
//! installed icon pack's in `packs/<package>`. The `art.json` beside them
//! says what each picture is; Larks and Phone Settings read it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use larksdroid_contracts::applications::application_id;
use larksdroid_supervisor::control::AndroidApplication;
use serde::{Deserialize, Serialize};

use super::{
    ApplicationSource, CatalogError, create_directory, decode_base64, io_error, validate_icon,
    write_if_changed,
};

const FILE: &str = "art.json";
/// 32 of them fit the framework's pixel budget for a batch.
const SIZE: u32 = 176;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    /// An uncut square, to be shaped.
    Whole,
    /// An icon with its own outline.
    Plain,
    /// Nothing for this app here.
    None,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Icon {
    key: String,
    kind: Kind,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct Art {
    /// The icon pack's name, empty for the apps' own.
    name: String,
    icons: BTreeMap<String, Icon>,
}

/// Brings the folders up to date; how many pictures changed, and whether some
/// could not be drawn yet.
pub(super) fn reconcile(
    root: &Path,
    applications: &[AndroidApplication],
    source: &mut impl ApplicationSource,
) -> Result<(usize, bool), CatalogError> {
    let packs = source.icon_packs()?;
    let (mut updated, mut retry) = folder(&root.join("apps"), "", "", applications, None, source)?;
    let folders = root.join("packs");
    for pack in &packs {
        let (more, again) = folder(
            &folders.join(&pack.package),
            &pack.name,
            &pack.key,
            applications,
            Some(&pack.package),
            source,
        )?;
        updated += more;
        retry |= again;
    }
    for entry in fs::read_dir(&folders).into_iter().flatten().flatten() {
        let installed = packs
            .iter()
            .any(|pack| entry.file_name() == pack.package.as_str());
        if !installed && entry.path().join(FILE).is_file() {
            fs::remove_dir_all(entry.path())
                .map_err(|error| io_error("remove an icon pack's icons", error))?;
            updated += 1;
        }
    }
    Ok((updated, retry))
}

fn folder(
    path: &Path,
    name: &str,
    pack_key: &str,
    applications: &[AndroidApplication],
    pack: Option<&str>,
    source: &mut impl ApplicationSource,
) -> Result<(usize, bool), CatalogError> {
    create_directory(path)?;
    let old: Art = fs::read(path.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut art = Art {
        name: name.to_owned(),
        icons: BTreeMap::new(),
    };
    let user = source.user();
    let mut needed = Vec::new();
    for application in applications {
        let id = application_id(user, &application.component);
        // The part after the last colon is the shape: these have none.
        let own = application
            .icon_key
            .rsplit_once(':')
            .map_or(application.icon_key.as_str(), |(own, _)| own);
        let key = format!("{own}@{pack_key}");
        match old.icons.get(&id) {
            Some(icon)
                if icon.key == key
                    && (icon.kind == Kind::None || path.join(file(&id)).is_file()) =>
            {
                art.icons.insert(id, icon.clone());
            }
            _ => needed.push((id, key, application.component.clone())),
        }
    }
    let mut updated = 0;
    let mut retry = false;
    for batch in needed.chunks(32) {
        let components: Vec<String> = batch.iter().map(|(_, _, name)| name.clone()).collect();
        let mut drawn = source.icon_art(&components, SIZE, pack)?;
        for (id, key, component) in batch {
            let Some(answer) = drawn.remove(component) else {
                // As the launcher's own icons: the last one stays meanwhile.
                retry = true;
                if let Some(icon) = old.icons.get(id) {
                    art.icons.insert(id.clone(), icon.clone());
                }
                continue;
            };
            let (kind, picture) = match answer.split_at_checked(1) {
                Some(("w", picture)) => (Kind::Whole, picture),
                Some(("i", picture)) => (Kind::Plain, picture),
                None => (Kind::None, ""),
                _ => return Err(CatalogError::InvalidIcon("unknown icon art".into())),
            };
            if kind != Kind::None {
                let picture = decode_base64(picture)?;
                validate_icon(&picture)?;
                if write_if_changed(&path.join(file(id)), &picture)? {
                    updated += 1;
                }
            }
            let key = key.clone();
            art.icons.insert(id.clone(), Icon { key, kind });
        }
    }
    let live: BTreeSet<String> = art
        .icons
        .iter()
        .filter(|(_, icon)| icon.kind != Kind::None)
        .map(|(id, _)| file(id))
        .collect();
    // Last, so whoever sees it change finds the pictures it lists.
    let _ = write_if_changed(&path.join(FILE), &serde_json::to_vec(&art)?)?;
    for id in old.icons.keys() {
        let name = file(id);
        if !live.contains(&name) {
            let _ = fs::remove_file(path.join(name));
        }
    }
    Ok((updated, retry))
}

fn file(id: &str) -> String {
    format!("larksdroid-{id}.png")
}

#[cfg(test)]
mod tests {
    use super::*;
    use larksdroid_supervisor::control::IconPack;

    /// A one-pixel PNG.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    #[derive(Default)]
    struct Source {
        packs: Vec<IconPack>,
        asked: Vec<(Option<String>, usize)>,
        missing: bool,
    }

    impl ApplicationSource for Source {
        fn user(&self) -> u32 {
            0
        }
        fn applications(&mut self) -> Result<Vec<AndroidApplication>, CatalogError> {
            unreachable!()
        }
        fn icon(&mut self, _: &str, _: u32) -> Result<Vec<u8>, CatalogError> {
            unreachable!()
        }
        fn icon_packs(&mut self) -> Result<Vec<IconPack>, CatalogError> {
            Ok(self.packs.clone())
        }
        fn icon_art(
            &mut self,
            components: &[String],
            _: u32,
            pack: Option<&str>,
        ) -> Result<BTreeMap<String, String>, CatalogError> {
            self.asked.push((pack.map(str::to_owned), components.len()));
            Ok(components
                .iter()
                .filter(|_| !self.missing)
                .map(|component| {
                    let answer = match (component.contains("old"), pack) {
                        (false, _) => format!("w{PNG}"),
                        (true, Some(_)) => format!("i{PNG}"),
                        (true, None) => String::new(),
                    };
                    (component.clone(), answer)
                })
                .collect())
        }
    }

    fn app(name: &str, key: &str) -> AndroidApplication {
        AndroidApplication {
            name: name.into(),
            package: format!("org.{name}"),
            component: format!("org.{name}/.Main"),
            icon_key: key.into(),
        }
    }

    fn read(root: &Path, folder: &str) -> Art {
        serde_json::from_slice(&fs::read(root.join(folder).join(FILE)).unwrap()).unwrap()
    }

    fn pack(key: &str) -> IconPack {
        IconPack {
            name: "Lines".into(),
            package: "org.lines".into(),
            key: key.into(),
        }
    }

    #[test]
    fn apps_and_packs_are_drawn_once_and_follow_what_is_installed() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let mut source = Source {
            packs: vec![pack("1")],
            ..Source::default()
        };
        let mut apps = vec![app("new", "1:a:circle"), app("old", "1:b:circle")];
        assert_eq!(reconcile(root, &apps, &mut source).unwrap(), (3, false));
        let id = application_id(0, "org.old/.Main");
        assert_eq!(read(root, "apps").icons[&id].kind, Kind::None);
        assert!(!root.join("apps").join(file(&id)).exists());
        let lines = read(root, "packs/org.lines");
        assert_eq!(
            (lines.name.as_str(), lines.icons[&id].kind),
            ("Lines", Kind::Plain)
        );
        assert!(root.join("packs/org.lines").join(file(&id)).is_file());

        // Another shape draws none of them again; a new version of the pack
        // draws its own.
        source.asked.clear();
        apps[0].icon_key = "1:a:heart".into();
        assert_eq!(reconcile(root, &apps, &mut source).unwrap(), (0, false));
        assert!(source.asked.is_empty());
        source.packs = vec![pack("2")];
        reconcile(root, &apps, &mut source).unwrap();
        assert_eq!(source.asked, [(Some("org.lines".to_owned()), 2)]);

        // An app and a pack that are gone take their pictures with them.
        source.packs.clear();
        apps.remove(0);
        reconcile(root, &apps, &mut source).unwrap();
        assert!(!root.join("packs/org.lines").exists());
        assert_eq!(fs::read_dir(root.join("apps")).unwrap().count(), 1);
    }

    #[test]
    fn what_android_could_not_draw_keeps_its_last_picture_and_is_asked_again() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let mut source = Source::default();
        reconcile(root, &[app("new", "1:a:")], &mut source).unwrap();
        source.missing = true;
        let newer = [app("new", "2:a:")];
        assert_eq!(reconcile(root, &newer, &mut source).unwrap(), (0, true));
        let id = application_id(0, "org.new/.Main");
        assert_eq!(read(root, "apps").icons[&id].key, "1:a@");
        assert!(root.join("apps").join(file(&id)).is_file());
        source.missing = false;
        assert!(!reconcile(root, &newer, &mut source).unwrap().1);
        assert_eq!(read(root, "apps").icons[&id].key, "2:a@");
    }
}
