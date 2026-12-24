//! Content blocker compilation: compiles the bundled JSON rule list and the
//! per-site exception list with WebKit, then hands the compiled lists to the
//! app which attaches/detaches them on the shared user content controller.

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_foundation::NSError;
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore};

use crate::config::{
    BLOCKER_EXCEPTIONS_IDENTIFIER, BLOCKER_IDENTIFIER, BLOCKER_RULES, ENABLE_BLOCKER,
};
use crate::util::nsstr;

/// True unless the compile-time switch is off or the runtime diagnostic
/// override `RUSTI_NO_BLOCKER=1` (or any non-zero value) is set.
pub fn blocker_enabled() -> bool {
    if !ENABLE_BLOCKER {
        return false;
    }
    match std::env::var("RUSTI_NO_BLOCKER") {
        Ok(value) => {
            let value = value.trim().to_ascii_lowercase();
            value.is_empty() || value == "0" || value == "false"
        }
        Err(_) => true,
    }
}

fn compile(
    mtm: MainThreadMarker,
    identifier: &str,
    rules: &str,
    on_result: impl Fn(*mut WKContentRuleList, *mut NSError) + 'static,
) {
    let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(mtm) }) else {
        return;
    };
    let identifier = nsstr(identifier);
    let encoded = nsstr(rules);
    let handler: RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)> =
        RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
            on_result(list, error);
        });

    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(&identifier),
            Some(&encoded),
            Some(&*handler),
        );
    }
}

/// Compile the bundled rule list and report it through `app::on_blocker_compiled`.
/// Called once at launch (even when the runtime toggle starts off, so enabling
/// it later is instant).
pub fn install(mtm: MainThreadMarker) {
    if !ENABLE_BLOCKER || !blocker_enabled() {
        crate::util::debug_log("content blocker compilation disabled (RUSTI_NO_BLOCKER)");
        crate::app::on_blocker_compiled(std::ptr::null_mut());
        return;
    }
    compile(mtm, BLOCKER_IDENTIFIER, BLOCKER_RULES, |list, error| {
        if !error.is_null() {
            let message = unsafe { &*error }.localizedDescription().to_string();
            eprintln!("[blocker] rule list compilation failed: {message}");
            crate::app::on_blocker_compiled(std::ptr::null_mut());
            return;
        }
        crate::app::on_blocker_compiled(list);
    });
}

/// JSON for the `ignore-previous-rules` exception list. Each host receives two
/// domain filters: the bare host and `*host` (WebKit treats a leading `*` as
/// matching subdomains too). Hosts are normalized by `settings`.
pub fn exceptions_json(hosts: &[String]) -> String {
    let mut out = String::from("[");
    for (i, host) in hosts.iter().enumerate() {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() {
            continue;
        }
        if !out.ends_with('[') {
            out.push(',');
        }
        let escaped = host.replace('\\', "\\\\").replace('"', "\\\"");
        out.push_str(&format!(
            r#"{{"trigger":{{"url-filter":".*","if-domain":["{escaped}","*{escaped}"]}},"action":{{"type":"ignore-previous-rules"}}}}"#
        ));
        let _ = i;
    }
    out.push(']');
    out
}

/// Compile the per-site exception list and report through
/// `app::on_blocker_exceptions_compiled`. An empty list clears exceptions
/// synchronously.
pub fn compile_exceptions(mtm: MainThreadMarker, hosts: &[String]) {
    let hosts: Vec<String> = hosts
        .iter()
        .map(|h| crate::settings::normalize_host(h))
        .filter(|h| !h.is_empty())
        .collect();
    if hosts.is_empty() {
        crate::app::on_blocker_exceptions_compiled(std::ptr::null_mut());
        return;
    }
    let json = exceptions_json(&hosts);
    compile(mtm, BLOCKER_EXCEPTIONS_IDENTIFIER, &json, |list, error| {
        if !error.is_null() {
            let message = unsafe { &*error }.localizedDescription().to_string();
            eprintln!("[blocker] exception list compilation failed: {message}");
            crate::app::on_blocker_exceptions_compiled(std::ptr::null_mut());
            return;
        }
        crate::app::on_blocker_exceptions_compiled(list);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exceptions_json_has_ignore_rule_for_each_host() {
        let json = exceptions_json(&["example.com".to_string(), "foo.test".to_string()]);
        assert_eq!(
            json,
            r#"[{"trigger":{"url-filter":".*","if-domain":["example.com","*example.com"]},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":".*","if-domain":["foo.test","*foo.test"]},"action":{"type":"ignore-previous-rules"}}]"#
        );
        assert_eq!(exceptions_json(&[]), "[]");
    }
}
