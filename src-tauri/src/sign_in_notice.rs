//! MP-R1-WP09: a Windows notification with quick Allow / Deny actions for a
//! remote sign-in that waits for the owner (Gate L follow-up 3).
//!
//! Security contract (MP-ADR-018 T11, T13, T15):
//! - each notification is bound to exactly one pending request through a
//!   single-use ticket from [`OAuthCore::consent_notice`], which lives and
//!   dies with that request and its unlock epoch;
//! - the ticket stays in this process's memory, inside the action handler.
//!   The notification XML and its action arguments carry only the
//!   owner-given app name and the words `allow` / `deny`: no request id,
//!   client id, address, token or ticket;
//! - pressing a button goes through [`OAuthCore::resolve_consent_notice`]
//!   with the owner authority, which fails closed while locked, after an
//!   epoch change, after expiry or when the request was already decided;
//! - the notification is withdrawn when its request leaves the waiting list
//!   (decided in the app, expired, revoked) and when the gateway stops.
//!
//! The words come from the page's i18n catalogs (English and Indonesian),
//! pushed by the shell through [`set_sign_in_notice_text`]; only the app
//! name is filled in here. Until the page has sent them, nothing is shown.
use super::{begin_unlocked, AppState};
use mind_place_integration::oauth::{ConsentDecision, OAuthCore};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

/// The Windows application user model id the installer's shortcut carries
/// (the bundle identifier in `tauri.conf.json`).
pub(crate) const TOAST_APP_ID: &str = "com.kaisabiyyi.mindplace";
const APP_PLACEHOLDER: &str = "{app}";
const MAX_TEXT_CHARS: usize = 200;
const MAX_APP_NAME_CHARS: usize = 64;

/// Localized notification words. `title` must contain `{app}` once; the
/// other fields must contain no placeholder at all.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoticeText {
    title: String,
    body: String,
    allow: String,
    deny: String,
}

static NOTICE_TEXT: Mutex<Option<NoticeText>> = Mutex::new(None);

fn plain(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= MAX_TEXT_CHARS
        && !text.chars().any(char::is_control)
}

impl NoticeText {
    fn valid(&self) -> bool {
        [&self.title, &self.body, &self.allow, &self.deny]
            .iter()
            .all(|text| plain(text))
            && self.title.matches(APP_PLACEHOLDER).count() == 1
            && [&self.body, &self.allow, &self.deny]
                .iter()
                .all(|text| !text.contains('{') && !text.contains('}'))
    }
}

/// The shell sends the current language's words on start and after a
/// language change. Harmless data: it grants nothing.
#[tauri::command]
pub(super) fn set_sign_in_notice_text(text: NoticeText) -> Result<(), String> {
    if !text.valid() {
        return Err("MP_SIGN_IN_NOTICE:Invalid text".to_owned());
    }
    *NOTICE_TEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
    Ok(())
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// The owner-given name, trimmed and bounded. Nothing else of the request
/// reaches the notification (T15).
fn shown_app_name(app_name: &str) -> String {
    let name: String = app_name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_APP_NAME_CHARS)
        .collect();
    name.trim().to_owned()
}

/// Notification XML. Action arguments are the fixed words `allow` and
/// `deny`; the body click (`launch`) does nothing.
pub(crate) fn toast_xml(text: &NoticeText, app_name: &str) -> Option<String> {
    let name = shown_app_name(app_name);
    if !text.valid() || name.is_empty() {
        return None;
    }
    let title = text.title.replacen(APP_PLACEHOLDER, &name, 1);
    Some(format!(
        concat!(
            "<toast launch=\"open\" duration=\"long\">",
            "<visual><binding template=\"ToastGeneric\">",
            "<text>{title}</text><text>{body}</text>",
            "</binding></visual>",
            "<actions>",
            "<action content=\"{allow}\" arguments=\"allow\" activationType=\"foreground\"/>",
            "<action content=\"{deny}\" arguments=\"deny\" activationType=\"foreground\"/>",
            "</actions>",
            "</toast>"
        ),
        title = xml_escape(&title),
        body = xml_escape(&text.body),
        allow = xml_escape(&text.allow),
        deny = xml_escape(&text.deny),
    ))
}

fn decision_for(argument: &str) -> Option<ConsentDecision> {
    match argument {
        "allow" => Some(ConsentDecision::Allow),
        "deny" => Some(ConsentDecision::Deny),
        _ => None,
    }
}

/// Notifications shown for the current gateway session, by pending request.
/// Owned by the session's watch thread.
#[derive(Default)]
pub(crate) struct Notices {
    shown: HashMap<String, Option<platform::Shown>>,
}

impl Notices {
    /// One watch tick: announce new waiting sign-ins, withdraw finished ones.
    pub(crate) fn tick(&mut self, state: &AppState, core: &Arc<OAuthCore>) {
        let Ok(waiting) = core.pending_requests(&state.security) else {
            self.clear();
            return;
        };
        self.shown.retain(|id, shown| {
            let keep = waiting.iter().any(|view| &view.id == id);
            if !keep {
                if let Some(shown) = shown {
                    shown.hide();
                }
            }
            keep
        });
        let text = NOTICE_TEXT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(text) = text else {
            return;
        };
        for view in waiting {
            if self.shown.contains_key(&view.id) {
                continue;
            }
            // Recorded even when nothing could be shown, so a request gets at
            // most one ticket and one attempt.
            let shown = announce(state, core, &text, &view.id);
            self.shown.insert(view.id, shown);
        }
    }

    /// Withdraw every notification (gateway stopped, lock, exit).
    pub(crate) fn clear(&mut self) {
        for (_, shown) in self.shown.drain() {
            if let Some(shown) = shown {
                shown.hide();
            }
        }
    }
}

