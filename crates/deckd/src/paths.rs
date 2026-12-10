//! Where things live on disk. Program files and user data are separate: an update replaces only the
//! program folder, never the data.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Paths {
    pub data: PathBuf,
    pub config: PathBuf,
    pub icons: PathBuf,
    pub plugins: PathBuf,
    pub iconpacks: PathBuf,
    /// installed own displays (.deckface), one folder each
    pub faces: PathBuf,
    pub wallpapers: PathBuf,
    pub logs: PathBuf,
    pub run: PathBuf,
    pub updates: PathBuf,
    pub downloads: PathBuf,
    /// what the UI keeps between starts (uistate.rs)
    pub ui: PathBuf,
}

impl Paths {
    /// `--data` argument, else `DECKSTUDIO_DATA`, else `%LOCALAPPDATA%\DeckStudio`.
    pub fn resolve(arg: Option<PathBuf>) -> Paths {
        let data = arg
            .or_else(|| std::env::var_os("DECKSTUDIO_DATA").map(PathBuf::from))
            .unwrap_or_else(|| local_appdata().join("DeckStudio"));
        Paths::at(data)
    }

    pub fn at(data: PathBuf) -> Paths {
        Paths {
            config: data.join("config.json"),
            icons: data.join("icons"),
            plugins: data.join("plugins"),
            iconpacks: data.join("iconpacks"),
            faces: data.join("faces"),
            wallpapers: data.join("wallpapers"),
            logs: data.join("logs"),
            run: data.join("run"),
            updates: data.join("updates"),
            downloads: data.join("downloads"),
            ui: data.join("ui"),
            data,
        }
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        for d in [
            &self.data,
            &self.icons,
            &self.plugins,
            &self.iconpacks,
            &self.faces,
            &self.wallpapers,
            &self.logs,
            &self.run,
        ] {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }

    pub fn runtime_file(&self) -> PathBuf {
        self.run.join("deckd.json")
    }
}

pub fn local_appdata() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn roaming_appdata() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// `%APPDATA%\Ulanzi\UlanziDeck`
pub fn ulanzi_appdata() -> PathBuf {
    roaming_appdata().join("Ulanzi").join("UlanziDeck")
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

/// `root/rel` if it stays inside root (no `..` escapes), else None.
pub fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = root.to_path_buf();
    for part in rel.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            p if p.contains(':') => return None,
            p => out.push(p),
        }
    }
    (out != root).then_some(out)
}

/// Copy a folder tree (used to take over data of the Python version).
pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<u64> {
    let mut n = 0;
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            n += copy_tree(&e.path(), &target)?;
        } else if !target.exists() {
            std::fs::copy(e.path(), &target)?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_blocks_escapes() {
        let r = Path::new("C:\\data");
        assert_eq!(inside(r, "a/b.png"), Some(PathBuf::from("C:\\data\\a\\b.png")));
        assert_eq!(inside(r, "../x"), None);
        assert_eq!(inside(r, "a/../../x"), None);
        assert_eq!(inside(r, "C:/Windows"), None);
        assert_eq!(inside(r, ""), None);
    }
}
