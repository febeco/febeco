//! Rebrands the product name in a Febeco-managed Chromium runtime.
//!
//! Window titles, menus and dialogs come from `<runtime>/locales/*.pak`. A
//! stock Chromium (Linux) or Chrome for Testing (Windows) build says
//! "Chromium" / "Chrome for Testing" there; Febeco rewrites those strings to
//! "Febeco Browser" once per runtime and records a marker so later launches
//! skip the work. Only runtimes Febeco provisioned (they carry
//! `RUNTIME_VERSION.txt`) are touched, never a system Chrome or Chromium.

use std::fs;
use std::io;
use std::path::Path;

pub const PRODUCT_NAME: &str = "Febeco Browser";
/// Bump when the replacement rules change so runtimes are rebranded again.
const BRAND_REVISION: &str = "febeco-brand-v2";
const MARKER_FILE: &str = ".febeco-branded";
const RUNTIME_VERSION_FILE: &str = "RUNTIME_VERSION.txt";
const PAK_VERSION: u32 = 5;

const SOURCE_NAMES: [&str; 3] = [
    "Google Chrome for Testing",
    "Chrome for Testing",
    "Chromium",
];

/// Korean particles after "Chromium" (final consonant) and their forms after
/// "Febeco Browser" (브라우저, final vowel).
const KO_PARTICLES: [(&str, &str); 6] = [
    ("으로", "로"),
    ("이나", "나"),
    ("을", "를"),
    ("은", "는"),
    ("과", "와"),
    ("이", "가"),
];

/// Rebrands the runtime that contains `chrome`. Returns the number of
/// rewritten strings, or `Ok(0)` when there was nothing to do.
pub fn brand_runtime(chrome: &Path) -> io::Result<usize> {
    let Some(dir) = chrome.parent() else {
        return Ok(0);
    };
    if !dir.join(RUNTIME_VERSION_FILE).is_file() {
        return Ok(0);
    }
    let marker = dir.join(MARKER_FILE);
    if fs::read_to_string(&marker).is_ok_and(|s| s.trim() == BRAND_REVISION) {
        return Ok(0);
    }
    let locales = dir.join("locales");
    let mut total = 0;
    if let Ok(entries) = fs::read_dir(&locales) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("pak") {
                continue;
            }
            let korean = path.file_stem().and_then(|s| s.to_str()) == Some("ko");
            let data = fs::read(&path)?;
            let (new, changed) = rebrand_pak(&data, korean)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            if changed > 0 {
                // Replace by rename so a running browser keeps its mapped copy.
                let tmp = path.with_extension("pak.febeco-tmp");
                fs::write(&tmp, &new)?;
                fs::rename(&tmp, &path)?;
                total += changed;
            }
        }
    }
    fs::write(&marker, BRAND_REVISION)?;
    Ok(total)
}

