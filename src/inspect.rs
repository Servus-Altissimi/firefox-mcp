use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::{
    Bidi,
    browse::truncate,
    driver::{self, Driver},
    value::to_local,
};

const MAX_EVAL_CHARS: usize = 50_000;
const POLL: Duration = Duration::from_millis(200);

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotArgs {
    pub tab: Option<String>,
    /// Outline only this element's subtree.
    #[serde(rename = "ref")]
    pub element: Option<String>,
    /// Only controls (links, buttons, fields), no headings or text.
    #[serde(default)]
    pub interactive_only: bool,
    /// Clamped to 1..1000. Default 300.
    pub max_nodes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindArgs {
    pub tab: Option<String>,
    /// CSS selector.
    pub css: Option<String>,
    /// XPath expression.
    pub xpath: Option<String>,
    /// ARIA role, e.g. "button"; combine with `name`.
    pub role: Option<String>,
    /// Accessible name to match with `role`.
    pub name: Option<String>,
    /// Visible text, case-insensitive; matches the innermost elements containing it.
    pub text: Option<String>,
    /// Clamped to 1..200. Default 20.
    pub max: Option<usize>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Match {
    #[serde(rename = "ref")]
    pub element: String,
    /// Role, name and state, as in a snapshot line.
    pub line: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FindOutput {
    pub tab: String,
    pub matches: Vec<Match>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadArgs {
    pub tab: Option<String>,
    /// Read only this element.
    #[serde(rename = "ref")]
    pub element: Option<String>,
    /// outerHTML instead of rendered text.
    #[serde(default)]
    pub html: bool,
    /// Characters to skip. Default 0.
    #[serde(default)]
    pub offset: usize,
    /// Clamped to 1..100000. Default 20000.
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvalArgs {
    pub tab: Option<String>,
    /// A JavaScript expression; a returned promise is awaited.
    pub expression: Option<String>,
    /// Instead of `expression`: a function like "(el, n) => el.value.repeat(n)", called with `refs` then `args`.
    pub function: Option<String>,
    /// Element refs passed first to `function`, as DOM elements.
    #[serde(default)]
    pub refs: Vec<String>,
    /// JSON values passed to `function` after the refs.
    #[serde(default)]
    pub args: Vec<Value>,
    /// Clamped to 1000..120000. Default 30000.
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct EvalOutput {
    /// The result as JSON; DOM nodes become element refs like "e12".
    pub result: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WaitState {
    /// selector: matches a shown element (default for selector).
    Visible,
    /// selector: matches nothing shown.
    Hidden,
    /// selector: matches any element.
    Attached,
    /// selector: matches nothing.
    Detached,
    /// text: on the page (default for text).
    Present,
    /// text: not on the page.
    Absent,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitArgs {
    pub tab: Option<String>,
    /// CSS selector to wait for.
    pub selector: Option<String>,
    /// Text to wait for in the page's rendered text (case-sensitive).
    pub text: Option<String>,
    /// Wait until the document finished loading.
    #[serde(default)]
    pub load: bool,
    pub state: Option<WaitState>,
    /// Clamped to 100..60000. Default 10000.
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct WaitOutput {
    pub elapsed_ms: u64,
    /// The element found, for selector with visible or attached.
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub element: Option<String>,
}

impl<B: Bidi> Driver<B> {
    /// The tab of `element` if given, else `tab`, else the current tab, plus the element's argument.
    async fn scope(&self, tab: Option<&str>, element: Option<&str>) -> Result<(String, Value), String> {
        match element {
            Some(handle) => {
                let element = self.element(handle)?;
                Ok((element.context.clone(), element.arg()))
            }
            None => Ok((self.tab(tab).await?, json!({"type": "null"}))),
        }
    }

    pub async fn snapshot(&self, args: SnapshotArgs) -> Result<String, String> {
        let (context, root) = self.scope(args.tab.as_deref(), args.element.as_deref()).await?;
        let max = args.max_nodes.unwrap_or(300).clamp(1, 1000);
        let page = self.run_json(&context, "metrics", vec![]).await?;
        let options = vec![root, to_local(&json!(max)), to_local(&json!(args.interactive_only))];
        let outline = self.run_json(&context, "snapshot", options).await?;
        let mut text = format!(
            "{} {} {}\n",
            self.tab_handle(&context),
            page["url"].as_str().unwrap_or_default(),
            serde_json::to_string(page["title"].as_str().unwrap_or_default()).unwrap_or_default()
        );
        let refs = outline["els"].as_array().cloned().unwrap_or_default();
        let rows = outline["rows"].as_array().cloned().unwrap_or_default();
        for (handle, row) in refs.iter().zip(&rows) {
            let depth = row[0].as_u64().unwrap_or(0).min(40) as usize;
            text.push_str(&format!(
                "{}{} {}\n",
                "  ".repeat(depth),
                handle.as_str().unwrap_or("?"),
                row[1].as_str().unwrap_or("")
            ));
        }
        let total = outline["total"].as_u64().unwrap_or(0);
        if total as usize > rows.len() {
            text.push_str(&format!(
                "(showing {} of {total} elements; pass a ref to outline part of the page, or raise max_nodes up to 1000)\n",
                rows.len()
            ));
        }
        if rows.is_empty() {
            text.push_str("(nothing shown)\n");
        }
        Ok(text)
    }

    pub async fn find(&self, args: FindArgs) -> Result<FindOutput, String> {
        let max = args.max.unwrap_or(20).clamp(1, 200);
        let given = [args.css.is_some(), args.xpath.is_some(), args.role.is_some(), args.text.is_some()];
        if given.iter().filter(|g| **g).count() != 1 {
            return Err("pass exactly one of css, xpath, role or text".into());
        }
        if args.name.is_some() && args.role.is_none() {
            return Err("name only works together with role".into());
        }
        let context = self.tab(args.tab.as_deref()).await?;
        // text and css go through page.js so they pierce open shadow roots; locateNodes (xpath, role) does not.
        let scripted = match (&args.text, &args.css) {
            (Some(text), _) => Some(("findText", text)),
            (_, Some(css)) => Some(("findCss", css)),
            _ => None,
        };
        let nodes: Vec<Value> = if let Some((function, needle)) = scripted {
            let found = self.run(&context, function, vec![to_local(&json!(needle)), to_local(&json!(max))]).await?;
            found["value"].as_array().cloned().unwrap_or_default()
        } else {
            let locator = match (&args.xpath, &args.role) {
                (Some(xpath), _) => json!({"type": "xpath", "value": xpath}),
                (_, Some(role)) => {
                    let mut value = json!({"role": role});
                    if let Some(name) = &args.name {
                        value["name"] = json!(name);
                    }
                    json!({"type": "accessibility", "value": value})
                }
                _ => unreachable!("exactly one locator was checked above"),
            };
            let found = self
                .send(
                    "browsingContext.locateNodes",
                    json!({"context": context, "locator": locator, "maxNodeCount": max}),
                )
                .await?;
            found["nodes"].as_array().cloned().unwrap_or_default()
        };
        let args: Vec<Value> =
            nodes.iter().filter_map(|n| n["sharedId"].as_str()).map(|s| json!({"sharedId": s})).collect();
        let lines = if args.is_empty() { json!([]) } else { self.run_json(&context, "describe", args).await? };
        let matches = nodes
            .iter()
            .zip(lines.as_array().into_iter().flatten())
            .filter_map(|(node, line)| {
                Some(Match {
                    element: self.element_handle(&context, node)?,
                    line: line.as_str().unwrap_or_default().into(),
                })
            })
            .collect();
        Ok(FindOutput { tab: self.tab_handle(&context), matches })
    }

    pub async fn read(&self, args: ReadArgs) -> Result<String, String> {
        let (context, root) = self.scope(args.tab.as_deref(), args.element.as_deref()).await?;
        let max = args.max_chars.unwrap_or(20_000).clamp(1, 100_000);
        let page = self.run_json(&context, "metrics", vec![]).await?;
        let body = self.run_json(&context, "readText", vec![root, to_local(&json!(args.html))]).await?;
        let body = body.as_str().unwrap_or_default();
        let total = body.chars().count();
        let chunk: String = body.chars().skip(args.offset).take(max).collect();
        let end = args.offset.min(total) + chunk.chars().count();
        let mut text = format!(
            "{} {} | characters {}-{} of {}\n\n{chunk}",
            self.tab_handle(&context),
            page["url"].as_str().unwrap_or_default(),
            args.offset.min(total),
            end,
            total
        );
        if end < total {
            text.push_str(&format!("\n\n(more: pass offset={end})"));
        }
        Ok(text)
    }

    pub async fn eval(&self, args: EvalArgs) -> Result<EvalOutput, String> {
        let timeout = Duration::from_millis(args.timeout_ms.unwrap_or(30_000).clamp(1000, 120_000));
        let (context, remote) = match (&args.expression, &args.function) {
            (Some(expression), None) => {
                if !args.refs.is_empty() || !args.args.is_empty() {
                    return Err("refs and args go with function, not expression".into());
                }
                let context = self.tab(args.tab.as_deref()).await?;
                let params = json!({
                    "expression": expression, "target": {"context": context},
                    "awaitPromise": true, "userActivation": true,
                });
                let reply = self.send_for("script.evaluate", params, timeout).await?;
                (context.clone(), driver::result(reply)?)
            }
            (None, Some(function)) => {
                let elements = args.refs.iter().map(|r| self.element(r)).collect::<Result<Vec<_>, _>>()?;
                let context = match elements.first() {
                    Some(first) => {
                        if elements.iter().any(|e| e.context != first.context) {
                            return Err("all refs must be in the same tab or frame".into());
                        }
                        first.context.clone()
                    }
                    None => self.tab(args.tab.as_deref()).await?,
                };
                let mut call_args: Vec<Value> = elements.iter().map(|e| e.arg()).collect();
                call_args.extend(args.args.iter().map(to_local));
                (context.clone(), self.call(&context, function, call_args, timeout).await?)
            }
            _ => return Err("pass exactly one of expression or function".into()),
        };
        let result = self.json(&context, &remote);
        let size = result.to_string().chars().count();
        if size > MAX_EVAL_CHARS {
            return Err(format!(
                "the result is {size} characters, over {MAX_EVAL_CHARS}; return less (slice or pick fields)"
            ));
        }
        Ok(EvalOutput { result })
    }

    pub async fn wait(&self, args: WaitArgs) -> Result<WaitOutput, String> {
        let given = [args.selector.is_some(), args.text.is_some(), args.load].iter().filter(|g| **g).count();
        if given != 1 {
            return Err("pass exactly one of selector, text or load".into());
        }
        let state = match (&args.selector, &args.text, args.state) {
            (Some(_), _, None) => WaitState::Visible,
            (_, Some(_), None) => WaitState::Present,
            (
                Some(_),
                _,
                Some(s @ (WaitState::Visible | WaitState::Hidden | WaitState::Attached | WaitState::Detached)),
            ) => s,
            (_, Some(_), Some(s @ (WaitState::Present | WaitState::Absent))) => s,
            (_, _, None) => WaitState::Present,
            (_, _, Some(s)) => return Err(format!("state {s:?} does not fit this wait").to_lowercase()),
        };
        let state_name = serde_json::to_value(state).unwrap_or_default();
        let context = self.tab(args.tab.as_deref()).await?;
        let timeout = Duration::from_millis(args.timeout_ms.unwrap_or(10_000).clamp(100, 60_000));
        let start = Instant::now();
        loop {
            let outcome = if args.load {
                self.run_json(&context, "metrics", vec![]).await.map(|m| json!(m["ready"] == "complete"))
            } else {
                let probe = [json!(args.selector), json!(args.text), state_name.clone()].iter().map(to_local).collect();
                self.run_json(&context, "probe", probe).await
            };
            match outcome {
                Ok(Value::Bool(false)) | Ok(Value::Null) => {}
                Ok(Value::String(handle)) => {
                    return Ok(WaitOutput { elapsed_ms: start.elapsed().as_millis() as u64, element: Some(handle) });
                }
                Ok(_) => return Ok(WaitOutput { elapsed_ms: start.elapsed().as_millis() as u64, element: None }),
                // A bad selector never heals; other errors come and go while a page navigates.
                Err(e) if e.starts_with("page script threw") => return Err(e),
                Err(_) => {}
            }
            if start.elapsed() >= timeout {
                let what = match (&args.selector, &args.text) {
                    (Some(s), _) => format!("selector {s:?} to be {}", state_name.as_str().unwrap_or_default()),
                    (_, Some(t)) => {
                        format!("text {:?} to be {}", truncate(t, 80), state_name.as_str().unwrap_or_default())
                    }
                    _ => "the page to finish loading".into(),
                };
                return Err(format!("timed out after {} ms waiting for {what}", timeout.as_millis()));
            }
            tokio::time::sleep(POLL).await;
        }
    }
}
