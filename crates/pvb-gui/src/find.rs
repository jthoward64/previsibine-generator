// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The installs of the game that Steam knows: its own, and those of shortcuts to other programs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const GAME: &str = "377160";

#[derive(Clone, Debug, PartialEq)]
pub struct Install {
    pub name: String,
    pub data: String,
    /// Empty where the game has not written one.
    pub plugins: String,
}

/// Steam's own install first.
pub fn installs() -> Vec<Install> {
    let mut found = Vec::new();
    let mut seen = Vec::new();
    for root in roots() {
        // the usual places are often links to each other
        let Ok(real) = root.canonicalize() else { continue };
        if !seen.contains(&real) {
            seen.push(real);
            found.extend(of_steam(&root));
        }
    }
    found
}

#[cfg(windows)]
fn roots() -> Vec<PathBuf> {
    let steam = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(r"Software\Valve\Steam");
    steam.and_then(|k| k.get_value::<String, _>("SteamPath")).map(PathBuf::from).into_iter().collect()
}

#[cfg(not(windows))]
fn roots() -> Vec<PathBuf> {
    let Some(home) = std::env::home_dir() else { return Vec::new() };
    [".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam", "snap/steam/common/.local/share/Steam"]
        .map(|p| home.join(p))
        .into()
}

fn of_steam(root: &Path) -> Vec<Install> {
    let mut libraries = vec![root.to_owned()];
    let listed = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
    libraries.extend(values(&listed, "path").map(PathBuf::from));
    let mut found: Vec<Install> = Vec::new();
    let mut add = |name: &str, folder: &Path, plugins: Option<PathBuf>| {
        let Some(data) = data(folder) else { return };
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        let i = Install { name: name.to_owned(), data: text(data), plugins: plugins.map(text).unwrap_or_default() };
        if !found.iter().any(|f| f.data == i.data && f.plugins == i.plugins) {
            found.push(i);
        }
    };
    for l in &libraries {
        let manifest = std::fs::read_to_string(l.join(format!("steamapps/appmanifest_{GAME}.acf"))).unwrap_or_default();
        for folder in values(&manifest, "installdir") {
            add("Fallout 4", &l.join("steamapps/common").join(folder), plugins(&l.join("steamapps/compatdata").join(GAME)));
        }
    }
    let users = std::fs::read_dir(root.join("userdata")).into_iter().flatten().flatten();
    for s in users.filter_map(|u| std::fs::read(u.path().join("config/shortcuts.vdf")).ok()).flat_map(|b| shortcuts(&b)) {
        let own = prefix(&s.options).or_else(|| libraries.iter().map(|l| l.join("steamapps/compatdata").join(s.id.to_string())).find(|p| p.is_dir()));
        let exe = Path::new(s.exe.trim_matches('"')).parent().map(Path::to_owned);
        for folder in exe.into_iter().chain([PathBuf::from(s.start.trim_matches('"'))]) {
            add(&s.name, &folder, own.as_deref().and_then(plugins));
        }
    }
    found
}

/// The entry of `folder` of this name in any case.
fn entry(folder: &Path, name: &str) -> Option<PathBuf> {
    let exact = folder.join(name);
    if exact.exists() {
        return Some(exact);
    }
    std::fs::read_dir(folder).ok()?.flatten().find(|e| e.file_name().eq_ignore_ascii_case(name)).map(|e| e.path())
}

/// The data folder of an install in `folder`.
fn data(folder: &Path) -> Option<PathBuf> {
    entry(folder, "Data").filter(|d| entry(d, "Fallout4.esm").is_some())
}

/// The load order the game keeps in a prefix, or in the user's own folder where it needs none.
fn plugins(prefix: &Path) -> Option<PathBuf> {
    let local = if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
    } else {
        // Proton's folder holds the prefix, Wine's is it
        let c = [prefix.join("pfx/drive_c"), prefix.join("drive_c")].into_iter().find(|c| c.is_dir())?;
        let users = std::fs::read_dir(c.join("users")).ok()?.flatten().map(|u| u.path().join("AppData/Local"));
        users.into_iter().find(|l| l.join("Fallout4").is_dir())?
    };
    entry(&local.join("Fallout4"), "plugins.txt")
}

