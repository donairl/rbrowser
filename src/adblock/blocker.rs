//! Filter decisions for web engines without a content filter of their own.

use super::Lists;
use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions},
    request::Request,
};
use serde_json::{Value, json};

pub struct Blocker {
    engine: Engine,
    allow: Vec<String>,
}

impl Blocker {
    pub fn new(lists: Lists, allow: Vec<String>) -> Self {
        let mut set = FilterSet::new(false);
        for list in lists {
            set.add_filter_list(list, ParseOptions::default());
        }
        Self { engine: Engine::new_with_filter_set(set), allow }
    }

    /// `page` is the top-level page making the request.
    pub fn should_block(&self, url: &str, page: &str, resource_type: &str) -> bool {
        !self.is_allowed(page)
            && Request::new(url, page, resource_type, "get")
                .is_ok_and(|r| self.engine.check_network_request(&r).should_block())
    }

    /// Script that hides ad elements on `page`, or None if there is nothing to hide.
    pub fn hide_script(&self, page: &str) -> Option<String> {
        if !page.starts_with("http") || self.is_allowed(page) {
            return None;
        }
        let found = self.engine.url_cosmetic_resources(page);
        Some(format!(
            "({HIDE_JS})({}, {});",
            json!(found.hide_selectors),
            !found.generichide
        ))
    }

    /// Answers the `cosmetic:` message `HIDE_JS` sends about the classes and ids in use.
    pub fn hide_more_script(&self, page: &str, message: &str) -> Option<String> {
        if self.is_allowed(page) {
            return None;
        }
        let names: Value = serde_json::from_str(message).ok()?;
        let list = |key: &str| -> Vec<&str> {
            names[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
        };
        let exceptions = self.engine.url_cosmetic_resources(page).exceptions;
        let selectors =
            self.engine.hidden_class_id_selectors(list("classes"), list("ids"), &exceptions);
        (!selectors.is_empty()).then(|| {
            format!("window.__focusBrowserHideAds && window.__focusBrowserHideAds({});", json!(selectors))
        })
    }

    fn is_allowed(&self, page: &str) -> bool {
        crate::url::is_blocked(page, &self.allow)
    }
}

impl std::fmt::Debug for Blocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Blocker")
    }
}

/// Generic rules are looked up by the classes and ids on the page, because there are too many
/// to apply all of them. A constructed stylesheet works regardless of the page's CSP.
const HIDE_JS: &str = r#"(selectors, generic) => {
  if (window.__focusBrowserHideAds) return;
  const sheet = new CSSStyleSheet();
  const hide = (list) => {
    for (const s of list) {
      // One rule each: an unsupported selector would void a shared rule.
      try { sheet.insertRule(s + '{display:none!important}', sheet.cssRules.length); } catch (e) {}
    }
  };
  Object.defineProperty(window, '__focusBrowserHideAds', { value: hide });
  hide(selectors);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  if (!generic) return;
  const seen = new Set();
  let timer = 0;
  const scan = () => {
    timer = 0;
    const classes = [], ids = [];
    const add = (name, prefix, out) => {
      if (name && !seen.has(prefix + name)) { seen.add(prefix + name); out.push(name); }
    };
    for (const el of document.querySelectorAll('[class], [id]')) {
      add(el.getAttribute('id'), '#', ids);
      for (const c of el.classList) add(c, '.', classes);
    }
    if (classes.length || ids.length) {
      window.ipc.postMessage('cosmetic:' + JSON.stringify({ classes, ids }));
    }
  };
  const schedule = () => { if (!timer) timer = setTimeout(scan, 100); };
  new MutationObserver(schedule).observe(document, {
    subtree: true, childList: true, attributes: true, attributeFilter: ['class', 'id'],
  });
  scan();
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_blocker() {
        let list = "[Adblock Plus 2.0]\n||ads.test^$third-party\n@@||ads.test/ok.js\n##.ad-box\nnews.test##.promo\n";
        let b = Blocker::new(vec![list.into()], vec!["good.test".into()]);
        let page = "https://www.news.test/";
        assert!(b.should_block("https://cdn.ads.test/a.js", page, "script"));
        assert!(!b.should_block("https://ads.test/ok.js", page, "script"));
        assert!(!b.should_block("https://cdn.test/a.js", page, "script"));
        assert!(!b.should_block("https://ads.test/a.js", "https://ads.test/", "script"));
        assert!(!b.should_block("https://ads.test/a.js", "https://www.good.test/", "script"));

        assert!(b.hide_script(page).unwrap().contains(".promo"));
        assert!(!b.hide_script("https://other.test/").unwrap().contains(".promo"));
        assert!(b.hide_script("https://good.test/").is_none());
        let message = r#"{"classes":["ad-box","x"],"ids":[]}"#;
        assert!(b.hide_more_script(page, message).unwrap().contains(".ad-box"));
        assert!(b.hide_more_script(page, r#"{"classes":["x"]}"#).is_none());
        assert!(b.hide_more_script(page, "junk").is_none());
    }
}
