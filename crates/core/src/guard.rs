//! What this computer says about itself, and what may leave it. All of it is the owner's choice, kept in
//! ~/.ai-workbench/config.json on each computer:
//!
//!   {
//!     "name": "studio",                        the name other computers know this one by (default: its host name)
//!     "label": "Mac mini",                     what people see instead of the name (default: the name)
//!     "shared_projects": ["my-app", "notes"],  only conversations in folders whose name begins with one of these are
//!                                              shown on other computers; the rest is only counted (default: all shown)
//!     "hidden_words": ["acme corp"],           a folder or a title holding one of these is never shown; capitals,
//!                                              spaces, dots, dashes and underscores make no difference
//!     "hidden_exact_words": ["ACME"]           the same, but only as a word of its own written exactly like this
//!   }
//!
//! Without the file everything is shown: they are all the owner's own computers. A file that cannot be read as
//! such shows nothing, so that a slip of the hand never sends out what the file was there to keep in.
use serde_json::Value;
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Clone, Default, Debug)]
pub struct Rules {
    pub name: Option<String>,
    pub label: Option<String>,
    pub shared: Option<Vec<String>>, // None = every project
    pub hidden: Vec<String>,
    pub hidden_exact: Vec<String>,
    pub closed: bool, // the file is there but broken: nothing leaves
}

fn squeeze(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| !matches!(c, ' ' | '_' | '.' | '-')).collect()
}

impl Rules {
    pub fn parse(text: &str) -> Rules {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return Rules { closed: true, ..Default::default() } };
        if !v.is_object() {
            return Rules { closed: true, ..Default::default() };
        }
        let words = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>());
        let one = |k: &str| v[k].as_str().map(str::trim).filter(|s| !s.is_empty() && s.chars().count() <= 40).map(String::from);
        Rules {
            name: one("name"),
            label: one("label"),
            // a list that is there but is not a list of words shares nothing, it does not share everything
            shared: if v["shared_projects"].is_null() { None } else { Some(words("shared_projects").unwrap_or_default().iter().map(|s| s.trim_start_matches('/').to_lowercase()).collect()) },
            hidden: words("hidden_words").unwrap_or_default().iter().map(|s| squeeze(s)).filter(|s| !s.is_empty()).collect(),
            hidden_exact: words("hidden_exact_words").unwrap_or_default(),
            closed: false,
        }
    }

    fn blocked(&self, s: &str) -> bool {
        let squeezed = squeeze(s);
        self.hidden.iter().any(|w| squeezed.contains(w.as_str())) || s.split(|c: char| !c.is_alphanumeric()).any(|w| self.hidden_exact.iter().any(|h| h == w))
    }

    /// True when a conversation may be shown on another computer.
    pub fn visible(&self, cwd: &str, title: &str) -> bool {
        if self.closed || self.blocked(cwd) || self.blocked(title) {
            return false;
        }
        let Some(shared) = &self.shared else { return true };
        let p = cwd.replace('\\', "/").to_lowercase();
        // a whole folder name has to begin with the project's word: "notes-about-my-app" is not that project
        shared.iter().any(|k| p.split('/').any(|part| part.starts_with(k.as_str())))
    }
}

pub fn file() -> std::path::PathBuf {
    crate::home().join(".ai-workbench").join("config.json")
}

/// The rules of this computer. Read again only when the file changed, so a long-running program follows an edit.
pub fn rules() -> Rules {
    static KEPT: Mutex<Option<(Option<SystemTime>, Rules)>> = Mutex::new(None);
    let stamp = std::fs::metadata(file()).and_then(|m| m.modified()).ok();
    let mut kept = KEPT.lock().unwrap();
    if let Some((at, r)) = kept.as_ref() {
        if *at == stamp {
            return r.clone();
        }
    }
    let r = match std::fs::read_to_string(file()) {
        Ok(text) => Rules::parse(text.trim_start_matches('\u{feff}')),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Rules::default(),
        Err(_) => Rules { closed: true, ..Default::default() },
    };
    *kept = Some((stamp, r.clone()));
    r
}

pub fn visible(cwd: &str, title: &str) -> bool {
    rules().visible(cwd, title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shared_projects_leave_the_computer() {
        let r = Rules::parse(r#"{"shared_projects":["my-app","/site","_ci"],"hidden_words":["acme corp"],"hidden_exact_words":["ACME"]}"#);
        assert!(r.visible("/Users/a/Project/My-App_Personal/camera", "相機延遲"));
        assert!(r.visible("/Users/a/Project/Site", "首頁"));
        assert!(!r.visible("/Users/a/Project/Warehouse", "出貨報表"), "a folder nobody listed is not named");
        assert!(!r.visible("/Users/a", "隨便問問"), "the home folder is not a project");
        assert!(!r.visible("/Users/a/Project/Employer/notes-about-my-app", "x"), "the word in the middle of a folder name is not the project");
        assert!(r.visible("/Users/a/Project/_ci/ios", "x"));
        assert!(!r.visible("/Users/a/Project/my-app/camera", "ACME 看板"), "a hidden word in the title hides it");
        assert!(!r.visible("/Users/a/Project/my-app/ACME_tools", "x"));
        assert!(!r.visible("/Users/a/Project/my-app/x", "notes for Acme-Corp."), "capitals and dashes make no difference");
        assert!(r.visible("/Users/a/Project/my-app/acmeville", "acme"), "the exact word counts only written exactly so, on its own");
    }

    #[test]
    fn no_file_shows_all_and_a_broken_file_shows_nothing() {
        assert!(Rules::default().visible("/Users/a/anything", "x"));
        assert!(Rules::parse("{}").visible("/Users/a/anything", "x"));
        assert!(!Rules::parse("{ not json").visible("/Users/a/anything", "x"));
        assert!(!Rules::parse("[]").visible("/Users/a/anything", "x"));
        assert!(!Rules::parse(r#"{"shared_projects":"my-app"}"#).visible("/Users/a/my-app", "x"), "a list that is not a list shares nothing");
        assert_eq!(Rules::parse(r#"{"name":" studio ","label":"Mac mini"}"#).name.as_deref(), Some("studio"));
    }
}