/// The prefix that launch options name.
fn prefix(options: &str) -> Option<PathBuf> {
    let words = words(options);
    ["STEAM_COMPAT_DATA_PATH=", "WINEPREFIX="].iter().find_map(|v| words.iter().find_map(|w| w.strip_prefix(v))).map(PathBuf::from)
}

/// The words of a command line as a shell parts them.
fn words(line: &str) -> Vec<String> {
    let (mut all, mut word, mut quote) = (Vec::new(), None::<String>, None);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', None | Some('"')) => word.get_or_insert_default().extend(chars.next()),
            (c, Some(q)) if c == q => quote = None,
            ('"' | '\'', None) => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (c, None) if c.is_whitespace() => all.extend(word.take()),
            (c, _) => word.get_or_insert_default().push(c),
        }
    }
    all.extend(word);
    all
}

/// The values of a key in Steam's text files, which have one to a line.
fn values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    text.lines().filter_map(move |l| match &words(l)[..] {
        [k, v] if k.eq_ignore_ascii_case(key) => Some(v.clone()),
        _ => None,
    })
}

#[derive(Debug, Default, PartialEq)]
struct Shortcut {
    id: u32,
    name: String,
    exe: String,
    start: String,
    options: String,
}

/// Those of a `shortcuts.vdf`, none if it is not one.
fn shortcuts(bytes: &[u8]) -> Vec<Shortcut> {
    let mut rest = bytes;
    let Some(Value::Map(mut top)) = map(&mut rest, 0) else { return Vec::new() };
    let Some(Value::Map(all)) = top.remove("shortcuts") else { return Vec::new() };
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|(k, _)| k.parse::<u32>().unwrap_or(u32::MAX));
    all.into_iter()
        .filter_map(|(_, v)| {
            let Value::Map(mut m) = v else { return None };
            let id = if let Some(Value::Number(n)) = m.get("appid") { *n } else { 0 };
            let mut text = |k: &str| if let Some(Value::Text(t)) = m.remove(k) { t } else { String::new() };
            Some(Shortcut { id, name: text("appname"), exe: text("exe"), start: text("startdir"), options: text("launchoptions") })
        })
        .collect()
}

enum Value {
    Map(HashMap<String, Value>),
    Text(String),
    Number(u32),
}

