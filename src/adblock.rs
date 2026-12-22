//! Ad blocking with EasyList and ABPindo.
//!
//! A background thread keeps the lists in the cache directory up to date. Applying them is
//! up to the web engine: WebKitGTK compiles them into a native content filter (`linux.rs`),
//! while on WebView2 every request is checked by the `adblock` engine (`windows.rs`).

#[cfg(target_os = "linux")]
#[path = "adblock/linux.rs"]
pub mod platform;
#[cfg(windows)]
#[path = "adblock/windows.rs"]
pub mod platform;
#[cfg(any(windows, test))]
#[path = "adblock/blocker.rs"]
pub mod blocker;

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const LISTS: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    (
        "abpindo.txt",
        "https://raw.githubusercontent.com/ABPindo/indonesianadblockrules/master/subscriptions/abpindo.txt",
    ),
];
/// The update interval both lists ask for.
const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 60 * 60);
const MAX_LIST_BYTES: u64 = 20 * 1024 * 1024;

/// Text of the filter lists.
pub type Lists = Vec<String>;

/// `$XDG_CACHE_HOME/rbrowser/adblock`, `~/.cache/rbrowser/adblock`,
/// or `%LOCALAPPDATA%\rbrowser\adblock` on Windows.
pub fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .or_else(|| std::env::var_os("LOCALAPPDATA").filter(|_| cfg!(windows)))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".cache")))
        .map(|d| d.join("rbrowser").join("adblock"))
}

/// Calls `on_lists` with the cached lists right away (empty on the first run), then again
/// if an update changed them.
pub fn spawn(dir: PathBuf, on_lists: impl Fn(Lists) + Send + 'static) {
    std::thread::spawn(move || {
        let cached = read_lists(&dir);
        on_lists(cached.clone());
        for (name, url) in LISTS {
            let path = dir.join(name);
            if is_fresh(&path) {
                continue;
            }
            // The old copy stays in use; the next start tries again.
            if let Err(e) = download(url, &path) {
                eprintln!("Ad filter list {url} not updated: {e}");
            }
        }
        let updated = read_lists(&dir);
        if updated != cached {
            on_lists(updated);
        }
    });
}

fn read_lists(dir: &Path) -> Lists {
    LISTS
        .iter()
        .filter_map(|(name, _)| fs::read_to_string(dir.join(name)).ok())
        .collect()
}

fn is_fresh(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < MAX_AGE))
}

fn download(url: &str, path: &Path) -> Result<(), Box<dyn Error>> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(60)))
        .tls_config(tls)
        .build()
        .into();
    let text = agent
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_LIST_BYTES)
        .read_to_string()?;
    // A captive portal's login page must not replace the list.
    if !text.trim_start_matches('\u{feff}').starts_with("[Adblock") {
        return Err("not a filter list".into());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Renamed into place so another rbrowser never reads half a file.
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temp, text)?;
    fs::rename(&temp, path)?;
    Ok(())
}

/// Converts the lists to WebKit's content blocker JSON. Sites in `allow` are exempt.
#[cfg(target_os = "linux")]
fn webkit_rules(lists: &Lists, allow: &[String]) -> Option<String> {
    use adblock::lists::{FilterSet, ParseOptions};
    // Debug mode is required for the conversion.
    let mut set = FilterSet::new(true);
    for list in lists {
        set.add_filter_list(list.clone(), ParseOptions::default());
    }
    let (rules, _) = set.into_content_blocking().ok()?;
    let mut rules = serde_json::to_value(rules).ok()?;
    let domains: Vec<_> = allow.iter().filter(|d| d.is_ascii()).map(|d| format!("*{d}")).collect();
    if !domains.is_empty() {
        // Undoes every rule before it, so it must come last.
        rules.as_array_mut()?.push(serde_json::json!({
            "trigger": {"url-filter": ".*", "if-domain": domains},
            "action": {"type": "ignore-previous-rules"},
        }));
    }
    Some(rules.to_string())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn test_webkit_rules() {
        let lists = vec!["[Adblock Plus 2.0]\n! comment\n||ads.test^\n##.ad-box\n".to_string()];
        let rules = webkit_rules(&lists, &["good.test".into()]).unwrap();
        let rules: Vec<serde_json::Value> = serde_json::from_str(&rules).unwrap();
        let has = |kind: &str| rules.iter().any(|r| r["action"]["type"] == kind);
        assert!(has("block") && has("css-display-none"));
        let last = rules.last().unwrap();
        assert_eq!(last["action"]["type"], "ignore-previous-rules");
        assert_eq!(last["trigger"]["if-domain"][0], "*good.test");
    }
}