fn announce(
    state: &AppState,
    core: &Arc<OAuthCore>,
    text: &NoticeText,
    request_id: &str,
) -> Option<platform::Shown> {
    if !platform::SUPPORTED {
        return None;
    }
    let notice = core.consent_notice(&state.security, request_id).ok()?;
    let xml = toast_xml(text, &notice.app_name)?;
    let ticket: Mutex<Option<Zeroizing<String>>> = Mutex::new(Some(notice.ticket));
    let state = state.clone();
    let core = core.clone();
    platform::show(&xml, move |argument: &str| {
        let Some(decision) = decision_for(argument) else {
            return;
        };
        let Some(ticket) = ticket.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return;
        };
        let Ok(lease) = begin_unlocked(&state) else {
            return;
        };
        let (state, core) = (state.clone(), core.clone());
        tauri::async_runtime::spawn(async move {
            let _ = super::mcp_commands::with_owner_authority(
                &state,
                lease,
                move |authority, security| {
                    core.resolve_consent_notice(authority, security, &ticket, decision)
                        .map_err(|_| "MP_SIGN_IN_NOTICE:No longer waiting".to_owned())
                },
            )
            .await;
        });
    })
}

#[cfg(windows)]
mod platform {
    use windows::core::{IInspectable, Interface, HSTRING};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{
        ToastActivatedEventArgs, ToastNotification, ToastNotificationManager, ToastNotifier,
    };

    pub(super) const SUPPORTED: bool = true;

    pub(crate) struct Shown {
        notifier: ToastNotifier,
        toast: ToastNotification,
    }

    impl Shown {
        pub(super) fn hide(&self) {
            let _ = self.notifier.Hide(&self.toast);
        }
    }

    pub(super) fn show(xml: &str, on_action: impl Fn(&str) + Send + 'static) -> Option<Shown> {
        let doc = XmlDocument::new().ok()?;
        doc.LoadXml(&HSTRING::from(xml)).ok()?;
        let toast = ToastNotification::CreateToastNotification(&doc).ok()?;
        toast
            .Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
                move |_, args| {
                    if let Some(args) = args.as_ref() {
                        if let Ok(args) = args.cast::<ToastActivatedEventArgs>() {
                            if let Ok(argument) = args.Arguments() {
                                on_action(&argument.to_string_lossy());
                            }
                        }
                    }
                    Ok(())
                },
            ))
            .ok()?;
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
            super::TOAST_APP_ID,
        ))
        .ok()?;
        notifier.Show(&toast).ok()?;
        Some(Shown { notifier, toast })
    }
}

#[cfg(not(windows))]
mod platform {
    pub(super) const SUPPORTED: bool = false;

    pub(crate) struct Shown;

    impl Shown {
        pub(super) fn hide(&self) {}
    }

    pub(super) fn show(_xml: &str, _on_action: impl Fn(&str) + Send + 'static) -> Option<Shown> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> NoticeText {
        NoticeText {
            title: "{app} is waiting for you to allow it".into(),
            body: "It can read nothing until you allow it.".into(),
            allow: "Allow".into(),
            deny: "Deny".into(),
        }
    }

    #[test]
    fn toast_shows_only_the_app_name_and_fixed_action_words() {
        let xml = toast_xml(&en(), "Gemini <work> & \"home\"").unwrap();
        assert!(xml.contains("<text>Gemini &lt;work&gt; &amp; &quot;home&quot; is waiting"));
        assert!(xml.contains("arguments=\"allow\""));
        assert!(xml.contains("arguments=\"deny\""));
        assert!(!xml.contains("{app}"));
        assert!(!xml.contains("mpg_"));
        assert!(!xml.contains("://"));
        let id = NoticeText {
            title: "{app} menunggu izinmu".into(),
            body: "Aplikasi ini belum bisa membaca apa pun sampai kamu mengizinkannya.".into(),
            allow: "Izinkan".into(),
            deny: "Tolak".into(),
        };
        let xml = toast_xml(&id, "Claude").unwrap();
        assert!(xml.contains("<text>Claude menunggu izinmu</text>"));
        assert!(xml.contains("content=\"Izinkan\""));
    }

    #[test]
    fn invalid_text_or_name_shows_nothing() {
        let mut no_placeholder = en();
        no_placeholder.title = "Waiting".into();
        let mut extra_placeholder = en();
        extra_placeholder.body = "{app} again".into();
        let mut control = en();
        control.allow = "Al\nlow".into();
        let mut long = en();
        long.body = "x".repeat(MAX_TEXT_CHARS + 1);
        for text in [no_placeholder, extra_placeholder, control, long] {
            assert!(!text.valid());
            assert!(set_sign_in_notice_text(text.clone()).is_err());
            assert!(toast_xml(&text, "Claude").is_none());
        }
        assert!(toast_xml(&en(), "   ").is_none());
        let long_name = "n".repeat(500);
        let xml = toast_xml(&en(), &long_name).unwrap();
        assert!(xml.contains(&"n".repeat(MAX_APP_NAME_CHARS)));
        assert!(!xml.contains(&"n".repeat(MAX_APP_NAME_CHARS + 1)));
    }

    #[test]
    fn only_the_two_fixed_arguments_decide() {
        assert_eq!(decision_for("allow"), Some(ConsentDecision::Allow));
        assert_eq!(decision_for("deny"), Some(ConsentDecision::Deny));
        for other in ["open", "", "Allow", "allow ", "mpg_cn_v1_x"] {
            assert_eq!(decision_for(other), None);
        }
    }

    #[test]
    fn toast_app_id_matches_the_bundle_identifier() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["identifier"], TOAST_APP_ID);
    }
}
