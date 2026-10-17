use std::{collections::HashMap, time::Duration};

use futures_util::future::join_all;
use rmcp::model::{CallToolResult, ContentBlock};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Bidi, Info, driver::Driver};

const MAX_SIDE: f64 = 8000.0;
// Base64 of a 5 MB image, the most a client accepts inline.
const MAX_IMAGE_B64: usize = 5 * 1024 * 1024 * 4 / 3;
const MAX_LOG_TEXT: usize = 500;

#[derive(Debug, Serialize, JsonSchema)]
pub struct StatusOutput {
    pub connected: bool,
    /// Why Firefox could not be reached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser: Option<Info>,
    /// Open top-level tabs.
    pub tabs: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TabAction {
    /// Every open tab with its handle, URL and title.
    #[default]
    List,
    /// A new tab (or window), optionally loading `url`.
    Open,
    /// Close the tabs in `tabs`.
    Close,
    /// Bring `tab` to the front.
    Activate,
    Reload,
    Back,
    Forward,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabsArgs {
    #[serde(default)]
    pub action: TabAction,
    /// Tab handle like "t2" for activate, reload, back and forward. Default the current tab.
    pub tab: Option<String>,
    /// Every tab to close, all in this one call.
    #[serde(default)]
    pub tabs: Vec<String>,
    /// URL for open.
    pub url: Option<String>,
    /// open: leave the current tab in front.
    #[serde(default)]
    pub background: bool,
    /// open: a new window instead of a tab.
    #[serde(default)]
    pub window: bool,
    /// list: also list each tab's frames (iframes), which take the same handles.
    #[serde(default)]
    pub frames: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Tab {
    /// Handle to pass as `tab`.
    pub tab: String,
    pub url: String,
    /// Page title; page-controlled text.
    pub title: Option<String>,
    /// Window number, 1-based in listing order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<usize>,
    /// The tab is the selected one in its window.
    pub visible: bool,
    /// The tab tools act on when `tab` is omitted.
    pub current: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<Frame>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Frame {
    pub tab: String,
    pub url: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Closed {
    pub tab: String,
    /// What the tab showed when it was closed.
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TabsOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tabs: Option<Vec<Tab>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab: Option<Tab>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<Vec<Closed>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    /// Return once the navigation starts.
    None,
    /// The DOM is parsed.
    Interactive,
    /// The page and its resources loaded.
    #[default]
    Complete,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NavigateArgs {
    /// http, https, file or about URL.
    pub url: String,
    pub tab: Option<String>,
    #[serde(default)]
    pub wait: Wait,
    /// Clamped to 1000..120000. Default 30000.
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    #[default]
    Png,
    Jpeg,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    /// Document CSS pixels from the top left of the page.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotArgs {
    pub tab: Option<String>,
    /// Capture only this element.
    #[serde(rename = "ref")]
    pub element: Option<String>,
    /// The whole scrollable page instead of the viewport.
    #[serde(default)]
    pub full_page: bool,
    /// A region of the page.
    pub clip: Option<Clip>,
    #[serde(default)]
    pub format: Format,
    /// jpeg quality 1..100. Default 80.
    pub quality: Option<u8>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogKind {
    #[default]
    All,
    Console,
    Network,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LogsArgs {
    #[serde(default)]
    pub kind: LogKind,
    /// Only this tab.
    pub tab: Option<String>,
    /// Only entries after this sequence number (the `next` of an earlier call). Default 0.
    #[serde(default)]
    pub since: u64,
    /// Clamped to 1..500. Default 100.
    pub limit: Option<usize>,
    /// Console errors, uncaught exceptions, HTTP 4xx/5xx and failed requests only.
    #[serde(default)]
    pub errors_only: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct LogEntry {
    pub seq: u64,
    /// console, javascript (uncaught error) or network.
    pub kind: String,
    pub tab: Option<String>,
    /// Page-controlled text, at most 500 characters.
    pub text: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct LogsOutput {
    pub entries: Vec<LogEntry>,
    /// Pass as `since` to get only newer entries.
    pub next: u64,
    /// More matching entries remain after this page.
    pub more: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DialogAction {
    #[default]
    List,
    Accept,
    Dismiss,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DialogArgs {
    #[serde(default)]
    pub action: DialogAction,
    /// The tab whose dialog to handle. Default: the only open dialog.
    pub tab: Option<String>,
    /// Text to enter into a prompt() before accepting.
    pub text: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Dialog {
    pub tab: String,
    /// alert, confirm, prompt or beforeunload.
    #[serde(rename = "type")]
    pub kind: String,
    /// Page-controlled text.
    pub message: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DialogOutput {
    /// Dialogs open now (list), or the one handled.
    pub dialogs: Vec<Dialog>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
}

impl<B: Bidi> Driver<B> {
    pub async fn status(&self) -> StatusOutput {
        let browser = match self.bidi().info().await {
            Ok(info) => info,
            Err(e) => return StatusOutput { connected: false, error: Some(e.to_string()), browser: None, tabs: 0 },
        };
        match self.send("browsingContext.getTree", json!({"maxDepth": 0})).await {
            Ok(tree) => {
                let tabs = tree["contexts"].as_array().map_or(0, Vec::len);
                StatusOutput { connected: true, error: None, browser: Some(browser), tabs }
            }
            Err(e) => StatusOutput { connected: false, error: Some(e), browser: Some(browser), tabs: 0 },
        }
    }

    pub async fn tabs(&self, args: TabsArgs) -> Result<TabsOutput, String> {
        let one = |tab| TabsOutput { tabs: None, tab: Some(tab), closed: None };
        match args.action {
            TabAction::List => Ok(TabsOutput { tabs: Some(self.list(args.frames).await?), tab: None, closed: None }),
            TabAction::Open => {
                if let Some(url) = &args.url {
                    check_url(url)?;
                }
                let kind = if args.window { "window" } else { "tab" };
                let created =
                    self.send("browsingContext.create", json!({"type": kind, "background": args.background})).await?;
                let context = created["context"].as_str().ok_or("Firefox returned no context for the new tab")?;
                self.tab_handle(context);
                if !args.background {
                    self.set_current(context);
                }
                if let Some(url) = &args.url {
                    let params = json!({"context": context, "url": url, "wait": "complete"});
                    self.send("browsingContext.navigate", params).await?;
                }
                Ok(one(self.describe_tab(context).await?))
            }
            TabAction::Close => Ok(TabsOutput { tabs: None, tab: None, closed: Some(self.close(&args.tabs).await?) }),
            TabAction::Activate => {
                let context = self.tab(args.tab.as_deref()).await?;
                self.send("browsingContext.activate", json!({"context": context})).await?;
                Ok(one(self.describe_tab(&context).await?))
            }
            TabAction::Reload => {
                let context = self.tab(args.tab.as_deref()).await?;
                self.send("browsingContext.reload", json!({"context": context, "wait": "complete"})).await?;
                Ok(one(self.describe_tab(&context).await?))
            }
            TabAction::Back | TabAction::Forward => {
                let context = self.tab(args.tab.as_deref()).await?;
                let delta = if args.action == TabAction::Back { -1 } else { 1 };
                self.send("browsingContext.traverseHistory", json!({"context": context, "delta": delta})).await?;
                Ok(one(self.describe_tab(&context).await?))
            }
        }
    }

    async fn list(&self, frames: bool) -> Result<Vec<Tab>, String> {
        let depth = if frames { json!({}) } else { json!({"maxDepth": 0}) };
        let tree = self.send("browsingContext.getTree", depth).await?;
        let contexts = tree["contexts"].as_array().cloned().unwrap_or_default();
        let mut windows: Vec<String> = Vec::new();
        let pages = join_all(
            contexts.iter().map(|c| self.run_json(c["context"].as_str().unwrap_or_default(), "metrics", vec![])),
        )
        .await;
        let current = self.tab(None).await.ok();
        let mut tabs = Vec::new();
        for (context, page) in contexts.iter().zip(pages) {
            let id = context["context"].as_str().unwrap_or_default();
            let window = context["clientWindow"].as_str().unwrap_or_default().to_string();
            let window = match windows.iter().position(|w| *w == window) {
                Some(n) => n + 1,
                None => {
                    windows.push(window);
                    windows.len()
                }
            };
            let page = page.unwrap_or_default();
            let mut nested = Vec::new();
            if frames {
                self.frames(context, &mut nested);
            }
            tabs.push(Tab {
                tab: self.tab_handle(id),
                url: context["url"].as_str().unwrap_or_default().to_string(),
                title: page["title"].as_str().map(String::from),
                window: Some(window),
                visible: page["visible"] == true,
                current: current.as_deref() == Some(id),
                frames: nested,
            });
        }
        Ok(tabs)
    }

    fn frames(&self, context: &Value, out: &mut Vec<Frame>) {
        for child in context["children"].as_array().into_iter().flatten() {
            out.push(Frame {
                tab: self.tab_handle(child["context"].as_str().unwrap_or_default()),
                url: child["url"].as_str().unwrap_or_default().to_string(),
            });
            self.frames(child, out);
        }
    }

    pub async fn describe_tab(&self, context: &str) -> Result<Tab, String> {
        let tree = self.send("browsingContext.getTree", json!({"root": context, "maxDepth": 0})).await?;
        let url = tree["contexts"][0]["url"].as_str().unwrap_or_default().to_string();
        let page = self.run_json(context, "metrics", vec![]).await.unwrap_or_default();
        let current = self.tab(None).await.ok();
        Ok(Tab {
            tab: self.tab_handle(context),
            url,
            title: page["title"].as_str().map(String::from),
            window: None,
            visible: page["visible"] == true,
            current: current.as_deref() == Some(context),
            frames: vec![],
        })
    }

    async fn close(&self, handles: &[String]) -> Result<Vec<Closed>, String> {
        if handles.is_empty() {
            return Err("close needs `tabs`, e.g. [\"t2\", \"t3\"]".into());
        }
        let tree = self.send("browsingContext.getTree", json!({"maxDepth": 0})).await?;
        let open: HashMap<String, String> = tree["contexts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                Some((c["context"].as_str()?.to_string(), c["url"].as_str().unwrap_or_default().to_string()))
            })
            .collect();
        let mut targets = Vec::new();
        for handle in handles {
            let context = self.lookup(handle)?;
            let url = open.get(&context).cloned().ok_or_else(|| format!("{handle} is not an open top-level tab"))?;
            targets.push((handle, context, url));
        }
        if targets.len() >= open.len() {
            return Err("that would close every tab and quit Firefox; open another tab first".into());
        }
        let mut closed = Vec::new();
        for (handle, context, url) in targets {
            let error = self.send("browsingContext.close", json!({"context": context})).await.err();
            closed.push(Closed { tab: handle.clone(), url, error });
        }
        Ok(closed)
    }

    pub async fn navigate(&self, args: NavigateArgs) -> Result<Tab, String> {
        check_url(&args.url)?;
        let context = self.tab(args.tab.as_deref()).await?;
        let wait = match args.wait {
            Wait::None => "none",
            Wait::Interactive => "interactive",
            Wait::Complete => "complete",
        };
        let timeout = Duration::from_millis(args.timeout_ms.unwrap_or(30_000).clamp(1000, 120_000));
        let params = json!({"context": context, "url": args.url, "wait": wait});
        self.send_for("browsingContext.navigate", params, timeout)
            .await
            .map_err(|e| format!("{e} (the page may still be loading; check with tabs or wait)"))?;
        self.describe_tab(&context).await
    }

    pub async fn screenshot(&self, args: ScreenshotArgs) -> Result<CallToolResult, String> {
        let chosen = [args.element.is_some(), args.full_page, args.clip.is_some()].iter().filter(|b| **b).count();
        if chosen > 1 {
            return Err("pass at most one of ref, full_page and clip".into());
        }
        let (context, origin, clip, what) = if let Some(handle) = &args.element {
            let element = self.element(handle)?;
            let clip = json!({"type": "element", "element": element.arg()});
            (element.context, "document", Some(clip), format!("element {handle}"))
        } else {
            let context = self.tab(args.tab.as_deref()).await?;
            let page = self.run_json(&context, "metrics", vec![]).await?;
            let dpr = page["dpr"].as_f64().unwrap_or(1.0);
            let (origin, clip, w, h, what) = match &args.clip {
                Some(c) => {
                    if c.width <= 0.0 || c.height <= 0.0 {
                        return Err("clip width and height must be positive".into());
                    }
                    let clip = json!({"type": "box", "x": c.x, "y": c.y, "width": c.width, "height": c.height});
                    ("document", Some(clip), c.width, c.height, "region")
                }
                None if args.full_page => {
                    let (w, h) = (page["width"].as_f64().unwrap_or(0.0), page["height"].as_f64().unwrap_or(0.0));
                    ("document", None, w, h, "full page")
                }
                None => {
                    let (w, h) =
                        (page["viewport"][0].as_f64().unwrap_or(0.0), page["viewport"][1].as_f64().unwrap_or(0.0));
                    ("viewport", None, w, h, "viewport")
                }
            };
            if w * dpr > MAX_SIDE || h * dpr > MAX_SIDE {
                return Err(format!(
                    "the {what} is {:.0}x{:.0} px, over the {MAX_SIDE} px limit; pass a clip of part of it",
                    w * dpr,
                    h * dpr
                ));
            }
            let what = format!("{what} of {}", self.tab_handle(&context));
            (context, origin, clip, what)
        };
        let mime = match args.format {
            Format::Png => json!({"type": "image/png"}),
            Format::Jpeg => {
                json!({"type": "image/jpeg", "quality": f64::from(args.quality.unwrap_or(80).clamp(1, 100)) / 100.0})
            }
        };
        let mut params = json!({"context": context, "origin": origin, "format": mime});
        if let Some(clip) = clip {
            params["clip"] = clip;
        }
        let shot = self.send("browsingContext.captureScreenshot", params).await?;
        let data = shot["data"].as_str().ok_or("Firefox returned no image data")?;
        if data.len() > MAX_IMAGE_B64 {
            return Err(format!(
                "the image is {} KB, over the 5 MB limit; use format jpeg, a clip or a ref",
                data.len() * 3 / 4 / 1024
            ));
        }
        let mime = mime["type"].as_str().unwrap_or("image/png").to_string();
        let note = format!("{what}, {mime}, {} KB", data.len() * 3 / 4 / 1024);
        Ok(CallToolResult::success(vec![ContentBlock::image(data, mime), ContentBlock::text(note)]))
    }

    pub async fn logs(&self, args: LogsArgs) -> Result<LogsOutput, String> {
        let limit = args.limit.unwrap_or(100).clamp(1, 500);
        let only = match &args.tab {
            Some(handle) => Some(self.lookup(handle)?),
            None => None,
        };
        let mut entries = Vec::new();
        let mut more = false;
        for event in self.bidi().events(args.since) {
            let p = &event.params;
            let (kind, context, error, text) = match event.method.as_str() {
                "log.entryAdded" if args.kind != LogKind::Network => {
                    let level = p["level"].as_str().unwrap_or("info");
                    let kind = if p["type"] == "javascript" { "javascript" } else { "console" };
                    let error = level == "error" || kind == "javascript";
                    (
                        kind,
                        &p["source"]["context"],
                        error,
                        format!("[{level}] {}", p["text"].as_str().unwrap_or_default()),
                    )
                }
                "network.responseCompleted" if args.kind != LogKind::Console => {
                    let status = p["response"]["status"].as_u64().unwrap_or(0);
                    let text = format!(
                        "{} {} {} ({})",
                        p["request"]["method"].as_str().unwrap_or("GET"),
                        status,
                        p["request"]["url"].as_str().unwrap_or_default(),
                        p["response"]["mimeType"].as_str().unwrap_or("?")
                    );
                    ("network", &p["context"], status >= 400, text)
                }
                "network.fetchError" if args.kind != LogKind::Console => {
                    let text = format!(
                        "{} failed {}: {}",
                        p["request"]["method"].as_str().unwrap_or("GET"),
                        p["request"]["url"].as_str().unwrap_or_default(),
                        p["errorText"].as_str().unwrap_or_default()
                    );
                    ("network", &p["context"], true, text)
                }
                _ => continue,
            };
            if (args.errors_only && !error) || (only.is_some() && context.as_str() != only.as_deref()) {
                continue;
            }
            if entries.len() == limit {
                more = true;
                break;
            }
            entries.push(LogEntry {
                seq: event.seq,
                kind: kind.into(),
                tab: context.as_str().map(|c| self.tab_handle(c)),
                text: truncate(&text, MAX_LOG_TEXT),
            });
        }
        let next = entries.last().map_or(args.since, |e| e.seq);
        Ok(LogsOutput { entries, next, more })
    }

    pub async fn dialog(&self, args: DialogArgs) -> Result<DialogOutput, String> {
        let mut open: Vec<(String, Value)> = Vec::new();
        for event in self.bidi().events(0) {
            let context = event.params["context"].as_str().unwrap_or_default().to_string();
            match event.method.as_str() {
                "browsingContext.userPromptOpened" => {
                    open.retain(|(c, _)| *c != context);
                    open.push((context, event.params));
                }
                "browsingContext.userPromptClosed" | "browsingContext.contextDestroyed" => {
                    open.retain(|(c, _)| *c != context)
                }
                _ => {}
            }
        }
        let dialog = |(context, p): &(String, Value)| Dialog {
            tab: self.tab_handle(context),
            kind: p["type"].as_str().unwrap_or_default().to_string(),
            message: truncate(p["message"].as_str().unwrap_or_default(), 2000),
        };
        if args.action == DialogAction::List {
            return Ok(DialogOutput { dialogs: open.iter().map(dialog).collect(), accepted: None });
        }
        let target = match &args.tab {
            Some(handle) => {
                let context = self.lookup(handle)?;
                open.iter().find(|(c, _)| *c == context).cloned().unwrap_or((context, json!({})))
            }
            None => match open.as_slice() {
                [one] => one.clone(),
                [] => return Err("no dialog is open".into()),
                many => {
                    let tabs: Vec<String> = many.iter().map(|(c, _)| self.tab_handle(c)).collect();
                    return Err(format!("dialogs are open in {}; pass tab", tabs.join(", ")));
                }
            },
        };
        let accept = args.action == DialogAction::Accept;
        let mut params = json!({"context": target.0, "accept": accept});
        if let Some(text) = &args.text {
            params["userText"] = json!(text);
        }
        self.send("browsingContext.handleUserPrompt", params).await?;
        Ok(DialogOutput { dialogs: vec![dialog(&target)], accepted: Some(accept) })
    }
}

/// Allows only the schemes a browsing agent needs; `javascript:` and `data:` would run or forge pages.
pub fn check_url(url: &str) -> Result<(), String> {
    let lower = url.trim_start().to_ascii_lowercase();
    if ["http://", "https://", "file://", "about:"].iter().any(|s| lower.starts_with(s)) {
        Ok(())
    } else {
        Err(format!("{url:?} must start with http://, https://, file:// or about:"))
    }
}

pub fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert!(check_url("https://example.com").is_ok());
        assert!(check_url("about:blank").is_ok());
        assert!(check_url("FILE:///tmp/x.html").is_ok());
        assert!(check_url("javascript:alert(1)").is_err());
        assert!(check_url("example.com").is_err());
    }

    #[test]
    fn truncates_on_chars() {
        assert_eq!(truncate("héllo", 2), "hé...");
        assert_eq!(truncate("hé", 2), "hé");
    }
}
