use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use tao::{
    event::{Event, StartCause},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::run_return::EventLoopExtRunReturn,
    window::WindowBuilder,
};
use wry::{PageLoadEvent, WebView, WebViewBuilder};

enum Message {
    Evaluate(
        reqwest::Url,
        String,
        mpsc::Sender<Result<serde_json::Value, String>>,
    ),
    Loaded(u64, String),
    Result(u64, String),
    Finished(Result<(), String>),
}

pub struct Browser(EventLoopProxy<Message>);

fn trusted_navigation(input: &str) -> bool {
    reqwest::Url::parse(input).is_ok_and(|url| {
        url.scheme() == "https"
            && matches!(url.host_str(), Some("tablist.net" | "www.tablist.net"))
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

fn allowed_navigation(input: &str) -> bool {
    if trusted_navigation(input) || input == "about:blank" {
        return true;
    }
    reqwest::Url::parse(input).is_ok_and(|url| {
        url.scheme() == "https"
            && matches!(url.host_str(), Some("www.google.com" | "www.recaptcha.net"))
            && url.path().starts_with("/recaptcha/")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

impl crate::tablist::Browser for Browser {
    fn evaluate(&self, url: reqwest::Url, script: String) -> Result<serde_json::Value, String> {
        if !trusted_navigation(url.as_str()) {
            return Err("Tablist page has an untrusted origin".into());
        }
        let (send, receive) = mpsc::channel();
        self.0
            .send_event(Message::Evaluate(url, script, send))
            .map_err(|_| "Tablist webview stopped".to_string())?;
        receive
            .recv_timeout(Duration::from_secs(80))
            .map_err(|_| "Timed out waiting for Tablist webview".to_string())?
    }
}

fn guarded_action(action: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(action))
        .unwrap_or_else(|_| Err("Tablist helper encountered an internal error".into()))
}

struct Pending {
    id: u64,
    script: String,
    reply: mpsc::Sender<Result<serde_json::Value, String>>,
    deadline: Instant,
    next_poll: Option<Instant>,
    polling: bool,
}

pub fn run(
    action: impl FnOnce(Browser) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let mut event_loop = EventLoopBuilder::<Message>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }
    let window = WindowBuilder::new()
        .with_visible(false)
        .with_title("Tablist")
        .build(&event_loop)
        .map_err(|error| error.to_string())?;
    let proxy = event_loop.create_proxy();
    let worker_proxy = proxy.clone();
    std::thread::spawn(move || {
        let result = guarded_action(|| action(Browser(worker_proxy.clone())));
        let _ = worker_proxy.send_event(Message::Finished(result));
    });
    let mut outcome = Err("Tablist webview stopped".to_string());
    let mut webview: Option<WebView> = None;
    let mut pending: Option<Pending> = None;
    let mut sequence = 0u64;
    event_loop.run_return(|event, _, control| {
        *control = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(100));
        match event {
            Event::UserEvent(Message::Evaluate(url, script, reply)) => {
                if pending.is_some() {
                    let _ = reply.send(Err("Tablist webview is busy".into()));
                    return;
                }
                sequence += 1;
                let id = sequence;
                let loaded_proxy = proxy.clone();
                let builder = WebViewBuilder::new()
                    .with_url(url.as_str())
                    .with_visible(false)
                    .with_navigation_handler(|url| allowed_navigation(&url))
                    .with_on_page_load_handler(move |event, url| {
                        if matches!(event, PageLoadEvent::Finished) {
                            let _ = loaded_proxy.send_event(Message::Loaded(id, url));
                        }
                    });
                match builder.build(&window) {
                    Ok(view) => {
                        webview = Some(view);
                        pending = Some(Pending {
                            id,
                            script,
                            reply,
                            deadline: Instant::now() + Duration::from_secs(30),
                            next_poll: None,
                            polling: false,
                        });
                    }
                    Err(error) => {
                        let _ = reply.send(Err(format!("Could not open Tablist page: {error}")));
                    }
                }
            }
            Event::UserEvent(Message::Loaded(id, url)) => {
                if let (Some(task), Some(view)) = (&mut pending, &webview) {
                    if task.id == id && task.next_poll.is_none() {
                        if !trusted_navigation(&url) {
                            if let Some(task) = pending.take() {
                                let _ = task.reply.send(Err("Tablist page navigated to an untrusted origin".into()));
                            }
                            webview = None;
                        } else if let Err(error) = view.evaluate_script(&format!(
                            "if (location.protocol === 'https:' && (location.hostname === 'tablist.net' || location.hostname === 'www.tablist.net') && !location.port) {{ {} }}",
                            task.script
                        )) {
                            if let Some(task) = pending.take() {
                                let _ = task.reply.send(Err(error.to_string()));
                            }
                            webview = None;
                        } else {
                            task.deadline = Instant::now() + Duration::from_secs(45);
                            task.next_poll = Some(Instant::now());
                        }
                    }
                }
            }
            Event::UserEvent(Message::Result(id, raw)) => {
                if let Some(task) = &mut pending {
                    if task.id == id {
                        task.polling = false;
                        match crate::tablist::parse_eval_json(&raw) {
                            Ok(value) if value.is_null() => {
                                task.next_poll = Some(Instant::now() + Duration::from_millis(100));
                            }
                            result => {
                                let result = result.and_then(|value| {
                                    if let Some(error) = value.get("error").and_then(|v| v.as_str()) {
                                        return Err(error.to_string());
                                    }
                                    value.get("data").cloned().ok_or_else(|| "Tablist returned an empty response".into())
                                });
                                if let Some(task) = pending.take() {
                                    let _ = task.reply.send(result);
                                }
                                webview = None;
                            }
                        }
                    }
                }
            }
            Event::UserEvent(Message::Finished(result)) => {
                outcome = result;
                *control = ControlFlow::Exit;
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) | Event::MainEventsCleared => {
                if pending.as_ref().is_some_and(|task| Instant::now() >= task.deadline) {
                    if let Some(task) = pending.take() {
                        let _ = task.reply.send(Err("Timed out obtaining Tablist data".into()));
                    }
                    webview = None;
                } else if let (Some(task), Some(view)) = (&mut pending, &webview) {
                    if !task.polling && task.next_poll.is_some_and(|time| Instant::now() >= time) {
                        let id = task.id;
                        let result_proxy = proxy.clone();
                        match view.evaluate_script_with_callback(
                            "location.protocol === 'https:' && (location.hostname === 'tablist.net' || location.hostname === 'www.tablist.net') && !location.port ? (window.__olooperTablistLookup === null ? null : JSON.stringify(window.__olooperTablistLookup)) : JSON.stringify({error: 'Tablist page navigated to an untrusted origin'})",
                            move |value| { let _ = result_proxy.send_event(Message::Result(id, value)); },
                        ) {
                            Ok(()) => task.polling = true,
                            Err(error) => {
                                if let Some(task) = pending.take() {
                                    let _ = task.reply.send(Err(error.to_string()));
                                }
                                webview = None;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    });
    outcome
}

#[cfg(test)]
mod tests {
    use super::{allowed_navigation, guarded_action, trusted_navigation};

    #[test]
    fn worker_panic_is_reported_instead_of_leaving_event_loop_waiting() {
        assert_eq!(
            guarded_action(|| panic!("simulated worker failure")),
            Err("Tablist helper encountered an internal error".into())
        );
        assert_eq!(
            guarded_action(|| Err("network failure".into())),
            Err("network failure".into())
        );
        assert_eq!(guarded_action(|| Ok(())), Ok(()));
    }

    #[test]
    fn navigation_stays_on_tablist_https() {
        assert!(trusted_navigation("https://tablist.net/looper/example"));
        assert!(trusted_navigation("https://www.tablist.net/"));
        assert!(!trusted_navigation("http://tablist.net/"));
        assert!(!trusted_navigation("https://tablist.net.evil.example/"));
        assert!(!trusted_navigation("https://user@tablist.net/"));
        assert!(!trusted_navigation("https://tablist.net:444/"));
        assert!(allowed_navigation(
            "https://www.google.com/recaptcha/api2/anchor"
        ));
        assert!(allowed_navigation(
            "https://www.recaptcha.net/recaptcha/api2/anchor"
        ));
        assert!(!trusted_navigation(
            "https://www.google.com/recaptcha/api2/anchor"
        ));
        assert!(!allowed_navigation("https://www.google.com/other"));
        assert!(!allowed_navigation(
            "https://www.google.com.evil.example/recaptcha/api2/anchor"
        ));
    }
}