/// A map of Steam's binary files up to its end, keys in lower case.
fn map(from: &mut &[u8], depth: usize) -> Option<Value> {
    let text = |from: &mut &[u8]| {
        let (t, rest) = from.split_at(from.iter().position(|b| *b == 0)?);
        *from = &rest[1..];
        Some(String::from_utf8_lossy(t).into_owned())
    };
    let mut m = HashMap::new();
    loop {
        let kind = *from.split_off_first()?;
        if kind == 8 {
            return Some(Value::Map(m));
        }
        let key = text(from)?.to_lowercase();
        let value = match kind {
            0 if depth < 8 => map(from, depth + 1)?,
            1 => Value::Text(text(from)?),
            2 => Value::Number(u32::from_le_bytes(*from.split_off(..4)?.first_chunk()?)),
            _ => return None,
        };
        m.insert(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortcut(n: u32, id: u32, name: &str, exe: &str, start: &str, options: &str) -> Vec<u8> {
        let mut b = format!("\0{n}\0\u{2}appid\0").into_bytes();
        b.extend(id.to_le_bytes());
        b.extend(format!("\u{1}AppName\0{name}\0\u{1}Exe\0{exe}\0\u{1}StartDir\0{start}\0\u{1}LaunchOptions\0{options}\0\0tags\0\u{8}\u{8}").bytes());
        b
    }

    fn file(shortcuts: &[Vec<u8>]) -> Vec<u8> {
        [&b"\0shortcuts\0"[..], &shortcuts.concat(), b"\x08\x08"].concat()
    }

    #[test]
    fn words_are_parted_as_a_shell_does() {
        assert_eq!(words(r#"A=1 B="x y" C=/a\ b 'd "e' %command%"#), ["A=1", "B=x y", "C=/a b", "d \"e", "%command%"]);
        assert_eq!(prefix(r#"STEAM_COMPAT_DATA_PATH="/my games/f4" %command%"#), Some("/my games/f4".into()));
        assert_eq!(prefix("PROTON_WAYLAND=1 %command%"), None);
        assert_eq!(values("\t\t\"path\"\t\t\"D:\\\\Steam Library\"\n\"apps\"\n", "path").collect::<Vec<_>>(), [r"D:\Steam Library"]);
    }

    #[test]
    fn a_cut_file_has_no_shortcuts() {
        let whole = file(&[shortcut(0, 3258122305, "F4", "\"/g/f.exe\"", "/g/", "")]);
        assert_eq!(shortcuts(&whole).len(), 1);
        assert_eq!(shortcuts(&whole)[0].id, 3258122305);
        for n in 0..whole.len() {
            assert!(shortcuts(&whole[..n]).is_empty());
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn installs_are_those_with_the_game_in_them() {
        let root = std::env::temp_dir().join(format!("pvb-find-{}", std::process::id()));
        let at = |p: &str| root.join(p).to_string_lossy().into_owned();
        let put = |p: &str, b: &[u8]| {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b).unwrap();
        };
        let local = "drive_c/users/steamuser/AppData/Local/Fallout4";
        put("lib/steamapps/appmanifest_377160.acf", b"\"AppState\"\n{\n\t\"installdir\"\t\t\"Fallout 4\"\n}\n");
        put("steam/steamapps/libraryfolders.vdf", format!("\"path\"\t\"{}\"\n\"path\"\t\"{}\"\n", at("steam"), at("lib")).as_bytes());
        put("lib/steamapps/common/Fallout 4/Data/Fallout4.esm", b"");
        put(&format!("lib/steamapps/compatdata/377160/pfx/{local}/Plugins.txt"), b"");
        put("copy/data/fallout4.esm", b"");
        put(&format!("steam/steamapps/compatdata/7/pfx/{local}/plugins.txt"), b"");
        put(&format!("other/{local}/plugins.txt"), b"");
        put("tool/tool.exe", b"");
        let exe = format!("\"{}\"", at("copy/f4se_loader.exe"));
        let other = format!("WINEPREFIX=\"{}\" %command%", at("other"));
        put("steam/userdata/1/config/shortcuts.vdf", &file(&[
            shortcut(0, 6, "Tool", &at("tool/tool.exe"), &at("tool"), ""),
            shortcut(1, 7, "Copy", &exe, &at("copy"), ""),
            shortcut(2, 8, "Copy, other mods", &exe, &at("copy"), &other),
            shortcut(3, 9, "Never run", &exe, &at("copy"), ""),
        ]));
        let found = of_steam(&root.join("steam"));
        std::fs::remove_dir_all(&root).unwrap();
        let want = |name: &str, data: &str, plugins: &str| Install {
            name: name.into(),
            data: at(data),
            plugins: if plugins.is_empty() { String::new() } else { at(plugins) },
        };
        assert_eq!(found, [
            want("Fallout 4", "lib/steamapps/common/Fallout 4/Data", &format!("lib/steamapps/compatdata/377160/pfx/{local}/Plugins.txt")),
            want("Copy", "copy/data", &format!("steam/steamapps/compatdata/7/pfx/{local}/plugins.txt")),
            want("Copy, other mods", "copy/data", &format!("other/{local}/plugins.txt")),
            want("Never run", "copy/data", ""),
        ]);
    }
}