/// Rewrites every string resource of a v5 locale pak.
pub fn rebrand_pak(data: &[u8], korean: bool) -> Result<(Vec<u8>, usize), String> {
    let u16_at = |o: usize| -> Result<u16, String> {
        data.get(o..o + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or_else(|| "truncated pak".to_owned())
    };
    let u32_at = |o: usize| -> Result<u32, String> {
        data.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "truncated pak".to_owned())
    };
    let version = u32_at(0)?;
    if version != PAK_VERSION {
        return Err(format!("unsupported pak version {version}"));
    }
    let encoding = *data.get(4).ok_or("truncated pak")?;
    let count = u16_at(8)? as usize;
    let alias_count = u16_at(10)? as usize;
    let header = 12;
    let mut entries = Vec::with_capacity(count + 1);
    for i in 0..=count {
        let o = header + i * 6;
        entries.push((u16_at(o)?, u32_at(o + 2)? as usize));
    }
    let alias_start = header + (count + 1) * 6;
    let aliases = data
        .get(alias_start..alias_start + alias_count * 4)
        .ok_or("truncated pak aliases")?;

    let mut blobs = Vec::with_capacity(count);
    let mut changed = 0;
    for i in 0..count {
        let (id, start) = entries[i];
        let end = entries[i + 1].1;
        let blob = data.get(start..end).ok_or("bad pak offsets")?;
        let new = match std::str::from_utf8(blob) {
            Ok(text) if SOURCE_NAMES.iter().any(|n| text.contains(n)) => {
                let s = rebrand_text(text, korean);
                changed += 1;
                s.into_bytes()
            }
            _ => blob.to_vec(),
        };
        blobs.push((id, new));
    }

    let data_start = alias_start + aliases.len();
    let mut out = Vec::with_capacity(data.len() + changed * 8);
    out.extend_from_slice(&PAK_VERSION.to_le_bytes());
    out.extend_from_slice(&[encoding, 0, 0, 0]);
    out.extend_from_slice(&(count as u16).to_le_bytes());
    out.extend_from_slice(&(alias_count as u16).to_le_bytes());
    let mut offset = data_start;
    for (id, blob) in &blobs {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += blob.len();
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(aliases);
    for (_, blob) in &blobs {
        out.extend_from_slice(blob);
    }
    Ok((out, changed))
}

fn rebrand_text(text: &str, korean: bool) -> String {
    let mut s = text.to_owned();
    for name in SOURCE_NAMES {
        if !korean || name != "Chromium" {
            s = s.replace(name, PRODUCT_NAME);
            continue;
        }
        // Korean: also switch the particle that follows to its post-vowel form.
        let mut out = String::with_capacity(s.len() + 16);
        let mut rest = s.as_str();
        while let Some(pos) = rest.find(name) {
            out.push_str(&rest[..pos]);
            out.push_str(PRODUCT_NAME);
            rest = &rest[pos + name.len()..];
            for (from, to) in KO_PARTICLES {
                if let Some(after) = rest.strip_prefix(from) {
                    if particle_ends(after) {
                        out.push_str(to);
                        rest = after;
                    }
                    break;
                }
            }
        }
        out.push_str(rest);
        s = out;
    }
    s
}

/// A particle is a whole particle (not the start of a longer word such as
/// "이제") when what follows is not a Hangul syllable.
fn particle_ends(after: &str) -> bool {
    after
        .chars()
        .next()
        .is_none_or(|c| !('\u{AC00}'..='\u{D7A3}').contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pak(strings: &[&str]) -> Vec<u8> {
        let count = strings.len();
        let header = 12;
        let data_start = header + (count + 1) * 6;
        let mut out = Vec::new();
        out.extend_from_slice(&5u32.to_le_bytes());
        out.extend_from_slice(&[1, 0, 0, 0]);
        out.extend_from_slice(&(count as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        let mut off = data_start;
        for (i, s) in strings.iter().enumerate() {
            out.extend_from_slice(&(i as u16 + 100).to_le_bytes());
            out.extend_from_slice(&(off as u32).to_le_bytes());
            off += s.len();
        }
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(off as u32).to_le_bytes());
        for s in strings {
            out.extend_from_slice(s.as_bytes());
        }
        out
    }

    fn strings(data: &[u8]) -> Vec<String> {
        let count = u16::from_le_bytes([data[8], data[9]]) as usize;
        let at = |i: usize| {
            let o = 12 + i * 6 + 2;
            u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) as usize
        };
        (0..count)
            .map(|i| String::from_utf8(data[at(i)..at(i + 1)].to_vec()).unwrap())
            .collect()
    }

    #[test]
    fn rebrands_names_and_korean_particles() {
        let src = pak(&[
            "Chromium을 다시 시작하시겠습니까?",
            "Chromium이 최신 버전임",
            "Chromium 정보",
            "Chromium으로 열기",
            "Chromium이제",
            "unchanged",
            "Google Chrome for Testing",
        ]);
        let (out, changed) = rebrand_pak(&src, true).unwrap();
        assert_eq!(changed, 6);
        assert_eq!(
            strings(&out),
            vec![
                "Febeco Browser를 다시 시작하시겠습니까?",
                "Febeco Browser가 최신 버전임",
                "Febeco Browser 정보",
                "Febeco Browser로 열기",
                "Febeco Browser이제",
                "unchanged",
                "Febeco Browser",
            ]
        );
        let (en, _) = rebrand_pak(&pak(&["About Chromium"]), false).unwrap();
        assert_eq!(strings(&en), vec!["About Febeco Browser"]);
        // Idempotent: a branded pak has nothing left to change.
        assert_eq!(rebrand_pak(&out, true).unwrap().1, 0);
    }

    #[test]
    fn only_touches_febeco_managed_runtimes_once() {
        let tmp = std::env::temp_dir().join(format!("febeco-brand-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("locales")).unwrap();
        fs::write(tmp.join("locales/en-US.pak"), pak(&["About Chromium"])).unwrap();
        let chrome = tmp.join("chrome");
        assert_eq!(brand_runtime(&chrome).unwrap(), 0, "no RUNTIME_VERSION.txt");
        fs::write(tmp.join(RUNTIME_VERSION_FILE), "159").unwrap();
        assert_eq!(brand_runtime(&chrome).unwrap(), 1);
        assert_eq!(brand_runtime(&chrome).unwrap(), 0, "marker skips rework");
        let data = fs::read(tmp.join("locales/en-US.pak")).unwrap();
        assert_eq!(strings(&data), vec!["About Febeco Browser"]);
        fs::remove_dir_all(&tmp).unwrap();
    }
}
