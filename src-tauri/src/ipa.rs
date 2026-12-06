//! Helpers to inspect and modify an IPA before sideloading it:
//! change bundle id / app name, enable file sharing, remove PlugIns and
//! inject `.dylib` / `.framework` files (tweaks).

use std::{
    collections::HashSet,
    fs::File,
    io::{Cursor, Read, Seek, Write},
    path::{Path, PathBuf},
};

use plist::{Dictionary, Value};
use serde::{Deserialize, Serialize};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::error::AppError;

fn misc(msg: &str, e: impl std::fmt::Display) -> AppError {
    AppError::Misc(format!("{msg}: {e}"))
}

/// Options chosen in the UI. Everything is optional / off by default.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IpaOptions {
    pub bundle_id: Option<String>,
    pub app_name: Option<String>,
    /// Sets UIFileSharingEnabled + LSSupportsOpeningDocumentsInPlace.
    pub file_sharing: bool,
    /// Drops everything under `Payload/<App>.app/PlugIns/`.
    pub remove_plugins: bool,
    /// Paths on disk of `.dylib` files or `.framework` directories to inject.
    pub inject: Vec<String>,
}

impl IpaOptions {
    fn bundle_id(&self) -> Option<&str> {
        self.bundle_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    fn app_name(&self) -> Option<&str> {
        self.app_name.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    /// True if applying these options would change the IPA at all.
    pub fn is_noop_for(&self, info: &IpaInfo) -> bool {
        self.bundle_id().is_none_or(|id| id == info.bundle_id)
            && self.app_name().is_none_or(|n| n == info.name)
            && !self.file_sharing
            && !self.remove_plugins
            && self.inject.is_empty()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IpaInfo {
    pub bundle_id: String,
    pub name: String,
}

struct MainInfo {
    /// e.g. `Payload/Foo.app`
    app_dir: String,
    bundle_id: String,
    name: String,
    executable: Option<String>,
}

// ---------------------------------------------------------------- zip helpers

fn entry_name<R: Read + Seek>(archive: &mut ZipArchive<R>, i: usize) -> Result<String, AppError> {
    let entry = archive
        .by_index_raw(i)
        .map_err(|e| misc("Failed to read IPA", e))?;
    let name = entry
        .name()
        .map_err(|e| misc("Invalid file name in IPA", e))?
        .into_owned();
    Ok(name)
}

fn read_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    i: usize,
) -> Result<(Vec<u8>, Option<u32>), AppError> {
    let mut buf = Vec::new();
    let mut entry = archive
        .by_index(i)
        .map_err(|e| misc("Failed to read IPA", e))?;
    entry
        .read_to_end(&mut buf)
        .map_err(|e| misc("Failed to read file from IPA", e))?;
    Ok((buf, entry.unix_mode()))
}

/// `Payload/<Name>.app/Info.plist` (the main app, not a nested bundle).
fn is_main_info_plist(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    parts.len() == 3
        && parts[0] == "Payload"
        && parts[1].ends_with(".app")
        && parts[2] == "Info.plist"
}

/// Any Info.plist inside the app bundle (main app, extensions, watch apps).
fn is_any_info_plist(name: &str) -> bool {
    name.starts_with("Payload/") && name.ends_with("/Info.plist")
}

fn plist_dict(bytes: &[u8]) -> Option<Dictionary> {
    Value::from_reader(Cursor::new(bytes))
        .ok()?
        .into_dictionary()
}

fn read_main_info<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<MainInfo, AppError> {
    for i in 0..archive.len() {
        let name = entry_name(archive, i)?;
        if !is_main_info_plist(&name) {
            continue;
        }
        let (buf, _) = read_entry(archive, i)?;
        let dict = plist_dict(&buf)
            .ok_or_else(|| AppError::Misc("Invalid Info.plist in IPA".into()))?;
        let s = |k: &str| dict.get(k).and_then(Value::as_string).map(str::to_string);
        let bundle_id = s("CFBundleIdentifier")
            .ok_or_else(|| AppError::Misc("The IPA has no CFBundleIdentifier".into()))?;
        let app_dir = name.trim_end_matches("/Info.plist").to_string();
        let fallback = app_dir
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim_end_matches(".app")
            .to_string();
        return Ok(MainInfo {
            bundle_id,
            name: s("CFBundleDisplayName")
                .or_else(|| s("CFBundleName"))
                .unwrap_or(fallback),
            executable: s("CFBundleExecutable"),
            app_dir,
        });
    }
    Err(AppError::Misc(
        "Invalid IPA: Payload/<App>.app/Info.plist not found".into(),
    ))
}

pub fn read_info(path: &Path) -> Result<IpaInfo, AppError> {
    let file = File::open(path).map_err(|e| misc("Failed to open IPA", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| misc("Invalid IPA (not a zip)", e))?;
    let info = read_main_info(&mut archive)?;
    Ok(IpaInfo {
        bundle_id: info.bundle_id,
        name: info.name,
    })
}

// ----------------------------------------------------------------- validation

/// Valid reverse-DNS style identifier: letters, digits, `-` and `.`.
pub fn validate_bundle_id(id: &str) -> Result<(), AppError> {
    let ok = !id.is_empty()
        && id.len() <= 155
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    if ok {
        Ok(())
    } else {
        Err(AppError::Misc(format!(
            "Invalid bundle identifier \"{id}\": use only letters, digits, '-' and '.'"
        )))
    }
}

// ---------------------------------------------------------------- plist edits

/// Maps `old` -> `new`, and `old.suffix` -> `new.suffix` (extensions, watch apps).
fn remap(value: &str, old: &str, new: &str) -> Option<String> {
    if value == old {
        Some(new.to_string())
    } else {
        value
            .strip_prefix(old)
            .filter(|rest| rest.starts_with('.'))
            .map(|rest| format!("{new}{rest}"))
    }
}

/// Returns the rewritten plist bytes, or `None` if nothing needed to change.
fn rewrite_plist(bytes: &[u8], old_id: &str, opts: &IpaOptions, is_main: bool) -> Option<Vec<u8>> {
    let mut value = Value::from_reader(Cursor::new(bytes)).ok()?;
    let dict = value.as_dictionary_mut()?;
    let mut changed = false;

    if let Some(new_id) = opts.bundle_id() {
        for key in ["CFBundleIdentifier", "WKCompanionAppBundleIdentifier"] {
            if let Some(Value::String(s)) = dict.get_mut(key) {
                if let Some(mapped) = remap(s, old_id, new_id) {
                    *s = mapped;
                    changed = true;
                }
            }
        }
    }
    if is_main {
        if let Some(name) = opts.app_name() {
            dict.insert("CFBundleDisplayName".into(), Value::String(name.into()));
            dict.insert("CFBundleName".into(), Value::String(name.into()));
            changed = true;
        }
        if opts.file_sharing {
            dict.insert("UIFileSharingEnabled".into(), Value::Boolean(true));
            dict.insert(
                "LSSupportsOpeningDocumentsInPlace".into(),
                Value::Boolean(true),
            );
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    let mut out = Vec::new();
    plist::to_writer_binary(&mut out, &value).ok()?;
    Some(out)
}

// -------------------------------------------------------------- Mach-O inject

const MH_MAGIC_64: u32 = 0xfeed_facf;
const FAT_MAGIC: u32 = 0xcafe_babe;
const LC_SEGMENT_64: u32 = 0x19;
const LC_LOAD_DYLIB: u32 = 0x0c;
const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;

fn rd32(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}
fn rd32be(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()))
}

/// Adds an `LC_LOAD_DYLIB` command to a thin 64-bit little-endian Mach-O,
/// using the zero padding between the load commands and the first section.
fn inject_thin(m: &mut [u8], load_path: &str) -> Result<(), String> {
    if rd32(m, 0) != Some(MH_MAGIC_64) {
        return Err("Only 64-bit arm64/x86_64 binaries are supported".into());
    }
    let ncmds = rd32(m, 16).ok_or("Truncated Mach-O header")? as usize;
    let sizeofcmds = rd32(m, 20).ok_or("Truncated Mach-O header")? as usize;

    let mut off = 32usize;
    let mut first_content = m.len();
    for _ in 0..ncmds {
        let cmd = rd32(m, off).ok_or("Truncated load command")?;
        let size = rd32(m, off + 4).ok_or("Truncated load command")? as usize;
        if size < 8 || off + size > m.len() {
            return Err("Corrupt load command".into());
        }
        match cmd {
            LC_SEGMENT_64 => {
                let nsects = rd32(m, off + 64).ok_or("Truncated segment")? as usize;
                for s in 0..nsects {
                    let sect = off + 72 + s * 80;
                    let sect_size = m.get(sect + 40..sect + 48).ok_or("Truncated section")?;
                    let sect_size = u64::from_le_bytes(sect_size.try_into().unwrap());
                    let sect_off = rd32(m, sect + 48).ok_or("Truncated section")? as usize;
                    if sect_size > 0 && sect_off > 0 {
                        first_content = first_content.min(sect_off);
                    }
                }
            }
            LC_LOAD_DYLIB | LC_LOAD_WEAK_DYLIB | LC_REEXPORT_DYLIB => {
                let name_off = rd32(m, off + 8).ok_or("Truncated dylib command")? as usize;
                let raw = m.get(off + name_off..off + size).ok_or("Corrupt dylib name")?;
                let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                if &raw[..end] == load_path.as_bytes() {
                    return Ok(()); // already injected
                }
            }
            _ => {}
        }
        off += size;
    }

    let cmd_size = (24 + load_path.len() + 1).div_ceil(8) * 8;
    let end_of_cmds = 32 + sizeofcmds;
    if end_of_cmds + cmd_size > first_content {
        return Err("Not enough header space to add a load command".into());
    }
    let dst = m
        .get_mut(end_of_cmds..end_of_cmds + cmd_size)
        .ok_or("Truncated Mach-O")?;
    dst.fill(0);
    dst[0..4].copy_from_slice(&LC_LOAD_DYLIB.to_le_bytes());
    dst[4..8].copy_from_slice(&(cmd_size as u32).to_le_bytes());
    dst[8..12].copy_from_slice(&24u32.to_le_bytes()); // name offset
    dst[12..16].copy_from_slice(&2u32.to_le_bytes()); // timestamp
    dst[16..20].copy_from_slice(&0x0001_0000u32.to_le_bytes()); // current version
    dst[20..24].copy_from_slice(&0x0001_0000u32.to_le_bytes()); // compat version
    dst[24..24 + load_path.len()].copy_from_slice(load_path.as_bytes());

    m[16..20].copy_from_slice(&((ncmds + 1) as u32).to_le_bytes());
    m[20..24].copy_from_slice(&((sizeofcmds + cmd_size) as u32).to_le_bytes());
    Ok(())
}

/// Injects into a thin or fat (universal) Mach-O binary.
fn inject_load_dylib(data: &mut [u8], load_path: &str) -> Result<(), String> {
    if rd32be(data, 0) == Some(FAT_MAGIC) {
        let n = rd32be(data, 4).ok_or("Truncated fat header")? as usize;
        for i in 0..n {
            let a = 8 + i * 20;
            let offset = rd32be(data, a + 8).ok_or("Truncated fat header")? as usize;
            let size = rd32be(data, a + 12).ok_or("Truncated fat header")? as usize;
            let slice = data
                .get_mut(offset..offset + size)
                .ok_or("Corrupt fat architecture entry")?;
            inject_thin(slice, load_path)?;
        }
        Ok(())
    } else {
        inject_thin(data, load_path)
    }
}

// ------------------------------------------------------------------ injection

/// Files to add to the IPA, plus the load path to add to the main executable.
struct Injection {
    files: Vec<(String, Vec<u8>)>,
    load_path: String,
}

fn collect_files(dir: &Path, rel: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let rel = rel.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            collect_files(&path, &rel, out)?;
        } else {
            out.push((path, rel));
        }
    }
    Ok(())
}

fn load_injection(app_dir: &str, path: &str) -> Result<Injection, AppError> {
    let p = Path::new(path);
    let file_name = p
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| AppError::Misc(format!("Invalid path to inject: {path}")))?
        .to_string();

    if p.is_dir() {
        if !file_name.ends_with(".framework") {
            return Err(AppError::Misc(format!(
                "Only .framework folders can be injected: {file_name}"
            )));
        }
        let mut list = Vec::new();
        collect_files(p, Path::new(""), &mut list)
            .map_err(|e| misc("Failed to read framework", e))?;
        let mut files = Vec::new();
        for (abs, rel) in list {
            let bytes = std::fs::read(&abs).map_err(|e| misc("Failed to read framework", e))?;
            let rel = rel.to_string_lossy().replace('\\', "/");
            files.push((format!("{app_dir}/Frameworks/{file_name}/{rel}"), bytes));
        }
        let stem = file_name.trim_end_matches(".framework");
        let executable = std::fs::read(p.join("Info.plist"))
            .ok()
            .and_then(|b| plist_dict(&b))
            .and_then(|d| {
                d.get("CFBundleExecutable")
                    .and_then(Value::as_string)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| stem.to_string());
        Ok(Injection {
            files,
            load_path: format!("@executable_path/Frameworks/{file_name}/{executable}"),
        })
    } else if file_name.ends_with(".dylib") {
        let bytes = std::fs::read(p).map_err(|e| misc("Failed to read dylib", e))?;
        Ok(Injection {
            files: vec![(format!("{app_dir}/Frameworks/{file_name}"), bytes)],
            load_path: format!("@executable_path/Frameworks/{file_name}"),
        })
    } else {
        Err(AppError::Misc(format!(
            "Unsupported file to inject: {file_name} (use .dylib or .framework)"
        )))
    }
}

// ---------------------------------------------------------------- main entry

/// Writes a modified copy of `src` to `dst` according to `opts`.
pub fn process_ipa(src: &Path, dst: &Path, opts: &IpaOptions) -> Result<(), AppError> {
    if let Some(id) = opts.bundle_id() {
        validate_bundle_id(id)?;
    }
    if let Some(name) = opts.app_name() {
        if name.contains('/') || name.chars().any(char::is_control) {
            return Err(AppError::Misc("Invalid app name".into()));
        }
    }

    let file = File::open(src).map_err(|e| misc("Failed to open IPA", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| misc("Invalid IPA (not a zip)", e))?;
    let main = read_main_info(&mut archive)?;

    let injections = opts
        .inject
        .iter()
        .map(|p| load_injection(&main.app_dir, p))
        .collect::<Result<Vec<_>, _>>()?;
    let injected_paths: HashSet<&str> = injections
        .iter()
        .flat_map(|i| i.files.iter().map(|(p, _)| p.as_str()))
        .collect();
    let main_exec_path = main
        .executable
        .as_ref()
        .map(|e| format!("{}/{}", main.app_dir, e));
    if !injections.is_empty() && main_exec_path.is_none() {
        return Err(AppError::Misc("The IPA has no CFBundleExecutable".into()));
    }
    let plugins_prefix = format!("{}/PlugIns/", main.app_dir);

    let out = File::create(dst).map_err(|e| misc("Failed to create modified IPA", e))?;
    let mut writer = ZipWriter::new(out);
    let werr = |e: &dyn std::fmt::Display| misc("Failed to write modified IPA", e);
    let deflate = || SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    for i in 0..archive.len() {
        let name = entry_name(&mut archive, i)?;

        if opts.remove_plugins && name.starts_with(&plugins_prefix) {
            continue;
        }
        // An injected file replaces any existing one with the same path.
        if injected_paths.contains(name.as_str()) {
            continue;
        }

        let mut new_bytes: Option<(Vec<u8>, Option<u32>)> = None;
        if is_any_info_plist(&name) {
            let (buf, mode) = read_entry(&mut archive, i)?;
            if let Some(b) = rewrite_plist(&buf, &main.bundle_id, opts, is_main_info_plist(&name))
            {
                new_bytes = Some((b, mode));
            }
        } else if !injections.is_empty() && Some(&name) == main_exec_path.as_ref() {
            let (mut buf, mode) = read_entry(&mut archive, i)?;
            for inj in &injections {
                inject_load_dylib(&mut buf, &inj.load_path).map_err(|e| {
                    AppError::Misc(format!("Failed to inject {}: {e}", inj.load_path))
                })?;
            }
            new_bytes = Some((buf, mode));
        }

        match new_bytes {
            Some((bytes, mode)) => {
                let mut o = deflate();
                if let Some(mode) = mode {
                    o = o.unix_permissions(mode);
                }
                writer.start_file(name, o).map_err(|e| werr(&e))?;
                writer.write_all(&bytes).map_err(|e| werr(&e))?;
            }
            None => {
                let raw = archive
                    .by_index_raw(i)
                    .map_err(|e| misc("Failed to read IPA", e))?;
                writer.raw_copy_file(raw).map_err(|e| werr(&e))?;
            }
        }
    }

    for inj in &injections {
        for (path, bytes) in &inj.files {
            writer
                .start_file(path.clone(), deflate().unix_permissions(0o755))
                .map_err(|e| werr(&e))?;
            writer.write_all(bytes).map_err(|e| werr(&e))?;
        }
    }

    writer.finish().map_err(|e| werr(&e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plist_bytes(id: &str, extra: &[(&str, &str)]) -> Vec<u8> {
        let mut d = Dictionary::new();
        d.insert("CFBundleIdentifier".into(), Value::String(id.into()));
        for (k, v) in extra {
            d.insert((*k).into(), Value::String((*v).into()));
        }
        let mut out = Vec::new();
        plist::to_writer_xml(&mut out, &Value::Dictionary(d)).unwrap();
        out
    }

    /// Minimal thin arm64-style Mach-O: header + one LC_SEGMENT_64 with one
    /// section whose data starts at 4096.
    fn fake_macho() -> Vec<u8> {
        let mut m = vec![0u8; 8192];
        m[0..4].copy_from_slice(&MH_MAGIC_64.to_le_bytes());
        m[16..20].copy_from_slice(&1u32.to_le_bytes());
        m[20..24].copy_from_slice(&152u32.to_le_bytes());
        let c = 32;
        m[c..c + 4].copy_from_slice(&LC_SEGMENT_64.to_le_bytes());
        m[c + 4..c + 8].copy_from_slice(&152u32.to_le_bytes());
        m[c + 64..c + 68].copy_from_slice(&1u32.to_le_bytes());
        let s = c + 72;
        m[s + 40..s + 48].copy_from_slice(&16u64.to_le_bytes());
        m[s + 48..s + 52].copy_from_slice(&4096u32.to_le_bytes());
        m[4096..4112].fill(0xAA);
        m
    }

    #[test]
    fn macho_thin_injection() {
        let mut m = fake_macho();
        inject_load_dylib(&mut m, "@executable_path/Frameworks/x.dylib").unwrap();
        assert_eq!(rd32(&m, 16), Some(2));
        let cmd = 32 + 152;
        assert_eq!(rd32(&m, cmd), Some(LC_LOAD_DYLIB));
        let size = rd32(&m, cmd + 4).unwrap() as usize;
        assert_eq!(size % 8, 0);
        assert_eq!(rd32(&m, 20), Some(152 + size as u32));
        let path = b"@executable_path/Frameworks/x.dylib";
        assert_eq!(&m[cmd + 24..cmd + 24 + path.len()], path);
        assert!(m[4096..4112].iter().all(|&b| b == 0xAA)); // content untouched
        // idempotent
        let before = m.clone();
        inject_load_dylib(&mut m, "@executable_path/Frameworks/x.dylib").unwrap();
        assert_eq!(before, m);
        // a second, different dylib
        inject_load_dylib(&mut m, "@executable_path/Frameworks/y.dylib").unwrap();
        assert_eq!(rd32(&m, 16), Some(3));
    }

    #[test]
    fn macho_fat_and_no_space() {
        let thin = fake_macho();
        let mut fat = vec![0u8; 8 + 20];
        fat[0..4].copy_from_slice(&FAT_MAGIC.to_be_bytes());
        fat[4..8].copy_from_slice(&1u32.to_be_bytes());
        fat[16..20].copy_from_slice(&16384u32.to_be_bytes()); // offset
        fat[20..24].copy_from_slice(&(thin.len() as u32).to_be_bytes());
        fat.resize(16384, 0);
        fat.extend_from_slice(&thin);
        inject_load_dylib(&mut fat, "@rpath/a.dylib").unwrap();
        assert_eq!(rd32(&fat, 16384 + 16), Some(2));

        // no padding left
        let mut tight = fake_macho();
        let s = 32 + 72;
        tight[s + 48..s + 52].copy_from_slice(&(32u32 + 152 + 8).to_le_bytes());
        assert!(inject_load_dylib(&mut tight, "@rpath/a.dylib").is_err());
        // 32-bit / garbage
        assert!(inject_load_dylib(&mut vec![0u8; 64], "@rpath/a.dylib").is_err());
    }

    #[test]
    fn process_ipa_all_options() {
        let dir = std::env::temp_dir().join(format!("ipa-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("a.ipa"), dir.join("b.ipa"));
        let dylib = dir.join("tweak.dylib");
        std::fs::write(&dylib, b"dylib-bytes").unwrap();

        let mut w = ZipWriter::new(File::create(&src).unwrap());
        let o = SimpleFileOptions::default().unix_permissions(0o755);
        let entries: Vec<(&str, Vec<u8>)> = vec![
            (
                "Payload/App.app/Info.plist",
                plist_bytes("com.foo.app", &[("CFBundleExecutable", "App"), ("CFBundleName", "Old")]),
            ),
            ("Payload/App.app/App", fake_macho()),
            ("Payload/App.app/PlugIns/X.appex/Info.plist", plist_bytes("com.foo.app.ext", &[])),
            ("Payload/App.app/PlugIns/X.appex/X", b"x".to_vec()),
            (
                "Payload/App.app/Watch/W.app/Info.plist",
                plist_bytes("com.foo.app.watch", &[("WKCompanionAppBundleIdentifier", "com.foo.app")]),
            ),
            ("Payload/App.app/Frameworks/F.framework/Info.plist", plist_bytes("org.other.fw", &[])),
        ];
        for (n, b) in &entries {
            w.start_file(*n, o).unwrap();
            w.write_all(b).unwrap();
        }
        w.finish().unwrap();

        let info = read_info(&src).unwrap();
        assert_eq!((info.bundle_id.as_str(), info.name.as_str()), ("com.foo.app", "Old"));

        let opts = IpaOptions {
            bundle_id: Some("com.apple.mine".into()),
            app_name: Some("Nuevo".into()),
            file_sharing: true,
            remove_plugins: true,
            inject: vec![dylib.to_string_lossy().into()],
        };
        assert!(!opts.is_noop_for(&info));
        process_ipa(&src, &dst, &opts).unwrap();

        let new_info = read_info(&dst).unwrap();
        assert_eq!(new_info.bundle_id, "com.apple.mine");
        assert_eq!(new_info.name, "Nuevo");

        let mut a = ZipArchive::new(File::open(&dst).unwrap()).unwrap();
        let names: Vec<String> = (0..a.len()).map(|i| entry_name(&mut a, i).unwrap()).collect();
        assert!(!names.iter().any(|n| n.contains("/PlugIns/")));
        assert!(names.contains(&"Payload/App.app/Frameworks/tweak.dylib".to_string()));

        let mut get = |n: &str| {
            let mut b = Vec::new();
            a.by_name(n).unwrap().read_to_end(&mut b).unwrap();
            b
        };
        let main = plist_dict(&get("Payload/App.app/Info.plist")).unwrap();
        assert_eq!(main.get("UIFileSharingEnabled").and_then(Value::as_boolean), Some(true));
        let watch = plist_dict(&get("Payload/App.app/Watch/W.app/Info.plist")).unwrap();
        assert_eq!(watch.get("CFBundleIdentifier").unwrap().as_string(), Some("com.apple.mine.watch"));
        assert_eq!(watch.get("WKCompanionAppBundleIdentifier").unwrap().as_string(), Some("com.apple.mine"));
        let fw = plist_dict(&get("Payload/App.app/Frameworks/F.framework/Info.plist")).unwrap();
        assert_eq!(fw.get("CFBundleIdentifier").unwrap().as_string(), Some("org.other.fw"));
        assert_eq!(get("Payload/App.app/Frameworks/tweak.dylib"), b"dylib-bytes");
        let exe = get("Payload/App.app/App");
        assert_eq!(rd32(&exe, 16), Some(2)); // load command added
        assert!(process_ipa(&src, &dst, &IpaOptions { bundle_id: Some("bad id!".into()), ..Default::default() }).is_err());
    }
}
